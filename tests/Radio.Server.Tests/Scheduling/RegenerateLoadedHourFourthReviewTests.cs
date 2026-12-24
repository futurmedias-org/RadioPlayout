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
/// « Régénérer la suite » : cas de la quatrieme relecture, vrai moteur. Un spot fixe que la nouvelle horloge ne prevoit plus n'est
/// jamais retire en silence ; la suite ne s'elargit jamais devant celle de l'apercu (insertion devant elle, ecran par evenement entre l'apercu et la
/// confirmation) ; une ligne gardee par un geste qui se precharge ne rend pas l'apercu perime ; les diagnostics d'heure sans ligne sont recalcules ;
/// duree de l'heure avec les ecrans a venir (projection).
/// </summary>
public sealed class RegenerateLoadedHourFourthReviewTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly long _jingleId;
    private readonly int _musicCat, _pubCat;
    private int _pub15, _pub45;
    private static readonly PickSourceDto None = new(null, null, null, null, null, null, null, null);

    public RegenerateLoadedHourFourthReviewTests(ITestOutputHelper output)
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

    // ---------------------------------------------------------------- 1 : spot fixe de l'ancienne horloge absent de la nouvelle

    /// <summary>
    /// Un sponsor fixe de l'horloge A ; la grille passe sur l'horloge B, sans lui. La suite qui le contenait n'est pas remplacee en silence : refus qui dit
    /// quoi faire, avec ou sans ligne d'arret ; le sponsor reste a venir.
    /// </summary>
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task A_fixed_spot_the_new_clock_no_longer_schedules_is_never_removed_silently(bool withStop)
    {
        var svc = await SetupAsync(Mode.DefaultNoScreens);
        long spot;
        using (var db = Db()) spot = db.MediaItems.First(m => m.Kind == ItemKind.Ad).Id;
        ClockSlotDto[] Slots(bool withSpot) => new[]
        {
            S(0, ClockSlotKind.Marker, null, 0, 1), S(1, ClockSlotKind.Item, "Jingle", item: _jingleId), S(2, ClockSlotKind.Fill, "Musique", src: Music, until: 25 * 60_000),
            S(3, ClockSlotKind.Item, withSpot ? "Sponsor" : "Jingle", item: withSpot ? spot : _jingleId),
            S(4, ClockSlotKind.Marker, null, 30 * 60_000, 2), S(5, ClockSlotKind.Item, "Jingle", item: _jingleId), S(6, ClockSlotKind.Fill, "Musique", src: Music),
        };
        var a = await svc.SaveClockAsync(new ClockDto(0, _stationId, "AVEC", "Avec sponsor", null, null, Slots(true)));
        await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, a.Id))).ToList());
        var (store, loader, writer) = await LoadAsync(svc, seed: 2);
        await using var _ = writer;
        using var sim = new AirSimulation(T0, playlist: store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(T0.AddMinutes(7));
        if (withStop)
        {
            var starts = LoadedHourTail.ProjectStarts(store.Playlist.Snapshot(), sim.Now);
            int at = store.Playlist.With(l => l.FindIndex(e => e.IsPending && e.LogHourUtc == T0 && starts.TryGetValue(e.Id, out var s) && s >= T0.AddMinutes(40)));
            store.Playlist.Insert(at, new PlaylistEntry
            {
                Title = "Annonce main",
                Artist = "Animateur",
                FilePath = "sim:30000/annonce",
                DurationMs = 30_000,
                Kind = ItemKind.Jingle,
                Cues = new CuePointsDto(0, 30_000, null, null, null, null, null, 0),
                Origin = EntryOrigin.Manual,
            });
        }
        var b = await svc.SaveClockAsync(new ClockDto(0, _stationId, "SANS", "Sans sponsor", null, null, Slots(false)));
        await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, b.Id))).ToList());
        var preview = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: false);
        preview.Replaced.Should().Contain(r => r.Kind == ItemKind.Ad, "le sponsor est dans la suite");
        var before = Ids(store);

        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: true, preview.PreviewToken, "steven", seed: 4);
        _out.WriteLine($"ligne d'arrêt {withStop} : {(res.Applied ? "appliquée" : res.Refusal)}");
        res.Applied.Should().BeFalse("un spot fixe que la nouvelle horloge ne prévoit plus n'est jamais retiré en silence");
        res.Refusal.Should().Contain("la nouvelle horloge ne le prévoit plus").And.Contain("rien n'a été remplacé").And.Contain("retirez de la playlist d'antenne");
        Ids(store).Should().Be(before);
        store.Playlist.Snapshot().Should().Contain(e => e.IsPending && e.MediaItemId == spot && e.LogHourUtc == T0);
    }

    // ---------------------------------------------------------------- 2 : la suite ne s'elargit jamais devant l'apercu

    /// <summary>
    /// Entre l'apercu et la confirmation, l'animateur insere un titre juste apres ce qui joue : le moteur rend le player de la ligne prechargee, qui
    /// redevient remplacable. La suite relue commencerait avant celle de l'apercu : refus, rien ne bouge.
    /// </summary>
    [Theory]
    [InlineData(7)]
    [InlineData(22)]
    public async Task A_line_inserted_in_front_of_the_rest_between_preview_and_confirmation_makes_the_preview_stale(int minute)
    {
        var svc = await SetupAsync(Mode.DefaultNoScreens);
        var (store, loader, writer) = await LoadAsync(svc, seed: 1);
        await using var _ = writer;
        using var sim = new AirSimulation(T0, playlist: store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(T0.AddMinutes(minute));
        var preview = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: false);
        preview.Refusal.Should().BeNull();
        int at = store.Playlist.With(l => l.FindIndex(e => e.IsPending));
        store.Playlist.Insert(at, new PlaylistEntry
        {
            Title = "Ajout main",
            Artist = "Animateur",
            FilePath = "sim:240000/ajout",
            DurationMs = 240_000,
            Kind = ItemKind.Music,
            Cues = new CuePointsDto(0, 240_000, null, null, null, null, null, 0),
            Origin = EntryOrigin.Manual,
        });
        sim.RunUntil(sim.Now.AddSeconds(2));
        var before = Ids(store);

        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: true, preview.PreviewToken, "steven", seed: 5);
        var widened = res.Replaced.Where(r => preview.Kept.Any(k => k.PlaylistEntryId == r.PlaylistEntryId)).ToList();
        _out.WriteLine($"{(res.Applied ? "appliquée" : res.Refusal)} ; gardées à l'aperçu puis remplacées : {widened.Count}");
        res.Refusal.Should().Be(LoadedHourRegeneration.PreviewChanged, "la suite relue commence avant celle de l'aperçu");
        Ids(store).Should().Be(before);
    }

    /// <summary>
    /// Sans geste : l'ecran PUB15 tire entre l'apercu (10:14:45) et la confirmation (10:15:05) et rend la ligne prechargee. Une ligne affichee « gardee »
    /// a l'apercu n'est jamais remplacee a la confirmation.
    /// </summary>
    [Fact]
    public async Task An_event_screen_firing_between_preview_and_confirmation_never_widens_the_rest()
    {
        var svc = await SetupAsync(Mode.EventScreens);
        var (store, loader, writer) = await LoadAsync(svc, seed: 3);
        await using var _ = writer;
        using var sim = new AirSimulation(T0, playlist: store.Playlist);
        FireEventScreens(sim);
        sim.Engine.PlayNext();
        sim.RunUntil(T0.AddMinutes(14).AddSeconds(45));
        var preview = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: false);
        preview.Refusal.Should().BeNull();
        sim.RunUntil(T0.AddMinutes(15).AddSeconds(5));
        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: true, preview.PreviewToken, "steven", seed: 5);
        var widened = res.Replaced.Where(r => preview.Kept.Any(k => k.PlaylistEntryId == r.PlaylistEntryId)).Select(r => r.Title).ToList();
        _out.WriteLine($"{(res.Applied ? "appliquée" : res.Refusal)} ; gardées à l'aperçu puis remplacées : [{string.Join(", ", widened)}]");
        widened.Should().BeEmpty("une ligne gardée à l'aperçu n'est jamais remplacée à la confirmation");
    }

    // ---------------------------------------------------------------- 3 : ligne gardee par un geste qui se precharge

    /// <summary>
    /// Marqueurs retouches sur une ligne devant la suite ; l'antenne enchaine jusqu'a ce qu'elle soit prechargee : un simple enchainement ne rend pas
    /// l'apercu perime, la confirmation remplace.
    /// </summary>
    [Fact]
    public async Task A_line_kept_by_a_gesture_that_gets_preloaded_does_not_make_the_preview_stale()
    {
        var svc = await SetupAsync(Mode.DefaultNoScreens);
        var (store, loader, writer) = await LoadAsync(svc, seed: 1);
        await using var _ = writer;
        using var sim = new AirSimulation(T0, playlist: store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(T0.AddMinutes(7));
        var target = store.Playlist.Snapshot().First(e => e.Status == EntryStatus.Queued && e.LogHourUtc == T0 && e.Kind == ItemKind.Music);
        store.Playlist.UpdateCues(target.Id, target.Cues with { CueOutMs = target.Cues.CueOutMs - 5000 }).Should().BeTrue();
        var preview = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: false);
        preview.Kept.Should().Contain(k => k.PlaylistEntryId == target.Id && k.Reason == LoadedHourRegeneration.KeptCues);
        var until = sim.Now.AddMinutes(8);
        while (sim.Now < until && store.Playlist.Snapshot().First(e => e.Id == target.Id).Status == EntryStatus.Queued) sim.RunUntil(sim.Now.AddSeconds(5));
        store.Playlist.Snapshot().First(e => e.Id == target.Id).Status.Should().NotBe(EntryStatus.Queued, "la ligne retouchée est préchargée");

        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: true, preview.PreviewToken, "steven", seed: 5);
        res.Applied.Should().BeTrue(res.Refusal);
    }

    // ---------------------------------------------------------------- 5 : conflits sans ligne de la generation d'origine

    /// <summary>
    /// Conflits deja ecrits : celui d'une ligne jouee reste (renumerote), celui d'une ligne remplacee et la duree partent ; sans ligne, seules les notes
    /// restent (un diagnostic d'heure peut porter sur la suite remplacee : le nouveau tirage le recalcule).
    /// </summary>
    [Fact]
    public async Task Conflicts_without_a_line_from_the_first_draw_are_recomputed_only_notes_stay()
    {
        var svc = await SetupAsync(Mode.DefaultNoScreens);
        var (store, loader, writer) = await LoadAsync(svc, seed: 1);
        await using var _ = writer;
        using var sim = new AirSimulation(T0, playlist: store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(T0.AddMinutes(9));
        var preview = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: false);
        var replacedIds = preview.Replaced.Select(r => r.PlaylistEntryId!.Value).ToHashSet();
        long playedId;
        using (var db = Db())
        {
            var h = db.LogHours.Include(x => x.Entries).First(x => x.StationId == _stationId && x.LogListId == 0 && x.HourStartUtc == T0);
            var rows = h.Entries.OrderBy(e => e.Position).ToList();
            var snap = store.Playlist.Snapshot();
            var played = rows.First(r => r.PlaylistEntryId is { } pid && snap.Any(e => e.Id == pid && e.Status == EntryStatus.Played));
            var rep = rows.First(r => r.PlaylistEntryId is { } pid && replacedIds.Contains(pid));
            playedId = played.PlaylistEntryId!.Value;
            var list = SchedulingMapping.ConflictsFromJson(h.ConflictsJson);
            list.Add(new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Info, T0, played.Position, "TEST jouée"));
            list.Add(new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Info, T0, rep.Position, "TEST remplacée"));
            list.Add(new ScheduleConflictDto(ScheduleConflictKind.ScreenFull, ConflictSeverity.Warning, T0, null, "TEST diagnostic d'heure"));
            list.Add(new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, T0, null, "TEST note"));
            list.Add(new ScheduleConflictDto(ScheduleConflictKind.HourOverrun, ConflictSeverity.Info, T0, null, "TEST durée"));
            h.ConflictsJson = SchedulingMapping.ConflictsToJson(list);
            db.SaveChanges();
        }
        (await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: true, null, "steven", seed: 3)).Applied.Should().BeTrue();
        using (var db = Db())
        {
            var h = db.LogHours.Include(x => x.Entries).First(x => x.StationId == _stationId && x.LogListId == 0 && x.HourStartUtc == T0);
            var list = SchedulingMapping.ConflictsFromJson(h.ConflictsJson);
            list.Should().Contain(c => c.Message == "TEST note");
            list.Should().NotContain(c => c.Message == "TEST diagnostic d'heure", "il pouvait porter sur la suite remplacée");
            list.Should().NotContain(c => c.Message == "TEST remplacée");
            list.Should().NotContain(c => c.Message == "TEST durée");
            list.Single(c => c.Message == "TEST jouée").Position.Should().Be(h.Entries.Single(r => r.PlaylistEntryId == playedId).Position);
        }
    }

    // ---------------------------------------------------------------- 4 : duree de l'heure avec les ecrans a venir (ProjectHour)

    private static PlaylistEntry Line(long id, int seconds, EntryTiming timing = EntryTiming.Normal, DateTime? fixedUtc = null, EntryStatus status = EntryStatus.Queued, DateTime? startedUtc = null)
        => new()
        {
            Id = id,
            MediaItemId = id,
            Kind = ItemKind.Music,
            Title = $"t{id}",
            Artist = "A",
            FilePath = $"/m/{id}.flac",
            DurationMs = seconds * 1000,
            Cues = new CuePointsDto(0, seconds * 1000, null, null, null, null, null, 0),
            Status = status,
            Origin = EntryOrigin.Log,
            LogHourUtc = T0,
            Timing = timing,
            FixedTimeUtc = fixedUtc,
            StartedAtUtc = startedUtc,
        };

    /// <summary>
    /// Projection de la duree de l'heure (<c>LogLoader.ProjectHour</c>) : a 10:40, ce qui joue finit a 10:42 ; 3 min, puis un repere souple a 10:50 (5 min),
    /// puis 4 min : l'heure finit a 10:59. Un ecran de 1:30 qui tire a 10:44 passe avant le repere souple, qui l'absorbe ; un ecran de 1:15 qui tire
    /// pendant la derniere ligne passe apres elle et pousse la fin a 11:00:15. Placements AfterNext et AtTime : projetes comme AfterCurrent (documente).
    /// </summary>
    [Theory]
    [InlineData(ScreenPlacement.AfterCurrent)]
    [InlineData(ScreenPlacement.AfterNext)]
    [InlineData(ScreenPlacement.AtTime)]
    public void The_hour_length_places_screens_to_come_at_their_firing_time(ScreenPlacement placement)
    {
        var now = T0.AddMinutes(40);
        var list = new List<PlaylistEntry>
        {
            Line(1, 180, status: EntryStatus.Playing, startedUtc: T0.AddMinutes(39)),
            Line(2, 180), Line(3, 300, EntryTiming.Soft, T0.AddMinutes(50)), Line(4, 240),
        };
        LogLoader.ProjectHour(list, T0, now).EndUtc.Should().Be(T0.AddMinutes(59));
        var absorbed = new[] { new ScreenBreak(7, "PUB44", "Écran", 44 * 60_000, 90_000, placement) };
        LogLoader.ProjectHour(list, T0, now, absorbed).EndUtc.Should().Be(T0.AddMinutes(59), "le repère souple de 10:50 absorbe l'écran de 10:44");
        var pushing = new[] { absorbed[0], new ScreenBreak(8, "PUB56", "Écran", 56 * 60_000, 75_000, placement) };
        var (_, delta, end) = LogLoader.ProjectHour(list, T0, now, pushing);
        end.Should().Be(T0.AddMinutes(60).AddSeconds(15), "l'écran de 10:56 passe après la dernière ligne");
        delta.Should().Be(15_000);
    }
}
