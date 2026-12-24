using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.VoiceTracking;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.VoiceTracking;

/// <summary>
/// Voice track libre cote serveur (complement ADR-0014 du 2026-10-01), sur SQLite (TestDatabase) : voix avant une ligne d'une heure planifiee,
/// baisse sous la voix, voix posee pendant une ligne (pose, reglage, retrait, refus), editions du log, chargement dans la playlist,
/// persistance de la playlist, purge, as-run.
/// </summary>
public sealed class VoiceOverlayServiceTests : IDisposable
{
    private static readonly DateTime T0 = new(2026, 10, 2, 10, 0, 0, DateTimeKind.Utc);
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string _dir;
    private readonly int _stationId;

    public VoiceOverlayServiceTests()
    {
        _options = _database.Options;
        _dir = Path.Combine(Path.GetTempPath(), "radio-vto-" + Guid.NewGuid().ToString("N"));
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        db.Categories.Add(mus);
        db.SaveChanges();
        for (int i = 0; i < 120; i++)
        {
            int sec = 180 + (i * 7) % 61;
            string path = $"/m/{i:D6}.flac";
            db.MediaItems.Add(new MediaItem
            {
                StationId = _stationId,
                CategoryId = mus.Id,
                Kind = ItemKind.Music,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = $"Titre {i:D4}",
                Artist = $"Artiste {i % 40:D3}",
                Album = $"Album {i / 12}",
                DurationMs = sec * 1000,
                AutoCueOutMs = sec * 1000,
                AutoSegueMs = sec * 1000 - 4000,
                SearchText = "x",
            });
        }
        db.SaveChanges();
    }

    public void Dispose()
    {
        _database.Dispose();
        try { if (Directory.Exists(_dir)) Directory.Delete(_dir, recursive: true); } catch (IOException) { }
    }

    private RadioDbContext Db() => new(_options);
    private VoiceTrackService Service() => new(Db, _dir);

    private static MemoryStream Wav(int ms)
    {
        int dataLen = ms * 48 * 2;
        var s = new MemoryStream(44 + dataLen);
        using (var w = new BinaryWriter(s, System.Text.Encoding.ASCII, leaveOpen: true))
        {
            w.Write("RIFF"u8); w.Write(36 + dataLen); w.Write("WAVE"u8);
            w.Write("fmt "u8); w.Write(16); w.Write((short)1); w.Write((short)1); w.Write(48_000); w.Write(96_000); w.Write((short)2); w.Write((short)16);
            w.Write("data"u8); w.Write(dataLen); w.Write(new byte[dataLen]);
        }
        s.Position = 0;
        return s;
    }

    private RegisterVoiceTrackRequest Request(int ms = 10_000, long? after = null, long? before = null, VoiceDuckDto? duck = null, string title = "VT test")
        => new(_stationId, "vt.wav", ms, new CuePointsDto(150, ms - 250, null, null, ms - 1500, null, 0, 0), null, null, before, null, "Marc", T0.AddHours(-1), title,
            LogEntryIdAfter: after, Duck: duck);

    private async Task<LogHourDto> HourAsync()
    {
        var sched = new SchedulingService(Db);
        await sched.CreateDefaultProgrammingAsync(_stationId);
        (await sched.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 3))).HoursGenerated.Should().Be(1);
        return (await sched.GetHourAsync(_stationId, T0))!;
    }

    [Fact]
    public async Task Voice_track_before_a_line_goes_right_before_it_takes_its_hard_time_and_keeps_its_duck()
    {
        var hour = await HourAsync();
        var first = hour.Entries[0];
        first.Timing.Should().Be((int)EntryTiming.Hard, "la premiere ligne de l'heure porte le top");
        var svc = Service();

        var placed = await svc.RegisterAndInsertAsync(Request(after: first.Id, duck: new VoiceDuckDto(-9, 300, 700)), Wav(10_000), editedBy: "julie", editedFrom: "10.0.0.5");

        var after = placed.Hour!;
        after.Entries.Should().HaveCount(hour.Entries.Count + 1);
        var vt = after.Entries[0];
        vt.Kind.Should().Be(ItemKind.Voicetrack);
        vt.MediaItemId.Should().Be(placed.Track.MediaItemId);
        vt.Timing.Should().Be((int)EntryTiming.Hard, "la voix part au top, a la place de la ligne");
        vt.FixedTimeUtc.Should().Be(first.FixedTimeUtc);
        vt.Duck.Should().Be(new VoiceDuckDto(-9, 300, 700));
        after.Entries[1].Id.Should().Be(first.Id);
        after.Entries[1].Timing.Should().Be((int)EntryTiming.Normal, "la ligne enchaine sous la voix");
        after.Entries[1].Cues.Should().Be(first.Cues, "rien n'est retouche sur la ligne d'apres");
        after.Entries[1].ScheduledAtUtc.Should().Be(T0.AddMilliseconds(vt.AirLengthMs));
        after.IsManuallyEdited.Should().BeTrue();
        after.EditedBy.Should().Be("julie");
        after.EditedFrom.Should().Be("10.0.0.5");
        after.Version.Should().Be(hour.Version + 1);

        // Apres une ligne : la baisse suit aussi.
        var target = after.Entries[4];
        var second = await svc.RegisterAndInsertAsync(Request(before: target.Id, duck: new VoiceDuckDto(-12, 400, 800)), Wav(8_000));
        second.Hour!.Entries[5].Kind.Should().Be(ItemKind.Voicetrack);
        second.Hour.Entries[5].Duck.Should().Be(new VoiceDuckDto());
    }

    [Fact]
    public async Task Overlay_is_posed_moved_and_removed_without_changing_the_hour_timing()
    {
        var hour = await HourAsync();
        var host = hour.Entries[2];
        host.Kind.Should().Be(ItemKind.Music);
        var svc = Service();
        var vt = await svc.RegisterAsync(Request(12_000, title: "VT : pendant " + host.Title), Wav(12_000));

        // Le poste envoie le voice track et le calage ; chemin et titre viennent de la mediatheque du serveur.
        var sent = new VoiceOverlayDto(vt.MediaItemId, @"C:\poste\prise.wav", "ignore", 0, 300, 11_500, 90_000, -14, 500, 900, 2);
        var posed = await svc.SetOverlayAsync(_stationId, host.Id, sent, "julie", "10.0.0.5");

        var line = posed.Entries[2];
        line.Overlay.Should().NotBeNull();
        line.Overlay!.FilePath.Should().Be(vt.FilePath);
        line.Overlay.Title.Should().Be("VT : pendant " + host.Title);
        line.Overlay.DurationMs.Should().Be(12_000);
        (line.Overlay.CueInMs, line.Overlay.CueOutMs, line.Overlay.OffsetMs).Should().Be((300, 11_500, 90_000));
        (line.Overlay.DuckDb, line.Overlay.DuckDownMs, line.Overlay.DuckUpMs, line.Overlay.GainDb).Should().Be((-14d, 500, 900, 2d));
        line.AirLengthMs.Should().Be(host.AirLengthMs, "une voix posee n'ajoute aucun temps d'antenne");
        posed.PlannedMs.Should().Be(hour.PlannedMs);
        posed.Entries.Select(e => e.ScheduledAtUtc).Should().Equal(hour.Entries.Select(e => e.ScheduledAtUtc));
        posed.IsManuallyEdited.Should().BeTrue();
        posed.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.ManualEdit && c.Message.StartsWith($"Voix posée pendant « {host.Title} » à 1:30") && c.Position == 2);

        var moved = await svc.SetOverlayAsync(_stationId, host.Id, sent with { OffsetMs = 30_000, DuckDb = -6 }, "julie", null);
        moved.Entries[2].Overlay!.OffsetMs.Should().Be(30_000);
        moved.Entries[2].Overlay!.DuckDb.Should().Be(-6);
        moved.Conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.ManualEdit).Which.Message.Should().Contain("réglée à 0:30");

        // Les editions du log gardent la voix avec sa ligne (deplacement), la perdent quand la ligne est remplacee.
        var sched = new SchedulingService(Db);
        var afterMove = await sched.MoveEntryAsync(_stationId, host.Id, 5);
        afterMove.Entries.Single(e => e.Id == host.Id).Overlay!.OffsetMs.Should().Be(30_000);
        var replaced = await sched.ReplaceEntryAsync(_stationId, host.Id, seed: 1);
        replaced.Entries.Should().OnlyContain(e => e.Overlay == null);
        replaced.Entries.Should().Contain(e => e.Note != null && e.Note.Contains("voix posée retirée"));

        // Retrait sur une autre ligne.
        var other = replaced.Entries[1];
        await svc.SetOverlayAsync(_stationId, other.Id, sent with { OffsetMs = 1_000 });
        var removed = await svc.SetOverlayAsync(_stationId, other.Id, null, "julie", null);
        removed.Entries[1].Overlay.Should().BeNull();
        removed.Conflicts.Should().Contain(c => c.Message.StartsWith("Voix posée retirée"));
    }

    [Fact]
    public async Task Overlay_is_refused_where_it_cannot_play()
    {
        var hour = await HourAsync();
        var host = hour.Entries[2];
        var svc = Service();
        var vt = await svc.RegisterAsync(Request(5_000), Wav(5_000));
        var ok = new VoiceOverlayDto(vt.MediaItemId, "", "", 0, 0, 0, 10_000);

        var unknownLine = () => svc.SetOverlayAsync(_stationId, 999_999, ok);
        await unknownLine.Should().ThrowAsync<ArgumentException>().WithMessage("*inconnue*");
        var noMedia = () => svc.SetOverlayAsync(_stationId, host.Id, ok with { MediaItemId = null });
        await noMedia.Should().ThrowAsync<ArgumentException>().WithMessage("*voice track enregistré*");
        var music = () => svc.SetOverlayAsync(_stationId, host.Id, ok with { MediaItemId = host.MediaItemId });
        await music.Should().ThrowAsync<ArgumentException>().WithMessage("*n'est pas un voice track*");
        var beyond = () => svc.SetOverlayAsync(_stationId, host.Id, ok with { OffsetMs = host.AirLengthMs + 1_000 });
        await beyond.Should().ThrowAsync<ArgumentException>().WithMessage("*après la fin de l'élément*");

        // Sur une ligne voice track : refus.
        var withVt = await svc.RegisterAndInsertAsync(Request(before: host.Id), Wav(6_000));
        var vtLine = withVt.Hour!.Entries[3];
        vtLine.Kind.Should().Be(ItemKind.Voicetrack);
        var onVt = () => svc.SetOverlayAsync(_stationId, vtLine.Id, ok);
        await onVt.Should().ThrowAsync<ArgumentException>().WithMessage("*ne peut pas porter de voix*");

        // Heure chargee : la voix se pose dans la playlist.
        using (var db = Db())
        {
            (await db.LogHours.SingleAsync(h => h.HourStartUtc == T0)).State = 1;
            await db.SaveChangesAsync();
        }
        var locked = () => svc.SetOverlayAsync(_stationId, host.Id, ok);
        await locked.Should().ThrowAsync<InvalidOperationException>().WithMessage("*déjà chargée*");
    }

    [Fact]
    public async Task Overlays_and_ducks_reach_the_playlist_survive_a_restart_and_keep_their_voice_tracks_from_the_purge()
    {
        var hour = await HourAsync();
        var svc = Service();
        var vt = await svc.RegisterAsync(Request(5_000, title: "voix posée") with { RecordedAtUtc = DateTime.UtcNow.AddDays(-60) }, Wav(5_000));
        await svc.SetOverlayAsync(_stationId, hour.Entries[3].Id, new VoiceOverlayDto(vt.MediaItemId, "", "", 0, 0, 0, 20_000));
        var placed = await svc.RegisterAndInsertAsync(Request(after: hour.Entries[6].Id, duck: new VoiceDuckDto(-10, 200, 600)), Wav(6_000));

        await using (var writer = new DurableWriter(Db))
        {
            var store = new PlaylistStore(_stationId, Db, writer);
            await store.LoadAsync();
            int added = await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-5), TimeSpan.FromMinutes(30));
            added.Should().Be(placed.Hour!.Entries.Count);
            var list = store.Playlist.Snapshot();
            var host = list.Single(e => e.Overlay is not null);
            host.Title.Should().Be(hour.Entries[3].Title);
            host.Overlay!.FilePath.Should().Be(vt.FilePath);
            host.Overlay.OffsetMs.Should().Be(20_000);
            list.Single(e => e.Kind == ItemKind.Voicetrack).Duck.Should().Be(new VoiceDuckDto(-10, 200, 600));
            (await writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        }

        // Redemarrage : la playlist relue de la base garde voix et baisse.
        await using (var writer = new DurableWriter(Db))
        {
            var reloaded = await new PlaylistStore(_stationId, Db, writer).LoadAsync();
            var list = reloaded.Snapshot();
            list.Single(e => e.Overlay is not null).Overlay!.MediaItemId.Should().Be(vt.MediaItemId);
            list.Single(e => e.Kind == ItemKind.Voicetrack).Duck!.DuckDb.Should().Be(-10);
        }

        // Le voice track pose pendant une ligne est reference : la purge le garde.
        (await svc.PurgeAsync(_stationId, TimeSpan.FromDays(30))).Should().Be(0);
        File.Exists(vt.FilePath).Should().BeTrue();
    }

    [Fact]
    public void Overlay_as_run_line_is_attached_to_its_host_with_its_own_key()
    {
        var host = new PlaylistEntry { Id = 42, Title = "Bruxelles", Artist = "Angèle", Kind = ItemKind.Music };
        var overlay = new VoiceOverlayDto(7, "/srv/vt/a.wav", "VT : pendant Bruxelles", 9_000, 0, 9_000, 60_000);
        var start = new DateTime(2026, 10, 2, 10, 1, 0, DateTimeKind.Utc);
        var ended = new OverlayEvent(EntryEventKind.Ended, host, overlay, start.AddSeconds(9), start, TimeSpan.FromSeconds(9)).ToAsRun("srv", "server", "Serveur");
        ended.Kind.Should().Be(ItemKind.Voicetrack);
        ended.MediaItemId.Should().Be(7);
        ended.PlaylistEntryId.Should().Be(42);
        ended.Title.Should().Be("VT : pendant Bruxelles");
        ended.Artist.Should().Be("Voice track");
        ended.PlayedMs.Should().Be(9_000);
        ended.Note.Should().Be("voix pendant « Bruxelles »");
        ended.ClientKey.Should().Be($"srv:42:voix:{start.Ticks}").And.NotBe($"srv:42:{start.Ticks}", "jamais la cle de la ligne hote");
        new OverlayEvent(EntryEventKind.Cut, host, overlay, start.AddSeconds(3), start, TimeSpan.FromSeconds(3)).ToAsRun("srv", "server", "Serveur").Note.Should().EndWith("· coupée");
    }
}
