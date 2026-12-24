using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// « Régénérer la suite » : cas trouves a la relecture. Fin d'heure de la PLAYLIST apres remplacement (lignes gardees comprises),
/// heure fixe gardee, top d'une heure a venir, meme element a deux creneaux, annulation apres le remplacement.
/// Horloge FLASH : flash d'info a :00 (heure fixe), musique jusqu'a :30, le meme flash a :30 (heure fixe), musique jusqu'a la fin.
/// </summary>
public sealed class RegenerateLoadedHourReviewTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly int _musicCat;
    private readonly long _flash;

    public RegenerateLoadedHourReviewTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
        db.Categories.AddRange(mus, jin);
        db.SaveChanges();
        _musicCat = mus.Id;
        for (int i = 0; i < 400; i++)
        {
            int sec = 180 + (i * 7) % 61;
            string path = $"/m/{i:D6}.flac";
            db.MediaItems.Add(new MediaItem
            {
                StationId = st.Id,
                CategoryId = mus.Id,
                Kind = ItemKind.Music,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = $"Titre {i:D4}",
                Artist = $"Artiste {i % 60:D3}",
                Album = $"Album {i / 12}",
                Energy = 1 + i % 10,
                DurationMs = sec * 1000,
                AutoCueOutMs = sec * 1000,
                AutoSegueMs = sec * 1000 - 4000,
                SearchText = "x",
            });
        }
        for (int j = 0; j < 3; j++)
        {
            string path = $"/j/{j}.wav";
            db.MediaItems.Add(new MediaItem { StationId = st.Id, CategoryId = jin.Id, Kind = ItemKind.Jingle, FilePath = path, FilePathHash = RadioDbContext.HashPath(path), Title = $"Jingle {j}", Artist = "", DurationMs = 8000, SearchText = "j" });
        }
        var flash = new MediaItem { StationId = st.Id, Kind = ItemKind.News, FilePath = "/n/flash.wav", FilePathHash = RadioDbContext.HashPath("/n/flash.wav"), Title = "Flash info", Artist = "", DurationMs = 60_000, AutoCueOutMs = 60_000, SearchText = "flash" };
        db.MediaItems.Add(flash);
        db.SaveChanges();
        _flash = flash.Id;
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Db() => new(_options);

    /// <summary>« Maintenant » fige pour le test (le chargeur le relit au moment de lire et de remplacer).</summary>
    private static Task<LoadedHourRegenerationDto> Regen(LogLoader loader, int station, PlaylistStore store, DateTime hour, DateTime now, bool confirmed, string? by = null, string? from = null,
        string? token = null, CancellationToken ct = default)
        => loader.RegenerateLoadedHourAsync(station, store, hour, () => now, confirmed, token, by, from, ct: ct);

    private async Task<(SchedulingService Svc, PlaylistStore Store, LogLoader Loader, DurableWriter Writer)> OnAirAsync(bool flashClock)
    {
        var svc = new SchedulingService(Db);
        await svc.CreateDefaultProgrammingAsync(_stationId);
        if (flashClock)
        {
            var none = new PickSourceDto(null, null, null, null, null, null, null, null);
            var music = new PickSourceDto(_musicCat, null, null, null, null, null, null, null);
            var clock = await svc.SaveClockAsync(new ClockDto(0, _stationId, "FLASH", "Flash", null, null, new[]
            {
                new ClockSlotDto(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, none, null, null),
                new ClockSlotDto(0, 1, ClockSlotKind.Item, "Flash", 0, 0, _flash, null, none, null, null),
                new ClockSlotDto(0, 2, ClockSlotKind.Fill, "Musique", 0, 0, null, null, music, null, null),
                new ClockSlotDto(0, 3, ClockSlotKind.Item, "Flash", 30 * 60_000, 1, _flash, null, none, null, null),
                new ClockSlotDto(0, 4, ClockSlotKind.Fill, "Musique", 0, 0, null, null, music, null, null),
            }));
            var cells = new List<GridAssignmentDto>();
            for (int d = 0; d < 7; d++) for (int h = 0; h < 24; h++) cells.Add(new GridAssignmentDto(d, h, clock.Id));
            await svc.SetGridAsync(_stationId, cells);
        }
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 1));
        var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(10));
        return (svc, store, loader, writer);
    }

    /// <summary>L'antenne joue la ligne de l'heure T0 en cours a <paramref name="at"/> (les precedentes jouees) ; rend la ligne a l'antenne.</summary>
    private static PlaylistEntry AirAt(PlaylistStore store, DateTime at)
    {
        PlaylistEntry? playing = null;
        store.Playlist.Mutate(list =>
        {
            var hour = list.Where(e => e.LogHourUtc == T0).ToList();
            int k = hour.FindLastIndex(e => e.ScheduledAtUtc <= at);
            for (int i = 0; i < k; i++) { hour[i].Status = EntryStatus.Played; hour[i].StartedAtUtc = hour[i].ScheduledAtUtc; hour[i].EndedAtUtc = hour[i].ScheduledAtUtc + hour[i].AirLength; }
            playing = hour[k];
            playing.Status = EntryStatus.Playing;
            playing.StartedAtUtc = playing.ScheduledAtUtc;
        });
        return playing!;
    }

    /// <summary>Fin prevue de la derniere ligne de l'heure dans la playlist (lignes gardees comprises).</summary>
    private static DateTime ProjectedEnd(PlaylistStore store, DateTime hour, DateTime now)
    {
        var list = store.Playlist.Snapshot();
        var starts = LoadedHourTail.ProjectStarts(list, now);
        var last = list.Last(e => e.LogHourUtc == hour && e.IsPending);
        return starts[last.Id] + last.AirLength;
    }

    private static void Retouch(PlaylistStore store, PlaylistEntry e) => store.Playlist.UpdateCues(e.Id, e.Cues with { CueInMs = e.Cues.CueInMs + 200 }).Should().BeTrue();

    [Fact]
    public async Task Lines_kept_after_the_resume_point_keep_their_time_and_the_hour_still_ends_at_its_top()
    {
        var (_, store, loader, writer) = await OnAirAsync(flashClock: false);
        await using var _ = writer;
        AirAt(store, T0.AddMinutes(7));
        var now = T0.AddMinutes(7).AddSeconds(5);
        var pending = store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0 && e.IsPending).ToList();
        var soft40 = pending.Single(e => e.Timing == EntryTiming.Soft && e.FixedTimeUtc == T0.AddMinutes(40));
        Retouch(store, pending[6]);
        Retouch(store, soft40);
        Retouch(store, pending[^2]);
        var endBefore = ProjectedEnd(store, T0, now);

        var res = await Regen(loader, _stationId, store, T0, now, true);
        res.Applied.Should().BeTrue(res.Refusal);
        var after = store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0 && e.IsPending).ToList();
        after.Count(e => e.Timing == EntryTiming.Soft && e.FixedTimeUtc == T0.AddMinutes(40)).Should().Be(1, "un seul jingle de :40, celui qu'on a garde");
        after.Should().Contain(e => e.Id == soft40.Id);
        var endAfter = ProjectedEnd(store, T0, now);
        (endAfter - endBefore).Duration().Should().BeLessThan(TimeSpan.FromSeconds(30), $"la fin d'heure de la playlist ne bouge pas (avant {endBefore:HH:mm:ss}, après {endAfter:HH:mm:ss})");
    }

    [Fact]
    public async Task A_kept_fixed_time_line_is_not_drawn_a_second_time()
    {
        var (_, store, loader, writer) = await OnAirAsync(flashClock: true);
        await using var _ = writer;
        AirAt(store, T0.AddMinutes(10));
        var now = T0.AddMinutes(10).AddSeconds(5);
        var flash30 = store.Playlist.Snapshot().Single(e => e.LogHourUtc == T0 && e.IsPending && e.Timing == EntryTiming.Hard && e.FixedTimeUtc == T0.AddMinutes(30));
        Retouch(store, flash30);

        var res = await Regen(loader, _stationId, store, T0, now, true);
        res.Applied.Should().BeTrue(res.Refusal);
        store.Playlist.Snapshot().Count(e => e.LogHourUtc == T0 && e.IsPending && e.Timing == EntryTiming.Hard && e.FixedTimeUtc == T0.AddMinutes(30))
            .Should().Be(1, "jamais deux départs à heure fixe à :30");
    }

    [Fact]
    public async Task An_upcoming_hour_keeps_its_fixed_top()
    {
        var (_, store, loader, writer) = await OnAirAsync(flashClock: true);
        await using var _ = writer;
        AirAt(store, T0.AddMinutes(10));
        var up = await Regen(loader, _stationId, store, T0.AddHours(1), T0.AddMinutes(10).AddSeconds(5), true);
        up.Applied.Should().BeTrue(up.Refusal);
        var next = store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0.AddHours(1)).ToList();
        next[0].Timing.Should().Be(EntryTiming.Hard, "le top de l'heure suivante reste à heure fixe");
        next[0].FixedTimeUtc.Should().Be(T0.AddHours(1));
    }

    [Fact]
    public async Task A_fixed_time_first_in_the_rest_keeps_its_time()
    {
        var (_, store, loader, writer) = await OnAirAsync(flashClock: true);
        await using var _ = writer;
        // Le flash de :30 est la premiere ligne a remplacer, a plus de 45 s : il reste a heure fixe.
        AirAt(store, T0.AddMinutes(29));
        var res = await Regen(loader, _stationId, store, T0, T0.AddMinutes(29), true);
        res.Applied.Should().BeTrue(res.Refusal);
        var first = store.Playlist.Snapshot().First(e => e.LogHourUtc == T0 && e.IsPending);
        first.MediaItemId.Should().Be(_flash);
        first.Timing.Should().Be(EntryTiming.Hard);
        first.FixedTimeUtc.Should().Be(T0.AddMinutes(30));
    }

    [Fact]
    public async Task The_same_item_at_two_slots_is_told_apart_by_its_slot_the_flash_already_aired_does_not_come_back()
    {
        var (_, store, loader, writer) = await OnAirAsync(flashClock: true);
        await using var _ = writer;
        AirAt(store, T0.AddMinutes(22));
        var res = await Regen(loader, _stationId, store, T0, T0.AddMinutes(22).AddSeconds(5), true);
        res.Applied.Should().BeTrue(res.Refusal);
        var after = store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0).ToList();
        after.Count(e => e.MediaItemId == _flash).Should().Be(2, "le flash de :00 déjà passé et celui de :30, jamais un troisième");
        after.Where(e => e.IsPending).First().MediaItemId.Should().NotBe(_flash, "le flash de :00 ne rouvre pas la suite");
    }

    // ------------------------------------------------------------------ lecture et remplacement, sans base

    private static readonly DateTime Now = T0.AddMinutes(12);

    private static PlaylistEntry Line(long id, DateTime? hour, EntryStatus status = EntryStatus.Queued, EntryOrigin origin = EntryOrigin.Log) => new()
    {
        Id = id,
        MediaItemId = id,
        Kind = ItemKind.Music,
        Title = "t" + id,
        Artist = "A",
        FilePath = $"/m/{id}.flac",
        DurationMs = 180_000,
        Cues = new CuePointsDto(0, 180_000, null, null, null, null, null, 0),
        FadeOutMs = 3000,
        Status = status,
        Origin = origin,
        LogHourUtc = hour,
        StartedAtUtc = status == EntryStatus.Playing ? Now.AddSeconds(-60) : status is EntryStatus.Played or EntryStatus.Skipped ? Now.AddMinutes(-5) : null,
    };

    private static LogEntryRow Row(int position, long playlistId) => new()
    {
        Position = position,
        PlaylistEntryId = playlistId,
        MediaItemId = playlistId,
        Kind = ItemKind.Music,
        Title = "t",
        Artist = "A",
        FilePath = $"/m/{playlistId}.flac",
        DurationMs = 180_000,
        CueInMs = 0,
        CueOutMs = 180_000,
        FadeOutMs = 3000,
        State = 1,
    };

    [Fact]
    public void A_skipped_line_never_counts_as_aired()
    {
        var list = new List<PlaylistEntry> { Line(1, T0, EntryStatus.Skipped), Line(2, T0, EntryStatus.Playing), Line(3, T0), Line(4, T0) };
        var tail = LoadedHourTail.Classify(list, T0, new[] { Row(0, 1), Row(1, 2), Row(2, 3), Row(3, 4) }, Now, TimeSpan.FromSeconds(20));
        tail.Aired.Select(a => a.MediaItemId).Should().Contain(2L).And.NotContain(1L, "une ligne sautée n'a pas été diffusée");
    }

    [Fact]
    public void Nothing_is_replaced_when_a_line_was_retouched_or_something_was_slipped_in_front_during_the_draw()
    {
        var list = new List<PlaylistEntry> { Line(2, T0, EntryStatus.Playing), Line(3, T0), Line(4, T0) };
        var rows = new[] { Row(1, 2), Row(2, 3), Row(3, 4) };
        var tail = LoadedHourTail.Classify(list, T0, rows, Now, TimeSpan.FromSeconds(20));
        tail.Replaceable.Select(e => e.Id).Should().Equal(3, 4);

        var retouched = list.Select(e => e.Clone()).ToList();
        retouched[2].Overlay = new VoiceOverlayDto(null, "/vt/a.wav", "Voix", 8000, 0, 8000, 5000);
        Splice(tail, retouched).Should().BeFalse("une voix posée pendant le tirage ne se perd pas");

        var slipped = list.Select(e => e.Clone()).ToList();
        slipped.Insert(1, Line(77, null, origin: EntryOrigin.Manual));
        Splice(tail, slipped).Should().BeFalse("une insertion « en suivant » devant la suite la décale");
    }

    private static bool Splice(LoadedHourTail tail, List<PlaylistEntry> list)
        => tail.Splice(list, new[] { Line(101, T0) }, Now) is not null;

    [Fact]
    public async Task Once_the_playlist_is_replaced_a_cancelled_request_still_writes_the_log()
    {
        var (svc, store, loader, writer) = await OnAirAsync(flashClock: false);
        await using var _ = writer;
        AirAt(store, T0.AddMinutes(7));
        using var cts = new CancellationTokenSource();
        store.Playlist.Changed += () => cts.Cancel(); // le poste ferme juste apres le remplacement
        var version = (await svc.GetHourAsync(_stationId, T0))!.Version;
        var res = await Regen(loader, _stationId, store, T0, T0.AddMinutes(7).AddSeconds(5), true, "steven", ct: cts.Token);
        res.Applied.Should().BeTrue(res.Refusal);
        var hour = (await svc.GetHourAsync(_stationId, T0))!;
        hour.Version.Should().Be(version + 1, "le log suit la playlist, annulation ou pas");
        var pending = store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0 && e.IsPending).Select(e => e.Id).ToHashSet();
        using var db = Db();
        (await db.LogEntries.AsNoTracking().CountAsync(r => r.LogHour!.HourStartUtc == T0 && r.LogHour.LogListId == 0 && r.PlaylistEntryId != null && pending.Contains(r.PlaylistEntryId.Value)))
            .Should().Be(pending.Count);
    }
}
