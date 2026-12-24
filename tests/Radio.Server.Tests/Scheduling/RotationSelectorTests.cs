using FluentAssertions;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>Regles de rotation, une par une, puis l'echelle d'assouplissement. Tout est en memoire et deterministe.</summary>
public sealed class RotationSelectorTests
{
    private static readonly DateTime Local = TimeZoneInfo.ConvertTimeFromUtc(T0, Paris);

    private static (RotationSelector Selector, SeparationIndex History, MediaCatalog Catalog) Build(IEnumerable<Candidate> items, RotationRules? rules = null, int seed = 1,
        IReadOnlyDictionary<int, CategoryRule>? catRules = null, IEnumerable<Category>? categories = null, IEnumerable<VirtualFolder>? folders = null)
    {
        var catalog = new MediaCatalog(items, categories, folders);
        var history = new SeparationIndex();
        return (new RotationSelector(catalog, history, rules ?? Rules(), catRules, new Random(seed)), history, catalog);
    }

    private static PickRequest Req(PickSource? src = null, DateTime? at = null, Candidate? previous = null, int? maxAir = null, IReadOnlyDictionary<int, int>? counts = null)
    {
        var utc = at ?? T0;
        return new PickRequest(src ?? Src(), utc, TimeZoneInfo.ConvertTimeFromUtc(utc, Paris), maxAir, previous, counts);
    }

    [Fact]
    public void Artist_separation_excludes_the_artist_before_the_window_and_allows_it_after()
    {
        var a = Cand(1, "Angele", "Bruxelles");
        var b = Cand(2, "Stromae", "Alors on danse");
        var (sel, history, _) = Build(new[] { a, b }, Rules(artist: 60, title: 10, album: 0, slow: false, window: 100));
        history.Record(Cand(9, "Angele", "Balance ton quoi"), T0.AddMinutes(-30));

        for (int i = 0; i < 20; i++) sel.Pick(Req()).Item!.Id.Should().Be(2, "Angele est passee il y a 30 min, separation 60 min");
        var later = Req(at: T0.AddMinutes(31));
        Enumerable.Range(0, 40).Select(_ => sel.Pick(later).Item!.Id).Should().Contain(1, "a 61 min, Angele redevient eligible");
    }

    [Fact]
    public void Title_separation_works_in_both_directions_of_time()
    {
        var a = Cand(1, "A", "X");
        var b = Cand(2, "B", "Y");
        var (sel, history, _) = Build(new[] { a, b }, Rules(artist: 0, title: 180, album: 0, slow: false, window: 100));
        history.Record(a, T0.AddMinutes(120)); // planifie plus tard dans le log (regeneration d'une heure au milieu)
        for (int i = 0; i < 20; i++) sel.Pick(Req()).Item!.Id.Should().Be(2, "le titre 1 est planifie 2 h plus tard, separation 3 h");
        Enumerable.Range(0, 40).Select(_ => sel.Pick(Req(at: T0.AddMinutes(-70))).Item!.Id).Should().Contain(1, "a 190 min de distance, le titre 1 est eligible");
    }

    [Fact]
    public void Album_separation_is_the_first_rule_dropped_after_energy_flow()
    {
        var a = Cand(1, "A", "X", album: "Best of");
        var b = Cand(2, "A", "Y", album: "Best of");
        var (sel, history, _) = Build(new[] { a, b }, Rules(artist: 0, title: 0, album: 30, slow: false, window: 100));
        history.Record(a, T0.AddMinutes(-10));
        var o = sel.Pick(Req());
        o.Success.Should().BeTrue();
        o.RelaxLevel.Should().Be(2, "les deux titres sont du meme album passe il y a 10 min : separation album ignoree");
        o.RelaxedRules.Should().Contain("album");
    }

    [Fact]
    public void Energy_flow_never_chains_two_slow_titles_when_an_alternative_exists()
    {
        var slow1 = Cand(1, "A", "Lente", energy: 2);
        var slow2 = Cand(2, "B", "Lente aussi", energy: 3);
        var fast = Cand(3, "C", "Rapide", energy: 8);
        var (sel, _, _) = Build(new[] { slow1, slow2, fast }, Rules(artist: 0, title: 0, album: 0, slow: true, window: 100));
        for (int i = 0; i < 30; i++)
        {
            var o = sel.Pick(Req(previous: slow1));
            o.Item!.Id.Should().Be(3);
            o.RelaxLevel.Should().Be(0);
        }
        var (sel2, _, _) = Build(new[] { slow1, slow2 }, Rules(artist: 0, title: 0, album: 0, slow: true, window: 100));
        var relaxed = sel2.Pick(Req(previous: slow1));
        relaxed.Item!.Id.Should().Be(2);
        relaxed.RelaxLevel.Should().Be(1, "seul palier necessaire : flux d'energie");
        relaxed.RelaxedRules.Should().Be("deux titres lents de suite acceptés");
        relaxed.Violations.Should().Be("deux titres lents de suite");
    }

    [Fact]
    public void Dayparting_and_validity_dates_are_hard_filters_never_relaxed()
    {
        var night = Cand(1, "A", "Nuit", hoursMask: Keys.HoursMask(0, 1, 2, 3, 4, 5));       // 12:00 Paris : exclu
        var weekend = Cand(2, "B", "Week-end", daysMask: Keys.DaysMask(DayOfWeek.Saturday, DayOfWeek.Sunday)); // lundi : exclu
        var expired = Cand(3, "C", "Expire", end: T0.AddDays(-1));
        var future = Cand(4, "D", "Futur", start: T0.AddDays(1));
        var ok = Cand(5, "E", "Ok", hoursMask: Keys.HoursMask(12), daysMask: Keys.DaysMask(DayOfWeek.Monday), start: T0.AddDays(-1), end: T0.AddDays(1));
        var (sel, _, _) = Build(new[] { night, weekend, expired, future, ok }, Rules(window: 100));
        for (int i = 0; i < 20; i++) sel.Pick(Req()).Item!.Id.Should().Be(5);

        // Masque 168 h (ADR-0028) : prioritaire sur les anciens masques heures × jours quand il existe
        string onlyMonday12 = WeekMasks.Set(new string('0', 168), DayOfWeek.Monday, 12, true);
        var masked = Cand(6, "F", "Masque", weekMask: onlyMonday12);
        var blocked = Cand(7, "G", "Bloqué", weekMask: WeekMasks.Set(WeekMasks.Full, DayOfWeek.Monday, 12, false), hoursMask: Keys.HoursMask(12));
        var (sel3, _, _) = Build(new[] { masked, blocked }, Rules(window: 100));
        for (int i = 0; i < 20; i++) sel3.Pick(Req()).Item!.Id.Should().Be(6, "seul le masque 168 h compte quand il existe");
        masked.IsAvailableAt(Local.AddHours(1)).Should().BeFalse();
        masked.IsAvailableAt(Local.AddDays(7)).Should().BeTrue();
        WeekMasks.Count(onlyMonday12).Should().Be(1);
        WeekMasks.Normalize(WeekMasks.Full).Should().BeNull();
        WeekMasks.FromLegacy(Keys.HoursMask(12), Keys.DaysMask(DayOfWeek.Monday)).Should().Be(onlyMonday12);

        var (sel2, _, _) = Build(new[] { night, weekend, expired, future }, Rules(window: 100));
        var o = sel2.Pick(Req());
        o.Success.Should().BeFalse();
        o.FailureKind.Should().Be(ScheduleConflictKind.NoCandidate);
        o.Failure.Should().Contain("masque de diffusion").And.Contain("le lundi à 12:00", "l'echec est dit en heure locale et en mots").And.NotContain("UTC");
        o.RelaxLevel.Should().Be(RotationSelector.MaxRelaxLevel);
    }

    [Fact]
    public void Max_air_length_constraint_selects_a_shorter_item()
    {
        var longOne = Cand(1, "A", "Long", seconds: 300);
        var shortOne = Cand(2, "B", "Court", seconds: 90);
        var (sel, _, _) = Build(new[] { longOne, shortOne }, Rules(window: 100));
        for (int i = 0; i < 10; i++) sel.Pick(Req(maxAir: 120_000)).Item!.Id.Should().Be(2);
        sel.Pick(Req(maxAir: 60_000)).Failure.Should().Contain("ne tient dans");
    }

    [Fact]
    public void Category_subtree_folder_subtree_year_energy_and_genre_filters_apply()
    {
        var cats = new[] { new Category { Id = 1, Code = "MUS", StationId = 1 }, new Category { Id = 2, Code = "CLASSIQUES", StationId = 1, ParentId = 1 }, new Category { Id = 3, Code = "JIN", StationId = 1 } };
        var folders = new[] { new VirtualFolder { Id = 10, StationId = 1, Path = "/Musique" }, new VirtualFolder { Id = 11, StationId = 1, Path = "/Musique/80s", ParentId = 10 }, new VirtualFolder { Id = 12, StationId = 1, Path = "/Habillage" } };
        var items = new[]
        {
            Cand(1, "A", "Classiques 80s", category: 2, folders: new[] { 11 }, year: 1985, genre: "Pop", energy: 5),
            Cand(2, "B", "Current", category: 1, folders: new[] { 10 }, year: 2025, genre: "Pop", energy: 9),
            Cand(3, "C", "Jingle", category: 3, folders: new[] { 12 }),
        };
        var (sel, _, catalog) = Build(items, Rules(window: 100), categories: cats, folders: folders);
        catalog.Matching(Src(category: 1)).Select(c => c.Id).Should().BeEquivalentTo(new long[] { 1, 2 }, "la sous-categorie CLASSIQUES est incluse dans MUS");
        catalog.Matching(Src(category: 2)).Select(c => c.Id).Should().BeEquivalentTo(new long[] { 1 });
        catalog.Matching(Src(category: null, folder: 10)).Select(c => c.Id).Should().BeEquivalentTo(new long[] { 1, 2 }, "le sous-dossier /Musique/80s est inclus");
        catalog.Matching(Src(category: null, folder: 11)).Select(c => c.Id).Should().BeEquivalentTo(new long[] { 1 });
        catalog.Matching(Src(category: 1, yearFrom: 1980, yearTo: 1989)).Select(c => c.Id).Should().BeEquivalentTo(new long[] { 1 });
        catalog.Matching(Src(category: 1, energyMin: 8)).Select(c => c.Id).Should().BeEquivalentTo(new long[] { 2 });
        catalog.Matching(Src(category: null, genre: "pop")).Select(c => c.Id).Should().BeEquivalentTo(new long[] { 1, 2 }, "genre insensible a la casse");
        catalog.Matching(Src(category: null)).Should().HaveCount(3, "source vide = toute la mediatheque");
        sel.Pick(Req(Src(category: 3))).Item!.Id.Should().Be(3);
        var empty = sel.Pick(Req(Src(category: 99)));
        empty.FailureKind.Should().Be(ScheduleConflictKind.EmptySource);
        empty.Failure.Should().Be("La catégorie n° 99 ne contient aucun titre actif.");
        // Le nom de la categorie est dit quand le catalogue le connait, jamais l'identifiant nu.
        var (sel2, _, _) = Build(Array.Empty<Candidate>(), Rules(window: 100), categories: new[] { new Category { Id = 7, Code = "CLASSIQUES", Name = "Classiques 80s", StationId = 1 } });
        sel2.Pick(Req(Src(category: 7))).Failure.Should().Be("La catégorie Classiques 80s ne contient aucun titre actif.");
    }

    [Fact]
    public void Relaxation_ladder_stops_at_the_lowest_level_that_yields_a_candidate()
    {
        // Un seul artiste, deux titres, artiste passe il y a 20 min : niveau 3 (artiste / 2 = 30 min) ne suffit pas, niveau 4 (artiste / 4 = 15 min) oui.
        var a = Cand(1, "Solo", "Un");
        var b = Cand(2, "Solo", "Deux");
        var (sel, history, _) = Build(new[] { a, b }, Rules(artist: 60, title: 180, album: 0, slow: false, window: 100));
        history.Record(Cand(3, "Solo", "Trois"), T0.AddMinutes(-20));
        var o = sel.Pick(Req());
        o.Success.Should().BeTrue();
        o.RelaxLevel.Should().Be(4);
        o.RelaxedRules.Should().Be("séparations réduites : titre de moitié, artiste au quart");

        // Passe il y a 5 min : meme le niveau 4 echoue, niveau 5 = toutes les regles ignorees (et c'est dit, en mots puis en chiffres).
        var (sel2, history2, _) = Build(new[] { a, b }, Rules(artist: 60, title: 180, album: 0, slow: false, window: 100));
        history2.Record(Cand(3, "Solo", "Trois"), T0.AddMinutes(-5));
        var o2 = sel2.Pick(Req());
        o2.Success.Should().BeTrue();
        o2.RelaxLevel.Should().Be(RotationSelector.MaxRelaxLevel);
        o2.RelaxedRules.Should().Be("toutes les règles ignorées");
        o2.Violations.Should().Be("même artiste il y a 5 min (minimum 1 h)");
        o2.Detail.Should().Contain("palier 5/5").And.Contain("artiste à 5 min (fenêtre 60 min, pénalité 46)");
        o2.Eligible.Should().Be(2, "les deux titres sont eligibles au dernier palier");
    }

    [Fact]
    public void Explain_speaks_like_an_operator_before_and_after_the_instant()
    {
        var a = Cand(1, "Angele", "Bruxelles", album: "Brol");
        var (sel, history, _) = Build(new[] { a }, Rules(artist: 60, title: 180, album: 30, slow: true, window: 100, track: 180));
        history.Record(a, T0.AddMinutes(-90));                                        // meme fichier, meme titre, meme album, meme artiste : il y a 1 h 30
        history.Record(Cand(9, "Angele", "Balance ton quoi"), T0.AddMinutes(34));      // meme artiste, planifie 34 min plus tard
        var req = Req();
        sel.Explain(a, req).Should().Be("même fichier il y a 1 h 30 (minimum 3 h), même titre il y a 1 h 30 (minimum 3 h) et même artiste 34 min plus tard (minimum 1 h)");
        sel.ExplainDetail(a, req).Should().Be("piste à 90 min (fenêtre 180 min, pénalité 50), titre à 90 min (fenêtre 180 min, pénalité 40), artiste à 34 min (fenêtre 60 min, pénalité 22)");

        var slow = Cand(2, "B", "Lente", energy: 2);
        var (sel2, _, _) = Build(new[] { slow }, Rules(artist: 0, title: 0, album: 0, slow: true, window: 100, track: 0), catRules: new Dictionary<int, CategoryRule> { [1] = new CategoryRule { CategoryId = 1, MaxPerHour = 2 } });
        sel2.Explain(slow, Req(previous: Cand(3, "C", "Lente aussi", energy: 1), counts: new Dictionary<int, int> { [1] = 2 })).Should().Be("deux titres lents de suite et plafond de 2 par heure déjà atteint");
        sel2.Explain(slow, Req()).Should().Be("aucune règle enfreinte");

        RotationSelector.Minutes(0.4).Should().Be("moins d'une minute");
        RotationSelector.Minutes(34).Should().Be("34 min");
        RotationSelector.Minutes(60).Should().Be("1 h");
        RotationSelector.Minutes(150).Should().Be("2 h 30");
        RotationSelector.Minutes(125).Should().Be("2 h 05");
        RotationSelector.JoinFr(new[] { "a", "b", "c" }).Should().Be("a, b et c");
        RotationSelector.DescribeLevel(0).Should().Be("toutes les règles respectées");
        RotationSelector.DescribeLevel(3).Should().Be("séparation artiste réduite de moitié");
    }

    // ------------------------------------------------------------------ penalites et separation piste (ADR-0027)

    [Fact]
    public void Penalty_budget_accepts_graded_violations_and_prefers_the_least_penalized()
    {
        // Artiste A passe il y a 45 min (fenetre 60, penalite 50) : penalite graduee 50 × 15/60 = 12,5.
        var a = Cand(1, "A", "Un");
        var b = Cand(2, "B", "Deux");
        var (sel, history, _) = Build(new[] { a, b }, Rules(artist: 60, title: 0, album: 0, slow: false, window: 100, maxPenalty: 20));
        history.Record(Cand(9, "A", "Autre"), T0.AddMinutes(-45));
        history.Record(b, T0.AddMinutes(-400)); // b est le moins recemment... non : b a un passage, a jamais : a d'abord dans l'ordre LRU du catalogue

        var picks = Enumerable.Range(0, 40).Select(_ => sel.Pick(Req())).ToList();
        picks.Should().OnlyContain(o => o.RelaxLevel == 0, "la penalite tient dans le budget de 20 : aucun assouplissement");
        picks.Should().Contain(o => o.Item!.Id == 1 && Math.Abs(o.Penalty - 12.5) < 0.01 && o.Violations == "même artiste il y a 45 min (minimum 1 h)" && o.Detail!.Contains("artiste à 45 min (fenêtre 60 min, pénalité 13)"));
        picks.Should().Contain(o => o.Item!.Id == 2 && o.Penalty == 0 && o.Violations == null);

        // Passe il y a 10 min : penalite 41,7 > budget 20 → l'artiste B sort seul au palier 0
        var (sel2, history2, _) = Build(new[] { a, b }, Rules(artist: 60, title: 0, album: 0, slow: false, window: 100, maxPenalty: 20));
        history2.Record(Cand(9, "A", "Autre"), T0.AddMinutes(-10));
        for (int i = 0; i < 20; i++) { var o = sel2.Pick(Req()); o.Item!.Id.Should().Be(2); o.RelaxLevel.Should().Be(0); o.Penalty.Should().Be(0); }

        // Fenetre de tirage : les moins penalises d'abord. Trois titres du meme artiste passes a 10, 30 et 50 min, budget large : le plus loin sort en premier (fenetre 34 % = 1 candidat).
        var c1 = Cand(11, "Z", "Dix"); var c2 = Cand(12, "Z", "Trente"); var c3 = Cand(13, "Z", "Cinquante");
        var (sel3, history3, _) = Build(new[] { c1, c2, c3 }, Rules(artist: 60, title: 0, album: 0, slow: false, window: 34, maxPenalty: 100, track: 180));
        history3.Record(Cand(91, "Z", "x1"), T0.AddMinutes(-10));
        history3.Record(Cand(92, "Z", "x2"), T0.AddMinutes(-30));
        history3.Record(Cand(93, "Z", "x3"), T0.AddMinutes(-50));
        // Tous ont la meme penalite artiste (le passage le plus proche est a 10 min pour tous : meme artiste). On distingue par la piste : c1 lui-meme passe il y a 10 min.
        history3.Record(c1, T0.AddMinutes(-100));
        var o3 = sel3.Pick(Req());
        o3.Item!.Id.Should().NotBe(11, "c1 cumule artiste + piste : il est le plus penalise, hors de la fenetre des moins penalises");
        o3.RelaxLevel.Should().Be(0);
    }

    [Fact]
    public void Track_separation_is_distinct_from_title_separation()
    {
        // Deux enregistrements du meme titre (reprise) : la separation « titre » les couvre tous les deux, la separation « piste » seulement le meme fichier.
        var original = Cand(1, "A", "Hymne");
        var cover = Cand(2, "A", "Hymne");
        var other = Cand(3, "B", "Autre");
        var rules = Rules(artist: 0, title: 0, album: 0, slow: false, window: 100, track: 180);
        var (sel, history, _) = Build(new[] { original, cover, other }, rules);
        history.Record(original, T0.AddMinutes(-30));
        var ids = Enumerable.Range(0, 40).Select(_ => sel.Pick(Req()).Item!.Id).Distinct().ToList();
        ids.Should().BeEquivalentTo(new long[] { 2, 3 }, "seule la piste passee il y a 30 min est exclue ; la reprise (meme titre, autre fichier) reste eligible");

        var (sel2, history2, _) = Build(new[] { original, cover, other }, Rules(artist: 0, title: 180, album: 0, slow: false, window: 100, track: 0));
        history2.Record(original, T0.AddMinutes(-30));
        Enumerable.Range(0, 40).Select(_ => sel2.Pick(Req()).Item!.Id).Distinct().Should().BeEquivalentTo(new long[] { 3 }, "separation titre : la reprise est exclue aussi");

        // Surcharge de categorie : piste 5 min pour les jingles (categorie 5) malgre 180 min a la station
        var jingle = Cand(7, "", "Jingle", category: 5);
        var catRules = new Dictionary<int, CategoryRule> { [5] = new CategoryRule { CategoryId = 5, TrackSeparationMin = 5, TitleSeparationMin = 5 } };
        var (sel3, history3, _) = Build(new[] { jingle }, Rules(artist: 0, title: 0, album: 0, slow: false, window: 100, track: 180), catRules: catRules);
        history3.Record(jingle, T0.AddMinutes(-10));
        var o = sel3.Pick(Req(Src(category: 5)));
        o.RelaxLevel.Should().Be(0, "10 min > 5 min de separation piste pour cette categorie");
        o.Penalty.Should().Be(0);
    }

    [Fact]
    public void Same_seed_gives_the_same_sequence_and_least_recently_played_come_first()
    {
        var lib = Library(200);
        lib[0].LastRef = T0.AddDays(-30); // le plus ancien passe
        for (int i = 1; i < 200; i++) lib[i].LastRef = T0.AddHours(-i); // les autres : plus recents
        // Jamais diffuses : 3 titres sans LastRef, ils sortent en premier.
        var never = new[] { Cand(901, "N1", "Jamais 1"), Cand(902, "N2", "Jamais 2"), Cand(903, "N3", "Jamais 3") };
        var all = lib.Concat(never).ToList();

        List<long> Run(int seed)
        {
            var (sel, history, catalog) = Build(all.Select(Clone), Rules(artist: 0, title: 0, album: 0, slow: false, window: 1), seed);
            var picks = new List<long>();
            var at = T0;
            for (int i = 0; i < 10; i++)
            {
                var c = sel.Pick(Req(at: at)).Item!;
                picks.Add(c.Id);
                history.Record(c, at);
                catalog.Touch(c, at);
                at = at.AddMinutes(4);
            }
            return picks;
        }
        var first = Run(7);
        new long[] { 901, 902, 903 }.Should().Contain(first[0], "jamais diffuses d'abord (fenetre 1 % = 3 candidats, tirage parmi eux)");
        first.Take(5).Should().Contain(new long[] { 901, 902, 903 }, "les jamais diffuses sortent tous dans les premiers tirages");
        first.Should().OnlyHaveUniqueItems("chaque tirage recule l'element choisi");
        first.Should().NotContain(lib[1].Id, "le plus recemment diffuse (il y a 1 h) ne sort pas");
        Run(7).Should().Equal(first, "meme graine, meme resultat");
        Run(8).Should().NotEqual(first, "graine differente, tirage different");
    }

    private static Candidate Clone(Candidate c) => new()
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
        Year = c.Year,
        Energy = c.Energy,
        LastRef = c.LastRef,
    };

    [Fact]
    public void Category_rule_overrides_separation_and_caps_the_count_per_hour()
    {
        var a = Cand(1, "A", "Pub 1", category: 5);
        var b = Cand(2, "B", "Pub 2", category: 5);
        var m = Cand(3, "C", "Musique", category: 1);
        var catRules = new Dictionary<int, CategoryRule> { [5] = new CategoryRule { CategoryId = 5, TitleSeparationMin = 5, TrackSeparationMin = 5, MaxPerHour = 1 } };
        var (sel, history, _) = Build(new[] { a, b, m }, Rules(artist: 0, title: 180, album: 0, slow: false, window: 100), catRules: catRules);
        history.Record(a, T0.AddMinutes(-10));
        // Separation titre de la categorie 5 = 5 min : a est de nouveau eligible malgre les 180 min globales.
        Enumerable.Range(0, 30).Select(_ => sel.Pick(Req(Src(category: 5))).Item!.Id).Should().Contain(1);
        // Plafond par heure atteint : la categorie ne fournit plus qu'en dernier recours (niveau 5).
        var counts = new Dictionary<int, int> { [5] = 1 };
        var o = sel.Pick(Req(Src(category: 5), counts: counts));
        o.RelaxLevel.Should().Be(RotationSelector.MaxRelaxLevel, "MaxPerHour n'est ignore qu'au dernier palier");
    }

    [Fact]
    public void Never_the_same_item_twice_in_a_row_even_with_all_rules_relaxed()
    {
        var a = Cand(1, "A", "X");
        var b = Cand(2, "A", "Y");
        var (sel, history, _) = Build(new[] { a, b }, Rules(artist: 60, title: 180, album: 0, slow: false, window: 100));
        history.Record(a, T0.AddMinutes(-1));
        history.Record(b, T0.AddMinutes(-2));
        var o = sel.Pick(Req(previous: a));
        o.Item!.Id.Should().Be(2);
        o.RelaxLevel.Should().Be(RotationSelector.MaxRelaxLevel);
    }

    [Fact]
    public void Separation_index_finds_the_nearest_occurrence_on_either_side()
    {
        var idx = new SeparationIndex();
        idx.Add("k", T0);
        idx.Add("k", T0.AddHours(3));
        idx.NearestDistance("k", T0.AddMinutes(20)).Should().Be(TimeSpan.FromMinutes(20));
        idx.NearestDistance("k", T0.AddMinutes(170)).Should().Be(TimeSpan.FromMinutes(10));
        idx.NearestDistance("k", T0.AddHours(-5)).Should().Be(TimeSpan.FromHours(5));
        idx.NearestDistance("autre", T0).Should().BeNull();
        idx.HasWithin("k", T0.AddMinutes(20), TimeSpan.FromMinutes(20)).Should().BeFalse("strictement inferieur");
        idx.HasWithin("k", T0.AddMinutes(20), TimeSpan.FromMinutes(21)).Should().BeTrue();
        idx.Remove("k", T0).Should().BeTrue();
        idx.NearestDistance("k", T0.AddMinutes(20)).Should().Be(TimeSpan.FromMinutes(160));
    }

    [Fact]
    public void Air_length_filter_and_relax_ceiling_are_hard_limits_for_the_end_of_a_fill()
    {
        var shortOne = Cand(1, "A", "Court", seconds: 150);
        var longOne = Cand(2, "B", "Long", seconds: 290);
        var (sel, history, _) = Build(new[] { shortOne, longOne }, Rules(artist: 60, title: 10, album: 0, slow: false, window: 100));
        var fits = Req() with { AirLengthOk = l => l >= 280_000 && l <= 300_000 };
        for (int i = 0; i < 10; i++) sel.Pick(fits).Item!.Id.Should().Be(2, "seul le titre de 4:50 finit l'heure dans la fenetre");

        history.Record(Cand(9, "B", "Autre"), T0.AddMinutes(-10)); // l'artiste B est passe il y a 10 min
        sel.Pick(fits with { MaxRelaxLevel = 0 }).Success.Should().BeFalse("tentative de fin exacte : les regles ne s'assouplissent pas");
        var relaxed = sel.Pick(fits);
        relaxed.Item!.Id.Should().Be(2);
        relaxed.RelaxLevel.Should().BeGreaterThan(0, "sans plafond, l'echelle d'assouplissement reste celle de toujours");
    }
}
