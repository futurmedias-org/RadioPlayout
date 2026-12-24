using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Migration;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Ecrans dans l'heure cote service (complement ADR-0011 du 2026-09-30), sur SQLite : generer toutes les listes recopie les ecrans dans les
/// heures principales et marque leurs heures integrees ; une liste sans creneau Ecran passe par son evenement ; un ecran regenere ou edite
/// seul met sa copie a jour ; une horloge sans creneau libere l'ecran ; les lignes d'un ecran se modifient dans sa liste ; le chargeur
/// amene les lignes avec leur groupe et charge l'heure de l'ecran ; validation des horloges ; suppression d'une liste ; mise en place des
/// creneaux Ecran sur des horloges du staging (conversion des AdBreak, positions mAirList d'une base source simulee).
/// </summary>
public sealed partial class ScreensInHourServiceTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly long _jingleId;
    private readonly int _musicCat, _jingleCat, _pubCat;
    private int _pub15, _pub45, _mainClock;
    private static readonly PickSourceDto None = new(null, null, null, null, null, null, null, null);

    public ScreensInHourServiceTests()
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
        (_musicCat, _jingleCat, _pubCat) = (mus.Id, jin.Id, pub.Id);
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
    private PickSourceDto Music => new(_musicCat, null, null, null, null, null, null, null);

    private static ClockSlotDto S(int pos, ClockSlotKind kind, string? label = null, int offset = 0, int timing = 0, long? item = null, PickSourceDto? src = null, int? until = null, int? list = null)
        => new(0, pos, kind, label, offset, timing, item, null, src ?? None, until, null, 1, list);

    /// <summary>
    /// Une station type en petit : ecrans PUB15 (95 s) et PUB45 (80 s) generes par leur horloge sur toute la grille, evenements « Écran PUB15 / PUB45 »
    /// actifs (comme sur le staging), horloge principale avec deux creneaux Ecran a 15:00 et 45:00 en heure fixe (ou seulement PUB15).
    /// </summary>
    private async Task SetupAsync(bool pub45Slot = true, int screenTiming = 1)
    {
        var svc = Service();
        foreach (var (code, minute, target) in new[] { ("PUB15", 15, 95_000), ("PUB45", 45, 80_000) })
        {
            var list = await svc.SaveListAsync(new LogListDto(0, _stationId, code, $"Ecran pub H{minute}", minute, minute, target));
            if (code == "PUB15") _pub15 = list.Id; else _pub45 = list.Id;
            var clock = await svc.SaveClockAsync(new ClockDto(0, _stationId, "E" + code, "Écran " + code, "#E74C3C", null, new[]
            {
                S(0, ClockSlotKind.Item, "DECRO PUB BIP", item: _jingleId),
                S(1, ClockSlotKind.Fill, "Spots", src: new PickSourceDto(_pubCat, null, null, null, null, null, null, null)),
                S(2, ClockSlotKind.Item, "RACCRO PUB BIP", item: _jingleId),
            }, list.Id));
            await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, clock.Id, "default", list.Id))).ToList());
            await new EventService(Db).SaveEventAsync(new EventDto(0, _stationId, "Écran " + code, true, EventSchedule.Hourly(minute.ToString(System.Globalization.CultureInfo.InvariantCulture)).ToDto(),
                new ActionList("Écran " + code, new PlayoutAction[] { new InsertListAction(code) }).ToXml(), null, null));
        }
        var slots = new List<ClockSlotDto>
        {
            S(0, ClockSlotKind.Item, "TOP HORAIRE", item: _jingleId),
            S(1, ClockSlotKind.Fill, "Bloc 1", src: Music, until: 870_000),
            S(2, ClockSlotKind.ListInsert, "Ecran pub H15", screenTiming == 0 ? 0 : 900_000, screenTiming, list: _pub15),
            S(3, ClockSlotKind.Item, "JINGLE COURT", item: _jingleId),
            S(4, ClockSlotKind.Fill, "Bloc 2", src: Music, until: 2_660_000),
        };
        if (pub45Slot) slots.Add(S(5, ClockSlotKind.ListInsert, "Ecran pub H45", screenTiming == 0 ? 0 : 2_700_000, screenTiming, list: _pub45));
        slots.Add(S(6, ClockSlotKind.Item, "JINGLE COURT", item: _jingleId));
        slots.Add(S(7, ClockSlotKind.Fill, "Bloc 3", src: Music));
        slots.Add(S(8, ClockSlotKind.Marker, "Fin de l'heure", 3_600_000, 1));
        var main = await svc.SaveClockAsync(new ClockDto(0, _stationId, "FLUX_GENERAL_SANS_INFO", "FLUX - General sans info", "#4A90E2", null, slots));
        _mainClock = main.Id;
        await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, main.Id))).ToList());
    }

    private async Task<int> StateOf(int listId, DateTime hour) { using var db = Db(); return (await db.LogHours.SingleAsync(h => h.StationId == _stationId && h.LogListId == listId && h.HourStartUtc == hour)).State; }

    [Fact]
    public async Task Generating_all_lists_integrates_both_screens_marks_their_hours_and_totals_sixty_minutes()
    {
        await SetupAsync();
        var svc = Service();
        var report = await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 5, AllLists: true));
        report.Lists!.Select(l => l.Code).Should().Equal("MAIN", "PUB15", "PUB45");

        var main = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), true);
        var p15 = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), true, _pub15);
        var p45 = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), true, _pub45);
        for (int k = 0; k < 3; k++)
        {
            var h = main[k];
            var copy15 = h.Entries.Where(e => e.ScreenListId == _pub15).ToList();
            copy15.Select(e => (e.MediaItemId, e.Title)).Should().Equal(p15[k].Entries.Select(e => (e.MediaItemId, e.Title)), "les lignes de l'ecran H15, dans l'ordre");
            copy15.Should().OnlyContain(e => e.ScreenName == "Ecran pub H15");
            h.Entries.Where(e => e.ScreenListId == _pub45).Select(e => e.Title).Should().Equal(p45[k].Entries.Select(e => e.Title));
            copy15[0].Timing.Should().Be(1);
            copy15[0].ScheduledAtUtc.Should().Be(h.HourStartUtc.AddMinutes(15), "l'ecran a heure fixe part a 15:00");
            h.ScreensMs.Should().Be(0, "les deux ecrans sont dans l'heure : rien a reserver pour leurs evenements");
            h.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs, "60:00 au total, lignes d'ecran comprises");
            h.Conflicts.Should().NotContain(c => c.Kind == ScheduleConflictKind.ScreenNotInserted || c.Kind == ScheduleConflictKind.ScreenMissing || c.Kind == ScheduleConflictKind.MarkerGap);
            p15[k].State.Should().Be(ScreenIntegration.IntegratedState, "l'heure de l'ecran est marquee integree : son evenement ne l'insere pas");
            p45[k].State.Should().Be(ScreenIntegration.IntegratedState);
        }
    }

    [Fact]
    public async Task A_list_without_screen_slot_still_goes_through_its_event()
    {
        await SetupAsync(pub45Slot: false);
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 8, AllLists: true));
        var main = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(2), true);
        var p45 = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(2), false, _pub45);
        for (int k = 0; k < 2; k++)
        {
            main[k].Entries.Should().Contain(e => e.ScreenListId == _pub15);
            main[k].Entries.Should().NotContain(e => e.ScreenListId == _pub45);
            main[k].ScreensMs.Should().Be(p45[k].PlannedMs, "PUB45 garde sa reservation : son evenement l'insere, comme avant");
            main[k].DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs);
            p45[k].State.Should().Be(0, "pas integree : l'evenement de :45 l'insere");
            (await StateOf(_pub15, main[k].HourStartUtc)).Should().Be(ScreenIntegration.IntegratedState);
        }
    }

    [Fact]
    public async Task A_screen_regenerated_or_edited_alone_updates_its_copy_in_the_main_hour()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 3, AllLists: true));
        var before = (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(2), true))[0];

        // --list PUB15 avec une autre graine : l'ecran change, la copie de l'heure principale suit ; l'heure reste integree.
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 99, LogListId: _pub15));
        var screen = (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(1), true, _pub15))[0];
        var after = (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(1), true))[0];
        after.Entries.Where(e => e.ScreenListId == _pub15).Select(e => e.MediaItemId).Should().Equal(screen.Entries.Select(e => e.MediaItemId), "la copie suit l'ecran regenere");
        after.Entries.Where(e => e.ScreenListId == null).Select(e => e.Id).Should().Equal(before.Entries.Where(e => e.ScreenListId == null).Select(e => e.Id), "les autres lignes ne bougent pas");
        after.Version.Should().Be(before.Version, "ce n'est pas une edition de l'heure principale");
        after.Entries.First(e => e.ScreenListId == _pub15).ScheduledAtUtc.Should().Be(T0.AddMinutes(15), "l'heure fixe du creneau est gardee");
        screen.State.Should().Be(ScreenIntegration.IntegratedState, "l'ecran regenere reste integre : son evenement ne le double pas");
        after.DeltaMs.Should().Be(after.PlannedMs - HourTiming.HourMs);

        // Edition de l'ecran (ligne retiree) : la copie perd la meme ligne.
        var removed = screen.Entries[1];
        await svc.RemoveEntryAsync(_stationId, removed.Id);
        var edited = (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(1), true))[0];
        edited.Entries.Where(e => e.ScreenListId == _pub15).Should().HaveCount(screen.Entries.Count - 1);
        (await StateOf(_pub15, T0)).Should().Be(ScreenIntegration.IntegratedState);
    }

    [Fact]
    public async Task A_main_hour_regenerated_without_screen_slot_releases_the_screen_to_its_event()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 4, AllLists: true));
        (await StateOf(_pub45, T0)).Should().Be(ScreenIntegration.IntegratedState);
        var clock = (await svc.GetClocksAsync(_stationId)).Single(c => c.Id == _mainClock);
        await svc.SaveClockAsync(clock with { Slots = clock.Slots.Where(s => s.LogListId != _pub45).ToList() });

        await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 4, LogListId: LogListDto.MainId));
        (await StateOf(_pub45, T0)).Should().Be(0, "l'horloge n'integre plus PUB45 : son evenement l'insere de nouveau");
        (await StateOf(_pub15, T0)).Should().Be(ScreenIntegration.IntegratedState);
        var main = (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(1), true))[0];
        main.Entries.Should().NotContain(e => e.ScreenListId == _pub45);
        main.ScreensMs.Should().BeGreaterThan(0, "PUB45 est reserve de nouveau");
    }

    [Fact]
    public async Task Screen_lines_are_edited_in_the_screen_list_and_the_main_hour_stays_consistent()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 6, AllLists: true));
        var main = (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(1), true))[0];
        var copy = main.Entries.First(e => e.ScreenListId == _pub15);
        var act = () => svc.ReplaceEntryAsync(_stationId, copy.Id);
        (await act.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*Ecran pub H15*liste de l'écran*");
        await ((Func<Task>)(() => svc.RemoveEntryAsync(_stationId, copy.Id))).Should().ThrowAsync<InvalidOperationException>();

        // Insertion au milieu de l'ecran : ramenee apres lui (le groupe reste d'un seul tenant).
        int inside = main.Entries.ToList().FindIndex(e => e.ScreenListId == _pub15) + 2;
        long musicId;
        using (var db = Db()) musicId = await db.MediaItems.Where(m => m.Kind == ItemKind.Music).OrderByDescending(m => m.Id).Select(m => m.Id).FirstAsync();
        var edited = await svc.InsertEntryAsync(_stationId, T0, inside, musicId);
        var group = edited.Entries.Select((e, i) => (e, i)).Where(x => x.e.ScreenListId == _pub15).Select(x => x.i).ToList();
        (group[^1] - group[0]).Should().Be(group.Count - 1, "le groupe de l'ecran reste contigu");
        edited.Entries[group[^1] + 1].MediaItemId.Should().Be(musicId, "l'element insere passe juste apres l'ecran");

        // Import d'un fichier dans l'heure principale : plus de copie, l'ecran repasse par son evenement.
        string xml = await svc.ExportHourAsync(_stationId, T0);
        await svc.ImportHourAsync(_stationId, T0, xml);
        (await StateOf(_pub15, T0)).Should().Be(0, "l'heure importee ne porte plus l'ecran : il n'est plus integre");
    }

    [Fact]
    public async Task Log_loader_brings_the_screen_lines_with_their_group_and_loads_the_screen_hour()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 2, AllLists: true));
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(20));
        var snap = store.Playlist.Snapshot();
        var screen = snap.Where(e => e.Screen == "Ecran pub H15").ToList();
        screen.Should().HaveCount((await svc.GetHourAsync(_stationId, T0, _pub15))!.Entries.Count, "les lignes de l'ecran arrivent avec l'heure, a l'avance");
        screen.Should().OnlyContain(e => e.Note == "PUB15" && e.LogHourUtc == T0, "note = code de la liste (reporting), heure de log d'origine");
        screen[0].Timing.Should().Be(EntryTiming.Hard);
        screen[0].FixedTimeUtc.Should().Be(T0.AddMinutes(15));
        PlaylistDtoMapping.ToDto(screen[0]).Screen.Should().Be("Ecran pub H15", "contrat 1.5 : le poste groupe les lignes");

        var p15 = (await svc.GetHourAsync(_stationId, T0, _pub15))!;
        p15.State.Should().Be(1, "l'heure de l'ecran est chargee avec l'heure principale");
        using (var db = Db())
        {
            var rows = await db.LogEntries.Where(e => e.LogHour!.LogListId == _pub15 && e.LogHour.HourStartUtc == T0).OrderBy(e => e.Position).ToListAsync();
            rows.Select(r => r.PlaylistEntryId).Should().Equal(screen.Select(e => (long?)e.Id), "chaque ligne de l'ecran est reliee a sa ligne de playlist (as-run → liste d'origine)");
        }
        (await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 7, LogListId: _pub15))).HoursSkipped.Should().Be(1, "l'ecran charge est verrouille");
    }

    /// <summary>
    /// « Régénérer la suite » d'une heure chargee avec ses deux ecrans encore a venir : ils sont recopies une fois chacun dans la suite,
    /// a leur heure fixe, et les lignes de leur liste sont reliees aux NOUVELLES lignes de playlist (as-run → liste d'origine), heures d'ecran chargees.
    /// </summary>
    [Fact]
    public async Task Regenerating_the_rest_of_a_loaded_hour_copies_its_screens_again_and_links_them_to_the_new_playlist_lines()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 2, AllLists: true));
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(20));
        var screens = new[] { (List: _pub15, Label: "Ecran pub H15", Minute: 15), (List: _pub45, Label: "Ecran pub H45", Minute: 45) };
        var oldCopies = store.Playlist.Snapshot().Where(e => e.Screen != null).Select(e => e.Id).ToList();
        oldCopies.Should().NotBeEmpty();

        // L'antenne a joue le top et deux titres, joue le troisieme depuis 30 s.
        DateTime now = default;
        store.Playlist.Mutate(list =>
        {
            var hour = list.Where(e => e.LogHourUtc == T0).ToList();
            for (int i = 0; i < 3; i++) { hour[i].Status = EntryStatus.Played; hour[i].StartedAtUtc = hour[i].ScheduledAtUtc; hour[i].EndedAtUtc = hour[i].ScheduledAtUtc + hour[i].AirLength; }
            hour[3].Status = EntryStatus.Playing;
            hour[3].StartedAtUtc = hour[3].ScheduledAtUtc;
            now = hour[3].ScheduledAtUtc!.Value.AddSeconds(30);
        });

        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => now, confirmed: true, requestedBy: "steven");
        res.Applied.Should().BeTrue(res.Refusal);
        res.Replaced.Select(r => r.PlaylistEntryId!.Value).Should().Contain(oldCopies, "les deux ecrans sont dans la suite");
        var snap = store.Playlist.Snapshot();
        snap.Select(e => e.Id).Should().NotIntersectWith(oldCopies);
        foreach (var (listId, label, minute) in screens)
        {
            var copies = snap.Where(e => e.Screen == label).ToList();
            var own = (await svc.GetHourAsync(_stationId, T0, listId))!;
            copies.Should().HaveCount(own.Entries.Count, $"{label} recopie une fois, en entier");
            copies[0].Timing.Should().Be(EntryTiming.Hard, "l'ecran garde son heure fixe, encore a venir");
            copies[0].FixedTimeUtc.Should().Be(T0.AddMinutes(minute));
            own.State.Should().Be(1, "l'heure de l'ecran reste chargee");
            using var db = Db();
            var rows = await db.LogEntries.Where(e => e.LogHour!.LogListId == listId && e.LogHour.HourStartUtc == T0).OrderBy(e => e.Position).ToListAsync();
            rows.Select(r => r.PlaylistEntryId).Should().Equal(copies.Select(e => (long?)e.Id), $"chaque ligne de {label} est reliee a sa nouvelle ligne de playlist");
        }
        using (var db = Db())
        {
            var main = await db.LogEntries.Where(e => e.LogHour!.LogListId == 0 && e.LogHour.HourStartUtc == T0 && e.ScreenListId != null).ToListAsync();
            main.Select(r => r.PlaylistEntryId).Should().OnlyContain(id => id != null && snap.Any(e => e.Id == id && e.Screen != null), "le log de l'heure suit les nouvelles copies");
        }
    }

    [Fact]
    public async Task Clock_validation_refuses_a_screen_slot_without_list_elsewhere_than_main_or_twice()
    {
        await SetupAsync();
        var svc = Service();
        var clock = (await svc.GetClocksAsync(_stationId)).Single(c => c.Id == _mainClock);
        // Poste 0.2.11 : le creneau revient sans sa liste.
        var old = clock with { Slots = clock.Slots.Select(s => s.Kind == ClockSlotKind.ListInsert ? s with { LogListId = null } : s).ToList() };
        (await ((Func<Task>)(() => svc.SaveClockAsync(old))).Should().ThrowAsync<ArgumentException>()).WithMessage("*écran sans liste*0.2.12*");
        var twice = clock with { Slots = clock.Slots.Select(s => s.LogListId == _pub45 ? s with { LogListId = _pub15 } : s).ToList() };
        await ((Func<Task>)(() => svc.SaveClockAsync(twice))).Should().ThrowAsync<ArgumentException>().WithMessage("*deux fois*");
        var unknown = clock with { Slots = clock.Slots.Select(s => s.LogListId == _pub45 ? s with { LogListId = 999 } : s).ToList() };
        await ((Func<Task>)(() => svc.SaveClockAsync(unknown))).Should().ThrowAsync<ArgumentException>().WithMessage("*inconnue*");
        var screenClock = (await svc.GetClocksAsync(_stationId)).Single(c => c.Code == "EPUB15");
        var inScreen = screenClock with { Slots = screenClock.Slots.Append(S(3, ClockSlotKind.ListInsert, list: _pub45)).ToList() };
        await ((Func<Task>)(() => svc.SaveClockAsync(inScreen))).Should().ThrowAsync<ArgumentException>().WithMessage("*liste principale*");
        (await svc.GetClocksAsync(_stationId)).Single(c => c.Id == _mainClock).Slots.Where(s => s.Kind == ClockSlotKind.ListInsert).Select(s => s.LogListId).Should().Equal(new int?[] { _pub15, _pub45 }, "rien n'a ete perdu");
    }

    [Fact]
    public async Task Deleting_a_screen_list_removes_its_copies_and_its_slots()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 1, AllLists: true));
        (await svc.DeleteListAsync(_stationId, _pub45)).Should().BeTrue();
        var main = (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(1), true))[0];
        main.Entries.Should().NotContain(e => e.ScreenListId == _pub45);
        main.Entries.Should().Contain(e => e.ScreenListId == _pub15);
        (await svc.GetClocksAsync(_stationId)).Single(c => c.Id == _mainClock).Slots.Should().NotContain(s => s.LogListId == _pub45);
    }

    // ------------------------------------------------------------------ clock screens : horloges du staging

    /// <summary>Horloges comme sur le staging : FLUX converti a la main avec deux AdBreak (15:00 / 45:00 H), NUIT importee de mAirList sans ecran, STD locale.</summary>
    private async Task<(ClockDto Flux, ClockDto Nuit, ClockDto Std)> StagingClocksAsync()
    {
        var svc = Service();
        foreach (var (code, minute, target) in new[] { ("PUB15", 15, 95_000), ("PUB45", 45, 80_000) })
        {
            var list = await svc.SaveListAsync(new LogListDto(0, _stationId, code, $"Ecran pub H{minute}", minute, minute, target));
            if (code == "PUB15") _pub15 = list.Id; else _pub45 = list.Id;
        }
        var top = new PickSourceDto(_jingleCat, null, null, null, null, null, null, null);
        var flux = await svc.SaveClockAsync(new ClockDto(0, _stationId, "FLUX_GENERAL_SANS_INFO", "FLUX - General sans info", "#4A90E2", "Import mAirList", new[]
        {
            S(0, ClockSlotKind.Pick, "TOP HORAIRE AUTO", src: top), S(1, ClockSlotKind.Fill, "Bloc 1", until: 870_000), S(2, ClockSlotKind.AdBreak, null, 900_000, 1),
            S(3, ClockSlotKind.Pick, "JINGLE COURTS", src: top), S(4, ClockSlotKind.Fill, "Bloc 2", until: 2_660_000), S(5, ClockSlotKind.AdBreak, null, 2_700_000, 1),
            S(6, ClockSlotKind.Pick, "JINGLE COURTS", src: top), S(7, ClockSlotKind.Fill, "Bloc 3 (fin d'heure)"), S(8, ClockSlotKind.Marker, "Fin de L'heure", 3_600_000, 1),
        }));
        var nuit = await svc.SaveClockAsync(new ClockDto(0, _stationId, "FLUX_NUIT", "FLUX - Nuit", "#4A90E2", "Import mAirList", new[]
        {
            S(0, ClockSlotKind.Marker, "Start", 0, 2), S(1, ClockSlotKind.Pick, "TOP HORAIRE AUTO", src: top), S(2, ClockSlotKind.Fill, "Bloc 1", until: 870_000),
            S(3, ClockSlotKind.Pick, "JINGLE COURTS", src: top), S(4, ClockSlotKind.Fill, "Bloc 2", until: 2_660_000), S(5, ClockSlotKind.Pick, "JINGLE COURTS", src: top),
            S(6, ClockSlotKind.Fill, "Bloc 3 (fin d'heure)"), S(7, ClockSlotKind.Marker, "Fin", 3_600_000, 2),
        }));
        var std = await svc.CreateDefaultProgrammingAsync(_stationId);
        return (flux, nuit, std);
    }

    /// <summary>Base mAirList d'origine simulee (mairlist_src) : les deux modeles d'heure avec leurs AllFromSubPlaylist, dossiers et sous-playlists.</summary>
    private static InMemoryMairListSource MairListSource()
    {
        const string body = "<DBTemplateItem Class=\"Random\" Folder=\"18\"/><DBTemplateItem Class=\"MusicBlock\" Duration=\"870.000\"/>"
            + "<DBTemplateItem Class=\"AllFromSubPlaylist\" SubPlaylist=\"1\" Duration=\"110.000\"/><DBTemplateItem Class=\"Random\" Folder=\"12\"/>"
            + "<DBTemplateItem Class=\"MusicBlock\" Block=\"2\" Duration=\"1650.000\"/><DBTemplateItem Class=\"AllFromSubPlaylist\" SubPlaylist=\"2\" Duration=\"100.000\"/>"
            + "<DBTemplateItem Class=\"Random\" Folder=\"12\"/><DBTemplateItem Class=\"MusicFill\" Block=\"3\" Infinite=\"true\"/>";
        return new InMemoryMairListSource(new MairListSnapshot
        {
            Folders = { new(2, null, "2 HABILLAGE"), new(12, 2, "JINGLE COURTS"), new(18, 2, "TOP HORAIRE AUTO") },
            Subplaylists = { new(1, "Ecran pub H15", 95), new(2, "Ecran pub H45", 80) },
            Templates =
            {
                new(2, "FLUX - General sans info", "<DBTemplate><DBTemplateItem Class=\"StartOfHour\" ItemTitle=\"Start\" Timing=\"Soft\"/>" + body + "<DBTemplateItem Class=\"EndOfHour\" ItemTitle=\"Fin\" Timing=\"Soft\" FixTime=\"01:00:00\"/></DBTemplate>"),
                new(3, "FLUX - Nuit", "<DBTemplate><DBTemplateItem Class=\"StartOfHour\" ItemTitle=\"Start\" Timing=\"Soft\"/>" + body + "<DBTemplateItem Class=\"EndOfHour\" ItemTitle=\"Fin\" Timing=\"Soft\" FixTime=\"01:00:00\"/></DBTemplate>"),
            },
        });
    }

    [Fact]
    public async Task Clock_screens_converts_the_staging_ad_breaks_and_adds_the_mairlist_positions_once()
    {
        var (flux, nuit, std) = await StagingClocksAsync();
        var converter = new ScreenSlotConverter(Db);

        var dry = await converter.RunAsync(_stationId, MairListSource(), dryRun: true);
        dry.Converted.Should().Be(2);
        dry.Added.Should().Be(2);
        (await Service().GetClocksAsync(_stationId)).Single(c => c.Id == flux.Id).Slots.Should().Contain(s => s.Kind == ClockSlotKind.AdBreak, "simulation : rien n'est ecrit");

        var report = await converter.RunAsync(_stationId, MairListSource());
        var text = report.ToString();
        text.Should().Contain("FLUX_GENERAL_SANS_INFO").And.Contain("→ Écran « Ecran pub H15 » (PUB15), heure fixe 15:00").And.Contain("→ Écran « Ecran pub H45 » (PUB45), heure fixe 45:00");
        text.Should().Contain("créneaux Écran en place après conversion", "FLUX a ses ecrans (convertis) : pas de positions mAirList en plus");
        text.Should().Contain("+ Écran « Ecran pub H15 » (PUB15) après le créneau 3 « Bloc 1 »");
        (report.Converted, report.Added, report.ClocksChanged).Should().Be((2, 2, 2));

        var clocks = await Service().GetClocksAsync(_stationId);
        var f = clocks.Single(c => c.Id == flux.Id);
        f.Slots.Select(s => s.Kind).Should().Equal(ClockSlotKind.Pick, ClockSlotKind.Fill, ClockSlotKind.ListInsert, ClockSlotKind.Pick, ClockSlotKind.Fill, ClockSlotKind.ListInsert, ClockSlotKind.Pick, ClockSlotKind.Fill, ClockSlotKind.Marker);
        (f.Slots[2].LogListId, f.Slots[2].OffsetMs, f.Slots[2].Timing, f.Slots[2].Label).Should().Be((_pub15, 900_000, 1, "Ecran pub H15"), "heure et timing gardes");
        (f.Slots[5].LogListId, f.Slots[5].OffsetMs, f.Slots[5].Timing).Should().Be((_pub45, 2_700_000, 1));
        f.Slots.Where(s => s.Kind != ClockSlotKind.ListInsert).Select(s => (s.Kind, s.Label, s.OffsetMs, s.Timing, s.FillUntilMs))
            .Should().Equal(flux.Slots.Where(s => s.Kind != ClockSlotKind.AdBreak).Select(s => (s.Kind, s.Label, s.OffsetMs, s.Timing, s.FillUntilMs)), "les autres creneaux ne changent pas");

        var n = clocks.Single(c => c.Id == nuit.Id);
        n.Slots.Select(s => s.Kind).Should().Equal(ClockSlotKind.Marker, ClockSlotKind.Pick, ClockSlotKind.Fill, ClockSlotKind.ListInsert, ClockSlotKind.Pick, ClockSlotKind.Fill, ClockSlotKind.ListInsert, ClockSlotKind.Pick, ClockSlotKind.Fill, ClockSlotKind.Marker);
        (n.Slots[3].LogListId, n.Slots[3].Timing, n.Slots[3].OffsetMs).Should().Be((_pub15, 0, 0), "apres le bloc 1, enchaine, comme l'AllFromSubPlaylist d'origine");
        n.Slots[6].LogListId.Should().Be(_pub45, "apres le bloc 2");
        clocks.Single(c => c.Id == std.Id).Slots.Should().NotContain(s => s.Kind == ClockSlotKind.ListInsert, "horloge sans modele mAirList : inchangee");

        var again = await converter.RunAsync(_stationId, MairListSource());
        (again.Converted, again.Added, again.ClocksChanged, again.AlreadyEquipped).Should().Be((0, 0, 0, 2), "relancer ne double rien");
    }

    [Fact]
    public async Task Clock_screens_keeps_ad_breaks_when_campaigns_book_the_main_list()
    {
        var (flux, _, _) = await StagingClocksAsync();
        long spot;
        using (var db = Db()) spot = await db.MediaItems.Where(m => m.Kind == ItemKind.Ad).Select(m => m.Id).FirstAsync();
        var today = DateOnly.FromDateTime(DateTime.UtcNow);
        await Service().SaveCampaignAsync(new AdCampaignDto(0, _stationId, "Garage", null, spot, today.AddDays(-1), today.AddDays(30), 1, true, null, new[] { new AdCampaignSlotDto(1, 8, 0) }));
        var report = await new ScreenSlotConverter(Db).RunAsync(_stationId, null);
        report.Converted.Should().Be(0);
        report.Warnings.Should().Contain(w => w.Contains("réservent la liste principale"));
        (await Service().GetClocksAsync(_stationId)).Single(c => c.Id == flux.Id).Slots.Count(s => s.Kind == ClockSlotKind.AdBreak).Should().Be(2);
    }

    /// <summary>
    /// « Retirer l'écran de cette heure » (contrat 1.29) : l'heure de l'ecran est videe dans sa liste (« modifiée à la main »), ses copies
    /// quittent l'heure principale, son heure n'est plus integree (son evenement n'inserera rien) ; les autres ecrans et les autres heures ne bougent pas ;
    /// la campagne garde sa reservation (le releve comptera un passage de moins).
    /// </summary>
    [Fact]
    public async Task Removing_a_screen_from_an_hour_empties_its_hour_in_its_list_and_only_that_hour_changes()
    {
        await SetupAsync();
        var svc = Service();
        long spot;
        using (var db = Db()) spot = await db.MediaItems.Where(m => m.Kind == ItemKind.Ad).OrderBy(m => m.Id).Select(m => m.Id).FirstAsync();
        var monday = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(T0, Paris));
        // Lundi 13 h (heure de Paris) : un passage du spot reserve dans l'ecran de :15 (le releve compte les reservations, pas le log).
        var campaign = await svc.SaveCampaignAsync(new AdCampaignDto(0, _stationId, "Garage", null, spot, monday, monday.AddDays(6), 5, true, null, new[] { new AdCampaignSlotDto(1, 13, _pub15) }));
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 5, AllLists: true));
        var hour = T0.AddHours(1);
        var screenBefore = (await svc.GetHourAsync(_stationId, hour, _pub15))!;
        var bookedBefore = (await svc.CampaignReportAsync(_stationId, campaign.Id, T0, T0.AddHours(3))).Booked;
        var others = (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), true)).Where(h => h.HourStartUtc != hour).ToList();

        var done = await svc.RemoveScreenFromHourAsync(_stationId, hour, _pub15, T0, "steven", "poste-1");
        done.ScreenName.Should().Be("Ecran pub H15");
        done.Removed.Should().Equal(screenBefore.Entries.Select(e => MediaDeleteRules.Label(e.Artist, e.Title)), "les lignes retirees, pour l'audit");
        done.Hour.Entries.Should().NotContain(e => e.ScreenListId == _pub15, "les copies quittent l'heure principale");
        done.Hour.Entries.Should().Contain(e => e.ScreenListId == _pub45, "l'autre ecran reste");
        var screen = (await svc.GetHourAsync(_stationId, hour, _pub15))!;
        screen.Entries.Should().BeEmpty("l'heure de l'ecran est videe dans sa liste : son evenement n'inserera rien");
        screen.IsManuallyEdited.Should().BeTrue();
        screen.EditedBy.Should().Be("steven");
        (await StateOf(_pub15, hour)).Should().Be(0, "plus integree : rendue a son evenement, qui la trouve vide");
        (await StateOf(_pub45, hour)).Should().Be(ScreenIntegration.IntegratedState);
        var after = (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), true)).Where(h => h.HourStartUtc != hour).ToList();
        after.Select(h => h.Entries.Select(e => e.Id).ToList()).Should().BeEquivalentTo(others.Select(h => h.Entries.Select(e => e.Id).ToList()), o => o.WithStrictOrdering(), "les autres heures ne changent pas");
        (await StateOf(_pub15, T0)).Should().Be(ScreenIntegration.IntegratedState);
        (await svc.CampaignReportAsync(_stationId, campaign.Id, T0, T0.AddHours(3))).Booked.Should().Be(bookedBefore, "la reservation reste");

        // Recalcul de l'heure principale (un autre ecran edite) : l'ecran retire ne revient pas.
        await svc.RetimeMainHoursAsync(_stationId, hour, hour.AddHours(1));
        (await svc.GetHourAsync(_stationId, hour))!.Entries.Should().NotContain(e => e.ScreenListId == _pub15);
        // Deja vide : rien a faire, rien n'est ecrit.
        var again = await svc.RemoveScreenFromHourAsync(_stationId, hour, _pub15, T0, "steven");
        again.Removed.Should().BeEmpty();
        (await svc.GetHourAsync(_stationId, hour, _pub15))!.Version.Should().Be(screen.Version);
    }

    [Fact]
    public async Task Removing_a_screen_from_a_screen_inserted_by_its_event_works_too_and_refusals_are_written()
    {
        await SetupAsync(pub45Slot: false);
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 8, AllLists: true));
        var hour = T0.AddHours(2);
        var main = (await svc.GetHourAsync(_stationId, hour))!;
        main.ScreensMs.Should().BeGreaterThan(0, "PUB45 passe par son evenement : son temps est reserve");
        var done = await svc.RemoveScreenFromHourAsync(_stationId, hour, _pub45, T0);
        done.Removed.Should().NotBeEmpty();
        (await svc.GetHourAsync(_stationId, hour, _pub45))!.Entries.Should().BeEmpty();
        done.Hour.ScreensMs.Should().Be(0, "plus rien a reserver pour l'ecran retire");

        // Heure principale chargee : refus ; ecran deja insere par son evenement : refus ; heure passee : refus ; liste principale : refus.
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(20));
        var loaded = () => svc.RemoveScreenFromHourAsync(_stationId, T0, _pub15, T0);
        (await loaded.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*déjà chargée*");
        using (var db = Db()) await db.LogHours.Where(h => h.LogListId == _pub45 && h.HourStartUtc == T0.AddHours(1)).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 1));
        var inserted = () => svc.RemoveScreenFromHourAsync(_stationId, T0.AddHours(1), _pub45, T0);
        (await inserted.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*déjà passé*");
        var past = () => svc.RemoveScreenFromHourAsync(_stationId, T0.AddHours(1), _pub15, T0.AddHours(3));
        (await past.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*passée*");
        var mainList = () => svc.RemoveScreenFromHourAsync(_stationId, T0.AddHours(1), LogListDto.MainId, T0);
        await mainList.Should().ThrowAsync<ArgumentException>();
    }
}
