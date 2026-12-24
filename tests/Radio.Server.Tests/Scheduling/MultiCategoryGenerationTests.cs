using System.Security.Cryptography;
using System.Text;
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

/// <summary>
/// Appartenance a plusieurs categories (complement ADR-0006 du 2026-11-17) vue par le generateur : un titre sans categorie
/// secondaire est tire exactement comme avant (meme graine, meme log, empreinte epinglee sur la branche principale), un titre secondaire dans
/// une categorie peut etre tire par elle, et les separations restent calculees sur le titre.
/// </summary>
public sealed class MultiCategoryGenerationTests : IDisposable
{
    /// <summary>
    /// Empreinte du log de 24 h de la station de test (graine 5), calculee sur la branche principale (1b7e135) AVANT la fonctionnalite, avec ce
    /// meme test. Elle ne doit jamais changer tant qu'aucun titre n'a de categorie secondaire.
    /// </summary>
    internal const string MainLogFingerprint = "1A05C743A390C10F18579E60819B628A282FA0957F3F41353C91413F432C2AEC";

    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly ITestOutputHelper _out;
    private readonly int _stationId;
    private readonly int _hit, _club, _gold, _goldSub, _jingles, _spare;

    public MultiCategoryGenerationTests(ITestOutputHelper output)
    {
        _out = output;
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var hit = new Category { StationId = st.Id, Code = "HIT", Name = "Courant", Kind = ItemKind.Music, SortOrder = 0 };
        var club = new Category { StationId = st.Id, Code = "DANSE", Name = "Danse", Kind = ItemKind.Music, SortOrder = 1 };
        var gold = new Category { StationId = st.Id, Code = "GOLD", Name = "Classiques", Kind = ItemKind.Music, SortOrder = 2 };
        var spare = new Category { StationId = st.Id, Code = "RESERVE", Name = "Réserve", Kind = ItemKind.Music, SortOrder = 3 };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle, SortOrder = 4 };
        db.Categories.AddRange(hit, club, gold, spare, jin);
        db.SaveChanges();
        var goldSub = new Category { StationId = st.Id, Code = "GOLD80", Name = "Classiques 80", Kind = ItemKind.Music, ParentId = gold.Id, SortOrder = 5 };
        db.Categories.Add(goldSub);
        db.SaveChanges();
        (_hit, _club, _gold, _goldSub, _jingles, _spare) = (hit.Id, club.Id, gold.Id, goldSub.Id, jin.Id, spare.Id);
        int[] cats = { _hit, _hit, _club, _gold, _goldSub };
        for (int i = 0; i < 400; i++)
        {
            int sec = 170 + (i * 11) % 71;
            string path = $"/m/{i:D5}.flac";
            db.MediaItems.Add(new MediaItem
            {
                StationId = _stationId,
                CategoryId = cats[i % cats.Length],
                Kind = ItemKind.Music,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = $"Titre {i:D4}",
                Artist = $"Artiste {i % 70:D3}",
                Album = $"Album {i / 9}",
                Year = 1975 + i % 50,
                Energy = 1 + i % 10,
                DurationMs = sec * 1000,
                AutoCueOutMs = sec * 1000,
                AutoSegueMs = sec * 1000 - 3500,
                SearchText = "x",
                LastPlayedAt = i % 3 == 0 ? T0.AddHours(-30).AddMinutes(i) : null,
            });
        }
        for (int j = 0; j < 4; j++)
        {
            string path = $"/j/{j}.wav";
            db.MediaItems.Add(new MediaItem { StationId = _stationId, CategoryId = _jingles, Kind = ItemKind.Jingle, FilePath = path, FilePathHash = RadioDbContext.HashPath(path), Title = $"Jingle {j}", Artist = "", DurationMs = 8000, SearchText = "j" });
        }
        db.SaveChanges();
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Db() => new(_options);
    private SchedulingService Service() => new(Db);

    /// <summary>Horloge qui tire dans chaque categorie (sous-categorie comprise par GOLD), avec des regles de categorie et une heure souple.</summary>
    private async Task ProgramAsync(SchedulingService s)
    {
        await s.SaveRulesAsync(_stationId, (await s.GetRulesAsync(_stationId)) with { TitleSeparationMin = 180, ArtistSeparationMin = 45 });
        await s.SaveCategoryRuleAsync(new CategoryRuleDto(_club, null, 60, 3));
        await s.SaveCategoryRuleAsync(new CategoryRuleDto(_gold, 240, null, null));
        long jingle;
        using (var db = Db()) jingle = await db.MediaItems.Where(m => m.StationId == _stationId && m.Kind == ItemKind.Jingle).OrderBy(m => m.Id).Select(m => m.Id).FirstAsync();
        PickSourceDto Src(int? cat, int? energyMin = null) => new(cat, null, null, null, energyMin, null, null, null);
        var none = Src(null);
        var slots = new List<ClockSlotDto>();
        int p = 0;
        void Add(ClockSlotKind kind, string? label, PickSourceDto src, int offset = 0, int timing = 0, long? item = null)
            => slots.Add(new ClockSlotDto(0, p++, kind, label, offset, timing, item, null, src, null, null));
        Add(ClockSlotKind.Marker, null, none, 0, 1);
        Add(ClockSlotKind.Item, "Jingle", none, item: jingle);
        Add(ClockSlotKind.Pick, "Courant", Src(_hit));
        Add(ClockSlotKind.Pick, "Danse", Src(_club));
        Add(ClockSlotKind.Pick, "Classique", Src(_gold));
        Add(ClockSlotKind.Pick, "Courant énergique", Src(_hit, 6));
        Add(ClockSlotKind.Fill, "Danse", Src(_club));
        Add(ClockSlotKind.Marker, null, none, 30 * 60_000, 2);
        Add(ClockSlotKind.Item, "Jingle", none, item: jingle);
        Add(ClockSlotKind.Pick, "Classique 80", Src(_goldSub));
        Add(ClockSlotKind.Fill, "Courant", Src(_hit));
        var clock = await s.SaveClockAsync(new ClockDto(0, _stationId, "MULTI", "Toutes les couleurs", null, null, slots));
        var cells = new List<GridAssignmentDto>();
        for (int d = 0; d < 7; d++) for (int h = 0; h < 24; h++) cells.Add(new GridAssignmentDto(d, h, clock.Id));
        await s.SetGridAsync(_stationId, cells);
    }

    /// <summary>Le log tel que l'antenne le recevra (element, instant, timing, source, note) et les conflits, ligne par ligne.</summary>
    private static string Describe(IReadOnlyList<LogHourDto> hours, GenerationReportDto report)
    {
        var sb = new StringBuilder();
        foreach (var h in hours)
        {
            sb.Append("H ").Append(h.HourStartUtc.ToString("O")).Append(' ').Append(h.DeltaMs).Append('\n');
            foreach (var e in h.Entries)
                sb.Append(e.Position).Append('|').Append(e.MediaItemId).Append('|').Append(e.Title).Append('|').Append(e.ScheduledAtUtc.ToString("O")).Append('|')
                  .Append(e.Timing).Append('|').Append(e.FixedTimeUtc?.ToString("O")).Append('|').Append(e.AirLengthMs).Append('|').Append(e.SourceLabel).Append('|').Append(e.Note).Append('\n');
        }
        foreach (var c in report.Conflicts) sb.Append("C ").Append(c.Kind).Append('|').Append(c.Severity).Append('|').Append(c.HourStartUtc.ToString("O")).Append('|').Append(c.Position).Append('|').Append(c.Message).Append('|').Append(c.Detail).Append('\n');
        return sb.ToString();
    }

    private static string Fingerprint(string log) => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(log)));

    private async Task<string> GenerateDayAsync(SchedulingService s)
    {
        var report = await s.GenerateAsync(_stationId, T0, T0.AddHours(24), new GenerationOptions(Seed: 5));
        report.HoursGenerated.Should().Be(24);
        var hours = await s.GetHoursAsync(_stationId, T0, T0.AddHours(24), includeEntries: true);
        return Describe(hours, report);
    }

    [Fact]
    public async Task Without_secondary_categories_the_log_is_identical_to_the_main_branch()
    {
        var s = Service();
        await ProgramAsync(s);
        string log = await GenerateDayAsync(s);
        string print = Fingerprint(log);
        _out.WriteLine($"empreinte : {print} ({log.Split('\n').Length} lignes)");
        print.Should().Be(MainLogFingerprint, "sans categorie secondaire, meme graine, meme log que la branche principale");
    }

    private async Task<List<long>> MusicAsync(int category)
    {
        using var db = Db();
        return await db.MediaItems.AsNoTracking().Where(m => m.StationId == _stationId && m.CategoryId == category).OrderBy(m => m.Id).Select(m => m.Id).ToListAsync();
    }

    private async Task AddSecondaryAsync(int category, IEnumerable<long> ids)
    {
        var r = await new MediaLibraryService(Db).SetSecondaryCategoryAsync(_stationId, new MediaCategoryMembershipRequest(ids.ToList(), category));
        r.Refused.Should().BeEmpty();
    }

    [Fact]
    public async Task Secondary_categories_that_no_source_draws_from_leave_the_log_identical()
    {
        // Une categorie secondaire que rien ne tire (ni horloge, ni sequence) : le catalogue la connait, le tirage ne la voit jamais.
        await AddSecondaryAsync(_spare, (await MusicAsync(_hit)).Where((_, i) => i % 2 == 0).Concat(await MusicAsync(_gold)));
        var s = Service();
        await ProgramAsync(s);
        Fingerprint(await GenerateDayAsync(s)).Should().Be(MainLogFingerprint);
    }

    [Fact]
    public async Task Each_category_draws_the_title_and_separation_stays_on_the_title()
    {
        // Un tiers des titres « Courant » sont aussi « Danse », et quelques « Classiques » aussi « Courant ».
        var hits = await MusicAsync(_hit);
        var alsoDance = hits.Where((_, i) => i % 3 == 0).ToHashSet();
        await AddSecondaryAsync(_club, alsoDance);
        var goldAlsoHit = (await MusicAsync(_gold)).Take(10).ToHashSet();
        await AddSecondaryAsync(_hit, goldAlsoHit);
        var s = Service();
        await ProgramAsync(s);
        string log = await GenerateDayAsync(s);
        Fingerprint(log).Should().NotBe(MainLogFingerprint, "les categories tirent maintenant aussi leurs titres secondaires");

        var hours = await s.GetHoursAsync(_stationId, T0, T0.AddHours(24), includeEntries: true);
        var entries = hours.SelectMany(h => h.Entries).Where(e => e.Kind == ItemKind.Music).OrderBy(e => e.ScheduledAtUtc).ToList();
        entries.Where(e => e.SourceLabel == "Danse").Select(e => e.MediaItemId!.Value).Should().Contain(id => alsoDance.Contains(id), "« Danse » tire des titres rangés dans « Courant »");
        entries.Where(e => e.SourceLabel == "Courant").Select(e => e.MediaItemId!.Value).Should().Contain(id => alsoDance.Contains(id), "et « Courant » les tire toujours");

        // Separation sur le titre : jamais deux passages a moins de 3 h, quelle que soit la categorie qui l'a tire, sauf regles ignorees (note de la ligne).
        var sameTitleTooClose = new List<string>();
        foreach (var g in entries.GroupBy(e => e.MediaItemId))
        {
            var list = g.ToList();
            for (int i = 1; i < list.Count; i++)
                if (list[i].ScheduledAtUtc - list[i - 1].ScheduledAtUtc < TimeSpan.FromHours(3) && string.IsNullOrEmpty(list[i].Note))
                    sameTitleTooClose.Add($"{list[i].Title} : {list[i - 1].SourceLabel} {list[i - 1].ScheduledAtUtc:HH:mm} puis {list[i].SourceLabel} {list[i].ScheduledAtUtc:HH:mm}");
        }
        sameTitleTooClose.Should().BeEmpty();
        var crossed = entries.GroupBy(e => e.MediaItemId).Where(g => g.Any(e => e.SourceLabel == "Danse") && g.Any(e => e.SourceLabel!.StartsWith("Courant", StringComparison.Ordinal))).ToList();
        crossed.Should().NotBeEmpty("des titres passent par leurs deux categories dans la journee");
        _out.WriteLine($"{crossed.Count} titres tires par deux categories ; exemple : {string.Join(" / ", crossed[0].Select(e => $"{e.SourceLabel} {e.ScheduledAtUtc:HH:mm}"))}");
    }

    [Fact]
    public void Six_hours_with_secondary_categories_play_on_the_real_engine_without_gap_late_top_or_title_repeated_too_soon()
    {
        // Station de rejeu d'antenne : un classique sur trois est aussi « courant » (jamais diffuse : en tete de l'ordre), un courant sur quatre aussi
        // « recurrent » ; les autres courants sont passes il y a 30 h, hors de toute separation.
        var library = AirHourScenario.Library().Select(c =>
            c.CategoryId == AirHourScenario.Classiques && c.Id % 3 == 0 ? WithSecondary(c, AirHourScenario.Current)
            : c.CategoryId == AirHourScenario.Current && c.Id % 4 == 0 ? WithSecondary(c, AirHourScenario.Recurrent)
            : c).ToList();
        foreach (var c in library.Where(c => c.CategoryId == AirHourScenario.Current)) c.LastRef = AirHourScenario.H0.AddHours(-30);
        // Memes regles que AirHourScenario.Context (tolerance 30 s, habillage peu separe), autre catalogue.
        var ctx = Context(library, Rules(artist: 30, title: 120, album: 0, tol: 30), 23, templates: AirHourScenario.Templates, catRules: new Dictionary<int, CategoryRule>
        {
            [AirHourScenario.Jingles] = new() { CategoryId = AirHourScenario.Jingles, TitleSeparationMin = 10, TrackSeparationMin = 10 },
            [AirHourScenario.Tops] = new() { CategoryId = AirHourScenario.Tops, TitleSeparationMin = 10, TrackSeparationMin = 10 },
        });
        var gen = new LogGenerator(ctx);
        var clocks = new[] { "JOURNEE", "MUSIQUE", "HABILLAGE", "JOURNEE", "MUSIQUE", "JOURNEE" };
        var h0 = AirHourScenario.H0;
        var hours = Enumerable.Range(0, clocks.Length).Select(k => (Start: h0.AddHours(k), Plan: gen.GenerateHour(h0.AddHours(k), AirHourScenario.ByName(clocks[k])))).ToList();
        var planned = hours.SelectMany(h => h.Plan.Entries).Where(e => e.Kind == ItemKind.Music).ToList();
        planned.Should().Contain(e => e.Candidate!.SecondaryCategoryIds.Length > 0 && e.SourceLabel == $"cat {AirHourScenario.Current}" && e.CategoryId == AirHourScenario.Classiques,
            "un classique est tire par la categorie courant");

        using var sim = new AirSimulation(h0);
        var topLines = new Dictionary<DateTime, long>();
        int loaded = 0;
        void Load() { var added = sim.Playlist.InsertHour(hours[loaded].Start, AirHourScenario.ToPlaylist(hours[loaded].Plan)); topLines[hours[loaded].Start] = added[0].Id; loaded++; }
        Load();
        var idle = TimeSpan.Zero;
        DateTime? idleSince = null;
        sim.BeforeStep = s =>
        {
            if (loaded < hours.Count && s.Now >= hours[loaded].Start.AddMinutes(-15)) Load();
            bool silent = s.Engine.Current is null || s.Engine.CurrentRemaining == TimeSpan.Zero;
            if (silent) idleSince ??= s.Now;
            else if (idleSince is { } since) { if (s.Now - since > idle) idle = s.Now - since; idleSince = null; }
        };
        sim.Engine.PlayNext();
        var end = h0.AddHours(clocks.Length - 1).AddMinutes(30);
        sim.RunUntil(end);

        idle.Should().BeLessThan(TimeSpan.FromSeconds(10), "aucun silence a l'antenne");
        foreach (var top in hours.Skip(1).Select(h => h.Start).Where(t => t < end))
            (sim.StartOf(topLines[top]) - top)!.Value.Should().BeLessThan(TimeSpan.FromMilliseconds(50), $"le top de {top:HH:mm} part a l'heure");
        // Sur ce qui a reellement joue : un titre ne repasse pas avant 2 h (separation titre de la station) sans que la ligne le dise.
        var played = sim.Playlist.Snapshot().Where(e => e.Kind == ItemKind.Music && e.StartedAtUtc is not null).OrderBy(e => e.StartedAtUtc).ToList();
        played.Count.Should().BeGreaterThan(60);
        var notes = hours.SelectMany(h => h.Plan.Entries).Where(e => !string.IsNullOrEmpty(e.Note)).Select(e => (e.MediaItemId, e.ScheduledAtUtc)).ToHashSet();
        foreach (var g in played.GroupBy(e => e.MediaItemId))
        {
            var list = g.ToList();
            for (int i = 1; i < list.Count; i++)
                if (list[i].StartedAtUtc!.Value - list[i - 1].StartedAtUtc!.Value < TimeSpan.FromHours(2))
                    notes.Should().Contain(x => x.MediaItemId == list[i].MediaItemId, $"« {list[i].Title} » repasse a {list[i].StartedAtUtc:HH:mm} : seulement si la ligne dit que les regles ont ete assouplies");
        }
    }

    // ------------------------------------------------------------------ catalogue et selecteur, en memoire

    private static readonly DateTime Local = TimeZoneInfo.ConvertTimeFromUtc(T0, Paris);

    private static Candidate WithSecondary(Candidate c, params int[] secondary) => new()
    {
        Id = c.Id,
        Kind = c.Kind,
        Title = c.Title,
        Artist = c.Artist,
        Album = c.Album,
        TitleKey = c.TitleKey,
        ArtistKey = c.ArtistKey,
        AlbumKey = c.AlbumKey,
        FilePath = c.FilePath,
        DurationMs = c.DurationMs,
        Cues = c.Cues,
        AirLengthMs = c.AirLengthMs,
        CategoryId = c.CategoryId,
        FolderIds = c.FolderIds,
        SecondaryCategoryIds = secondary,
        Energy = c.Energy,
        LastRef = c.LastRef,
    };

    private static PickRequest Req(PickSource src, DateTime? at = null, IReadOnlyDictionary<int, int>? counts = null)
    {
        var utc = at ?? T0;
        return new PickRequest(src, utc, TimeZoneInfo.ConvertTimeFromUtc(utc, Paris), HourCategoryCounts: counts);
    }

    [Fact]
    public void A_source_matches_the_primary_or_a_secondary_category_including_sub_categories()
    {
        var categories = new[]
        {
            new Category { Id = 1, Code = "HIT" }, new Category { Id = 2, Code = "DANSE" }, new Category { Id = 3, Code = "GOLD" }, new Category { Id = 4, Code = "GOLD80", ParentId = 3 },
        };
        var a = WithSecondary(Cand(1, "A", "X", category: 1), 2, 4);
        var b = Cand(2, "B", "Y", category: 2);
        var catalog = new MediaCatalog(new[] { a, b }, categories);
        catalog.Matching(Src(1)).Select(c => c.Id).Should().Equal(1);
        catalog.Matching(Src(2)).Select(c => c.Id).Should().BeEquivalentTo(new[] { 1L, 2L });
        catalog.Matching(Src(3)).Select(c => c.Id).Should().Equal(new[] { 1L }, "GOLD tire sa sous-categorie GOLD80, ou le titre est en secondaire");
        catalog.PoolSize(Src(2)).Should().Be(2);
        catalog.Matching(Src(1, yearFrom: 2000)).Should().BeEmpty("les autres filtres de la source s'appliquent toujours");
    }

    [Fact]
    public void A_title_that_just_played_in_one_category_is_kept_out_of_the_other()
    {
        var a = WithSecondary(Cand(1, "A", "X", category: 1), 2);
        var b = Cand(2, "B", "Y", category: 2);
        var history = new SeparationIndex();
        var selector = new RotationSelector(new MediaCatalog(new[] { a, b }), history, Rules(artist: 0, title: 180, album: 0, slow: false, window: 100), rng: new Random(1));
        history.Record(a, T0.AddMinutes(-30)); // passe il y a 30 min, tire par HIT
        for (int i = 0; i < 20; i++) selector.Pick(Req(Src(2))).Item!.Id.Should().Be(2, "DANSE ne le reprend pas : la separation est celle du titre");

        var alone = new RotationSelector(new MediaCatalog(new[] { a }), history, Rules(artist: 0, title: 180, album: 0, slow: false, window: 100), rng: new Random(1));
        var forced = alone.Pick(Req(Src(2)));
        forced.Item!.Id.Should().Be(1);
        forced.RelaxLevel.Should().Be(RotationSelector.MaxRelaxLevel, "seul dans DANSE, il ne passe qu'en ignorant les regles, et c'est dit");
        forced.Violations.Should().Contain("même titre");
    }

    [Fact]
    public void Category_rules_and_caps_follow_the_primary_category_wherever_the_title_is_drawn()
    {
        var a = WithSecondary(Cand(1, "A", "X", category: 1), 2); // range dans HIT, aussi dans DANSE
        var c = Cand(3, "C", "Z", category: 2);
        var caps = new Dictionary<int, CategoryRule> { [2] = new CategoryRule { CategoryId = 2, MaxPerHour = 1 } };
        var selector = new RotationSelector(new MediaCatalog(new[] { a, c }), new SeparationIndex(), Rules(artist: 0, title: 0, album: 0, slow: false, window: 100), caps, new Random(1));
        var counts = new Dictionary<int, int> { [2] = 1 }; // plafond de DANSE atteint dans l'heure
        for (int i = 0; i < 20; i++) selector.Pick(Req(Src(2), counts: counts)).Item!.Id.Should().Be(1, "le plafond de DANSE s'applique aux titres ranges dans DANSE, pas a ceux qui y sont en secondaire");
    }
}
