using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>Generation d'une heure : remplissage, reperes, modeles, elements fixes, rapport de conflits.</summary>
public sealed class LogGeneratorTests
{
    private const long JingleId = 9000;

    private static List<Candidate> LibraryWithJingle(int n = 300)
    {
        var lib = Library(n);
        lib.Add(Cand(JingleId, "", "Jingle station", seconds: 8, category: 3, kind: ItemKind.Jingle));
        return lib;
    }

    [Fact]
    public void Standard_clock_fills_the_hour_with_fixed_top_soft_markers_and_no_conflict()
    {
        var ctx = Context(LibraryWithJingle());
        var plan = new LogGenerator(ctx).GenerateHour(T0, StandardClock(JingleId, Src()));

        plan.Conflicts.Where(c => c.Severity != ConflictSeverity.Info).Should().BeEmpty(string.Join(" | ", plan.Conflicts.Select(c => c.Message)));
        plan.Entries.Should().NotBeEmpty();
        plan.Entries[0].Kind.Should().Be(ItemKind.Jingle);
        plan.Entries[0].Timing.Should().Be(EntryTiming.Hard);
        plan.Entries[0].FixedTimeUtc.Should().Be(T0);
        plan.Entries[0].ScheduledAtUtc.Should().Be(T0);
        plan.DeltaMs.Should().BeInRange(-30_000, 240_000, "l'heure est remplie : jamais courte, au plus un titre de debordement");

        var softs = plan.Entries.Where(e => e.Timing == EntryTiming.Soft).ToList();
        softs.Should().HaveCount(2);
        softs.Select(e => e.FixedTimeUtc).Should().Equal(T0.AddMinutes(20), T0.AddMinutes(40));
        softs.Should().OnlyContain(e => e.Kind == ItemKind.Jingle);
        // Un repere souple attend son heure : l'element est planifie a l'heure du repere ou apres, jamais avant.
        foreach (var s in softs) s.ScheduledAtUtc.Should().BeOnOrAfter(s.FixedTimeUtc!.Value);

        plan.Entries.Select(e => e.ScheduledAtUtc).Should().BeInAscendingOrder();
        for (int i = 1; i < plan.Entries.Count; i++)
            plan.Entries[i].ScheduledAtUtc.Should().BeOnOrAfter(plan.Entries[i - 1].ScheduledAtUtc.AddMilliseconds(plan.Entries[i - 1].AirLengthMs), "pas de chevauchement");
        // Chaque bloc se termine a moins de la tolerance avant son repere (le remplissage cherche un element qui tient).
        plan.Entries.Where(e => e.Kind == ItemKind.Music).Should().OnlyContain(e => e.Note == null, "aucune regle assouplie avec 300 titres");
    }

    [Fact]
    public void Separation_rules_hold_across_a_whole_day_with_a_sufficient_library()
    {
        var ctx = Context(LibraryWithJingle(400), Rules(artist: 60, title: 180, album: 30));
        var gen = new LogGenerator(ctx);
        var clock = StandardClock(JingleId, Src());
        var all = new List<PlannedEntry>();
        var conflicts = new List<ScheduleConflictDto>();
        for (int h = 0; h < 24; h++)
        {
            var plan = gen.GenerateHour(T0.AddHours(h), clock);
            all.AddRange(plan.Entries);
            conflicts.AddRange(plan.Conflicts);
        }
        conflicts.Where(c => c.Severity == ConflictSeverity.Error).Should().BeEmpty(string.Join(" | ", conflicts.Select(c => c.Message)));
        var music = all.Where(e => e.Kind == ItemKind.Music).ToList();
        music.Should().HaveCountGreaterThan(24 * 12);
        // Verification independante des separations sur le log produit.
        foreach (var g in music.GroupBy(e => e.Artist))
        {
            var times = g.Select(e => e.ScheduledAtUtc).OrderBy(t => t).ToList();
            for (int i = 1; i < times.Count; i++) (times[i] - times[i - 1]).Should().BeGreaterThanOrEqualTo(TimeSpan.FromMinutes(60), $"artiste {g.Key}");
        }
        foreach (var g in music.GroupBy(e => e.MediaItemId))
        {
            var times = g.Select(e => e.ScheduledAtUtc).OrderBy(t => t).ToList();
            for (int i = 1; i < times.Count; i++) (times[i] - times[i - 1]).Should().BeGreaterThanOrEqualTo(TimeSpan.FromMinutes(180), $"titre {g.Key}");
        }
        // Flux d'energie : jamais deux lents consecutifs (energie <= 3), y compris a cheval sur deux heures.
        for (int i = 1; i < music.Count; i++)
            (music[i - 1].Candidate!.IsSlow(3) && music[i].Candidate!.IsSlow(3)).Should().BeFalse($"positions {i - 1}/{i}");
    }

    [Fact]
    public void Too_small_library_relaxes_rules_and_says_so_never_silently()
    {
        var lib = Library(6, artists: 2); // 6 titres, 2 artistes : impossible de tenir 60 min d'artiste
        lib.Add(Cand(JingleId, "", "Jingle", seconds: 8, category: 3, kind: ItemKind.Jingle));
        var plan = new LogGenerator(Context(lib)).GenerateHour(T0, StandardClock(JingleId, Src()));
        plan.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.RuleRelaxed);
        plan.Conflicts.Where(c => c.Kind == ScheduleConflictKind.RuleRelaxed).Should().OnlyContain(c => c.Position != null && c.Message.Contains(" : "));
        plan.Entries.Where(e => e.Note != null).Should().NotBeEmpty("la ligne porte la regle assouplie");
        plan.DeltaMs.Should().BeInRange(-30_000, 240_000, "l'heure est quand meme remplie");
    }

    [Fact]
    public void Empty_source_gives_explicit_conflict_and_hour_underrun()
    {
        var plan = new LogGenerator(Context(LibraryWithJingle())).GenerateHour(T0, Clock("X", Marker(0, 0), Item(1, JingleId), Fill(2, Src(category: 42))));
        plan.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.EmptySource && c.Severity == ConflictSeverity.Error);
        plan.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.HourUnderrun && c.Message.StartsWith("Il manque"));
        plan.Entries.Should().HaveCount(1);
    }

    [Fact]
    public void Missing_or_unknown_fixed_item_is_reported_and_skipped()
    {
        var lib = LibraryWithJingle();
        lib.Add(Cand(9001, "", "Jingle perdu", seconds: 8, category: 3, kind: ItemKind.Jingle, missing: true));
        var plan = new LogGenerator(Context(lib)).GenerateHour(T0, Clock("X", Item(0, 9001, "Perdu"), Item(1, 9999, "Inconnu"), Fill(2, Src())));
        plan.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.MissingFile && c.Message.Contains("Perdu"));
        plan.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.ItemUnavailable && c.Message.Contains("Inconnu"));
        plan.Entries.Should().OnlyContain(e => e.Kind == ItemKind.Music);
    }

    [Fact]
    public void No_clock_in_grid_is_an_error_with_an_empty_hour()
    {
        var plan = new LogGenerator(Context(LibraryWithJingle())).GenerateHour(T0, null);
        plan.Entries.Should().BeEmpty();
        plan.Conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.NoClock && c.Severity == ConflictSeverity.Error);
        plan.DeltaMs.Should().Be(-HourTiming.HourMs);
    }

    [Fact]
    public void Template_expands_its_slots_in_order_and_fill_cycles_through_them()
    {
        var lib = Library(100, category: 1).Concat(Library(100, category: 2, firstId: 1000)).ToList();
        var template = new MusicTemplate { Id = 7, StationId = 1, Code = "AB", Name = "A puis B", Slots = { new MusicTemplateSlot { Position = 0, Label = "A", Source = Src(category: 1) }, new MusicTemplateSlot { Position = 1, Label = "B", Source = Src(category: 2) } } };
        var templates = new Dictionary<int, MusicTemplate> { [7] = template };
        var plan = new LogGenerator(Context(lib, templates: templates)).GenerateHour(T0, Clock("T", Template(0, 7), Template(1, 7)));
        plan.Entries.Select(e => e.CategoryId).Should().Equal(1, 2, 1, 2);
        plan.Entries.Select(e => e.SourceLabel).Should().Equal("A", "B", "A", "B");

        var fill = new LogGenerator(Context(lib, templates: templates)).GenerateHour(T0, Clock("F", Fill(0, new PickSource(), templateId: 7)));
        fill.Entries.Count.Should().BeGreaterThan(10);
        for (int i = 0; i < fill.Entries.Count; i++) fill.Entries[i].CategoryId.Should().Be(i % 2 == 0 ? 1 : 2, "alternance A/B en boucle");
        fill.DeltaMs.Should().BeInRange(-30_000, 240_000);

        var missing = new LogGenerator(Context(lib)).GenerateHour(T0, Clock("M", Template(0, 99)));
        missing.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.ItemUnavailable && c.Message.Contains("séquence musicale n° 99") && c.Advice!.Contains("SÉQUENCES"));
    }

    [Fact]
    public void Fill_respects_max_items_and_explicit_target()
    {
        var plan = new LogGenerator(Context(LibraryWithJingle())).GenerateHour(T0, Clock("X", Fill(0, Src(), maxItems: 3), Fill(1, Src(), untilMs: 30 * 60_000), Marker(2, 30 * 60_000, 1), Item(3, JingleId), Fill(4, Src())));
        plan.Entries.Take(3).Should().OnlyContain(e => e.Kind == ItemKind.Music);
        var hard = plan.Entries.Single(e => e.Timing == EntryTiming.Hard);
        hard.FixedTimeUtc.Should().Be(T0.AddMinutes(30));
        hard.ScheduledAtUtc.Should().Be(T0.AddMinutes(30));
        plan.Conflicts.Where(c => c.Kind == ScheduleConflictKind.MarkerGap).Should().BeEmpty("le remplissage cible le repere a 30 min");
        plan.DeltaMs.Should().BeInRange(-30_000, 240_000);
    }

    [Fact]
    public void Hour_timing_reports_marker_overrun_gap_and_hour_overrun_explicitly()
    {
        var hour = T0;
        var entries = new List<PlannedEntry>
        {
            PlannedEntry.From(Cand(1, "A", "Long", seconds: 25 * 60)),
            PlannedEntry.From(Cand(2, "B", "Fixe", seconds: 60)),                       // heure fixe :20 -> deborde de 5 min : coupe
            PlannedEntry.From(Cand(3, "C", "Court", seconds: 60)),
            PlannedEntry.From(Cand(4, "D", "Souple", seconds: 60)),                     // souple :40 -> trou de 18 min
            PlannedEntry.From(Cand(5, "E", "Final", seconds: 30 * 60)),                 // -> depasse l'heure
        };
        entries[1].Timing = EntryTiming.Hard; entries[1].FixedTimeUtc = hour.AddMinutes(20);
        entries[3].Timing = EntryTiming.Soft; entries[3].FixedTimeUtc = hour.AddMinutes(40);
        var conflicts = new List<ScheduleConflictDto>();
        var (planned, delta) = HourTiming.Apply(hour, entries, TimeSpan.FromSeconds(30), conflicts);

        conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.MarkerOverrun && c.Position == 1 && c.Message.Contains("5:00") && c.Message.Contains("coupé"));
        conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.MarkerGap && c.Position == 3 && c.Message.Contains("18:00") && c.Message.Contains("silence"));
        conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.HourOverrun && c.Severity == ConflictSeverity.Warning && c.Message.Contains("11:00"));
        entries[1].ScheduledAtUtc.Should().Be(hour.AddMinutes(20));
        entries[2].ScheduledAtUtc.Should().Be(hour.AddMinutes(21));
        entries[3].ScheduledAtUtc.Should().Be(hour.AddMinutes(40));
        entries[4].ScheduledAtUtc.Should().Be(hour.AddMinutes(41));
        planned.Should().Be(71 * 60_000);
        delta.Should().Be(11 * 60_000);
    }

    [Fact]
    public void Previous_item_from_history_drives_energy_flow_of_the_first_pick()
    {
        var slowPrev = Cand(500, "Z", "Lent precedent", energy: 1);
        var lib = new List<Candidate> { Cand(1, "A", "Lent", energy: 2), Cand(2, "B", "Rapide", energy: 9) };
        var gen = new LogGenerator(Context(lib, Rules(artist: 0, title: 0, album: 0, window: 100))) { Previous = slowPrev };
        var plan = gen.GenerateHour(T0, Clock("X", Pick(0, Src())));
        plan.Entries[0].MediaItemId.Should().Be(2);
    }

    // ------------------------------------------------------------------ sequences musicales par case de grille

    [Fact]
    public void Grid_sequence_feeds_template_and_fill_slots_block_by_block()
    {
        var lib = Library(100, category: 1).Concat(Library(100, category: 2, firstId: 1000)).Concat(Library(100, category: 3, firstId: 2000)).ToList();
        var journee = new MusicTemplate
        {
            Id = 11,
            StationId = 1,
            Code = "JOURNEE",
            Name = "Journée",
            Slots =
            {
                new MusicTemplateSlot { Position = 0, Label = "A1", Source = Src(category: 1), Block = 1 },
                new MusicTemplateSlot { Position = 1, Label = "B1", Source = Src(category: 2), Block = 1 },
                new MusicTemplateSlot { Position = 2, Label = "C2", Source = Src(category: 3), Block = 2 },
            },
        };
        var ctx = Context(lib, templates: new Dictionary<int, MusicTemplate> { [11] = journee });
        // L'horloge ne porte aucune sequence : bloc 1 en tete, bloc 2 en remplissage
        var clock = Clock("STRUCT", GridTemplate(0, block: 1), GridFill(1, block: 2, untilMs: 20 * 60_000), Marker(2, 20 * 60_000, 2), GridTemplate(3, block: 3), GridFill(4, block: 2));
        var plan = new LogGenerator(ctx).GenerateHour(T0, clock, journee);

        plan.MusicTemplate.Should().BeSameAs(journee);
        plan.Entries.Take(2).Select(e => e.CategoryId).Should().Equal(new int?[] { 1, 2 }, "bloc 1 de la sequence");
        var fill = plan.Entries.Skip(2).TakeWhile(e => e.CategoryId == 3).ToList();
        fill.Count.Should().BeGreaterThan(3, "le remplissage boucle sur le bloc 2 (categorie 3)");
        // Bloc 3 absent de la sequence : tous les creneaux de la sequence, dans l'ordre
        plan.Entries.Skip(2 + fill.Count).Take(3).Select(e => e.CategoryId).Should().Equal(1, 2, 3);
        plan.Conflicts.Where(c => c.Severity == ConflictSeverity.Error).Should().BeEmpty(string.Join(" | ", plan.Conflicts.Select(c => c.Message)));

        // Sans sequence de grille ni sequence propre : conflit ecrit, heure courte
        var none = new LogGenerator(Context(lib)).GenerateHour(T0, Clock("STRUCT", GridTemplate(0)), null);
        none.Entries.Should().BeEmpty();
        none.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.ItemUnavailable && c.Message.Contains("attend une séquence musicale mais n'en a aucune"));

        // Une sequence propre au creneau l'emporte sur celle de la grille
        var nuit = new MusicTemplate { Id = 12, StationId = 1, Code = "NUIT", Name = "Nuit", Slots = { new MusicTemplateSlot { Position = 0, Source = Src(category: 3), Block = 1 } } };
        var both = new LogGenerator(Context(lib, templates: new Dictionary<int, MusicTemplate> { [11] = journee, [12] = nuit })).GenerateHour(T0, Clock("OWN", Template(0, 12)), journee);
        both.Entries.Select(e => e.CategoryId).Should().Equal(3);
    }

    // ------------------------------------------------------------------ « extraits à venir » (ADR-0029)

    [Fact]
    public void Auto_hook_slot_places_a_placeholder_with_a_nominal_duration()
    {
        var ctx = Context(LibraryWithJingle());
        var slot = new ClockSlot { Id = 105, Position = 1, Kind = ClockSlotKind.AutoHook, Label = "Dans un instant", MaxItems = 2 };
        var plan = new LogGenerator(ctx).GenerateHour(T0, Clock("HOOK", Item(0, JingleId), slot, Fill(2, Src())));
        var hook = plan.Entries[1];
        hook.Kind.Should().Be(ItemKind.Hook);
        hook.MediaItemId.Should().BeNull();
        hook.FilePath.Should().Be("hook:2");
        hook.AirLengthMs.Should().Be(2 * LogGenerator.HookNominalMs);
        hook.Title.Should().Be("Dans un instant");
        hook.SourceLabel.Should().Be("Dans un instant");
        hook.ScheduledAtUtc.Should().Be(T0.AddMilliseconds(plan.Entries[0].AirLengthMs));
        plan.Entries.Count.Should().BeGreaterThan(3, "le remplissage suit");
        plan.Conflicts.Where(c => c.Severity == ConflictSeverity.Error).Should().BeEmpty(string.Join(" | ", plan.Conflicts.Select(c => c.Message)));
    }

    // ------------------------------------------------------------------ ecrans pub et campagnes

    [Fact]
    public void Ad_break_places_booked_spots_by_priority_within_the_campaign_period_and_the_screen_target()
    {
        var lib = Library(50);
        lib.Add(Cand(7001, "Annonceur A", "Spot A", seconds: 20, category: 4, kind: ItemKind.Ad));
        lib.Add(Cand(7002, "Annonceur B", "Spot B", seconds: 25, category: 4, kind: ItemKind.Ad));
        lib.Add(Cand(7003, "Annonceur C", "Spot C", seconds: 15, category: 4, kind: ItemKind.Ad));
        lib.Add(Cand(JingleId, "", "Jingle pub", seconds: 5, category: 3, kind: ItemKind.Jingle));
        for (int i = 0; i < 8; i++) lib.Add(Cand(8000 + i, $"Medley {i}", $"Comblage {i}", seconds: 10, category: 5, kind: ItemKind.Other));
        var monday = new DateOnly(2026, 9, 21);
        var campaigns = new[]
        {
            new CampaignBooking(1, "Campagne A", 7001, 5, monday, monday.AddDays(6), 1, 12, 7, 1),             // lundi 12 h Paris, ecran 7, prioritaire
            new CampaignBooking(2, "Campagne B", 7002, 1, monday, monday.AddDays(6), 1, 12, 7, 1),
            new CampaignBooking(3, "Campagne C", 7003, 9, monday.AddDays(1), monday.AddDays(6), 1, 12, 7, 1),  // hors periode ce lundi
            new CampaignBooking(4, "Campagne D", 7001, 9, monday, monday.AddDays(6), 1, 12, 0, 1),             // liste principale : pas cet ecran
        };
        var ctx = Context(lib, rules: Rules(tol: 2), campaigns: campaigns);
        // Ecran de 80 s : jingle, spots reserves, comblage jusqu'a 75 s, jingle de fermeture
        var clock = Clock("PUB15", Item(0, JingleId, "Ouverture"), AdBreak(1), Fill(2, Src(category: 5), untilMs: 75_000), Item(3, JingleId, "Fermeture"));
        var plan = new LogGenerator(ctx).GenerateHour(T0, clock, null, logListId: 7, targetMs: 80_000);

        plan.Entries.Select(e => e.MediaItemId).Take(3).Should().Equal(JingleId, 7001, 7002);
        plan.Entries.Where(e => e.Kind == ItemKind.Ad).Select(e => e.SourceLabel).Should().Equal("PUB · Campagne A", "PUB · Campagne B");
        plan.Entries.Last().MediaItemId.Should().Be(JingleId);
        plan.Entries.Count(e => e.Kind == ItemKind.Other).Should().BeInRange(2, 3, "comblage de 25 s en comblages de 10 s");
        plan.Conflicts.Where(c => c.Severity == ConflictSeverity.Error).Should().BeEmpty(string.Join(" | ", plan.Conflicts.Select(c => c.Message)));
        plan.Conflicts.Should().NotContain(c => c.Kind == ScheduleConflictKind.HourUnderrun, "la cible est l'ecran de 80 s, pas l'heure");
        plan.PlannedMs.Should().BeInRange(75_000, 95_000);

        // Plafond de spots : le surplus est signale, jamais perdu en silence
        var capped = new LogGenerator(Context(lib, campaigns: campaigns)).GenerateHour(T0, Clock("PUB", AdBreak(0, maxItems: 1)), null, 7, 80_000);
        capped.Entries.Should().ContainSingle().Which.MediaItemId.Should().Be(7001);
        capped.Conflicts.Should().Contain(c => c.Severity == ConflictSeverity.Warning && c.Message.Contains("plein") && c.Message.Contains("Campagne B"));

        // Aucune reservation a cette heure : information ecrite, ecran vide, ecart mesure sur la cible (avertissement, pas erreur)
        var none = new LogGenerator(Context(lib, campaigns: campaigns)).GenerateHour(T0.AddHours(1), Clock("PUB", AdBreak(0)), null, 7, 80_000);
        none.Entries.Should().BeEmpty();
        none.Conflicts.Should().Contain(c => c.Severity == ConflictSeverity.Info && c.Message.Contains("aucune campagne"));
        none.DeltaMs.Should().Be(-80_000);
        none.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.HourUnderrun && c.Severity == ConflictSeverity.Warning && c.Message.Contains("écran"));

        // Spot retire de la mediatheque : erreur ecrite avec le nom de la campagne
        var gone = new LogGenerator(Context(lib.Where(c => c.Id != 7002).ToList(), campaigns: campaigns)).GenerateHour(T0, Clock("PUB", AdBreak(0)), null, 7, 80_000);
        gone.Conflicts.Should().Contain(c => c.Severity == ConflictSeverity.Error && c.Message.Contains("Campagne B") && c.Message.Contains("introuvable"));
        capped.Conflicts.Single(c => c.Message.Contains("plein")).Kind.Should().Be(ScheduleConflictKind.ScreenFull, "un ecran plein n'est pas une heure trop longue");
    }

    // ------------------------------------------------------------------ conflits lisibles (2026-09-23 : « on comprend rien »)

    /// <summary>Tout conflit ecrit par le generateur est lisible par un operateur : heure locale (jamais d'UTC), un conseil, un detail technique a part.</summary>
    [Fact]
    public void Every_conflict_has_local_time_advice_and_technical_detail()
    {
        var lib = Library(6, artists: 2);
        lib.Add(Cand(JingleId, "", "Jingle", seconds: 8, category: 3, kind: ItemKind.Jingle));
        lib.Add(Cand(9001, "", "Jingle perdu", seconds: 8, category: 3, kind: ItemKind.Jingle, missing: true));
        var gen = new LogGenerator(Context(lib));
        var conflicts = new List<ScheduleConflictDto>();
        conflicts.AddRange(gen.GenerateHour(T0, StandardClock(JingleId, Src())).Conflicts);                                   // regles assouplies / ignorees
        conflicts.AddRange(gen.GenerateHour(T0.AddHours(1), Clock("X", Marker(0, 0), Item(1, JingleId), Fill(2, Src(category: 42)))).Conflicts); // source vide, heure courte
        conflicts.AddRange(gen.GenerateHour(T0.AddHours(2), Clock("Y", Item(0, 9001, "Perdu"), Item(1, 9999, "Inconnu"), Template(2, 99), Fill(3, Src()))).Conflicts); // fichier, element, sequence
        conflicts.AddRange(gen.GenerateHour(T0.AddHours(3), null).Conflicts);                                                    // aucune horloge
        conflicts.AddRange(gen.GenerateHour(T0.AddHours(4), Clock("G", Item(0, JingleId), Marker(1, 30 * 60_000, 2), Item(2, JingleId))).Conflicts); // trou avant repere, heure courte
        // Un seul artiste, passe il y a 20 min : palier 4 (avertissement) ; passe il y a 5 min : toutes les regles ignorees (erreur).
        var solo = new[] { Cand(1, "Solo", "Un"), Cand(2, "Solo", "Deux") };
        var warn = Context(solo, Rules(artist: 60, title: 180, album: 0, slow: false, window: 100));
        warn.History.Record(Cand(3, "Solo", "Trois"), T0.AddMinutes(-20));
        conflicts.AddRange(new LogGenerator(warn).GenerateHour(T0, Clock("W", Pick(0, Src()))).Conflicts.Where(c => c.Kind == ScheduleConflictKind.RuleRelaxed));
        var err = Context(solo, Rules(artist: 60, title: 180, album: 0, slow: false, window: 100));
        err.History.Record(Cand(3, "Solo", "Trois"), T0.AddMinutes(-5));
        conflicts.AddRange(new LogGenerator(err).GenerateHour(T0, Clock("E", Pick(0, Src()))).Conflicts.Where(c => c.Kind == ScheduleConflictKind.RuleRelaxed));

        conflicts.Should().HaveCountGreaterThan(8);
        conflicts.Select(c => c.Kind).Distinct().Should().Contain(new[] { ScheduleConflictKind.RuleRelaxed, ScheduleConflictKind.EmptySource, ScheduleConflictKind.HourUnderrun, ScheduleConflictKind.MissingFile, ScheduleConflictKind.ItemUnavailable, ScheduleConflictKind.NoClock, ScheduleConflictKind.MarkerGap });
        foreach (var c in conflicts)
        {
            c.Message.Should().NotContain("UTC").And.NotContainEquivalentOf("RuleRelaxed").And.NotContain("#", "ni jargon ni identifiant nu dans la phrase : {0}", c.Message);
            c.Message.Should().EndWith(".", "une phrase : {0}", c.Message);
            c.Advice.Should().NotBeNullOrWhiteSpace("un conseil par conflit : {0}", c.Message);
            c.Detail.Should().NotBeNullOrWhiteSpace("le detail technique existe, a part : {0}", c.Message);
            ScheduleConflictText.Label(c.Kind, c.Severity).Should().NotBeNullOrWhiteSpace();
        }
        // Heure locale de la station (Paris = UTC+2 le 21/09) : la grille vide est datee « lundi 21/09 à 15 h », pas 13 h.
        conflicts.Single(c => c.Kind == ScheduleConflictKind.NoClock).Message.Should().Be("La grille n'a pas d'horloge pour le lundi 21/09 à 15 h : rien ne peut être programmé.");
        // Trou avant le repere souple de 16:30:00 (14:30 UTC), en heure locale, avec la duree du silence.
        var gap = conflicts.Single(c => c.Kind == ScheduleConflictKind.MarkerGap);
        gap.Message.Should().StartWith("Rien n'est prévu pendant 29:52 avant le repère souple de 16:30:00 : silence à l'antenne");
        gap.Advice.Should().Contain("remplissage");
        gap.Detail.Should().Contain("trou 29:52").And.Contain("tolérance 30 s");
        // Source vide : la source est nommee, le conseil renvoie a l'onglet HORLOGES.
        var empty = conflicts.Single(c => c.Kind == ScheduleConflictKind.EmptySource);
        empty.Message.Should().Be("Le remplissage (créneau 3) tire dans la catégorie n° 42, qui ne contient aucun titre actif : rien n'a été programmé.");
        empty.Advice.Should().Contain("HORLOGES");
        // Heure courte : la cible et le manque en m:ss, la consequence a l'antenne.
        conflicts.First(c => c.Kind == ScheduleConflictKind.HourUnderrun).Message.Should().MatchRegex(@"^Il manque \d+:\d\d pour arriver à 60:00 : l'heure suivante partira en avance");
        // Regles : la phrase nomme le titre et dit la regle en mots ; le detail garde palier, penalites et fenetres.
        var relaxed = conflicts.Where(c => c.Kind == ScheduleConflictKind.RuleRelaxed).ToList();
        relaxed.Should().NotBeEmpty();
        relaxed.Should().OnlyContain(c => c.Message.Contains("même artiste") || c.Message.Contains("même titre") || c.Message.Contains("même fichier") || c.Message.Contains("même album") || c.Message.Contains("lents"));
        relaxed.Should().OnlyContain(c => c.Detail!.Contains("palier") && c.Detail.Contains("pénalité") && c.Detail.Contains("éligible"));
        relaxed.Where(c => c.Severity == ConflictSeverity.Warning).Should().NotBeEmpty().And.OnlyContain(c => c.Message.Contains(" pour trouver un titre — "));
        relaxed.Where(c => c.Severity == ConflictSeverity.Error).Should().NotBeEmpty().And.OnlyContain(c => c.Message.StartsWith("Aucun titre ne respectait les règles : ") && c.Message.Contains(" passe alors que "));
        relaxed.Should().Contain(c => c.Message == "Solo - Un : séparations réduites : titre de moitié, artiste au quart pour trouver un titre — même artiste il y a 20 min (minimum 1 h)."
                                   || c.Message == "Solo - Deux : séparations réduites : titre de moitié, artiste au quart pour trouver un titre — même artiste il y a 20 min (minimum 1 h).");
        relaxed.Should().Contain(c => c.Message == "Aucun titre ne respectait les règles : Solo - Un passe alors que même artiste il y a 5 min (minimum 1 h) (aucun des 2 titres disponibles ne convenait)."
                                   || c.Message == "Aucun titre ne respectait les règles : Solo - Deux passe alors que même artiste il y a 5 min (minimum 1 h) (aucun des 2 titres disponibles ne convenait).");
    }

    [Fact]
    public void Line_note_is_the_short_readable_form_of_the_relaxed_rule()
    {
        var lib = Library(6, artists: 2);
        lib.Add(Cand(JingleId, "", "Jingle", seconds: 8, category: 3, kind: ItemKind.Jingle));
        var plan = new LogGenerator(Context(lib)).GenerateHour(T0, StandardClock(JingleId, Src()));
        var notes = plan.Entries.Where(e => e.Note is not null).Select(e => e.Note!).ToList();
        notes.Should().NotBeEmpty();
        notes.Should().OnlyContain(n => n.StartsWith("séparation") || n.StartsWith("séparations") || n.StartsWith("règles ignorées : ") || n.StartsWith("deux titres lents") || n.StartsWith("écart accepté : "));
        notes.Should().OnlyContain(n => n.Contains("même ") || n.Contains("lents") || n.Contains("plafond"));
        notes.Should().NotContain(n => n.Contains("pénalité") || n.Contains("fenêtre") || n.Contains("½") || n.Contains("palier"), "les chiffres restent dans le detail du conflit, pas dans la colonne note");
    }

    [Fact]
    public void Marker_and_hour_conflicts_are_written_in_station_local_time()
    {
        var hour = T0; // 10:00 UTC = 12:00 Paris
        var entries = new List<PlannedEntry>
        {
            PlannedEntry.From(Cand(1, "A", "Long", seconds: 25 * 60)),
            PlannedEntry.From(Cand(2, "B", "Fixe", seconds: 60)),
            PlannedEntry.From(Cand(3, "C", "Court", seconds: 60)),
            PlannedEntry.From(Cand(4, "D", "Souple", seconds: 60)),
            PlannedEntry.From(Cand(5, "E", "Final", seconds: 30 * 60)),
        };
        entries[1].Timing = EntryTiming.Hard; entries[1].FixedTimeUtc = hour.AddMinutes(20);
        entries[3].Timing = EntryTiming.Soft; entries[3].FixedTimeUtc = hour.AddMinutes(40);
        var conflicts = new List<ScheduleConflictDto>();
        HourTiming.Apply(hour, entries, TimeSpan.FromSeconds(30), conflicts, HourTiming.HourMs, Paris);

        conflicts.Single(c => c.Kind == ScheduleConflictKind.MarkerOverrun).Message.Should().Be("A - Long déborde de 5:00 sur le repère fixe de 12:20:00 : il sera coupé en fondu.");
        conflicts.Single(c => c.Kind == ScheduleConflictKind.MarkerGap).Message.Should().Be("Rien n'est prévu pendant 18:00 avant le repère souple de 12:40:00 : silence à l'antenne si le repère attend son heure.");
        conflicts.Single(c => c.Kind == ScheduleConflictKind.HourOverrun).Message.Should().Be("L'heure planifiée dépasse 60:00 de 11:00 : le dernier titre sera coupé par le repère de l'heure suivante ou la décalera.");
        conflicts.Should().OnlyContain(c => !c.Message.Contains("UTC") && !string.IsNullOrEmpty(c.Advice) && c.Detail!.Contains("tolérance 30 s"));
        conflicts.Single(c => c.Kind == ScheduleConflictKind.HourOverrun).Detail.Should().Be("planifié 1:11:00 · cible 60:00 · écart +11:00 · tolérance 30 s");

        // Écran de 80 s trop court : le libelle du catalogue devient « Écran incomplet » (avertissement), la phrase parle de l'ecran.
        var screen = new List<ScheduleConflictDto>();
        HourTiming.Apply(hour, new List<PlannedEntry> { PlannedEntry.From(Cand(6, "", "Spot", seconds: 20)) }, TimeSpan.FromSeconds(2), screen, 80_000, Paris);
        var under = screen.Single(c => c.Kind == ScheduleConflictKind.HourUnderrun);
        under.Severity.Should().Be(ConflictSeverity.Warning);
        under.Message.Should().Be("Il manque 1:00 pour arriver à la durée cible de l'écran (1:20) : l'antenne reprendra plus tôt que prévu.");
        ScheduleConflictText.Label(under.Kind, under.Severity).Should().Be("Écran incomplet");
    }

    // ------------------------------------------------------------------ duree d'antenne effective (complement ADR-0011 du 2026-09-29)

    [Theory]
    [InlineData("MUSIQUE")]
    [InlineData("JOURNEE")]
    [InlineData("ELECTRO")]
    [InlineData("HABILLAGE")]
    public void Fill_ends_every_hour_between_five_seconds_short_and_ten_seconds_long_without_relaxing_rules(string clockName)
    {
        // Station realiste (marqueurs varies, jingles « sur intro », titres electro de 6 a 10 min), trois jours d'heures d'affilee.
        var gen = new LogGenerator(AirHourScenario.Context());
        var clock = AirHourScenario.ByName(clockName);
        var deltas = Enumerable.Range(0, 72).Select(h => gen.GenerateHour(AirHourScenario.H0.AddHours(h), clock)).Select(p => (p.DeltaMs, Relaxed: p.Conflicts.Count(c => c.Kind == ScheduleConflictKind.RuleRelaxed && c.Severity != ConflictSeverity.Info))).ToList();
        deltas.Should().OnlyContain(d => d.DeltaMs >= -LogGenerator.FillEarlyMs && d.DeltaMs <= LogGenerator.FillLateMs, "l'heure finit dans la fenetre du top, mesuree au temps d'antenne effectif");
        deltas.Sum(d => d.Relaxed).Should().Be(0, "viser la fin de l'heure ne se paie pas en regles de rotation");
        deltas.Average(d => d.DeltaMs).Should().BePositive("mieux vaut finir un peu long (coupe en fondu par le top) que court (bouche-trou)");
    }

    [Fact]
    public void Fill_measures_songs_to_their_segue_not_to_their_cue_out()
    {
        // Titres de 3:20 dont le suivant part 12 s avant la fin : l'heure est remplie au segue (sinon 18 titres × 12 s = 3:36 de trou).
        var lib = Enumerable.Range(1, 200).Select(i =>
        {
            int dur = 180_000 + (i * 997) % 40_000;
            var c = Cand(i, $"Artiste {i % 50}", $"Titre {i}", dur / 1000);
            var cues = new CuePointsDto(0, dur, null, null, dur - 12_000, null, null, 0);
            return new Candidate
            {
                Id = c.Id,
                Kind = c.Kind,
                Title = c.Title,
                Artist = c.Artist,
                TitleKey = c.TitleKey,
                ArtistKey = c.ArtistKey,
                AlbumKey = c.AlbumKey,
                FilePath = c.FilePath,
                DurationMs = dur,
                Cues = cues,
                AirLengthMs = Candidate.AirLength(c.Kind, c.FilePath, cues, dur),
                CategoryId = 1
            };
        }).ToList();
        var plan = new LogGenerator(Context(lib)).GenerateHour(T0, Clock("F", Marker(0, 0, 1), Fill(1, Src())));
        plan.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs);
        plan.Entries.Should().OnlyContain(e => e.AirLengthMs == e.Cues.SegueMs - e.Cues.CueInMs);
        plan.Entries.Sum(e => (long)e.Cues.CueOutMs!.Value).Should().BeGreaterThan(HourTiming.HourMs + 150_000L, "la duree des fichiers deborde largement : seul le segue compte");
    }

    [Fact]
    public void Fill_leaves_room_for_the_fixed_items_that_close_the_hour()
    {
        var lib = LibraryWithJingle();
        var clock = Clock("FIN", Marker(0, 0, 1), Item(1, JingleId, "Top"), Fill(2, Src()), Item(3, JingleId, "Jingle de fin"));
        var gen = new LogGenerator(Context(lib));
        for (int h = 0; h < 12; h++)
        {
            var plan = gen.GenerateHour(T0.AddHours(h), clock);
            plan.Entries[^1].MediaItemId.Should().Be(JingleId, "le jingle de fin ferme l'heure");
            plan.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs, "le remplissage s'arrete assez tot pour que le jingle finisse au top");
        }
    }

    [Fact]
    public void Hour_timing_and_backtiming_use_the_same_air_time_rule()
    {
        var hour = T0;
        var entries = new List<PlannedEntry>
        {
            PlannedEntry.From(Cand(1, "A", "Premier", seconds: 200)),
            PlannedEntry.From(Cand(2, "B", "Souple", seconds: 60)),
            PlannedEntry.From(Cand(3, "C", "Commande", seconds: 30, kind: ItemKind.Command)),
            PlannedEntry.From(Cand(4, "D", "Fixe", seconds: 60)),
        };
        entries[1].Timing = EntryTiming.Soft; entries[1].FixedTimeUtc = hour.AddSeconds(230);
        entries[3].Timing = EntryTiming.Hard; entries[3].FixedTimeUtc = hour.AddSeconds(300);
        HourTiming.Apply(hour, entries, TimeSpan.FromSeconds(30), new List<ScheduleConflictDto>());

        var playlist = entries.Select((e, i) => new PlaylistEntry { Id = i + 1, Kind = e.Kind, Title = e.Title, FilePath = e.FilePath, DurationMs = e.DurationMs, Cues = e.Cues, Timing = e.Timing, FixedTimeUtc = e.FixedTimeUtc }).ToList();
        Backtiming.Compute(playlist, hour, null);
        playlist.Select(p => p.ScheduledAtUtc).Should().Equal(entries.Select(e => (DateTime?)e.ScheduledAtUtc));
        entries.Select(e => e.ScheduledAtUtc).Should().Equal(hour, hour.AddSeconds(230), hour.AddSeconds(290), hour.AddSeconds(300));
        entries[2].AirLengthMs.Should().Be(0, "une commande ne prend pas l'antenne");
    }
}
