using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.VoiceTracking;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.VoiceTracking;

/// <summary>Voice tracks cote serveur sur SQLite (TestDatabase) et un dossier VT temporaire : enregistrement, insertion dans le log, purge, liste.</summary>
public sealed class VoiceTrackServiceTests : IDisposable
{
    private static readonly DateTime T0 = new(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc);
    private static readonly DateTime RecordedAt = new(2026, 9, 21, 9, 30, 0, DateTimeKind.Utc);

    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string _dir;
    private readonly int _stationId;
    private readonly int _musicCat;
    private readonly int _vtCat;

    public VoiceTrackServiceTests()
    {
        _options = _database.Options;
        _dir = Path.Combine(Path.GetTempPath(), "radio-vt-" + Guid.NewGuid().ToString("N"));
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
        var vt = new Category { StationId = st.Id, Code = "VT", Name = "Voice tracks", Kind = ItemKind.Voicetrack };
        db.Categories.AddRange(mus, jin, vt);
        db.SaveChanges();
        _musicCat = mus.Id;
        _vtCat = vt.Id;
        for (int i = 0; i < 120; i++)
        {
            int sec = 180 + (i * 7) % 61;
            string path = $"/m/{i:D6}.flac";
            db.MediaItems.Add(new MediaItem
            {
                StationId = _stationId,
                CategoryId = _musicCat,
                Kind = ItemKind.Music,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = $"Titre {i:D4}",
                Artist = $"Artiste {i % 40:D3}",
                Album = $"Album {i / 12}",
                Year = 1980 + i % 45,
                Energy = 1 + i % 10,
                DurationMs = sec * 1000,
                AutoCueOutMs = sec * 1000,
                AutoSegueMs = sec * 1000 - 4000,
                SearchText = "x",
            });
        }
        db.MediaItems.Add(new MediaItem { StationId = _stationId, CategoryId = jin.Id, Kind = ItemKind.Jingle, FilePath = "/j/0.wav", FilePathHash = RadioDbContext.HashPath("/j/0.wav"), Title = "Jingle 0", Artist = "", DurationMs = 8000, SearchText = "j" });
        db.SaveChanges();
    }

    public void Dispose()
    {
        _database.Dispose();
        try { if (Directory.Exists(_dir)) Directory.Delete(_dir, recursive: true); } catch (IOException) { }
    }

    private RadioDbContext Db() => new(_options);
    private VoiceTrackService Service() => new(Db, _dir);

    /// <summary>WAV PCM 16 bits mono 48 kHz de la duree demandee (entete RIFF valide, donnees a zero).</summary>
    private static MemoryStream Wav(int ms, int rate = 48_000, short channels = 1)
    {
        int dataLen = ms * rate / 1000 * channels * 2;
        var ms2 = new MemoryStream(44 + dataLen);
        using (var w = new BinaryWriter(ms2, System.Text.Encoding.ASCII, leaveOpen: true))
        {
            w.Write("RIFF"u8); w.Write(36 + dataLen); w.Write("WAVE"u8);
            w.Write("fmt "u8); w.Write(16); w.Write((short)1); w.Write(channels); w.Write(rate); w.Write(rate * channels * 2); w.Write((short)(channels * 2)); w.Write((short)16);
            w.Write("data"u8); w.Write(dataLen); w.Write(new byte[dataLen]);
        }
        ms2.Position = 0;
        return ms2;
    }

    private static RegisterVoiceTrackRequest Request(int stationId, int durationMs = 12_000, string who = "Marc", DateTime? at = null, long? previous = null, CuePointsDto? previousCues = null, long? logEntryBefore = null, string title = "VT test")
        => new(stationId, "vt test.wav", durationMs, new CuePointsDto(150, durationMs - 250, null, null, durationMs - 1500, null, 800, 0), previous, previousCues, logEntryBefore, null, who, at ?? RecordedAt, title);

    [Fact]
    public async Task Register_writes_the_file_and_creates_the_media_item_with_its_cues()
    {
        var svc = Service();
        long prevId;
        using (var db = Db()) prevId = await db.MediaItems.Where(m => m.Kind == ItemKind.Music).OrderBy(m => m.Id).Select(m => m.Id).FirstAsync();
        var prevCues = new CuePointsDto(0, 200_000, null, null, 190_000, null, 2000, 0);

        var dto = await svc.RegisterAsync(Request(_stationId, previous: prevId, previousCues: prevCues), Wav(12_000));

        dto.MediaItemId.Should().BeGreaterThan(0);
        dto.Title.Should().Be("VT test");
        dto.RecordedBy.Should().Be("Marc");
        dto.RecordedAtUtc.Should().Be(RecordedAt);
        dto.DurationMs.Should().Be(12_000);
        dto.Cues.Should().Be(new CuePointsDto(150, 11_750, null, null, 10_500, null, 800, 0));
        dto.FilePath.Should().StartWith(Path.Combine(_dir, "RADIO", "2026", "09"));
        Path.GetFileName(dto.FilePath).Should().Be("20260921-093000-vt_test.wav");
        File.Exists(dto.FilePath).Should().BeTrue();
        new FileInfo(dto.FilePath).Length.Should().Be(44 + 12_000 * 48 * 2, "entete RIFF + 12 s de PCM 16 bits mono 48 kHz");
        Directory.GetFiles(Path.GetDirectoryName(dto.FilePath)!, "*.tmp").Should().BeEmpty("ecriture atomique : pas de fichier temporaire residuel");

        using (var db = Db())
        {
            var m = await db.MediaItems.SingleAsync(x => x.Id == dto.MediaItemId);
            m.Kind.Should().Be(ItemKind.Voicetrack);
            m.Artist.Should().Be("Voice track");
            m.Comment.Should().Be("VT par Marc");
            m.CategoryId.Should().Be(_vtCat, "la categorie VT existe pour cette station");
            m.FilePathHash.Should().Be(RadioDbContext.HashPath(dto.FilePath));
            m.FileSize.Should().Be(new FileInfo(dto.FilePath).Length);
            m.SearchText.Should().Contain("vt test").And.Contain("marc");
            m.AddedAt.Should().Be(RecordedAt);
            (m.CueInMs, m.CueOutMs, m.SegueMs, m.FadeOutMs).Should().Be((150, 11_750, 10_500, 800));
            m.SampleRate.Should().Be(48_000);
            m.Channels.Should().Be(1);

            // Par defaut, le titre precedent en mediatheque n'est pas modifie : le VT ne revise que l'instance dans le log.
            var prev = await db.MediaItems.SingleAsync(x => x.Id == prevId);
            prev.SegueMs.Should().BeNull();
            prev.FadeOutMs.Should().BeNull();
        }

        // Deuxieme VT a la meme seconde : nom de fichier suffixe, pas d'ecrasement.
        var second = await svc.RegisterAsync(Request(_stationId, previous: prevId, previousCues: prevCues), Wav(3_000), applyToPreviousMedia: true);
        Path.GetFileName(second.FilePath).Should().Be("20260921-093000-vt_test-2.wav");
        using (var db = Db())
        {
            var prev = await db.MediaItems.SingleAsync(x => x.Id == prevId);
            (prev.SegueMs, prev.FadeOutMs).Should().Be((190_000, 2000), "application explicite demandee");
        }

        // Marqueurs incoherents : refus, aucun fichier ecrit.
        var bad = Request(_stationId) with { Cues = new CuePointsDto(5000, 4000, null, null, null, null, null, 0) };
        var act = () => svc.RegisterAsync(bad, Wav(1000));
        await act.Should().ThrowAsync<ArgumentException>().WithMessage("*incohérents*");
        Directory.GetFiles(_dir, "*", SearchOption.AllDirectories).Should().HaveCount(2);
    }

    [Fact]
    public async Task Insert_into_a_planned_hour_places_the_vt_after_the_target_and_revises_the_previous_segue()
    {
        var sched = new SchedulingService(Db);
        await sched.CreateDefaultProgrammingAsync(_stationId);
        var report = await sched.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 1));
        report.HoursGenerated.Should().Be(1);
        var hour = (await sched.GetHourAsync(_stationId, T0))!;
        int n = hour.Entries.Count;
        var target = hour.Entries[2];
        target.Kind.Should().Be(ItemKind.Music);
        int oldSegue = target.Cues.SegueMs!.Value;

        var svc = Service();
        var vt = await svc.RegisterAsync(Request(_stationId, durationMs: 12_000), Wav(12_000));
        var prevCues = target.Cues with { SegueMs = oldSegue - 6000, FadeOutMs = 2000 };

        var after = (await svc.InsertIntoLogAsync(_stationId, target.Id, vt.MediaItemId, prevCues))!;

        after.Should().NotBeNull();
        after.Entries.Should().HaveCount(n + 1);
        after.Entries[2].Id.Should().Be(target.Id);
        after.Entries[3].MediaItemId.Should().Be(vt.MediaItemId);
        after.Entries[3].Kind.Should().Be(ItemKind.Voicetrack);
        after.Entries[3].Cues.Should().Be(vt.Cues);
        after.Entries[3].AirLengthMs.Should().Be(10_500 - 150, "du cue-in au segue");
        after.Entries[3].SourceLabel.Should().Be("VT");
        after.Entries[3].Note.Should().Be("voice track inséré à la main");
        after.Entries[3].Timing.Should().Be(0);

        // Ligne precedente revisee : segue avance, fondu de la session, temps d'antenne raccourci en consequence.
        after.Entries[2].Cues.SegueMs.Should().Be(oldSegue - 6000);
        after.Entries[2].Cues.FadeOutMs.Should().Be(2000);
        after.Entries[2].AirLengthMs.Should().Be(target.AirLengthMs - 6000);

        // Positions et heures projetees recalculees.
        after.Entries.Select(e => e.Position).Should().Equal(Enumerable.Range(0, n + 1));
        after.Entries.Select(e => e.ScheduledAtUtc).Should().BeInAscendingOrder();
        after.Entries[3].ScheduledAtUtc.Should().Be(after.Entries[2].ScheduledAtUtc.AddMilliseconds(after.Entries[2].AirLengthMs));
        after.Entries[4].ScheduledAtUtc.Should().Be(after.Entries[3].ScheduledAtUtc.AddMilliseconds(after.Entries[3].AirLengthMs));
        after.Entries[0].ScheduledAtUtc.Should().Be(T0, "l'heure fixe d'ouverture est conservee");
        after.PlannedMs.Should().BeInRange(hour.PlannedMs - 6000, hour.PlannedMs + (10_500 - 150), "un VT de 10,35 s ajoute, 6 s retirees au precedent, le reste absorbe par les reperes souples");
        after.Conflicts.Should().Contain(c => c.Message.StartsWith("Voice track inséré à la main") && c.Position == 3);
        after.State.Should().Be(0);

        // Persistance : relecture identique, la ligne VT reference bien le MediaItem.
        var reread = (await sched.GetHourAsync(_stationId, T0))!;
        reread.Entries.Select(e => (e.Id, e.Position, e.MediaItemId)).Should().Equal(after.Entries.Select(e => (e.Id, e.Position, e.MediaItemId)));

        // Ligne inconnue : null, rien ne change.
        (await svc.InsertIntoLogAsync(_stationId, 999_999, vt.MediaItemId, null)).Should().BeNull();
        // Pas un voice track : refus.
        var notVt = () => svc.InsertIntoLogAsync(_stationId, target.Id, target.MediaItemId!.Value, null);
        await notVt.Should().ThrowAsync<ArgumentException>().WithMessage("*n'est pas un voice track*");

        // Heure deja chargee dans la playlist (State 1) : refus explicite.
        using (var db = Db())
        {
            var row = await db.LogHours.SingleAsync(h => h.StationId == _stationId && h.HourStartUtc == T0);
            row.State = 1;
            await db.SaveChangesAsync();
        }
        var locked = () => svc.InsertIntoLogAsync(_stationId, target.Id, vt.MediaItemId, null);
        await locked.Should().ThrowAsync<InvalidOperationException>().WithMessage("*déjà chargée*");
        (await sched.GetHourAsync(_stationId, T0))!.Entries.Should().HaveCount(n + 1, "rien n'a ete insere");
    }

    [Fact]
    public async Task Purge_removes_only_unreferenced_vts_older_than_the_retention()
    {
        var svc = Service();
        var now = DateTime.UtcNow;
        var oldFree = await svc.RegisterAsync(Request(_stationId, at: now.AddDays(-40), title: "vieux libre"), Wav(1000));
        var oldInLog = await svc.RegisterAsync(Request(_stationId, at: now.AddDays(-41), title: "vieux dans le log"), Wav(1000));
        var oldInPlaylist = await svc.RegisterAsync(Request(_stationId, at: now.AddDays(-42), title: "vieux dans la playlist"), Wav(1000));
        var recent = await svc.RegisterAsync(Request(_stationId, at: now.AddDays(-2), title: "récent"), Wav(1000));
        using (var db = Db())
        {
            var h = new LogHourRow { StationId = _stationId, HourStartUtc = T0, State = 0 };
            h.Entries.Add(new LogEntryRow { StationId = _stationId, Position = 0, MediaItemId = oldInLog.MediaItemId, Kind = ItemKind.Voicetrack, Title = "x", FilePath = oldInLog.FilePath, DurationMs = 1000, ScheduledAtUtc = T0 });
            db.LogHours.Add(h);
            db.PlaylistEntries.Add(new PlaylistEntryRow { Id = 1, StationId = _stationId, Sequence = 0, MediaItemId = oldInPlaylist.MediaItemId, Kind = ItemKind.Voicetrack, Title = "y", FilePath = oldInPlaylist.FilePath, DurationMs = 1000 });
            await db.SaveChangesAsync();
        }

        (await svc.PurgeAsync(_stationId, TimeSpan.FromDays(30))).Should().Be(1);

        File.Exists(oldFree.FilePath).Should().BeFalse();
        File.Exists(oldInLog.FilePath).Should().BeTrue();
        File.Exists(oldInPlaylist.FilePath).Should().BeTrue();
        File.Exists(recent.FilePath).Should().BeTrue();
        using (var db = Db())
        {
            var ids = await db.MediaItems.Where(m => m.Kind == ItemKind.Voicetrack).Select(m => m.Id).ToListAsync();
            ids.Should().BeEquivalentTo(new[] { oldInLog.MediaItemId, oldInPlaylist.MediaItemId, recent.MediaItemId });
        }
        (await svc.PurgeAsync(_stationId, TimeSpan.FromDays(30))).Should().Be(0, "deja purge");
        (await svc.PurgeAsync(_stationId, TimeSpan.Zero)).Should().Be(1, "retention nulle : le recent non reference part aussi");
    }

    [Fact]
    public async Task List_returns_the_vts_recorded_in_the_period_in_chronological_order()
    {
        var svc = Service();
        var d1 = new DateTime(2026, 9, 20, 8, 0, 0, DateTimeKind.Utc);
        var d2 = new DateTime(2026, 9, 21, 8, 0, 0, DateTimeKind.Utc);
        var d3 = new DateTime(2026, 9, 22, 8, 0, 0, DateTimeKind.Utc);
        var b = await svc.RegisterAsync(Request(_stationId, at: d2, who: "Léa", title: "B"), Wav(500));
        var a = await svc.RegisterAsync(Request(_stationId, at: d1, who: "Marc", title: "A"), Wav(500));
        var c = await svc.RegisterAsync(Request(_stationId, at: d3, who: "Marc", title: "C"), Wav(500));

        var all = await svc.ListAsync(_stationId, d1, d3.AddSeconds(1));
        all.Select(v => v.MediaItemId).Should().Equal(a.MediaItemId, b.MediaItemId, c.MediaItemId);
        all.Select(v => v.Title).Should().Equal("A", "B", "C");
        all[1].RecordedBy.Should().Be("Léa");
        all[1].RecordedAtUtc.Should().Be(d2);

        (await svc.ListAsync(_stationId, d1, d3)).Select(v => v.Title).Should().Equal("A", "B");
        (await svc.ListAsync(_stationId, d2, d2.AddHours(1))).Should().ContainSingle().Which.Title.Should().Be("B");
        (await svc.ListAsync(_stationId + 1, d1, d3.AddDays(1))).Should().BeEmpty("autre station");
        // Les titres musicaux ne sont jamais listes.
        (await svc.ListAsync(_stationId, DateTime.MinValue, DateTime.MaxValue)).Should().HaveCount(3);
    }

    [Fact]
    public async Task Register_never_overwrites_nor_deletes_a_temporary_file_it_did_not_create()
    {
        // Un .tmp etranger sur le nom vise (enregistrement concurrent encore ouvert, ou reste d'un plantage) :
        // le service passe au nom suivant et laisse ce fichier intact, meme apres une erreur de son cote.
        string dir = Path.Combine(_dir, "RADIO", "2026", "09");
        Directory.CreateDirectory(dir);
        string foreignTmp = Path.Combine(dir, "20260921-093000-vt_test.wav.tmp");
        string leftoverTmp = Path.Combine(dir, "20260921-093000-vt_test-2.wav.tmp");
        File.WriteAllBytes(leftoverTmp, new byte[] { 9, 9, 9 });
        var svc = Service();
        VoiceTrackDto dto;
        using (var held = new FileStream(foreignTmp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
        {
            held.Write(new byte[] { 1, 2, 3 });
            held.Flush();

            dto = await svc.RegisterAsync(Request(_stationId), Wav(1000));

            // Echec apres reservation (contenu vide) : seul le .tmp du service est nettoye.
            var empty = () => svc.RegisterAsync(Request(_stationId), new MemoryStream());
            await empty.Should().ThrowAsync<ArgumentException>().WithMessage("*vide*");
        }

        Path.GetFileName(dto.FilePath).Should().Be("20260921-093000-vt_test-3.wav", "les noms 1 et 2 sont reserves par des .tmp etrangers");
        File.Exists(dto.FilePath).Should().BeTrue();
        File.ReadAllBytes(foreignTmp).Should().Equal(new byte[] { 1, 2, 3 }, "le .tmp concurrent n'a ete ni ecrase ni supprime");
        File.ReadAllBytes(leftoverTmp).Should().Equal(new byte[] { 9, 9, 9 }, "le .tmp residuel n'a ete ni ecrase ni supprime");
        Directory.GetFiles(dir).Select(Path.GetFileName).Should().BeEquivalentTo(new[] { "20260921-093000-vt_test.wav.tmp", "20260921-093000-vt_test-2.wav.tmp", "20260921-093000-vt_test-3.wav" });
    }

    [Fact]
    public async Task Register_bounds_the_author_so_the_comment_column_never_overflows()
    {
        var svc = Service();
        string longName = new string('x', 500);

        var dto = await svc.RegisterAsync(Request(_stationId, who: "  " + longName + "  "), Wav(500));

        dto.RecordedBy.Should().HaveLength(VoiceTrackService.MaxRecordedByLength);
        using var db = Db();
        var m = await db.MediaItems.SingleAsync(x => x.Id == dto.MediaItemId);
        m.Comment.Should().Be(VoiceTrackConventions.CommentPrefix + new string('x', VoiceTrackService.MaxRecordedByLength));
        m.Comment!.Length.Should().BeLessThanOrEqualTo(1024);
        m.SearchText.Length.Should().BeLessThanOrEqualTo(768);
    }

    [Fact]
    public async Task Purge_never_touches_voicetracks_stored_outside_the_vt_root()
    {
        // Un element Kind Voicetrack issu d'un scan (ScanRoot.DefaultKind = Voicetrack) pointe vers la mediatheque
        // de l'utilisateur : la purge ne doit ni supprimer son fichier ni sa ligne, meme vieux et non reference.
        var svc = Service();
        var now = DateTime.UtcNow;
        string external = Path.Combine(Path.GetTempPath(), "radio-vt-ext-" + Guid.NewGuid().ToString("N") + ".wav");
        try
        {
            using (var f = File.Create(external)) Wav(100).CopyTo(f);
            long scannedId;
            using (var db = Db())
            {
                var scanned = new MediaItem
                {
                    StationId = _stationId,
                    CategoryId = _vtCat,
                    Kind = ItemKind.Voicetrack,
                    FilePath = external,
                    FilePathHash = RadioDbContext.HashPath(external),
                    Title = "VT importé",
                    Artist = "Voice track",
                    DurationMs = 100,
                    SearchText = "vt importe",
                    AddedAt = now.AddDays(-400),
                };
                db.MediaItems.Add(scanned);
                await db.SaveChangesAsync();
                scannedId = scanned.Id;
            }
            var owned = await svc.RegisterAsync(Request(_stationId, at: now.AddDays(-400), title: "vieux libre"), Wav(100));
            svc.IsUnderRoot(owned.FilePath).Should().BeTrue();
            svc.IsUnderRoot(external).Should().BeFalse();
            svc.IsUnderRoot(_dir).Should().BeFalse("la racine elle-meme n'est pas un fichier VT");

            (await svc.PurgeAsync(_stationId, TimeSpan.FromDays(30))).Should().Be(1, "seul le VT range sous la racine est purge");

            File.Exists(external).Should().BeTrue();
            File.Exists(owned.FilePath).Should().BeFalse();
            using (var db = Db())
            {
                (await db.MediaItems.AnyAsync(m => m.Id == scannedId)).Should().BeTrue();
                (await db.MediaItems.AnyAsync(m => m.Id == owned.MediaItemId)).Should().BeFalse();
            }
        }
        finally { File.Delete(external); }
    }

    [Fact]
    public void Safe_segment_and_wav_header_helpers()
    {
        VoiceTrackService.SafeSegment("Tubes Été / ../x", "vt").Should().Be("Tubes_Ete___.._x", "un seul segment : accents retires, separateurs remplaces, jamais de remontee de dossier");
        VoiceTrackService.SafeSegment("..", "vt").Should().Be("vt");
        VoiceTrackService.SafeSegment("  ", "station").Should().Be("station");
        VoiceTrackService.SafeSegment("Morning-Show_2026", "vt").Should().Be("Morning-Show_2026");

        string path = Path.Combine(Path.GetTempPath(), "radio-vt-" + Guid.NewGuid().ToString("N") + ".wav");
        try
        {
            using (var f = File.Create(path)) Wav(10, 44_100, 2).CopyTo(f);
            VoiceTrackService.ReadWavFormat(path).Should().Be(((int?)44_100, (int?)2, (int?)16));
            File.WriteAllBytes(path, new byte[] { 1, 2, 3 });
            VoiceTrackService.ReadWavFormat(path).Should().Be(((int?)null, (int?)null, (int?)null));
        }
        finally { File.Delete(path); }
    }
}
