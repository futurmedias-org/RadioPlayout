using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// « Régénérer la suite » : cas de la troisieme relecture, sur le vrai moteur d'antenne (<see cref="AirSimulation"/>). Top d'une heure
/// a venir regeneree avec une horloge sans repere a :00 (type staging, mAirList) ; ecrans PUB15 / PUB45 inseres par leur evenement pendant les lignes
/// prechargees ; duree de l'heure ecrite au log telle que l'antenne la joue ; spot tire dans une categorie ; jeton d'apercu a travers un enchainement ;
/// conflits et notes des regenerations precedentes gardes ; regenerations successives sans doublon ni ligne remplacee qui part.
/// </summary>
public sealed class RegenerateLoadedHourThirdReviewTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly long _jingleId;
    private readonly int _musicCat, _pubCat;
    private int _pub15, _pub45;
    private static readonly PickSourceDto None = new(null, null, null, null, null, null, null, null);

    public RegenerateLoadedHourThirdReviewTests(ITestOutputHelper output)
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
        var pub = new Category { StationId = st.Id, Code = "PUB", Name = "Spots", Kind = ItemKind.Ad };
        db.Categories.AddRange(mus, jin, pub);
        db.SaveChanges();
        (_musicCat, _pubCat) = (mus.Id, pub.Id);
        // Fichiers synthetiques du rejeu : « sim:<ms>/<nom> ».
        void Add(int cat, ItemKind kind, string prefix, int i, int ms, string artist)
        {
            string path = $"sim:{ms}/{prefix}{i:D5}";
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
        for (int i = 0; i < 400; i++) Add(mus.Id, ItemKind.Music, "m", i, (180 + (i * 7) % 61) * 1000, $"Artiste {i % 60:D3}");
        for (int i = 0; i < 3; i++) Add(jin.Id, ItemKind.Jingle, "j", i, 8000, "");
        for (int i = 0; i < 12; i++) Add(pub.Id, ItemKind.Ad, "p", i, (20 + i * 3 % 16) * 1000, "");
        db.SaveChanges();
        _jingleId = db.MediaItems.First(m => m.Kind == ItemKind.Jingle).Id;
    }

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => new(_options);
    private PickSourceDto Music => new(_musicCat, null, null, null, null, null, null, null);

    private static ClockSlotDto S(int pos, ClockSlotKind kind, string? label = null, int offset = 0, int timing = 0, long? item = null, PickSourceDto? src = null, int? until = null, int? list = null)
        => new(0, pos, kind, label, offset, timing, item, null, src ?? None, until, null, 1, list);

    /// <summary>Ecrans PUB15 / PUB45 inseres par leur evenement ; horloge type staging (sans repere a :00) qui les integre ; horloge par defaut seule.</summary>
    public enum Mode { EventScreens, IntegratedStaging, DefaultNoScreens }

    private async Task<SchedulingService> SetupAsync(Mode mode)
    {
        var svc = new SchedulingService(Db);
        await svc.CreateDefaultProgrammingAsync(_stationId);
        if (mode == Mode.DefaultNoScreens) return svc;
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
        if (mode == Mode.IntegratedStaging)
        {
            var main = await svc.SaveClockAsync(new ClockDto(0, _stationId, "FLUX", "FLUX general", "#4A90E2", null, new List<ClockSlotDto>
            {
                S(0, ClockSlotKind.Item, "TOP HORAIRE", item: _jingleId),
                S(1, ClockSlotKind.Fill, "Bloc 1", src: Music, until: 870_000),
                S(2, ClockSlotKind.ListInsert, "Ecran pub H15", 900_000, 1, list: _pub15),
                S(3, ClockSlotKind.Item, "JINGLE COURT", item: _jingleId),
                S(4, ClockSlotKind.Fill, "Bloc 2", src: Music, until: 2_660_000),
                S(5, ClockSlotKind.ListInsert, "Ecran pub H45", 2_700_000, 1, list: _pub45),
                S(6, ClockSlotKind.Item, "JINGLE COURT", item: _jingleId),
                S(7, ClockSlotKind.Fill, "Bloc 3", src: Music),
                S(8, ClockSlotKind.Marker, "Fin de l'heure", 3_600_000, 1),
            }));
            await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, main.Id))).ToList());
        }
        return svc;
    }

    /// <summary>Heures T0 et T0+1 generees, T0 chargee, T0+1 chargee « a l'heure » ; la playlist et son chargeur.</summary>
    private async Task<(PlaylistStore Store, LogLoader Loader, DurableWriter Writer)> LoadAsync(SchedulingService svc, int seed, int hours = 2)
    {
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(hours), new GenerationOptions(Seed: seed, AllLists: true));
        var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        (await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(10))).HourStartUtc.Should().Be(T0.AddHours(1));
        return (store, loader, writer);
    }

    /// <summary>L'action InsertList d'un ecran (position Next) a l'instant de son evenement, comme <c>ServerActionHost.InsertListAsync</c>.</summary>
    private void FireScreen(Playlist playlist, int listId, DateTime hour)
    {
        using var db = Db();
        if (db.LogEntries.Any(e => e.ScreenListId == listId && e.LogHour!.LogListId == 0 && e.LogHour.HourStartUtc == hour)) return; // integre
        var h = db.LogHours.Include(x => x.Entries).FirstOrDefault(x => x.StationId == _stationId && x.LogListId == listId && x.HourStartUtc == hour);
        if (h is null || h.State is not (0 or 2) || h.Entries.Count == 0) return;
        var rows = h.Entries.OrderBy(e => e.Position).ToList();
        var entries = rows.Select(SchedulingMapping.ToPlaylistEntry).ToList();
        foreach (var e in entries) { e.Screen = h.LogListId == _pub15 ? "Ecran pub H15" : "Ecran pub H45"; e.Timing = EntryTiming.Normal; e.FixedTimeUtc = null; }
        h.State = 1;
        foreach (var r in rows) r.State = 1;
        db.SaveChanges();
        int at = playlist.With(l => { int f = l.FindIndex(e => e.IsPending); return f < 0 ? l.Count : Math.Min(f + 1, l.Count); });
        for (int i = 0; i < entries.Count; i++) rows[i].PlaylistEntryId = playlist.Insert(at + i, entries[i]).Id;
        db.SaveChanges();
    }

    /// <summary>Les evenements PUB15 et PUB45 tirent a leur minute (heures T0 et T0+1).</summary>
    private void FireEventScreens(AirSimulation sim)
    {
        var fired = new HashSet<(int, int)>();
        sim.BeforeStep = s =>
        {
            foreach (var (m, id) in new[] { (15, _pub15), (45, _pub45) })
                foreach (var h in new[] { T0, T0.AddHours(1) })
                    if (s.Now >= h.AddMinutes(m) && fired.Add((m, h.Hour))) FireScreen(s.Playlist, id, h);
        };
    }

    private static string Ids(PlaylistStore store) => string.Join(",", store.Playlist.Snapshot().Select(e => e.Id));

    // ---------------------------------------------------------------- B1 : top d'une heure a venir regeneree, horloge sans repere a :00

    /// <summary>
    /// Horloge type staging (« TOP HORAIRE » sans repere a :00) : a 10:50, l'heure de 11:00 est regeneree ; sa premiere ligne garde son heure fixe
    /// 11:00:00, une seconde regeneration n'est pas refusee, et le top part a 11:00:00 meme si l'animateur ajoute 2 minutes en fin de 10h.
    /// </summary>
    [Fact]
    public async Task An_upcoming_hour_regenerated_with_a_clock_without_top_marker_keeps_its_top_at_its_hour()
    {
        var svc = await SetupAsync(Mode.IntegratedStaging);
        var (store, loader, writer) = await LoadAsync(svc, seed: 3);
        await using var _ = writer;
        using var sim = new AirSimulation(T0, playlist: store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(T0.AddMinutes(50));

        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0.AddHours(1), () => sim.Now, confirmed: true, null, "steven", seed: 9);
        res.Applied.Should().BeTrue(res.Refusal);
        var first = store.Playlist.Snapshot().First(e => e.LogHourUtc == T0.AddHours(1));
        first.Timing.Should().Be(EntryTiming.Hard, "la première ligne d'une heure part à son top, comme au chargement");
        first.FixedTimeUtc.Should().Be(T0.AddHours(1));
        var again = await loader.RegenerateLoadedHourAsync(_stationId, store, T0.AddHours(1), () => sim.Now, confirmed: false);
        again.Refusal.Should().BeNull("l'heure suivante est toujours à sa place");

        // L'animateur ajoute une annonce de 2 min juste avant l'heure suivante : le top coupe a 11:00.
        int at = store.Playlist.With(l => l.FindIndex(e => e.LogHourUtc == T0.AddHours(1)));
        store.Playlist.Insert(at, new PlaylistEntry
        {
            Title = "Annonce longue",
            Artist = "Animateur",
            FilePath = "sim:120000/annonce",
            DurationMs = 120_000,
            Kind = ItemKind.Jingle,
            Cues = new CuePointsDto(0, 120_000, null, null, null, null, null, 0),
            Origin = EntryOrigin.Manual,
        });
        sim.RunUntil(T0.AddHours(1).AddMinutes(1));
        _out.WriteLine($"top de 11h parti à {sim.StartOf(first.Id):HH:mm:ss.fff}");
        (sim.StartOf(first.Id)!.Value - T0.AddHours(1)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top suivant part à 11:00:00");
    }

    // ---------------------------------------------------------------- B2 + I1 : ecrans a venir par leur evenement, duree ecrite au log

    /// <summary>
    /// Ecrans PUB15 (1:43) et PUB45 (1:15) inseres par leur evenement. La suite regeneree a <paramref name="minute"/> leur garde leur temps, y compris
    /// quand leur evenement tire avant la reprise (pendant les lignes prechargees) : le dernier titre de l'heure n'est pas coupe au top, et le log
    /// ecrit la duree de l'heure telle que l'antenne la joue (pas de faux depassement, ecrans absorbes par les reperes souples).
    /// </summary>
    [Theory]
    [InlineData(7)]
    [InlineData(10)]
    [InlineData(12)]
    [InlineData(42)]
    public async Task Screens_still_to_come_by_their_event_keep_their_time_and_the_log_tells_what_the_air_plays(int minute)
    {
        var svc = await SetupAsync(Mode.EventScreens);
        var (store, loader, writer) = await LoadAsync(svc, seed: 3);
        await using var _ = writer;
        long top = store.Playlist.Snapshot().First(e => e.LogHourUtc == T0.AddHours(1)).Id;
        using var sim = new AirSimulation(T0, playlist: store.Playlist);
        FireEventScreens(sim);
        sim.Engine.PlayNext();
        sim.RunUntil(T0.AddMinutes(minute));

        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: true, null, "steven", seed: 13);
        res.Applied.Should().BeTrue(res.Refusal);
        var hour = (await svc.GetHourAsync(_stationId, T0))!;
        _out.WriteLine($"{sim.Now:HH:mm:ss} : suite de {res.FromUtc:HH:mm:ss}, log {hour.DeltaMs} ms, conflits [{string.Join(" | ", hour.Conflicts.Where(c => c.Kind is ScheduleConflictKind.HourOverrun or ScheduleConflictKind.HourUnderrun).Select(c => c.Message))}]");
        sim.RunUntil(T0.AddHours(1).AddMinutes(1));

        var cut = sim.Events.Where(e => e.Entry.LogHourUtc == T0 && e.Kind == EntryEventKind.Cut).ToList();
        foreach (var c in cut) _out.WriteLine($"coupé à {c.AtUtc:HH:mm:ss} « {c.Entry.Title} » joué {c.Played.TotalSeconds:0} s sur {c.Entry.AirLength.TotalSeconds:0} s");
        cut.Should().NotContain(c => c.Entry.AirLength - c.Played > TimeSpan.FromSeconds(15), "les écrans à venir ont gardé leur temps : rien n'est coupé au top");
        (sim.StartOf(top)!.Value - T0.AddHours(1)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50));
        hour.Conflicts.Should().NotContain(c => c.Kind == ScheduleConflictKind.HourOverrun || c.Kind == ScheduleConflictKind.HourUnderrun,
            "l'antenne finit à l'heure : le log ne dit pas le contraire");
    }

    // ---------------------------------------------------------------- I2 : spot tire dans une categorie

    /// <summary>
    /// Horloge avec un creneau Tirage dans la categorie des spots (promo tournante, hors ecran) : le nouveau tirage en prend un autre, ce n'est pas un
    /// spot reserve ; la suite de l'heure en cours et l'heure suivante entiere se regenerent, quelle que soit la graine.
    /// </summary>
    [Theory]
    [InlineData(1)]
    [InlineData(2)]
    [InlineData(3)]
    public async Task A_spot_drawn_from_a_category_does_not_block_the_regeneration(int seed)
    {
        var svc = await SetupAsync(Mode.DefaultNoScreens);
        var pub = new PickSourceDto(_pubCat, null, null, null, null, null, null, null);
        var clock = await svc.SaveClockAsync(new ClockDto(0, _stationId, "PROMO", "Promo tournante", null, null, new[]
        {
            S(0, ClockSlotKind.Marker, null, 0, 1), S(1, ClockSlotKind.Item, "Jingle", item: _jingleId), S(2, ClockSlotKind.Fill, "Musique", src: Music, until: 25 * 60_000),
            S(3, ClockSlotKind.Pick, "Promo", src: pub),
            S(4, ClockSlotKind.Marker, null, 30 * 60_000, 2), S(5, ClockSlotKind.Item, "Jingle", item: _jingleId), S(6, ClockSlotKind.Fill, "Musique", src: Music),
        }));
        await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, clock.Id))).ToList());
        var (store, loader, writer) = await LoadAsync(svc, seed);
        await using var _ = writer;
        using var sim = new AirSimulation(T0, playlist: store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(T0.AddMinutes(7));

        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: true, null, "steven", seed: seed + 20);
        res.Applied.Should().BeTrue(res.Refusal);
        var next = await loader.RegenerateLoadedHourAsync(_stationId, store, T0.AddHours(1), () => sim.Now, confirmed: true, null, "steven", seed: seed + 20);
        next.Applied.Should().BeTrue(next.Refusal);
    }

    // ---------------------------------------------------------------- mineurs : jeton a travers un enchainement, conflits gardes

    /// <summary>
    /// Entre l'apercu et la confirmation, l'antenne enchaine (une ligne part, une autre se precharge) : la suite a seulement glisse, le jeton reste
    /// valable et la confirmation remplace ce qui reste a remplacer, sans refus.
    /// </summary>
    [Fact]
    public async Task The_preview_token_survives_a_handover_between_the_preview_and_the_confirmation()
    {
        var svc = await SetupAsync(Mode.DefaultNoScreens);
        var (store, loader, writer) = await LoadAsync(svc, seed: 1);
        await using var _ = writer;
        using var sim = new AirSimulation(T0, playlist: store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(T0.AddMinutes(7));
        var playing = store.Playlist.Snapshot().Last(e => e.Status == EntryStatus.Playing).Id;
        var preview = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: false);
        preview.Refusal.Should().BeNull();
        sim.RunUntil(T0.AddMinutes(12));
        store.Playlist.Snapshot().Last(e => e.Status == EntryStatus.Playing).Id.Should().NotBe(playing, "l'antenne a enchaîné");

        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: true, preview.PreviewToken, "steven");
        res.Applied.Should().BeTrue(res.Refusal);
        res.FromUtc.Should().BeAfter(preview.FromUtc!.Value, "la suite repart de l'instant relu");
    }

    /// <summary>Deux regenerations de suite : la note de la premiere et les conflits de la partie deja jouee restent au log de l'heure.</summary>
    [Fact]
    public async Task A_second_regeneration_keeps_the_notes_and_conflicts_already_written()
    {
        var svc = await SetupAsync(Mode.DefaultNoScreens);
        var (store, loader, writer) = await LoadAsync(svc, seed: 1);
        await using var _ = writer;
        using var sim = new AirSimulation(T0, playlist: store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(T0.AddMinutes(7));
        (await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: true, null, "steven")).Applied.Should().BeTrue();
        sim.RunUntil(T0.AddMinutes(25));
        (await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: true, null, "julie")).Applied.Should().BeTrue();
        var notes = (await svc.GetHourAsync(_stationId, T0))!.Conflicts.Where(c => c.Kind == ScheduleConflictKind.ManualEdit && c.Message.StartsWith("Suite de l'heure régénérée", StringComparison.Ordinal)).ToList();
        notes.Should().HaveCount(2, "la note de la première régénération reste");
        notes.Should().Contain(n => n.Message.Contains("steven")).And.Contain(n => n.Message.Contains("julie"));
    }

    // ---------------------------------------------------------------- non-regression : regenerations successives sur le vrai moteur

    /// <summary>
    /// Regenerations successives a :07, :25, :50 puis de l'heure suivante, ecrans par evenement ou integres : aucune ligne remplacee ne part, aucun titre
    /// ne passe deux fois dans l'heure, le top suivant part a l'heure.
    /// </summary>
    [Theory]
    [InlineData(Mode.EventScreens, 1)]
    [InlineData(Mode.EventScreens, 2)]
    [InlineData(Mode.IntegratedStaging, 1)]
    [InlineData(Mode.DefaultNoScreens, 4)]
    public async Task Successive_regenerations_never_air_a_replaced_line_nor_a_title_twice(Mode mode, int seed)
    {
        var svc = await SetupAsync(mode);
        var (store, loader, writer) = await LoadAsync(svc, seed);
        await using var _ = writer;
        using var sim = new AirSimulation(T0, playlist: store.Playlist);
        if (mode == Mode.EventScreens) FireEventScreens(sim);
        sim.Engine.PlayNext();
        var replaced = new HashSet<long>();
        foreach (var (minute, hour) in new[] { (7, T0), (25, T0), (50, T0), (51, T0.AddHours(1)) })
        {
            sim.RunUntil(T0.AddMinutes(minute));
            var p = await loader.RegenerateLoadedHourAsync(_stationId, store, hour, () => sim.Now, confirmed: false);
            var r = p.Refusal is null ? await loader.RegenerateLoadedHourAsync(_stationId, store, hour, () => sim.Now, confirmed: true, p.PreviewToken, "steven", seed: seed * 7 + minute) : p;
            foreach (var x in r.Replaced) replaced.Add(x.PlaylistEntryId!.Value);
            _out.WriteLine($"{mode} g{seed} {sim.Now:HH:mm} {hour:HH}h : {(r.Applied ? $"de {r.FromUtc:HH:mm:ss}, {r.Added.Count} tirées" : "refus : " + r.Refusal)}");
        }
        var top = store.Playlist.Snapshot().First(e => e.LogHourUtc == T0.AddHours(1));
        sim.RunUntil(T0.AddHours(1).AddMinutes(1));
        sim.Events.Where(e => e.Kind == EntryEventKind.Started).Select(e => e.Entry.Id).Should().NotIntersectWith(replaced, "aucune ligne remplacée ne part");
        sim.Events.Where(e => e.Kind == EntryEventKind.Started && e.Entry.Kind == ItemKind.Music && e.Entry.LogHourUtc == T0).Select(e => e.Entry.MediaItemId)
            .Should().OnlyHaveUniqueItems("pas deux fois le même titre dans l'heure");
        (sim.StartOf(top.Id)!.Value - T0.AddHours(1)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50));
    }
}
