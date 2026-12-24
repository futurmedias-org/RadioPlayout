using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Heure complete cote service (compléments ADR-0011 / ADR-0020 du 2026-09-30), sur SQLite : « générer » fait toutes les listes, les ecrans
/// d'abord, et la principale reserve leur place ; un ecran genere seul recalcule la duree des heures principales ; ecran sans evenement
/// signale ; verrou de generation ; generation automatique (horloge manuelle : rattrapage au demarrage, passage de 03:30 sans toucher aux
/// heures existantes, incident d'horizon, verrou pris puis nouvel essai).
/// </summary>
public sealed class HourCompleteServiceTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly long _jingleId;
    private int _pub15, _pub45;

    public HourCompleteServiceTests()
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
        var pub = new Category { StationId = st.Id, Code = "PUB", Name = "Spots", Kind = ItemKind.Ad };
        db.Categories.AddRange(mus, jin, pub);
        db.SaveChanges();
        void Add(int cat, ItemKind kind, string prefix, int i, int ms, string artist)
        {
            string path = $"/{prefix}/{i:D5}.wav";
            db.MediaItems.Add(new MediaItem
            {
                StationId = st.Id,
                CategoryId = cat,
                Kind = kind,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = $"{prefix} {i:D4}",
                Artist = artist,
                Album = kind == ItemKind.Music ? $"Album {i / 12}" : null,
                Energy = 1 + i % 10,
                DurationMs = ms,
                AutoCueOutMs = ms,
                AutoSegueMs = kind == ItemKind.Music ? ms - 4000 : null,
                SearchText = "x",
            });
        }
        for (int i = 0; i < 300; i++) Add(mus.Id, ItemKind.Music, "m", i, (180 + (i * 7) % 61) * 1000, $"Artiste {i % 40:D3}");
        for (int i = 0; i < 3; i++) Add(jin.Id, ItemKind.Jingle, "j", i, 3000, "");
        for (int i = 0; i < 12; i++) Add(pub.Id, ItemKind.Ad, "p", i, (20 + i * 3 % 16) * 1000, "");
        db.SaveChanges();
        _jingleId = db.MediaItems.First(m => m.Kind == ItemKind.Jingle).Id;
    }

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => new(_options);
    private SchedulingService Service() => new(Db);

    /// <summary>Programmation type en petit : horloge principale par defaut, ecrans PUB15 (95 s) et PUB45 (80 s) sur toute la grille, evenements d'insertion.</summary>
    private async Task SetupAsync(bool events = true, bool pub45Event = true)
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        int pubCat;
        using (var db = Db()) pubCat = db.Categories.Single(c => c.Code == "PUB").Id;
        foreach (var (code, minute, target) in new[] { ("PUB15", 15, 95_000), ("PUB45", 45, 80_000) })
        {
            var list = await svc.SaveListAsync(new LogListDto(0, _stationId, code, $"Écran pub H{minute}", minute, minute, target));
            if (code == "PUB15") _pub15 = list.Id; else _pub45 = list.Id;
            // Horloge d'ecran type : jingle d'ouverture, spots jusqu'a la cible (moins la fermeture), jingle de fermeture.
            var clock = await svc.SaveClockAsync(new ClockDto(0, _stationId, "E" + code, "Écran " + code, "#E74C3C", null, new[]
            {
                new ClockSlotDto(0, 0, ClockSlotKind.Item, "DECRO", 0, 0, _jingleId, null, none, null, null),
                new ClockSlotDto(0, 1, ClockSlotKind.Fill, "Spots", 0, 0, null, null, new PickSourceDto(pubCat, null, null, null, null, null, null, null), null, null),
                new ClockSlotDto(0, 2, ClockSlotKind.Item, "RACCRO", 0, 0, _jingleId, null, none, null, null),
            }, list.Id));
            await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, clock.Id, "default", list.Id))).ToList());
            if (events && (code == "PUB15" || pub45Event))
                await new EventService(Db).SaveEventAsync(new EventDto(0, _stationId, "Écran " + code, true, EventSchedule.Hourly(minute.ToString(System.Globalization.CultureInfo.InvariantCulture)).ToDto(),
                    new ActionList("Écran " + code, new PlayoutAction[] { new InsertListAction(code) }).ToXml(), null, null));
        }
    }

    [Fact]
    public async Task Regenerating_a_screen_is_not_blocked_by_its_old_copies_in_the_main_hours()
    {
        // Un spot par heure, assez de spots pour tenir 4 h de separation : une regeneration tient les regles comme la premiere generation.
        await SetupAsync();
        var svc = Service();
        int pubCat;
        long[] spots;
        using (var db = Db())
        {
            pubCat = db.Categories.Single(c => c.Code == "PUB").Id;
            spots = db.MediaItems.Where(m => m.CategoryId == pubCat).OrderBy(m => m.Id).Select(m => m.Id).ToArray();
            // Plus qu'un ecran sur la grille, un seul spot par heure.
            db.MediaItems.Where(m => m.CategoryId == pubCat && m.Id > spots[7]).ExecuteUpdate(u => u.SetProperty(m => m.IsEnabled, false));
        }
        await svc.SaveCategoryRuleAsync(new CategoryRuleDto(pubCat, 180, 0, null, 240) { MaxPenalty = 0 });
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var clock = await svc.SaveClockAsync(new ClockDto(0, _stationId, "E1", "Écran un spot", "#E74C3C", null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.Pick, "Spot", 0, 0, null, null, new PickSourceDto(pubCat, null, null, null, null, null, null, null), null, null),
        }, _pub15));
        await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, clock.Id, "default", _pub15))).ToList());
        // L'autre ecran ne tire pas dans les memes spots : seule la copie de cet ecran peut le gener.
        var other = await svc.SaveClockAsync(new ClockDto(0, _stationId, "E2", "Écran sans spot", "#E74C3C", null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.Item, "Jingle", 0, 0, _jingleId, null, none, null, null),
        }, _pub45));
        await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, other.Id, "default", _pub45))).ToList());
        // Heure principale qui integre l'ecran : ses lignes y sont copiees.
        int musCat;
        using (var db = Db()) musCat = db.Categories.Single(c => c.Code == "MUS").Id;
        var music = new PickSourceDto(musCat, null, null, null, null, null, null, null);
        var main = await svc.SaveClockAsync(new ClockDto(0, _stationId, "MAINE", "Principale avec écran", "#3498DB", null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.Fill, "Bloc 1", 0, 0, null, null, music, 870_000, null),
            new ClockSlotDto(0, 1, ClockSlotKind.ListInsert, "Écran", 0, 0, null, null, none, null, null, 1, _pub15),
            new ClockSlotDto(0, 2, ClockSlotKind.Fill, "Bloc 2", 0, 0, null, null, music, null, null),
        }));
        await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, main.Id, "default"))).ToList());

        await svc.GenerateAsync(_stationId, T0, T0.AddHours(48), new GenerationOptions(Seed: 5, AllLists: true));
        var first = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(48), false, _pub15);
        first.SelectMany(h => h.Conflicts).Should().NotContain(c => c.Kind == ScheduleConflictKind.RuleRelaxed, "huit spots tiennent quatre heures de separation");
        using (var db = Db()) db.LogEntries.Count(e => e.ScreenListId == _pub15).Should().BeGreaterThan(0, "les heures principales integrent l'ecran");

        await svc.GenerateAsync(_stationId, T0, T0.AddHours(48), new GenerationOptions(Seed: 6, AllLists: true));
        var again = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(48), false, _pub15);
        again.SelectMany(h => h.Conflicts).Should().NotContain(c => c.Kind == ScheduleConflictKind.RuleRelaxed, "les anciennes copies de l'ecran vont etre remplacees : elles ne comptent pas");
    }

    [Fact]
    public async Task Generating_a_period_makes_the_screens_first_and_the_main_hours_reserve_them()
    {
        await SetupAsync();
        var svc = Service();
        var report = await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 5, AllLists: true));

        report.Lists.Should().NotBeNull();
        report.Lists!.Select(l => l.Code).Should().Equal("MAIN", "PUB15", "PUB45");
        report.Lists.Should().OnlyContain(l => l.HoursGenerated == 3);
        report.HoursGenerated.Should().Be(9);
        ScheduleConflictText.Describe(report).Should().StartWith("9 heures générées (Liste principale 3 · Écran pub H15 3 · Écran pub H45 3)");

        var main = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), true);
        var p15 = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), false, _pub15);
        var p45 = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), false, _pub45);
        for (int k = 0; k < 3; k++)
        {
            int screens = p15[k].PlannedMs + p45[k].PlannedMs;
            screens.Should().BeInRange(150_000, 200_000, "deux ecrans de 95 s et 80 s environ");
            main[k].ScreensMs.Should().Be(screens, "la principale reserve la duree planifiee des ecrans de la meme heure, generes juste avant");
            main[k].DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs, "60:00 au total, ecrans compris");
            (main[k].PlannedMs - main[k].ScreensMs).Should().BeInRange(HourTiming.HourMs - screens - LogGenerator.FillEarlyMs, HourTiming.HourMs - screens + LogGenerator.FillLateMs);
            main[k].Conflicts.Should().NotContain(c => c.Kind == ScheduleConflictKind.ScreenNotInserted);
        }
    }

    [Fact]
    public async Task Main_hours_reserve_list_targets_until_screens_exist_and_a_screen_generated_alone_retimes_them()
    {
        await SetupAsync();
        var svc = Service();
        (await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 3))).HoursGenerated.Should().Be(2);
        var before = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(2), true);
        before.Should().OnlyContain(h => h.ScreensMs == 95_000 + 80_000, "ecrans pas encore generes : la duree cible de chaque liste inseree a cette heure");

        // --list PUB15 : l'ecran seul ; les heures principales gardent leurs lignes et recalculent leur duree avec la duree planifiee de PUB15.
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 3, LogListId: _pub15));
        var p15 = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(2), false, _pub15);
        var after = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(2), true);
        for (int k = 0; k < 2; k++)
        {
            after[k].ScreensMs.Should().Be(p15[k].PlannedMs + 80_000);
            after[k].Entries.Select(e => e.Id).Should().Equal(before[k].Entries.Select(e => e.Id), "lignes inchangees");
            after[k].Version.Should().Be(before[k].Version, "un recalcul de duree n'est pas une edition");
            after[k].PlannedMs.Should().Be(after[k].DeltaMs + HourTiming.HourMs, "duree et ecart recalcules ensemble");
            Math.Abs(after[k].DeltaMs - before[k].DeltaMs).Should().BeLessThanOrEqualTo(Math.Abs(p15[k].PlannedMs - 95_000), "l'ecart bouge au plus de la difference entre l'ecran genere et sa duree cible");
        }
    }

    [Fact]
    public async Task A_screen_without_insertion_event_is_not_reserved_and_the_main_hour_says_so()
    {
        await SetupAsync(pub45Event: false);
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 9, AllLists: true));
        var main = (await svc.GetHourAsync(_stationId, T0))!;
        var p15 = (await svc.GetHourAsync(_stationId, T0, _pub15))!;
        main.ScreensMs.Should().Be(p15.PlannedMs, "PUB45 n'est insere par aucun evenement : sa place n'est pas reservee");
        var c = main.Conflicts.Should().ContainSingle(x => x.Kind == ScheduleConflictKind.ScreenNotInserted).Subject;
        c.Message.Should().Contain("Écran pub H45");
        ScheduleConflictText.Label(c.Kind, c.Severity).Should().Be("Écran non inséré");
    }

    [Fact]
    public async Task A_second_generation_is_refused_while_the_lock_is_held()
    {
        await SetupAsync();
        var svc = Service();
        var (lease, _) = await GenerationLock.TryAcquireAsync(Db, _stationId, "génération automatique", DateTime.UtcNow);
        lease.Should().NotBeNull();
        var busy = () => svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(AllLists: true, LockWait: TimeSpan.Zero));
        (await busy.Should().ThrowAsync<GenerationBusyException>()).Which.Message.Should().Contain("génération automatique");
        (await GenerationLock.TryAcquireAsync(Db, _stationId, "poste", DateTime.UtcNow)).HeldBy.Should().StartWith("génération automatique");
        await lease!.DisposeAsync();
        (await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(AllLists: true, LockWait: TimeSpan.Zero))).HoursGenerated.Should().Be(3);
        using var db = Db();
        db.ServerSettings.Any(s => s.Key == GenerationLock.Key(_stationId)).Should().BeFalse("le verrou est rendu apres la generation");
    }

    [Fact]
    public async Task An_expired_lock_is_taken_over()
    {
        var (old, _) = await GenerationLock.TryAcquireAsync(Db, _stationId, "processus arrete", DateTime.UtcNow - GenerationLock.Lease - TimeSpan.FromMinutes(1));
        old.Should().NotBeNull();
        var (lease, held) = await GenerationLock.TryAcquireAsync(Db, _stationId, "génération automatique", DateTime.UtcNow);
        lease.Should().NotBeNull("un bail expire (processus arrete en pleine generation) est repris");
        held.Should().BeNull();
        await lease!.DisposeAsync();
    }

    // ------------------------------------------------------------------ generation automatique

    private async Task SetAutoAsync(int days, int alert = 7)
    {
        var store = new ServerSettingsStore(Db);
        await store.SetAsync(ServerSettingsStore.AutoGenerateDaysKey("RADIO"), days.ToString(System.Globalization.CultureInfo.InvariantCulture));
        await store.SetAsync(ServerSettingsStore.AutoGenerateAlertDaysKey("RADIO"), alert.ToString(System.Globalization.CultureInfo.InvariantCulture));
    }

    private AutoGenerationService Auto(ManualClock clock, List<IncidentDto> incidents)
        => new(_stationId, "RADIO", Paris, Db, Service(), clock, incidents.Add);

    [Fact]
    public async Task Auto_generation_catches_up_at_startup_runs_at_half_past_three_keeps_existing_hours_and_raises_a_horizon_incident()
    {
        await SetupAsync();
        await SetAutoAsync(days: 2);
        var clock = new ManualClock(new DateTime(2026, 9, 21, 10, 5, 0, DateTimeKind.Utc)); // lundi 12:05 a Paris
        var incidents = new List<IncidentDto>();
        var auto = Auto(clock, incidents);

        // Demarrage : rien de planifie (horizon 0 < 2 jours) → rattrapage tout de suite, toutes les listes, de 13:00 a la fin du mercredi 23.
        await auto.TickAsync();
        auto.Runs.Should().ContainSingle().Which.Reason.Should().Be("rattrapage au démarrage");
        var first = auto.Runs[0];
        first.Error.Should().BeNull();
        first.FromUtc.Should().Be(new DateTime(2026, 9, 21, 11, 0, 0, DateTimeKind.Utc));
        first.ToUtc.Should().Be(new DateTime(2026, 9, 23, 22, 0, 0, DateTimeKind.Utc), "fin de J+2 a minuit, heure de Paris");
        first.Report!.Lists!.Select(l => (l.Code, l.HoursGenerated)).Should().Equal(("MAIN", 59), ("PUB15", 59), ("PUB45", 59));
        first.HorizonUtc.Should().Be(first.ToUtc);
        incidents.Should().ContainSingle(i => i.Kind == "programmation").Which.Message.Should().Contain("Programmation planifiée jusqu'au jeu. 24/09 à 00:00").And.Contain("seuil 7 j");

        // Une heure retouchee a la main le mercredi : la generation de la nuit ne l'ecrase pas (--keep).
        var svc = Service();
        var wednesday = new DateTime(2026, 9, 23, 8, 0, 0, DateTimeKind.Utc);
        var edited = await svc.RemoveEntryAsync(_stationId, (await svc.GetHourAsync(_stationId, wednesday))!.Entries[2].Id);

        // Nuit suivante : rien a 03:29, passage a 03:30 (heure de Paris), le jeudi 24 est genere ; un seul incident d'horizon par jour.
        clock.Set(new DateTime(2026, 9, 22, 1, 29, 0, DateTimeKind.Utc));
        await auto.TickAsync();
        auto.Runs.Should().HaveCount(1, "pas avant 03:30");
        clock.Set(new DateTime(2026, 9, 22, 1, 30, 5, DateTimeKind.Utc));
        await auto.TickAsync();
        auto.Runs.Should().HaveCount(2);
        var night = auto.Runs[1];
        night.Reason.Should().Be("génération de la nuit");
        night.ToUtc.Should().Be(new DateTime(2026, 9, 24, 22, 0, 0, DateTimeKind.Utc));
        night.Report!.Lists!.Single(l => l.Code == "MAIN").HoursGenerated.Should().Be(24, "seul le jeudi manquait : les heures existantes ne sont pas touchees");
        var kept = (await svc.GetHourAsync(_stationId, wednesday))!;
        kept.Entries.Select(e => e.Id).Should().Equal(edited.Entries.Select(e => e.Id));
        kept.Version.Should().Be(edited.Version);
        incidents.Where(i => i.Kind == "programmation").Should().HaveCount(2, "un incident d'horizon par jour tant qu'il est sous le seuil");

        // Meme jour : aucun second passage.
        clock.Set(new DateTime(2026, 9, 22, 2, 30, 0, DateTimeKind.Utc));
        await auto.TickAsync();
        auto.Runs.Should().HaveCount(2);
    }

    [Fact]
    public async Task Auto_generation_does_not_catch_up_when_the_horizon_is_long_enough_and_stays_quiet_above_the_alert()
    {
        await SetupAsync();
        await SetAutoAsync(days: 1, alert: 1);
        var now = new DateTime(2026, 9, 21, 10, 5, 0, DateTimeKind.Utc);
        await Service().GenerateAsync(_stationId, GridResolver.FloorHour(now), now.AddDays(2), new GenerationOptions(Seed: 1));
        var incidents = new List<IncidentDto>();
        var auto = Auto(new ManualClock(now), incidents);
        await auto.TickAsync();
        auto.Runs.Should().BeEmpty("horizon de 2 jours pour 1 jour demande : pas de rattrapage");
        incidents.Should().BeEmpty();
        (await auto.HorizonAsync(now, 5)).Should().Be(GridResolver.FloorHour(now.AddDays(2)).AddHours(1), "fin de la derniere heure planifiee sans trou");
    }

    [Fact]
    public async Task Auto_generation_that_finds_the_lock_taken_raises_an_incident_and_retries_later()
    {
        await SetupAsync();
        await SetAutoAsync(days: 1, alert: 0);
        var clock = new ManualClock(new DateTime(2026, 9, 21, 1, 0, 0, DateTimeKind.Utc)); // 03:00 a Paris
        var incidents = new List<IncidentDto>();
        var auto = Auto(clock, incidents);
        var (lease, _) = await GenerationLock.TryAcquireAsync(Db, _stationId, "julie (10.0.0.12)", DateTime.UtcNow);

        await auto.TickAsync(); // demarrage : horizon 0, rattrapage... mais une generation manuelle tient le verrou
        auto.Runs.Should().ContainSingle().Which.Error.Should().Contain("julie (10.0.0.12)");
        incidents.Should().ContainSingle().Which.Message.Should().StartWith("Génération automatique de la programmation impossible (rattrapage au démarrage)");

        clock.Set(clock.UtcNow.AddMinutes(5));
        await auto.TickAsync();
        auto.Runs.Should().HaveCount(1, "nouvel essai seulement apres le delai");

        await lease!.DisposeAsync();
        clock.Set(clock.UtcNow.Add(AutoGenerationService.RetryDelay));
        await auto.TickAsync();
        auto.Runs.Should().HaveCount(2);
        auto.Runs[1].Reason.Should().Be("nouvel essai (2)");
        auto.Runs[1].Error.Should().BeNull();
        auto.Runs[1].Report!.HoursGenerated.Should().BeGreaterThan(0);
        incidents.Should().HaveCount(1, "un seul incident pour l'echec, aucun d'horizon (seuil 0)");
    }

    [Fact]
    public async Task Auto_generation_settings_are_read_hot_with_defaults()
    {
        var store = new ServerSettingsStore(Db);
        (await AutoGenerateSettings.ReadAsync(store, "RADIO")).Should().Be(AutoGenerateSettings.Default);
        AutoGenerateSettings.Default.Should().Be(new AutoGenerateSettings(true, new TimeOnly(3, 30), 14, 7));
        await store.SetAsync(ServerSettingsStore.AutoGenerateEnabledKey("RADIO"), "off");
        await store.SetAsync(ServerSettingsStore.AutoGenerateTimeKey("RADIO"), "4h15");
        await store.SetAsync(ServerSettingsStore.AutoGenerateDaysKey("RADIO"), "21");
        await store.SetAsync(ServerSettingsStore.AutoGenerateAlertDaysKey("RADIO"), "illisible");
        var s = await AutoGenerateSettings.ReadAsync(store, "RADIO");
        s.Should().Be(new AutoGenerateSettings(false, new TimeOnly(4, 15), 21, 7));
        s.Describe().Should().Be("désactivée");

        var incidents = new List<IncidentDto>();
        var auto = Auto(new ManualClock(new DateTime(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc)), incidents);
        await auto.TickAsync();
        auto.Runs.Should().BeEmpty("desactivee : ni rattrapage ni passage");
    }
}
