using System.Diagnostics;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>Service de programmation sur SQLite : referentiel, generation persistante, chargement en playlist, editeur.</summary>
public sealed class SchedulingServiceTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly ITestOutputHelper _out;
    private readonly int _stationId;
    private readonly int _musicCat;
    private readonly int _jingleCat;

    public SchedulingServiceTests(ITestOutputHelper output)
    {
        _out = output;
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
        _jingleCat = jin.Id;
        Seed(db, 300, 40);
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Db() => new(_options);
    private SchedulingService Service() => new(Db);

    private void Seed(RadioDbContext db, int titles, int artists, int jingles = 3, int offset = 0)
    {
        db.ChangeTracker.AutoDetectChangesEnabled = false;
        for (int k = 0; k < titles; k++)
        {
            int i = offset + k;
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
                Artist = $"Artiste {i % artists:D3}",
                Album = $"Album {i / 12}",
                Year = 1980 + i % 45,
                Energy = 1 + i % 10,
                DurationMs = sec * 1000,
                AutoCueOutMs = sec * 1000,
                AutoSegueMs = sec * 1000 - 4000,
                SearchText = "x",
            });
        }
        for (int j = 0; j < jingles; j++)
        {
            string path = $"/j/{offset + j}.wav";
            db.MediaItems.Add(new MediaItem { StationId = _stationId, CategoryId = _jingleCat, Kind = ItemKind.Jingle, FilePath = path, FilePathHash = RadioDbContext.HashPath(path), Title = $"Jingle {j}", Artist = "", DurationMs = 8000, SearchText = "j" });
        }
        db.SaveChanges();
        db.ChangeTracker.AutoDetectChangesEnabled = true;
    }

    [Fact]
    public async Task Generation_never_picks_items_in_the_trash()
    {
        // Corbeille (ADR-0035) : IsEnabled = false, fichier toujours la. Le catalogue du generateur doit l'ignorer comme un fichier manquant.
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        HashSet<long> trashed;
        using (var db = Db())
        {
            var music = await db.MediaItems.Where(m => m.StationId == _stationId && m.Kind == ItemKind.Music).OrderBy(m => m.Id).ToListAsync();
            trashed = music.Where((_, i) => i % 3 != 0).Select(m => m.Id).ToHashSet(); // deux titres sur trois a la corbeille
            var library = new MediaLibraryService(Db);
            foreach (var id in trashed) (await library.TrashAsync(id)).Should().BeTrue();
        }
        var report = await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 7));
        report.HoursGenerated.Should().Be(3);
        var hours = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), includeEntries: true);
        var picked = hours.SelectMany(h => h.Entries).Where(e => e.Kind == ItemKind.Music).Select(e => e.MediaItemId!.Value).ToList();
        picked.Should().NotBeEmpty();
        picked.Should().NotIntersectWith(trashed, "un element a la corbeille n'est jamais tire");
    }

    [Fact]
    public async Task Generated_lines_carry_no_segue_and_no_outro_for_items_marked_none()
    {
        // (contrat 1.37) : « aucun » enchainement / outro sur la fiche, alors que l'analyse en a trouve un.
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        using (var db = Db())
        {
            foreach (var m in await db.MediaItems.Where(m => m.StationId == _stationId && m.Kind == ItemKind.Music).ToListAsync())
            {
                m.AutoOutroStartMs = m.DurationMs - 9000;
                m.NoSegue = true;
                m.NoOutro = true;
            }
            await db.SaveChangesAsync();
        }
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 3));
        var music = (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(1), includeEntries: true)).SelectMany(h => h.Entries).Where(e => e.Kind == ItemKind.Music).ToList();
        music.Should().NotBeEmpty();
        music.Should().OnlyContain(e => e.Cues.SegueMs == null && e.Cues.OutroStartMs == null, "le generateur lit les memes valeurs effectives que l'editeur");
        music.Should().OnlyContain(e => e.AirLengthMs == e.Cues.CueOutMs - e.Cues.CueInMs, "sans enchainement, la ligne dure jusqu'a sa fin");
    }

    [Fact]
    public async Task Default_programming_generates_a_full_day_and_persists_it()
    {
        var svc = Service();
        var clock = await svc.CreateDefaultProgrammingAsync(_stationId);
        clock.Slots.Should().HaveCount(9);
        (await svc.GetGridAsync(_stationId)).Should().HaveCount(7 * 24);

        var report = await svc.GenerateAsync(_stationId, T0, T0.AddHours(24), new GenerationOptions(Seed: 1));
        _out.WriteLine($"24 h : {report.Entries} elements, {report.Errors} erreurs, {report.Warnings} avertissements, {report.ElapsedSeconds:F2} s");
        report.HoursGenerated.Should().Be(24);
        report.HoursSkipped.Should().Be(0);
        report.Errors.Should().Be(0, string.Join(" | ", report.Conflicts.Select(c => c.Message)));
        report.Entries.Should().BeGreaterThan(24 * 12);

        var hours = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(24), includeEntries: true);
        hours.Should().HaveCount(24);
        hours.Should().OnlyContain(h => h.ClockName == clock.Name && h.State == 0 && h.DeltaMs >= -30_000 && h.DeltaMs <= 240_000);
        foreach (var h in hours)
        {
            h.Entries[0].Kind.Should().Be(ItemKind.Jingle);
            h.Entries[0].Timing.Should().Be((int)EntryTiming.Hard);
            h.Entries[0].FixedTimeUtc.Should().Be(h.HourStartUtc);
            h.Entries.Select(e => e.Position).Should().BeInAscendingOrder();
        }
        hours.SelectMany(h => h.Entries).Select(e => e.ScheduledAtUtc).Should().BeInAscendingOrder();

        // Sans ecrasement : rien n'est regenere.
        var again = await svc.GenerateAsync(_stationId, T0, T0.AddHours(24), new GenerationOptions(Overwrite: false));
        again.HoursGenerated.Should().Be(0);
        again.HoursSkipped.Should().Be(24);

        // Regeneration d'une seule heure : les autres ne bougent pas.
        var before = (await svc.GetHourAsync(_stationId, T0.AddHours(5)))!.Entries.Select(e => e.Id).ToList();
        var one = await svc.RegenerateHourAsync(_stationId, T0.AddHours(3), seed: 99);
        one.HoursGenerated.Should().Be(1);
        (await svc.GetHourAsync(_stationId, T0.AddHours(5)))!.Entries.Select(e => e.Id).Should().Equal(before);
        (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(24))).Should().HaveCount(24);
    }

    [Fact]
    public async Task Grid_exception_overrides_the_weekly_clock_for_that_local_hour()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        var special = await svc.SaveClockAsync(new ClockDto(0, _stationId, "SPECIAL", "Spéciale", null, null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.Fill, "Musique non-stop", 0, 0, null, null, new PickSourceDto(_musicCat, null, null, null, null, null, null, null), null, null),
        }));
        var date = new DateOnly(2026, 9, 21);
        await svc.AddExceptionAsync(_stationId, new GridExceptionDto(0, date, 14, special.Id, "test"));
        (await svc.GetExceptionsAsync(_stationId)).Should().ContainSingle(e => e.Hour == 14 && e.ClockId == special.Id);

        var utc14 = GridResolver.LocalHourToUtc(date, 14, Paris);
        var report = await svc.GenerateAsync(_stationId, utc14.AddHours(-1), utc14.AddHours(2), new GenerationOptions(Seed: 3));
        report.HoursGenerated.Should().Be(3);
        var hours = await svc.GetHoursAsync(_stationId, utc14.AddHours(-1), utc14.AddHours(2), true);
        hours.Select(h => h.ClockName).Should().Equal("Standard musique + habillage", "Spéciale", "Standard musique + habillage");
        hours[1].Entries.Should().OnlyContain(e => e.Kind == ItemKind.Music);
    }

    [Fact]
    public async Task As_run_history_is_respected_by_the_generation()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        long recent;
        using (var db = Db())
        {
            recent = await db.MediaItems.Where(m => m.Artist == "Artiste 000").Select(m => m.Id).FirstAsync();
            db.AsRun.Add(new AsRunEntry { StationId = _stationId, MediaItemId = recent, Kind = ItemKind.Music, Title = "t", Artist = "Artiste 000", StartedAtUtc = T0.AddMinutes(-10), PlayedMs = 1, ClientKey = "k1" });
            await db.SaveChangesAsync();
        }
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 5));
        var hour = (await svc.GetHourAsync(_stationId, T0))!;
        hour.Entries.Where(e => e.ScheduledAtUtc < T0.AddMinutes(50)).Should().NotContain(e => e.Artist == "Artiste 000", "separation artiste 60 min depuis le passage a -10 min");
    }

    [Fact]
    public async Task Log_loader_loads_due_hours_once_marks_them_and_locks_them_for_regeneration()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 1));

        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db);
        int added = await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(95));
        added.Should().BeGreaterThan(20);
        var snap = store.Playlist.Snapshot();
        snap.Count.Should().Be(added);
        snap[0].Timing.Should().Be(EntryTiming.Hard);
        snap[0].FixedTimeUtc.Should().Be(T0);
        snap.Count(e => e.Timing == EntryTiming.Hard).Should().Be(2, "heures T0 et T0+1 chargees, pas T0+2");

        (await loader.LoadDueHoursAsync(_stationId, store, T0.AddMinutes(5), TimeSpan.FromMinutes(90))).Should().Be(0, "pas de doublon");
        (await svc.GetHourAsync(_stationId, T0))!.State.Should().Be(1);
        (await svc.GetHourAsync(_stationId, T0.AddHours(2)))!.State.Should().Be(0);
        using (var db = Db()) (await db.LogEntries.Where(e => e.State == 1).AllAsync(e => e.PlaylistEntryId != null)).Should().BeTrue();

        var report = await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 2));
        report.HoursGenerated.Should().Be(1);
        report.HoursSkipped.Should().Be(2);
        report.Conflicts.Where(c => c.Kind == ScheduleConflictKind.HourLocked).Should().HaveCount(2);

        (await writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        using (var db = Db()) (await db.PlaylistEntries.CountAsync(p => p.StationId == _stationId)).Should().Be(added);
    }

    [Fact]
    public async Task Log_loader_cold_start_in_the_middle_of_an_hour_skips_past_lines_and_rejoins_the_schedule()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 1));
        var planned = (await svc.GetHourAsync(_stationId, T0))!.Entries;
        var now = T0.AddMinutes(25);

        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        int added = await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, now, TimeSpan.FromMinutes(90));
        var snap = store.Playlist.Snapshot();
        snap.Count.Should().Be(added);
        int expectedFirst = 0;
        while (expectedFirst + 1 < planned.Count && planned[expectedFirst + 1].ScheduledAtUtc <= now) expectedFirst++;
        expectedFirst.Should().BeInRange(3, planned.Count - 3, "25 minutes de l'heure sont passees");
        snap[0].Title.Should().Be(planned[expectedFirst].Title, "reprise sur la ligne en cours a T0+25, pas depuis le debut de l'heure");
        snap.Should().NotContain(e => e.Timing == EntryTiming.Hard && e.FixedTimeUtc == T0, "le repere de debut d'heure est passe");
        snap.Count(e => e.Timing == EntryTiming.Hard).Should().Be(1, "seul le repere de T0+1 reste");
        using (var db = Db())
        {
            (await db.LogEntries.CountAsync(e => e.State == 3)).Should().Be(expectedFirst, "lignes passees marquees sautees");
            (await db.LogEntries.Where(e => e.State == 3).AllAsync(e => e.PlaylistEntryId == null)).Should().BeTrue();
        }
        // Playlist deja garnie (reprise a chaud) : l'heure suivante est chargee entiere, rien n'est saute.
        int more = await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(70), TimeSpan.FromMinutes(90));
        more.Should().Be(0, "T0+1 deja chargee, T0+2 non generee");
    }

    [Fact]
    public async Task Log_loader_leaves_screen_lists_to_their_InsertList_event()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 1));
        var pub = await svc.SaveListAsync(new LogListDto(0, _stationId, "PUB15", "Écran pub H15", 15, 1, 80_000));
        using (var db = Db())
        {
            var jingle = await db.MediaItems.FirstAsync(m => m.CategoryId == _jingleCat);
            var hour = new LogHourRow { StationId = _stationId, LogListId = pub.Id, HourStartUtc = T0, ClockName = "Pub", State = 0 };
            hour.Entries.Add(new LogEntryRow { StationId = _stationId, Position = 0, MediaItemId = jingle.Id, Kind = ItemKind.Jingle, Title = "Spot", Artist = "", FilePath = jingle.FilePath, DurationMs = 5000, CueOutMs = 5000, AirLengthMs = 5000, ScheduledAtUtc = T0.AddMinutes(15), SourceLabel = "PUB15" });
            db.LogHours.Add(hour);
            await db.SaveChangesAsync();
        }
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(90));
        store.Playlist.Snapshot().Should().NotContain(e => e.Title == "Spot", "l'ecran est insere a H+15 par son evenement, pas charge en bloc");
        using (var db = Db()) (await db.LogHours.SingleAsync(h => h.LogListId == pub.Id)).State.Should().Be(0, "l'heure de l'ecran reste disponible pour InsertList");
    }

    [Fact]
    public async Task Editor_replaces_removes_inserts_moves_and_refuses_loaded_hours()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 1));
        var hour = (await svc.GetHourAsync(_stationId, T0))!;
        int n = hour.Entries.Count;

        // Remplacer par un nouveau tirage : autre element, meme position, meme timing, regles verifiees.
        hour.Version.Should().Be(1, "audit (ADR-0031) : v1 a la generation");
        hour.EditedBy.Should().Be("génération");
        var target = hour.Entries[3];
        var after = await svc.ReplaceEntryAsync(_stationId, target.Id, seed: 11);
        after.Version.Should().Be(2, "chaque edition incremente la version");
        after.EditedBy.Should().Be("opérateur", "sans identite fournie");
        after.EditedAtUtc.Should().NotBeNull();
        after.Entries.Should().HaveCount(n);
        after.Entries[3].MediaItemId.Should().NotBe(target.MediaItemId);
        after.Entries[3].Timing.Should().Be(target.Timing);
        after.Entries[3].Note.Should().StartWith("remplacé");
        after.Entries.Where(e => e.Kind == ItemKind.Music).Select(e => e.Artist).Should().OnlyHaveUniqueItems("aucun artiste deux fois dans l'heure (separation 60 min)");
        after.Conflicts.Should().Contain(c => c.Message.StartsWith("Heure modifiée à la main"));

        // Remplacer par un element precis.
        long chosen;
        using (var db = Db()) chosen = await db.MediaItems.Where(m => m.Kind == ItemKind.Music && m.Title == "Titre 0299").Select(m => m.Id).SingleAsync();
        after = await svc.ReplaceEntryAsync(_stationId, after.Entries[4].Id, mediaItemId: chosen);
        after.Entries[4].MediaItemId.Should().Be(chosen);

        // Retirer le jingle d'ouverture : l'heure fixe passe a l'element suivant, la duree est recalculee.
        int deltaBefore = after.DeltaMs;
        after = await svc.RemoveEntryAsync(_stationId, after.Entries[0].Id, editedBy: "julie", editedFrom: "studio-1");
        (after.Version, after.EditedBy, after.EditedFrom).Should().Be((4, "julie", "studio-1"));
        after.Conflicts.Should().Contain(c => c.Message.Contains("par julie (studio-1) · v4"));
        after.Entries.Should().HaveCount(n - 1);
        after.Entries[0].Timing.Should().Be((int)EntryTiming.Hard);
        after.Entries[0].FixedTimeUtc.Should().Be(T0);
        after.Entries[0].ScheduledAtUtc.Should().Be(T0);
        after.DeltaMs.Should().BeInRange(deltaBefore - 8000, deltaBefore, "8 s de jingle en moins, en partie ou en totalite absorbes par les reperes souples qui attendent leur heure");

        // Inserer a la main en position 1.
        after = await svc.InsertEntryAsync(_stationId, T0, 1, chosen);
        after.Entries.Should().HaveCount(n);
        after.Entries[1].MediaItemId.Should().Be(chosen);
        after.Entries[1].Note.Should().Be("ajouté à la main");
        after.Entries[1].ScheduledAtUtc.Should().Be(T0.AddMilliseconds(after.Entries[0].AirLengthMs));

        // Deplacer la ligne 1 en position 4 : l'ordre change, les heures projetees suivent.
        long movedId = after.Entries[1].Id;
        after = await svc.MoveEntryAsync(_stationId, movedId, 4);
        after.Entries[4].Id.Should().Be(movedId);
        after.Entries.Select(e => e.Position).Should().Equal(Enumerable.Range(0, n));
        after.Entries.Select(e => e.ScheduledAtUtc).Should().BeInAscendingOrder();

        // Masque de diffusion (ADR-0028) : une ligne placee a la main hors de son masque est signalee, jamais refusee ; pas de doublon d'une edition a l'autre.
        using (var db = Db())
        {
            var item = await db.MediaItems.SingleAsync(m => m.Id == chosen);
            item.WeekMask = WeekMasks.Set(WeekMasks.Full, DayOfWeek.Monday, 12, false); // lundi 12 h Paris = T0
            await db.SaveChangesAsync();
        }
        after = await svc.MoveEntryAsync(_stationId, movedId, 3);
        after.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.ItemUnavailable && c.Severity == ConflictSeverity.Warning && c.Message.Contains("hors masque"));
        int masked = after.Conflicts.Count(c => c.Message.Contains("hors masque"));
        masked.Should().BeInRange(1, 2, "une ou deux lignes portent cet element");
        after = await svc.MoveEntryAsync(_stationId, movedId, 2);
        after.Conflicts.Count(c => c.Message.Contains("hors masque")).Should().Be(masked, "recalcule a chaque edition, jamais cumule");

        // Heure chargee dans la playlist : plus d'edition.
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromHours(1));
        var act = () => svc.RemoveEntryAsync(_stationId, after.Entries[2].Id);
        await act.Should().ThrowAsync<InvalidOperationException>().WithMessage("*déjà chargée*");
    }

    [Fact]
    public async Task Rules_templates_and_clock_validation_round_trip()
    {
        var svc = Service();
        (await svc.GetRulesAsync(_stationId)).ArtistSeparationMin.Should().Be(60, "valeurs par defaut du metier");
        await svc.SaveRulesAsync(_stationId, new RotationRulesDto(90, 240, 45, false, 2, 20, 45));
        var rules = await svc.GetRulesAsync(_stationId);
        rules.Should().Be(new RotationRulesDto(90, 240, 45, false, 2, 20, 45));
        await svc.SaveRulesAsync(_stationId, rules with { ArtistSeparationMin = 75 });
        (await svc.GetRulesAsync(_stationId)).ArtistSeparationMin.Should().Be(75);

        var src = new PickSourceDto(_musicCat, null, 1980, 1989, null, null, null, null);
        var t = await svc.SaveTemplateAsync(new MusicTemplateDto(0, _stationId, "80S", "Années 80", null, new[] { new MusicTemplateSlotDto(0, 0, "Classiques", src), new MusicTemplateSlotDto(0, 1, "Classiques", src) }));
        t.Id.Should().BeGreaterThan(0);
        var back = (await svc.GetTemplatesAsync(_stationId)).Single();
        back.Slots.Should().HaveCount(2);
        back.Slots[0].Source.YearFrom.Should().Be(1980);
        await svc.SaveTemplateAsync(back with { Slots = back.Slots.Take(1).ToList() });
        (await svc.GetTemplatesAsync(_stationId)).Single().Slots.Should().HaveCount(1, "mise a jour par Id, sans doublon");

        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var bad = () => svc.SaveClockAsync(new ClockDto(0, _stationId, "BAD", "Bad", null, null, new[] { new ClockSlotDto(0, 0, ClockSlotKind.Item, null, 0, 0, null, null, none, null, null) }));
        await bad.Should().ThrowAsync<ArgumentException>().WithMessage("*sans MediaItemId*");
        var badGrid = () => svc.SetGridAsync(_stationId, new[] { new GridAssignmentDto(1, 12, 9999) });
        await badGrid.Should().ThrowAsync<ArgumentException>().WithMessage("*inconnue*");
        await svc.SaveCategoryRuleAsync(new CategoryRuleDto(_jingleCat, 5, null, 3));
        using var db = Db();
        (await db.CategoryRules.SingleAsync()).MaxPerHour.Should().Be(3);

        // Penalites (ADR-0027) : valeurs par defaut, aller-retour, surcharges par categorie listees et retirees quand vides
        rules.TrackSeparationMin.Should().Be(180);
        rules.MaxPenalty.Should().Be(0);
        rules.TrackPenalty.Should().Be(100);
        await svc.SaveRulesAsync(_stationId, rules with { TrackSeparationMin = 300, MaxPenalty = 25, ArtistPenalty = 40 });
        var pen = await svc.GetRulesAsync(_stationId);
        (pen.TrackSeparationMin, pen.MaxPenalty, pen.ArtistPenalty, pen.TitlePenalty).Should().Be((300, 25, 40, 80));
        var badRules = () => svc.SaveRulesAsync(_stationId, pen with { MaxPenalty = -1 });
        await badRules.Should().ThrowAsync<ArgumentException>();
        await svc.SaveCategoryRuleAsync(new CategoryRuleDto(_jingleCat, 5, 0, 3, TrackSeparationMin: 5, MaxPenalty: 10));
        var catRules = await svc.GetCategoryRulesAsync(_stationId);
        catRules.Should().ContainSingle().Which.Should().Be(new CategoryRuleDto(_jingleCat, 5, 0, 3, 5, null, 10));
        await svc.SaveCategoryRuleAsync(new CategoryRuleDto(_jingleCat, null, null, null));
        (await svc.GetCategoryRulesAsync(_stationId)).Should().BeEmpty("une surcharge sans aucune valeur est retiree");
        var badCat = () => svc.SaveCategoryRuleAsync(new CategoryRuleDto(999_999, 5, null, null));
        await badCat.Should().ThrowAsync<ArgumentException>();
    }

    [Fact]
    [Trait("Category", "Perf")]
    public async Task Generating_24_hours_with_20k_titles_stays_under_10_seconds()
    {
        using (var db = Db()) Seed(db, 20_000, 2_000, jingles: 0, offset: 1000);
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        var sw = Stopwatch.StartNew();
        var report = await svc.GenerateAsync(_stationId, T0, T0.AddHours(24), new GenerationOptions(Seed: 1));
        sw.Stop();
        _out.WriteLine($"20 300 titres, 24 h : {report.Entries} elements, {report.Errors} erreurs, {report.Warnings} avertissements, generation {report.ElapsedSeconds:F2} s (total {sw.Elapsed.TotalSeconds:F2} s)");
        report.HoursGenerated.Should().Be(24);
        report.Errors.Should().Be(0);
        sw.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(10));
    }

    [Fact]
    public async Task Grid_sequence_is_used_by_the_generation_and_recorded_on_the_hour()
    {
        var s = Service();
        var clock = await s.CreateDefaultProgrammingAsync(_stationId, "STD");
        // Une horloge « structure » : jingle fixe, puis remplissage sur la sequence de la grille
        var structure = await s.SaveClockAsync(new ClockDto(0, _stationId, "STRUCT", "Structure", null, null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.Fill, "Musique", 0, 0, null, null, new PickSourceDto(null, null, null, null, null, null, null, null), null, null, 1),
        }));
        var seq = await s.SaveTemplateAsync(new MusicTemplateDto(0, _stationId, "JOURNEE", "Journée", null, new[]
        {
            new MusicTemplateSlotDto(0, 0, "Musique", new PickSourceDto(_musicCat, null, null, null, null, null, null, null), 1),
        }));
        var cells = new List<GridAssignmentDto>();
        for (int d = 0; d < 7; d++) for (int h = 0; h < 24; h++) cells.Add(new GridAssignmentDto(d, h, structure.Id, GridRotation.Default, 0, seq.Id));
        await s.SetGridAsync(_stationId, cells);
        (await s.GetGridAsync(_stationId)).Should().OnlyContain(g => g.MusicTemplateId == seq.Id);

        var day = new DateTime(2026, 10, 5, 0, 0, 0, DateTimeKind.Utc);
        var report = await s.GenerateAsync(_stationId, day, day.AddHours(3), new GenerationOptions(true, 1, 0));
        report.Conflicts.Where(c => c.Severity == ConflictSeverity.Error).Should().BeEmpty(string.Join(" | ", report.Conflicts.Select(c => c.Message)));
        var hour = await s.GetHourAsync(_stationId, day);
        hour!.MusicTemplateName.Should().Be("Journée");
        hour.Entries.Should().NotBeEmpty();

        var preview = await s.PreviewAsync(_stationId, day, day.AddHours(2));
        preview.Hours.Should().OnlyContain(h => h.MusicTemplateId == seq.Id && h.MusicTemplateName == "Journée");

        var act = () => s.SetGridAsync(_stationId, new[] { new GridAssignmentDto(1, 1, structure.Id, GridRotation.Default, 0, 9999) });
        await act.Should().ThrowAsync<ArgumentException>().WithMessage("*Séquence musicale #9999*");
    }

    [Fact]
    public async Task Campaigns_fill_the_ad_screen_and_the_report_counts_bookings_and_plays()
    {
        var s = Service();
        long spot;
        using (var db = Db())
        {
            var ad = new MediaItem { StationId = _stationId, CategoryId = _jingleCat, Kind = ItemKind.Ad, FilePath = "/a/spot.wav", FilePathHash = RadioDbContext.HashPath("/a/spot.wav"), Title = "Spot Garage Martin", Artist = "", DurationMs = 20_000, AutoCueOutMs = 20_000, SearchText = "x" };
            db.MediaItems.Add(ad);
            db.SaveChanges();
            spot = ad.Id;
        }
        var pub = await s.SaveListAsync(new LogListDto(0, _stationId, "PUB15", "Écran pub H15", 15, 1, 80_000));
        pub.TargetMs.Should().Be(80_000);
        (await s.GetListsAsync(_stationId)).Single(l => l.Code == "PUB15").TargetMs.Should().Be(80_000);
        var clock = await s.SaveClockAsync(new ClockDto(0, _stationId, "PUB", "Écran", null, null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.AdBreak, "Écran", 0, 0, null, null, new PickSourceDto(null, null, null, null, null, null, null, null), null, null),
        }, pub.Id));
        await s.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, clock.Id, GridRotation.Default, pub.Id))).ToList());

        // Campagne en cours ou a venir quelle que soit la date du jour (GetCampaignsAsync masque les campagnes terminees) : le lundi de la
        // semaine prochaine.
        var monday = NextMonday(DateOnly.FromDateTime(DateTime.UtcNow)).AddDays(7);
        var c = await s.SaveCampaignAsync(new AdCampaignDto(0, _stationId, "Garage Martin", "Garage Martin SARL", spot, monday, monday.AddDays(13), 3, true, null, new[]
        {
            new AdCampaignSlotDto(1, 8, pub.Id), new AdCampaignSlotDto(1, 9, pub.Id, 2), new AdCampaignSlotDto(2, 8, pub.Id),
        }));
        c.Id.Should().BePositive();
        c.MediaTitle.Should().Be("Spot Garage Martin");
        c.MediaDurationMs.Should().Be(20_000);
        c.WeeklyBookings.Should().Be(4);
        (await s.GetCampaignsAsync(_stationId)).Should().ContainSingle(x => x.Name == "Garage Martin");

        // Generation de l'ecran du lundi 8 h et 9 h (Paris) : 1 puis 2 passages ; 10 h : ecran vide (information)
        var day = GridResolver.LocalHourToUtc(monday, 8, Paris);
        var report = await s.GenerateAsync(_stationId, day, day.AddHours(3), new GenerationOptions(true, 1, pub.Id));
        report.Errors.Should().Be(0, string.Join(" | ", report.Conflicts.Select(x => x.Message)));
        var h8 = await s.GetHourAsync(_stationId, day, pub.Id);
        h8!.Entries.Should().ContainSingle().Which.SourceLabel.Should().Be("PUB · Garage Martin");
        h8.DeltaMs.Should().Be(20_000 - 80_000, "ecart calcule sur la cible de l'ecran, pas sur l'heure");
        (await s.GetHourAsync(_stationId, day.AddHours(1), pub.Id))!.Entries.Should().HaveCount(2);
        (await s.GetHourAsync(_stationId, day.AddHours(2), pub.Id))!.Entries.Should().BeEmpty();

        // Preuve de passage : 4 reservations la premiere semaine, 1 passage reel dans l'as-run
        using (var db = Db())
        {
            db.AsRun.Add(new AsRunEntry { StationId = _stationId, MediaItemId = spot, Kind = ItemKind.Ad, Title = "Spot Garage Martin", StartedAtUtc = day.AddMinutes(15), PlayedMs = 20_000, Source = "server" });
            db.SaveChanges();
        }
        var r = await s.CampaignReportAsync(_stationId, c.Id, day.AddHours(-8), day.AddDays(7));
        r.Booked.Should().Be(4);
        r.Played.Should().Be(1);
        r.Plays.Single().StartedAtUtc.Should().Be(day.AddMinutes(15));
        r.MediaTitle.Should().Be("Spot Garage Martin");

        // Validation : spot inconnu, periode inversee, ecran inconnu
        var bad = () => s.SaveCampaignAsync(c with { MediaItemId = 999_999 });
        await bad.Should().ThrowAsync<ArgumentException>().WithMessage("*Spot*");
        var inverted = () => s.SaveCampaignAsync(c with { EndDate = monday.AddDays(-1) });
        await inverted.Should().ThrowAsync<ArgumentException>();
        var badList = () => s.SaveCampaignAsync(c with { Slots = new[] { new AdCampaignSlotDto(1, 8, 4242) } });
        await badList.Should().ThrowAsync<ArgumentException>().WithMessage("*Écran*");

        // Remplacement de la grille de passages et suppression
        var moved = await s.SaveCampaignAsync(c with { Slots = new[] { new AdCampaignSlotDto(3, 12, pub.Id) } });
        moved.Slots.Should().ContainSingle();
        (await s.DeleteCampaignAsync(_stationId, c.Id)).Should().BeTrue();
        (await s.GetCampaignsAsync(_stationId, true)).Should().BeEmpty();
    }

    [Fact]
    public async Task Log_loader_loads_the_next_planned_hour_on_demand()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 1));
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5)); // T0 seule : horizon court
        var first = await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(5));
        first.HourStartUtc.Should().Be(T0.AddHours(1), "la prochaine heure planifiee, sans attendre H:55");
        first.Added.Should().BeGreaterThan(10);
        (await svc.GetHourAsync(_stationId, T0.AddHours(2)))!.State.Should().Be(0, "une seule heure a la fois");
        var second = await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(6));
        second.HourStartUtc.Should().Be(T0.AddHours(2));
        var none = await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(7));
        none.Added.Should().Be(0);
        none.HourStartUtc.Should().BeNull("plus rien de planifie");
    }

    /// <summary>Heures principales generees avant toute horloge (station creee avant sa grille) : vides, en base.</summary>
    private async Task GenerateEmptyHoursAsync(SchedulingService svc, int hours)
    {
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(hours), new GenerationOptions(Seed: 1));
        using var db = Db();
        (await db.LogEntries.CountAsync(e => e.StationId == _stationId)).Should().Be(0, "sans horloge, les heures sont vides");
        (await db.LogHours.CountAsync(h => h.StationId == _stationId && h.LogListId == 0)).Should().Be(hours);
    }

    [Fact]
    public async Task A_generation_that_keeps_existing_hours_still_refills_empty_untouched_hours_once_the_grid_has_clocks()
    {
        var svc = Service();
        await GenerateEmptyHoursAsync(svc, 4);
        using (var db = Db())
        {
            var manual = await db.LogHours.SingleAsync(h => h.StationId == _stationId && h.LogListId == 0 && h.HourStartUtc == T0.AddHours(3));
            manual.IsManuallyEdited = true;
            await db.SaveChangesAsync();
        }
        var none = await svc.GenerateAsync(_stationId, T0, T0.AddHours(4), new GenerationOptions(Overwrite: false, Seed: 2));
        none.HoursGenerated.Should().Be(0, "toujours sans horloge : rien ne change, et pas d'erreur à chaque nuit");
        none.Errors.Should().Be(0);

        await svc.CreateDefaultProgrammingAsync(_stationId);
        var report = await svc.GenerateAsync(_stationId, T0, T0.AddHours(4), new GenerationOptions(Overwrite: false, Seed: 2));
        report.HoursGenerated.Should().Be(3, "les heures vides jamais retouchées comptent comme manquantes");
        report.HoursSkipped.Should().Be(1, "l'heure vidée à la main reste vide");
        for (int h = 0; h < 3; h++) (await svc.GetHourAsync(_stationId, T0.AddHours(h)))!.Entries.Should().HaveCountGreaterThan(10);
        (await svc.GetHourAsync(_stationId, T0.AddHours(3)))!.Entries.Should().BeEmpty();

        var again = await svc.GenerateAsync(_stationId, T0, T0.AddHours(4), new GenerationOptions(Overwrite: false, Seed: 3));
        again.HoursGenerated.Should().Be(0, "une heure remplie n'est plus touchée sans écraser");
    }

    [Fact]
    public async Task The_loader_refills_an_empty_hour_from_the_grid_just_before_loading_it_and_the_button_takes_it_instead_of_the_next_one()
    {
        var svc = Service();
        await GenerateEmptyHoursAsync(svc, 3);
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();

        (await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(15))).Should().Be(0, "sans service de programmation : chargée telle quelle, vide");
        (await svc.GetHourAsync(_stationId, T0))!.State.Should().Be(1);

        var loader = new LogLoader(Db, scheduling: svc);
        var next = await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(10));
        next.HourStartUtc.Should().Be(T0.AddHours(1), "l'heure suivante, vide en base, est regénérée puis chargée : pas celle d'après");
        next.Added.Should().BeGreaterThan(10);
        store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0.AddHours(1)).Should().HaveCount(next.Added);
        (await svc.GetHourAsync(_stationId, T0.AddHours(2)))!.Entries.Should().BeEmpty("seule l'heure chargée est regénérée");
    }

    [Fact]
    public async Task Load_hour_of_another_hour_goes_next_whole_without_fixed_times_and_replaces_only_its_own_upcoming_lines()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 1));
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        var manual = store.Playlist.Append(Loose("inséré à la main", EntryOrigin.Manual));
        int t0Lines = store.Playlist.Snapshot().Count(e => e.LogHourUtc == T0);

        // Heure d'apres (deux heures plus loin), chargee en entier : en suivant, devant ce qui etait a venir, sans heure fixe.
        var later = await loader.LoadHourAsync(_stationId, store, T0.AddHours(2).AddMinutes(17), T0.AddMinutes(10), atCurrentTime: false);
        later.Ok.Should().BeTrue();
        later.Expired.Should().Be(0);
        later.Replaced.Should().Be(0);
        var snap = store.Playlist.Snapshot().ToList();
        int first = snap.FindIndex(e => e.IsPending);
        snap.Skip(first).Take(later.Added).Should().OnlyContain(e => e.LogHourUtc == T0.AddHours(2) && e.Timing == EntryTiming.Normal && e.FixedTimeUtc == null,
            "l'heure part tout de suite, en suivant, sans attendre ni sauter son top");
        snap.FindIndex(e => e.Id == manual.Id).Should().BeGreaterThan(first, "ce qui était à venir passe après");
        (await svc.GetHourAsync(_stationId, T0.AddHours(2)))!.State.Should().Be(1);

        // La meme heure une seconde fois : ses propres lignes a venir sont remplacees, le reste ne bouge pas.
        var again = await loader.LoadHourAsync(_stationId, store, T0.AddHours(2), T0.AddMinutes(12), atCurrentTime: false);
        again.Ok.Should().BeTrue();
        again.Replaced.Should().Be(later.Added, "jamais deux fois la même heure en attente");
        store.Playlist.Snapshot().Count(e => e.LogHourUtc == T0.AddHours(2)).Should().Be(later.Added);
        store.Playlist.Snapshot().Count(e => e.LogHourUtc == T0).Should().Be(t0Lines, "l'heure en cours n'est pas touchée");
        store.Playlist.Snapshot().Should().Contain(e => e.Id == manual.Id);
        (await loader.LoadHourAsync(_stationId, store, T0.AddHours(5), T0.AddMinutes(12), atCurrentTime: false)).Refusal.Should().Contain("pas encore générée");
    }

    [Fact]
    public async Task Loading_the_current_hour_replaces_everything_upcoming_and_aligns_on_the_moment_the_line_on_air_hands_over()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 1));
        var rows = (await svc.GetHourAsync(_stationId, T0))!.Entries.OrderBy(e => e.Position).ToList();
        var now = rows[5].ScheduledAtUtc.AddSeconds(10);
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db, scheduling: svc);
        // A l'antenne : une ligne de 3 min qui laisse la place 5 s apres le depart prevu de la huitieme ligne de l'heure.
        var cues = new CuePointsDto(0, 180_000, null, null, null, null, null, 0);
        var onAir = store.Playlist.Append(new PlaylistEntry
        {
            Title = "à l'antenne",
            Artist = "A",
            FilePath = "/m/air.flac",
            DurationMs = 180_000,
            Cues = cues,
            Status = EntryStatus.Playing,
            StartedAtUtc = rows[7].ScheduledAtUtc.AddSeconds(-175)
        });
        store.Playlist.Append(Loose("inséré à la main", EntryOrigin.Manual));
        (await loader.LoadHourAsync(_stationId, store, T0.AddHours(1), now, atCurrentTime: false)).Ok.Should().BeTrue("l'heure suivante, en suivant");
        int upcoming = store.Playlist.Snapshot().Count(e => e.IsPending);

        var res = await loader.LoadHourAsync(_stationId, store, T0, now, atCurrentTime: true);
        res.Ok.Should().BeTrue(res.Refusal);
        res.Replaced.Should().Be(upcoming, "l'heure en cours remplace tout ce qui était à venir");
        res.Expired.Should().Be(7, "calée sur l'instant où la ligne à l'antenne laisse la place, pas sur le clic");
        var snap = store.Playlist.Snapshot().ToList();
        snap[0].Id.Should().Be(onAir.Id, "l'élément à l'antenne va au bout");
        snap.Skip(1).Take(7).Should().OnlyContain(e => e.Status == EntryStatus.Skipped && e.Note!.Contains("expiré"), "visibles, jamais jouées");
        snap[8].Status.Should().Be(EntryStatus.Queued);
        snap[8].Title.Should().Be(rows[7].Title, "l'heure reprend à la ligne prévue quand l'antenne se libère");
        snap[8].Timing.Should().Be(EntryTiming.Normal, "elle part tout de suite");
        snap.Should().NotContain(e => e.LogHourUtc == T0.AddHours(1) || e.Title == "inséré à la main");
        (await svc.GetHourAsync(_stationId, T0.AddHours(1)))!.State.Should().Be(0, "l'heure suivante remplacée revient à H:45");
        var hour = await svc.GetHourAsync(_stationId, T0);
        hour!.State.Should().Be(1);
        hour.Entries.OrderBy(e => e.Position).Take(7).Should().OnlyContain(e => e.State == 3);

        int before = store.Playlist.Snapshot().Count(e => e.IsPending);
        (await loader.LoadHourAsync(_stationId, store, T0, T0.AddHours(2), atCurrentTime: true)).Refusal.Should().Contain("chargez-la en entier",
            "une heure passée ne se cale pas sur l'heure");
        store.Playlist.Snapshot().Count(e => e.IsPending).Should().Be(before, "un refus ne retire rien");
    }

    [Fact]
    public async Task An_hour_removed_on_purpose_stays_out_of_the_automatic_loader_and_comes_back_with_load_hour()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 1));
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        var next = await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(10));
        next.HourStartUtc.Should().Be(T0.AddHours(1));

        store.Playlist.RemovePending(e => e.LogHourUtc == T0.AddHours(1)).Should().Be(next.Added);
        (await loader.LoadDueHoursAsync(_stationId, store, T0.AddMinutes(50), TimeSpan.FromMinutes(15))).Should().Be(0, "le chargement automatique ne ramène pas une heure retirée exprès");
        store.Playlist.Snapshot().Should().NotContain(e => e.LogHourUtc == T0.AddHours(1));

        var back = await loader.LoadHourAsync(_stationId, store, T0.AddHours(1), T0.AddMinutes(50), atCurrentTime: false);
        back.Ok.Should().BeTrue(back.Refusal);
        back.Added.Should().Be(next.Added, "« Charger une heure » la remet");
    }

    [Fact]
    public async Task Clearing_the_playlist_gives_the_removed_upcoming_hours_back_to_the_automatic_loader_but_not_the_current_hour()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 1));
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(10));
        await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(11));
        var hours = store.Playlist.With(l => l.Where(e => e.IsPending && e.LogHourUtc is not null).Select(e => e.LogHourUtc!.Value).Distinct().ToList());
        hours.Should().HaveCount(3);

        store.Playlist.ClearPending();
        (await loader.ReleaseRemovedHoursAsync(_stationId, store, hours, T0.AddMinutes(20))).Should().Be(2, "les deux heures à venir, pas celle en cours");
        (await svc.GetHourAsync(_stationId, T0))!.State.Should().Be(1, "l'heure en cours reste chargée : rechargée seulement à la demande");
        (await svc.GetHourAsync(_stationId, T0.AddHours(1)))!.State.Should().Be(0);
        (await svc.GetHourAsync(_stationId, T0.AddHours(2)))!.Entries.Should().OnlyContain(e => e.State == 0);

        int back = await loader.LoadDueHoursAsync(_stationId, store, T0.AddMinutes(46), TimeSpan.FromMinutes(15));
        back.Should().BeGreaterThan(10, "l'heure suivante revient à H:45 comme si rien n'avait été chargé");
        store.Playlist.Snapshot().Should().OnlyContain(e => e.LogHourUtc == T0.AddHours(1));
    }

    [Fact]
    public async Task Load_next_hour_never_jumps_to_an_hour_planned_days_later()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0.AddDays(3), T0.AddDays(3).AddHours(2), new GenerationOptions(Seed: 1)); // trou de programmation d'ici la
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var res = await new LogLoader(Db).LoadNextHourAsync(_stationId, store, T0.AddMinutes(20));
        res.HourStartUtc.Should().BeNull("rien de planifie dans les deux prochaines heures : on ne charge pas une heure trois jours plus tot");
        res.Added.Should().Be(0);
        (await svc.GetHourAsync(_stationId, T0.AddDays(3)))!.State.Should().Be(0, "l'heure lointaine reste a charger a son heure");
    }

    /// <summary>Le lundi qui suit <paramref name="day"/> (le jour meme s'il est un lundi).</summary>
    private static DateOnly NextMonday(DateOnly day) => day.AddDays(((int)DayOfWeek.Monday - (int)day.DayOfWeek + 7) % 7);

    private static PlaylistEntry Loose(string title, EntryOrigin origin = EntryOrigin.Other, EntryTiming timing = EntryTiming.Normal, DateTime? fixedAt = null)
        => new() { Title = title, Artist = "", FilePath = "/x/" + title + ".wav", DurationMs = 30_000, Cues = new CuePointsDto(0, 30_000, null, null, null, null, null, 0), Origin = origin, Timing = timing, FixedTimeUtc = fixedAt };

    [Fact]
    public async Task Log_loader_inserts_the_hour_at_its_place_never_twice_even_when_the_button_and_the_timer_race()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 1));
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        // Deja en fin de playlist : une insertion de l'animateur, et un element a heure imposee prevu apres l'heure suivante.
        var manual = store.Playlist.Append(Loose("inséré à la main", EntryOrigin.Manual));
        var later = store.Playlist.Append(Loose("flash T0+2:30", timing: EntryTiming.Hard, fixedAt: T0.AddHours(2).AddMinutes(30)));

        var next = await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(10));
        next.HourStartUtc.Should().Be(T0.AddHours(1));
        var snap = store.Playlist.Snapshot().ToList();
        var hour1 = snap.Where(e => e.LogHourUtc == T0.AddHours(1)).ToList();
        hour1.Should().HaveCount(next.Added).And.OnlyContain(e => e.Origin == EntryOrigin.Log);
        int first = snap.FindIndex(e => e.LogHourUtc == T0.AddHours(1));
        snap.FindIndex(e => e.Id == manual.Id).Should().Be(first - 1, "l'insertion de l'animateur reste devant : elle etait la pour passer avant");
        snap.Skip(first).Take(hour1.Count).Should().OnlyContain(e => e.LogHourUtc == T0.AddHours(1), "l'heure est d'un seul bloc");
        snap.Last().Id.Should().Be(later.Id, "ce qui est prevu plus tard reste apres l'heure chargee, pas derriere elle en fin de liste");
        snap.Take(first).Where(e => e.LogHourUtc is not null).Should().OnlyContain(e => e.LogHourUtc == T0, "juste apres l'heure precedente");

        // Base remise a « non chargee » (erreur de manipulation) : l'heure deja en playlist n'est pas reinseree.
        using (var db = Db())
        {
            var h = await db.LogHours.Include(x => x.Entries).SingleAsync(x => x.StationId == _stationId && x.LogListId == 0 && x.HourStartUtc == T0.AddHours(1));
            h.State = 0;
            foreach (var r in h.Entries) r.State = 0;
            await db.SaveChangesAsync();
        }
        (await loader.LoadDueHoursAsync(_stationId, store, T0.AddMinutes(50), LogLoader.DefaultHorizon)).Should().Be(0);
        store.Playlist.Snapshot().Should().HaveCount(snap.Count, "pas de doublon");

        // Bouton « Charger l'heure suivante » et chargement periodique en meme temps : une seule insertion.
        var both = await Task.WhenAll(
            loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(50)).ContinueWith(t => t.Result.Added),
            loader.LoadDueHoursAsync(_stationId, store, T0.AddMinutes(50), TimeSpan.FromMinutes(75)));
        int hour2 = store.Playlist.Snapshot().Count(e => e.LogHourUtc == T0.AddHours(2));
        hour2.Should().BeGreaterThan(10);
        both.Sum().Should().Be(hour2, "chargee une seule fois");
        // Le flash de T0+2:30, insere en avance, est range parmi les lignes de T0+2 a son heure (sinon, a 2:30, la regle des restes
        // sauterait toute la demi-heure qui le precederait dans la liste).
        var after = store.Playlist.Snapshot().ToList();
        int flash = after.FindIndex(e => e.Id == later.Id);
        after[flash - 1].LogHourUtc.Should().Be(T0.AddHours(2));
        after[flash - 1].ScheduledAtUtc.Should().BeOnOrBefore(T0.AddHours(2).AddMinutes(30));
        if (flash + 1 < after.Count) after[flash + 1].ScheduledAtUtc.Should().BeAfter(T0.AddHours(2).AddMinutes(30));
    }

    [Fact]
    public async Task Log_loader_default_horizon_brings_the_next_hour_at_quarter_to()
    {
        LogLoader.DefaultHorizon.Should().Be(TimeSpan.FromMinutes(15), "le top du debut d'heure doit etre en playlist bien avant ses 30 s de prechargement");
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 1));
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        (await loader.LoadDueHoursAsync(_stationId, store, T0.AddMinutes(44), LogLoader.DefaultHorizon)).Should().Be(0, "a H:44 l'heure suivante n'est pas encore chargee");
        (await loader.LoadDueHoursAsync(_stationId, store, T0.AddMinutes(45).AddSeconds(1), LogLoader.DefaultHorizon)).Should().BeGreaterThan(10, "vers H:45");
    }

    [Fact]
    public async Task Soft_marker_at_the_start_of_the_hour_is_loaded_as_a_hard_time_and_mid_hour_softs_keep_their_meaning()
    {
        var h = T0.AddDays(3);
        using (var db = Db())
        {
            var hour = new LogHourRow { StationId = _stationId, HourStartUtc = h, ClockName = "Import mAirList", State = 0 };
            LogEntryRow Row(int pos, string title, int timing, DateTime? fixedAt, int offsetMin) => new()
            {
                StationId = _stationId,
                Position = pos,
                Kind = ItemKind.Jingle,
                Title = title,
                Artist = "",
                FilePath = $"/j/{pos}.wav",
                DurationMs = 12_000,
                CueOutMs = 12_000,
                AirLengthMs = 12_000,
                Timing = timing,
                FixedTimeUtc = fixedAt,
                ScheduledAtUtc = h.AddMinutes(offsetMin),
                SourceLabel = "TOP HORAIRE AUTO",
            };
            hour.Entries.Add(Row(0, "TopHoraireReseaux", 2, h, 0));                     // StartOfHour Timing="Soft"
            hour.Entries.Add(Row(1, "titre", 0, null, 1));
            hour.Entries.Add(Row(2, "repère souple", 2, h.AddMinutes(20), 20));         // en cours d'heure : reste souple
            hour.Entries.Add(Row(3, "flash", 1, h.AddMinutes(30), 30));
            db.LogHours.Add(hour);
            await db.SaveChangesAsync();
        }
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        (await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, h.AddMinutes(-10), LogLoader.DefaultHorizon)).Should().Be(4);
        var snap = store.Playlist.Snapshot();
        snap.Select(e => e.Timing).Should().Equal(EntryTiming.Hard, EntryTiming.Normal, EntryTiming.Soft, EntryTiming.Hard);
        snap[0].FixedTimeUtc.Should().Be(h, "le top part a 00:00 pile");
        snap.Should().OnlyContain(e => e.LogHourUtc == h && e.Origin == EntryOrigin.Log);
        using (var db = Db())
            (await db.LogEntries.Where(e => e.LogHour!.HourStartUtc == h).OrderBy(e => e.Position).Select(e => e.Timing).ToListAsync()).Should().Equal(new[] { 2, 0, 2, 1 }, "le log et les horloges en base ne changent pas");
    }

    [Fact]
    public async Task First_line_of_an_hour_without_start_marker_is_loaded_as_a_hard_time_at_the_top()
    {
        var h = T0.AddDays(4);
        using (var db = Db())
        {
            var hour = new LogHourRow { StationId = _stationId, HourStartUtc = h, ClockName = "FLUX - General sans info", State = 0 };
            LogEntryRow Row(int pos, string title, int offsetMin) => new()
            {
                StationId = _stationId,
                Position = pos,
                Kind = ItemKind.Jingle,
                Title = title,
                Artist = "",
                FilePath = $"/t/{pos}.wav",
                DurationMs = 12_000,
                CueOutMs = 12_000,
                AirLengthMs = 12_000,
                Timing = 0,
                FixedTimeUtc = null,
                ScheduledAtUtc = h.AddMinutes(offsetMin),
                SourceLabel = "TOP HORAIRE AUTO",
            };
            hour.Entries.Add(Row(0, "TopHoraireMonde", 0));   // horloge sans repere « Start de l'heure » : le top n'a pas d'heure fixe en base
            hour.Entries.Add(Row(1, "titre", 1));
            db.LogHours.Add(hour);
            await db.SaveChangesAsync();
        }
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        (await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, h.AddMinutes(-10), LogLoader.DefaultHorizon)).Should().Be(2);
        var snap = store.Playlist.Snapshot();
        snap.Select(e => e.Timing).Should().Equal(EntryTiming.Hard, EntryTiming.Normal);
        snap[0].FixedTimeUtc.Should().Be(h, "une heure commence toujours a son top, meme sans repere de debut dans l'horloge");
        snap[1].FixedTimeUtc.Should().BeNull();
    }
}
