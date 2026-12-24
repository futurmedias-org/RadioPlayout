using FluentAssertions;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Xunit;
using Xunit.Abstractions;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Heure complete, ecrans compris (complement ADR-0011 du 2026-09-30) : une heure principale dans laquelle les evenements inserent deux
/// ecrans (95 s a :15, 80 s a :45) est remplie a 60:00 moins les ecrans (≈ 57:05) et fait 60:00 au total a −5 s / +10 s ; rejouee par le
/// vrai moteur avec les ecrans inseres comme l'action InsertList les insere, le top suivant part a HH:00:00 sans titre coupe de plus de
/// 10 s ni trou de plus de 5 s. Sans ecran, l'heure fait 60:00. Placement des ecrans dans la projection, calcul des ecrans d'une heure.
/// </summary>
public sealed class HourCompleteTests
{
    private readonly ITestOutputHelper _out;
    public HourCompleteTests(ITestOutputHelper output) => _out = output;

    private const int Pub15Ms = 95_000, Pub45Ms = 80_000;

    private static IReadOnlyList<ScreenBreak> TwoScreens() => new[]
    {
        new ScreenBreak(1, "PUB15", "Écran pub H15", 15 * 60_000, Pub15Ms),
        new ScreenBreak(2, "PUB45", "Écran pub H45", 45 * 60_000, Pub45Ms),
    };

    [Theory]
    [InlineData("MUSIQUE")]
    [InlineData("JOURNEE")]
    [InlineData("ELECTRO")]
    [InlineData("HABILLAGE")]
    public void Main_hour_reserves_the_screens_and_totals_sixty_minutes_within_the_window(string clockName)
    {
        foreach (int seed in new[] { 11, 23, 37 })
        {
            var gen = new LogGenerator(AirHourScenario.Context(seed));
            var withScreens = gen.GenerateHour(AirHourScenario.H0, AirHourScenario.ByName(clockName), screens: TwoScreens());
            var without = gen.GenerateHour(AirHourScenario.H0.AddHours(1), AirHourScenario.ByName(clockName));
            int content = withScreens.PlannedMs - withScreens.ScreensMs;
            _out.WriteLine($"{clockName} graine {seed} : avec ecrans {HourTiming.Fmt(TimeSpan.FromMilliseconds(withScreens.PlannedMs))} dont principale {HourTiming.Fmt(TimeSpan.FromMilliseconds(content))} ; sans ecran {HourTiming.Fmt(TimeSpan.FromMilliseconds(without.PlannedMs))}");

            withScreens.ScreensMs.Should().Be(Pub15Ms + Pub45Ms);
            content.Should().BeInRange(3_425_000 - LogGenerator.FillEarlyMs, 3_425_000 + LogGenerator.FillLateMs, "la principale fait ≈ 57:05 : 60:00 moins 1:35 et 1:20 d'ecrans");
            withScreens.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs, "60:00 au total, ecrans compris, a −5 s / +10 s");
            withScreens.PlannedMs.Should().Be(HourTiming.HourMs + withScreens.DeltaMs);
            withScreens.Conflicts.Should().NotContain(c => c.Kind == ScheduleConflictKind.HourUnderrun || c.Kind == ScheduleConflictKind.HourOverrun);

            without.ScreensMs.Should().Be(0);
            without.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs, "sans ecran, l'heure fait 60:00");
        }
    }

    [Fact]
    public void Screen_list_generation_ignores_reservations()
    {
        // Un ecran (liste separee avec duree cible) ne reserve rien : les ecrans ne s'inserent que dans la liste principale.
        var gen = new LogGenerator(AirHourScenario.Context());
        var plan = gen.GenerateHour(AirHourScenario.H0, Clock("PUB", Fill(0, Src(category: AirHourScenario.Jingles))), null, 7, 60_000, TwoScreens());
        plan.ScreensMs.Should().Be(0);
        plan.PlannedMs.Should().BeInRange(55_000, 70_000);
    }

    // ------------------------------------------------------------------ projection : place des ecrans

    private static List<PlannedEntry> Lines(int count, int ms)
    {
        var cues = new CuePointsDto(0, ms, null, null, null, null, null, 0);
        return Enumerable.Range(0, count).Select(i => new PlannedEntry { Kind = ItemKind.Music, Title = $"T{i}", FilePath = $"/m/{i}", DurationMs = ms, Cues = cues, AirLengthMs = ms }).ToList();
    }

    [Theory]
    [InlineData(ScreenPlacement.AfterNext, 7, 21 * 60_000)]    // part a 16:00 pendant la ligne 5 (15:00-18:00) : apres la ligne 6
    [InlineData(ScreenPlacement.AfterCurrent, 6, 18 * 60_000)] // position Top : juste apres la ligne 5
    public void Projection_places_the_screen_where_InsertList_puts_it(ScreenPlacement placement, int firstShifted, int naturalStartMs)
    {
        var lines = Lines(21, 180_000);
        var conflicts = new List<ScheduleConflictDto>();
        var (planned, delta) = HourTiming.Apply(T0, lines, TimeSpan.FromSeconds(30), conflicts, screens: new[] { new ScreenBreak(1, "PUB15", "Écran", 16 * 60_000, Pub15Ms, placement) });
        lines[firstShifted - 1].ScheduledAtUtc.Should().Be(T0.AddMilliseconds(naturalStartMs - 180_000), "la ligne avant l'ecran n'a pas bouge");
        lines[firstShifted].ScheduledAtUtc.Should().Be(T0.AddMilliseconds(naturalStartMs + Pub15Ms), "l'ecran passe juste avant");
        planned.Should().Be(21 * 180_000 + Pub15Ms);
        delta.Should().Be(planned - HourTiming.HourMs);
        conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.HourOverrun).Which.Message.Should().Contain("écrans compris");
    }

    [Fact]
    public void Projection_starts_a_hard_screen_at_its_time_and_counts_leftover_screens_before_the_top()
    {
        var lines = Lines(19, 180_000); // 57:00 de lignes
        var conflicts = new List<ScheduleConflictDto>();
        var (planned, _) = HourTiming.Apply(T0, lines, TimeSpan.FromSeconds(30), conflicts, screens: new[]
        {
            new ScreenBreak(1, "PUB15", "Écran", 16 * 60_000, 60_000, ScreenPlacement.AtTime),
            new ScreenBreak(2, "PUB59", "Écran de fin", 59 * 60_000, 30_000),
        });
        // La ligne 5 (15:00) est coupee a 16:00, l'ecran joue 16:00-17:00, la ligne 6 part a 17:00.
        lines[6].ScheduledAtUtc.Should().Be(T0.AddMinutes(17));
        // L'ecran de 59:00 part apres la derniere ligne (il n'a pas trouve sa place avant) et compte dans l'heure.
        planned.Should().Be((int)(lines[^1].ScheduledAtUtc - T0).TotalMilliseconds + 180_000 + 30_000);
        lines[^1].ScheduledAtUtc.Should().Be(T0.AddMinutes(17 + 12 * 3), "lignes 6 a 18 enchainees depuis 17:00");
    }

    // ------------------------------------------------------------------ ecrans d'une heure : l'evenement fait foi

    private static readonly DateTime H = T0; // lundi 21/09 12:00 Paris

    private static ScreenInsertion Hourly(string code, int minute, EntryTiming timing = EntryTiming.Normal, int offset = 0, int lead = 0, InsertPosition position = InsertPosition.Next)
        => new(code, EventSchedule.Hourly(minute.ToString(System.Globalization.CultureInfo.InvariantCulture), leadSeconds: lead), position, timing, offset, "Écran " + code);

    [Fact]
    public void Planner_takes_planned_screen_hours_then_list_targets_and_flags_screens_nothing_inserts()
    {
        var hours = new[] { H, H.AddHours(1), H.AddHours(2) };
        var lists = new[] { new ScreenList(1, "PUB15", "Écran pub H15", 95_000), new ScreenList(2, "PUB45", "Écran pub H45", 80_000), new ScreenList(3, "ORPHELIN", "Écran sans événement", 60_000) };
        var insertions = new[] { Hourly("pub15", 15, lead: 5), Hourly("PUB45", 45) };
        var planned = new Dictionary<(int, DateTime), (int, int)>
        {
            [(1, H)] = (97_000, 5),              // ecran genere : sa duree planifiee
            [(1, H.AddHours(1))] = (0, 0),        // ecran genere vide : rien d'insere
            [(3, H)] = (60_000, 3),               // planifie, mais aucun evenement ne l'insere
        };
        var plan = ScreenPlanner.Plan(hours, Paris, lists, insertions, planned, (list, hour) => hour != H.AddHours(2) || list != 2);

        var first = plan.For(H);
        first.Select(s => (s.Code, s.OffsetMs, s.LengthMs, s.Estimated)).Should().Equal(("PUB15", 15 * 60_000 - 5_000, 97_000, false), ("PUB45", 45 * 60_000, 80_000, true));
        plan.For(H.AddHours(1)).Select(s => s.Code).Should().Equal(new[] { "PUB45" }, "l'ecran vide ne reserve rien");
        plan.For(H.AddHours(2)).Select(s => (s.Code, s.LengthMs)).Should().Equal(new[] { ("PUB15", 95_000) }, "PUB45 n'a pas d'horloge a cette heure : rien a inserer");
        plan.NotInserted.Keys.Should().Equal(H);
        var conflict = plan.Conflicts(H, Paris).Should().ContainSingle().Subject;
        conflict.Kind.Should().Be(ScheduleConflictKind.ScreenNotInserted);
        conflict.Severity.Should().Be(ConflictSeverity.Warning);
        conflict.Message.Should().Contain("Écran sans événement").And.Contain("12 h").And.NotContain("UTC");
    }

    [Fact]
    public void Planner_reads_hard_insertions_and_named_lists_and_ignores_disabled_events()
    {
        var named = new Dictionary<string, ActionList>(StringComparer.OrdinalIgnoreCase) { ["ecrans"] = ActionList.ParseText("InsertList list=PUB45; PlayNext") };
        var events = new[]
        {
            new ScheduledEvent { Name = "Top", Schedule = EventSchedule.Hourly("0"), Actions = ActionList.ParseText("InsertList list=PUB15 timing=Hard offset=900") },
            new ScheduledEvent { Name = "Liste", Schedule = EventSchedule.Hourly("40"), Actions = ActionList.ParseText("RunList name=ecrans") },
            new ScheduledEvent { Name = "Coupe", IsEnabled = false, Schedule = EventSchedule.Hourly("50"), Actions = ActionList.ParseText("InsertList list=PUB50") },
        };
        var insertions = ScreenPlanner.FromEvents(events, named);
        insertions.Select(i => i.ListCode).Should().Equal("PUB15", "PUB45");
        var lists = new[] { new ScreenList(1, "PUB15", "H15", 95_000), new ScreenList(2, "PUB45", "H45", 80_000), new ScreenList(3, "PUB50", "H50", 30_000) };
        var plan = ScreenPlanner.Plan(new[] { H }, Paris, lists, insertions, new Dictionary<(int, DateTime), (int, int)>(), (_, _) => true);
        plan.For(H).Select(s => (s.Code, s.OffsetMs, s.Placement)).Should().Equal(("PUB15", 15 * 60_000, ScreenPlacement.AtTime), ("PUB45", 40 * 60_000, ScreenPlacement.AfterNext));
    }

    // ------------------------------------------------------------------ rejeu d'antenne : ecrans inseres a :15 et :45

    /// <summary>Lignes d'un ecran comme InsertList les pose : ouverture, spots, comblage, fermeture (sans segue : chaque ligne dure jusqu'a son cue-out).</summary>
    private static List<PlaylistEntry> Screen(string code, params int[] ms) => ms.Select((d, i) => new PlaylistEntry
    {
        Kind = i == 0 || i == ms.Length - 1 ? ItemKind.Jingle : ItemKind.Ad,
        Title = $"{code} {i + 1}",
        Artist = "",
        FilePath = $"sim:{d}",
        DurationMs = d,
        Cues = new CuePointsDto(0, d, null, null, null, null, null, 0),
        FadeOutMs = 0,
        Note = code,
    }).ToList();

    /// <summary>Insertion d'un ecran par l'action InsertList (position Next) : apres le premier element en attente, comme ServerActionHost.</summary>
    private static List<PlaylistEntry> InsertList(Playlist playlist, List<PlaylistEntry> lines)
    {
        int at = playlist.With(list => { int first = list.FindIndex(e => e.IsPending); return first < 0 ? list.Count : first + 1; });
        return lines.Select(l => playlist.Insert(at++, l)).ToList();
    }

    private static PlaylistEntry Line(string title, int durMs, int? segueMs = null, int fadeMs = 0, ItemKind kind = ItemKind.Music) => new()
    {
        Kind = kind,
        Title = title,
        Artist = "sim",
        FilePath = $"sim:{durMs}",
        DurationMs = durMs,
        Cues = new CuePointsDto(0, durMs, null, null, segueMs, null, fadeMs, 0),
        FadeOutMs = fadeMs,
        Origin = EntryOrigin.Log,
    };

    [Fact]
    public void A_screen_inserted_in_front_of_preloaded_lines_takes_a_player_and_starts_on_the_segue()
    {
        // Titre en fondu de 4 s, jingle « sur intro » (le suivant part 0,5 s apres lui), « Suite » deja prechargee dans le troisieme player.
        // L'ecran insere a 10 s (InsertList, position Next : apres le jingle) doit partir au segue du jingle ; il attendait la fin du fondu
        // du titre (3,5 s de retard), faute de player libre.
        var h0 = AirHourScenario.H0;
        using var sim = new AirSimulation(h0);
        sim.Playlist.Append(Line("Titre", 30_000, segueMs: 26_000, fadeMs: 4_000));
        var jingle = sim.Playlist.Append(Line("Jingle", 4_000, segueMs: 500, kind: ItemKind.Jingle));
        var after = sim.Playlist.Append(Line("Suite", 60_000));
        sim.Playlist.Append(Line("Encore", 60_000));
        List<PlaylistEntry>? screen = null;
        sim.BeforeStep = s => { if (screen is null && s.Now >= h0.AddSeconds(10)) screen = InsertList(s.Playlist, Screen("PUB15", 5_000, 24_000, 3_000)); };
        sim.Engine.PlayNext();
        sim.RunUntil(h0.AddSeconds(60));

        sim.StartOf(jingle.Id).Should().BeCloseTo(h0.AddMilliseconds(26_000), TimeSpan.FromMilliseconds(50));
        sim.StartOf(screen![0].Id).Should().BeCloseTo(h0.AddMilliseconds(26_500), TimeSpan.FromMilliseconds(50), "l'ecran part au segue du jingle, pas a la fin du fondu du titre");
        sim.StartOf(after.Id).Should().BeCloseTo(h0.AddMilliseconds(26_500 + 32_000), TimeSpan.FromMilliseconds(50), "« Suite » a rendu son player puis repart apres l'ecran, a l'heure");
    }

    [Theory]
    [InlineData("JOURNEE", 11)]
    [InlineData("MUSIQUE", 23)]
    [InlineData("HABILLAGE", 37)]
    public void On_air_the_two_screens_fit_and_the_next_top_starts_on_the_hour(string clockName, int seed)
    {
        var pub15 = Screen("PUB15", 1_000, 24_000, 3_000, 31_000, 30_000, 3_000, 3_000);   // 95 s
        var pub45 = Screen("PUB45", 1_000, 24_000, 3_000, 31_000, 18_000, 3_000);          // 80 s
        int Len(List<PlaylistEntry> s) => s.Sum(e => AirTime.LineMs(e.Kind, e.FilePath, e.Cues, e.DurationMs));
        Len(pub15).Should().Be(Pub15Ms);
        Len(pub45).Should().Be(Pub45Ms);
        var screens = new[] { new ScreenBreak(1, "PUB15", "H15", 15 * 60_000, Len(pub15)), new ScreenBreak(2, "PUB45", "H45", 45 * 60_000, Len(pub45)) };

        var gen = new LogGenerator(AirHourScenario.Context(seed));
        var h0 = AirHourScenario.H0;
        var top = h0.AddHours(1);
        var plan = gen.GenerateHour(h0, AirHourScenario.ByName(clockName), screens: screens);
        var next = gen.GenerateHour(top, AirHourScenario.ByName(clockName), screens: screens);

        using var sim = new AirSimulation(h0);
        var lines = sim.Playlist.InsertHour(h0, AirHourScenario.ToPlaylist(plan));
        long topLine = 0;
        TimeSpan? endOffset = null;
        DateTime? idleSince = null;
        bool loaded = false, in15 = false, in45 = false;
        var aired = new List<PlaylistEntry>();
        sim.BeforeStep = s =>
        {
            // Evenements d'ecran a :15 et :45 (action InsertList, position Next), heure suivante chargee a H:45 comme le chargeur.
            if (!in15 && s.Now >= h0.AddMinutes(15)) { in15 = true; aired.AddRange(InsertList(s.Playlist, pub15)); }
            if (!in45 && s.Now >= h0.AddMinutes(45)) { in45 = true; aired.AddRange(InsertList(s.Playlist, pub45)); }
            if (!loaded && s.Now >= top.AddMinutes(-15)) { loaded = true; topLine = s.Playlist.InsertHour(top, AirHourScenario.ToPlaylist(next))[0].Id; }
            bool idle = s.Engine.Current is null || s.Engine.CurrentRemaining == TimeSpan.Zero;
            idleSince = idle ? idleSince ?? s.Now : null;
            if (s.Now == top)
            {
                // Au top : trou (rien a enchainer depuis) ou reste de l'heure (ligne en cours + lignes en attente devant le top), ecrans compris.
                var leftover = s.Playlist.With(list => list.TakeWhile(e => e.Id != topLine).Where(e => e.IsPending).Sum(e => e.AirLength.TotalMilliseconds));
                endOffset = idleSince is { } since ? since - s.Now : s.Engine.CurrentRemaining + TimeSpan.FromMilliseconds(leftover);
            }
        };
        sim.Engine.PlayNext();
        sim.RunUntil(top.AddSeconds(20));

        var real = endOffset!.Value;
        var planned = TimeSpan.FromMilliseconds(plan.DeltaMs);
        var topStart = sim.StartOf(topLine);
        var worst = lines.Zip(plan.Entries).Select(x => (Line: x.First, Drift: (sim.StartOf(x.First.Id) ?? DateTime.MaxValue) - x.Second.ScheduledAtUtc)).MaxBy(x => x.Drift.Duration());
        _out.WriteLine($"{clockName} : principale {HourTiming.Fmt(TimeSpan.FromMilliseconds(plan.PlannedMs - plan.ScreensMs))} + ecrans {HourTiming.Fmt(TimeSpan.FromMilliseconds(plan.ScreensMs))}, plan {planned.TotalSeconds:+0.0;-0.0} s, fin reelle {real.TotalSeconds:+0.0;-0.0} s, top a +{(topStart - top)?.TotalMilliseconds:0} ms, pire depart {worst.Drift.TotalMilliseconds:0} ms ({worst.Line.Title})");

        foreach (var e in aired.Concat(lines).OrderBy(e => sim.StartOf(e.Id) ?? DateTime.MaxValue)) _out.WriteLine($"  {sim.StartOf(e.Id):HH:mm:ss.fff} {e.Kind,-6} {e.Title} ({e.AirLength.TotalSeconds:0.0} s) plan {plan.Entries.ElementAtOrDefault(lines.ToList().IndexOf(e))?.ScheduledAtUtc:HH:mm:ss.fff}");
        aired.Should().HaveCount(13).And.OnlyContain(e => sim.StartOf(e.Id) != null, "les deux ecrans sont passes dans l'heure");
        real.Should().BeGreaterThanOrEqualTo(TimeSpan.FromSeconds(-5), "jamais plus de 5 s de trou avant le top");
        real.Should().BeLessThanOrEqualTo(TimeSpan.FromSeconds(10), "au plus 10 s coupees en fondu par le top");
        real.Should().BeCloseTo(planned, TimeSpan.FromSeconds(1), "la projection place les ecrans ou l'antenne les joue : la fin reelle est celle du plan");
        worst.Drift.Duration().Should().BeLessThan(TimeSpan.FromSeconds(1), $"chaque ligne de l'heure part a son heure projetee, ecrans compris ({worst.Line.Title})");
        topStart.Should().NotBeNull();
        (topStart!.Value - top).Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top part a HH:00:00");
    }
}
