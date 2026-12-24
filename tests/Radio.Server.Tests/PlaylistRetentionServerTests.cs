using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>
/// Retention des lignes jouees cote serveur (retour staging du 2026-09-23) : ce que la retention retire de la memoire disparait aussi
/// de PlaylistEntries (l'as-run reste l'historique) et n'est pas ressuscite par PlaylistStore.LoadAsync au redemarrage.
/// </summary>
public sealed class PlaylistRetentionServerTests : IAsyncDisposable
{
    private static readonly TimeZoneInfo Plus2 = TimeZoneInfo.CreateCustomTimeZone("test+02", TimeSpan.FromHours(2), "UTC+2", "UTC+2");
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly int _stationId;
    private AudioEngine? _audio;
    private DurableWriter? _writer;
    private StationPlayoutService? _service;

    public PlaylistRetentionServerTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RET", Name = "Retention", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
    }

    private RadioDbContext Db() => new(_options);

    private static PlaylistEntry Entry(string title, EntryStatus status = EntryStatus.Queued, DateTime? endedUtc = null) => new()
    {
        Title = title,
        Artist = "A",
        FilePath = $"/m/{title}.flac",
        DurationMs = 180_000,
        Cues = new CuePointsDto(0, 180_000, null, null, null, null, null, 0),
        Status = status,
        StartedAtUtc = endedUtc?.AddMinutes(-3),
        EndedAtUtc = endedUtc,
    };

    [Fact]
    public async Task Purged_played_rows_are_deleted_and_not_reloaded_at_next_start()
    {
        _writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, _writer);
        var pl = await store.LoadAsync();
        var hourStart = new DateTime(2026, 9, 23, 13, 0, 0, DateTimeKind.Utc);
        pl.Append(Entry("vieux-1", EntryStatus.Played, hourStart.AddMinutes(-30)));
        pl.Append(Entry("vieux-2", EntryStatus.Skipped, hourStart.AddMinutes(-2)));
        pl.Append(Entry("vieux-3", EntryStatus.Error, hourStart.AddSeconds(-1)));
        pl.Append(Entry("heure-courante", EntryStatus.Played, hourStart.AddMinutes(4)));
        pl.Append(Entry("a-venir"));
        (await _writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        using (var db = Db()) (await db.PlaylistEntries.CountAsync(r => r.StationId == _stationId)).Should().Be(5);

        PlaylistRetention.Apply(pl, hourStart).Should().Be(3);
        (await _writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();

        using (var db = Db())
        {
            var titles = await db.PlaylistEntries.Where(r => r.StationId == _stationId).OrderBy(r => r.Sequence).Select(r => r.Title).ToListAsync();
            titles.Should().Equal(new[] { "heure-courante", "a-venir" }, "les lignes purgees ne restent pas en base (l'as-run est l'historique)");
        }

        // Redemarrage : un nouveau magasin ne ressuscite rien.
        var reloaded = await new PlaylistStore(_stationId, Db, _writer).LoadAsync();
        reloaded.Snapshot().Select(e => e.Title).Should().Equal("heure-courante", "a-venir");
        reloaded.Snapshot().Select(e => e.Status).Should().Equal(EntryStatus.Played, EntryStatus.Queued);
    }

    [Fact]
    public async Task Rows_reloaded_at_start_are_deleted_when_the_first_retention_pass_prunes_them()
    {
        // Retour de relecture : les lignes rechargees par LoadAsync doivent etre connues du diff de persistance, sinon la premiere
        // passe de l'arbitre (des le premier tick) les retire de la memoire sans les supprimer de la base et elles reviennent
        // a chaque redemarrage, en s'accumulant.
        _writer = new DurableWriter(Db);
        var hourStart = new DateTime(2026, 9, 23, 13, 0, 0, DateTimeKind.Utc);
        var first = await new PlaylistStore(_stationId, Db, _writer).LoadAsync();
        first.Append(Entry("vieux-1", EntryStatus.Played, hourStart.AddMinutes(-30)));
        first.Append(Entry("vieux-2", EntryStatus.Skipped, hourStart.AddMinutes(-2)));
        first.Append(Entry("heure-courante", EntryStatus.Played, hourStart.AddMinutes(4)));
        first.Append(Entry("a-venir"));
        (await _writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        using (var db = Db()) (await db.PlaylistEntries.CountAsync(r => r.StationId == _stationId)).Should().Be(4);
        var writtenAt = DateTime.UtcNow;

        // Redemarrage : nouveau magasin, les 4 lignes reviennent en memoire.
        var restarted = await new PlaylistStore(_stationId, Db, _writer).LoadAsync();
        restarted.Snapshot().Select(e => e.Title).Should().Equal("vieux-1", "vieux-2", "heure-courante", "a-venir");

        // Un ajout ne reecrit pas les lignes rechargees telles quelles (le diff part de l'etat en base, pas d'un dictionnaire vide).
        restarted.Append(Entry("nouveau"));
        (await _writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        using (var db = Db())
        {
            var rewritten = await db.PlaylistEntries.Where(r => r.StationId == _stationId && r.UpdatedAtUtc > writtenAt).Select(r => r.Title).ToListAsync();
            rewritten.Should().Equal(new[] { "nouveau" }, "seule la nouvelle ligne est ecrite");
        }

        // Premiere passe de la retention apres le redemarrage : l'heure precedente part de la memoire ET de la base.
        PlaylistRetention.Apply(restarted, hourStart).Should().Be(2);
        (await _writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        using (var db = Db())
        {
            var titles = await db.PlaylistEntries.Where(r => r.StationId == _stationId).OrderBy(r => r.Sequence).Select(r => r.Title).ToListAsync();
            titles.Should().Equal(new[] { "heure-courante", "a-venir", "nouveau" }, "les lignes rechargees puis purgees quittent PlaylistEntries");
        }

        // Troisieme demarrage : rien ne revient.
        var third = await new PlaylistStore(_stationId, Db, _writer).LoadAsync();
        third.Snapshot().Select(e => e.Title).Should().Equal("heure-courante", "a-venir", "nouveau");
        third.Snapshot().Select(e => e.Status).Should().Equal(EntryStatus.Played, EntryStatus.Queued, EntryStatus.Queued);
    }

    [Fact]
    public async Task Done_rows_beyond_the_reload_window_are_deleted_at_load()
    {
        // Les lignes terminees au-dela de la fenetre rechargee ne sont jamais vues par le diff : LoadAsync les supprime (fuites
        // anterieures a la retention sur le staging comprises), sinon elles s'accumulent en base a chaque redemarrage.
        _writer = new DurableWriter(Db);
        var ended = new DateTime(2026, 9, 23, 13, 5, 0, DateTimeKind.Utc);
        var first = await new PlaylistStore(_stationId, Db, _writer).LoadAsync();
        int total = PlaylistStore.LoadedDoneWindow + 5;
        for (int i = 0; i < total; i++) first.Append(Entry($"j-{i:00}", EntryStatus.Played, ended.AddSeconds(i)));
        first.Append(Entry("a-venir"));
        (await _writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        using (var db = Db()) (await db.PlaylistEntries.CountAsync(r => r.StationId == _stationId)).Should().Be(total + 1);

        var restarted = await new PlaylistStore(_stationId, Db, _writer).LoadAsync();
        var titles = restarted.Snapshot().Select(e => e.Title).ToList();
        titles.Should().HaveCount(PlaylistStore.LoadedDoneWindow + 1);
        titles.First().Should().Be("j-05", "les 5 plus anciennes ne sont pas rechargees");
        titles.Last().Should().Be("a-venir");

        using (var db = Db())
        {
            var inDb = await db.PlaylistEntries.Where(r => r.StationId == _stationId).OrderBy(r => r.Sequence).Select(r => r.Title).ToListAsync();
            inDb.Should().Equal(titles, "les lignes terminees hors fenetre sont supprimees de la base au chargement");
        }
        // Les lignes rechargees ont perdu 5 positions (sequences 5..55 en base, 0..50 en memoire) : le premier changement les renumerote.
        restarted.Append(Entry("nouveau"));
        (await _writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        using (var db = Db())
        {
            var sequences = await db.PlaylistEntries.Where(r => r.StationId == _stationId).OrderBy(r => r.Sequence).Select(r => r.Sequence).ToListAsync();
            sequences.Should().Equal(Enumerable.Range(0, PlaylistStore.LoadedDoneWindow + 2), "les positions en base suivent la memoire");
        }
    }

    [SkippableFact]
    public async Task Service_prunes_the_previous_hour_in_memory_and_in_the_database()
    {
        Skip.If(_ffmpeg is null, "ffmpeg introuvable");
        var fmt = new AudioFormat(48000, 2);
        _audio = new AudioEngine(fmt, new NullAudioBackend(), new FfmpegDecoderFactory(_ffmpeg!), new AudioEngineOptions(PlayerRingSeconds: 1));
        var bus = _audio.CreateBus("ON AIR");
        _audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, fmt, 20));
        _writer = new DurableWriter(Db);
        // Un studio fictif tient l'antenne : le serveur reste en veille et ne lit aucun fichier ; l'automation est arretee.
        var locks = new AirLockService(Db);
        (await locks.TryAcquireAsync(_stationId, "studio-test", "Studio test", LockHolderKind.Client, TimeSpan.FromHours(1))).Granted.Should().BeTrue();
        _service = new StationPlayoutService(_stationId, "RET", Db, _audio, bus, locks, _writer,
            options: new StationPlayoutOptions(Automation: new AutomationOptions(CheckFilesExist: false), TimeZone: Plus2));
        await _service.StartAsync();
        _service.Engine.Stop();

        // « Maintenant » fictif dans trois heures : la purge automatique de l'arbitre (horloge reelle) ne voit rien d'ancien,
        // seul l'appel explicite du test decide. Une ligne finie 10 min avant le debut de l'heure locale, une dans l'heure, une a venir.
        var now = DateTime.UtcNow.AddHours(3);
        var hourStart = PlaylistRetention.HourStartUtc(now, Plus2);
        var pl = _service.Store.Playlist;
        pl.Append(Entry("heure-precedente", EntryStatus.Played, hourStart.AddMinutes(-10)));
        pl.Append(Entry("heure-courante", EntryStatus.Played, hourStart.AddMinutes(1)));
        pl.Append(Entry("a-venir"));
        (await _writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();

        _service.PrunePlayed(now).Should().Be(1);

        _service.GetState().Playlist.Select(e => e.Title).Should().Equal("heure-courante", "a-venir");
        (await _writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        using (var db = Db())
            (await db.PlaylistEntries.Where(r => r.StationId == _stationId).OrderBy(r => r.Sequence).Select(r => r.Title).ToListAsync()).Should().Equal("heure-courante", "a-venir");
        var reloaded = await new PlaylistStore(_stationId, Db, _writer).LoadAsync();
        reloaded.Snapshot().Select(e => e.Title).Should().Equal(new[] { "heure-courante", "a-venir" }, "pas ressuscitee au redemarrage");

        // Passage a l'heure suivante : l'heure courante devient l'heure precedente et disparait ; la suite reste.
        _service.PrunePlayed(now.AddHours(1)).Should().Be(1);
        _service.GetState().Playlist.Select(e => e.Title).Should().Equal("a-venir");
        _service.PrunePlayed(now.AddHours(1)).Should().Be(0);
    }

    public async ValueTask DisposeAsync()
    {
        if (_service is not null) await _service.DisposeAsync();
        if (_writer is not null) await _writer.DisposeAsync();
        _audio?.Dispose();
        _database.Dispose();
    }
}
