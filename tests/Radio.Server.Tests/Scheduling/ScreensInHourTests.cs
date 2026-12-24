using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Ecrans dans l'heure (complement ADR-0011 du 2026-09-30, retour : « je n'ai pas les écrans pubs H15 et H45 ») : un creneau « Écran (liste
/// séparée) » recopie les lignes de l'heure de l'ecran a sa place dans l'heure principale, comme l'AllFromSubPlaylist de mAirList. Lignes a la
/// bonne place et marquees de leur liste, total 60:00 a −5 s / +10 s ecrans compris, ecran a heure fixe parti a 15:00 pile (le bloc d'avant
/// vise 15:00), ecran enchaine derriere le bloc musical, ecran absent ecrit sans reservation perdue, ecran pub vide sans repere orphelin,
/// heure d'un creneau donnee a son premier element seulement ; rejeu moteur : l'ecran part a 15:00 et le top suivant a HH:00:00.
/// </summary>
public sealed class ScreensInHourTests
{
    private readonly ITestOutputHelper _out;
    public ScreensInHourTests(ITestOutputHelper output) => _out = output;

    private const int Pub15 = 1, Pub45 = 2;
    private static readonly DateTime H0 = AirHourScenario.H0;

    private static ClockSlot Screen(int pos, int listId, int timing = 0, int offsetMs = 0, string? label = null)
        => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.ListInsert, LogListId = listId, Timing = timing, OffsetMs = offsetMs, Label = label };

    private static ClockSlot BlockFill(int pos, int? untilMs = null, string? label = null)
        => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.Fill, Source = new PickSource(), MusicTemplateId = 2, FillUntilMs = untilMs, Label = label };

    /// <summary>
    /// L'horloge « FLUX - General sans info » du staging une fois convertie : top, bloc 1 jusqu'a 14:30, Ecran PUB15 a 15:00 (heure fixe),
    /// jingle, bloc 2 jusqu'a 44:20, Ecran PUB45 a 45:00 (heure fixe), jingle, bloc 3 jusqu'a la fin, repere de fin d'heure.
    /// </summary>
    private static Clock StagingClock(int timing = 1) => Clock("FLUX_GENERAL_SANS_INFO",
        Pick(0, Src(category: AirHourScenario.Tops), "TOP HORAIRE AUTO"), BlockFill(1, 870_000, "Bloc 1"),
        Screen(2, Pub15, timing, timing == 0 ? 0 : 900_000, "Ecran pub H15"), Pick(3, Src(category: AirHourScenario.Jingles), "JINGLE COURTS"),
        BlockFill(4, 2_660_000, "Bloc 2"), Screen(5, Pub45, timing, timing == 0 ? 0 : 2_700_000, "Ecran pub H45"), Pick(6, Src(category: AirHourScenario.Jingles), "JINGLE COURTS"),
        BlockFill(7, null, "Bloc 3 (fin d'heure)"), Marker(8, 3_600_000, 1));

    /// <summary>Lignes d'un ecran telles que la liste separee les a generees : ouverture, spots, comblage, fermeture (sans segue).</summary>
    private static List<PlannedEntry> ScreenLines(string code, params int[] ms) => ms.Select((d, i) => new PlannedEntry
    {
        MediaItemId = 9000 + i,
        Kind = i == 0 || i == ms.Length - 1 ? ItemKind.Jingle : ItemKind.Ad,
        Title = $"{code} {i + 1}",
        Artist = "",
        FilePath = $"sim:{d}",
        DurationMs = d,
        Cues = new CuePointsDto(0, d, null, null, null, null, null, 0),
        FadeOutMs = 0,
        AirLengthMs = d,
        SourceLabel = i == 0 ? "DECRO PUB BIP" : i == ms.Length - 1 ? "RACCRO PUB BIP" : "PUB · spot",
    }).ToList();

    private static readonly int[] Pub15Ms = { 1_000, 24_000, 3_000, 31_000, 30_000, 3_000, 3_000 };  // 95 s
    private static readonly int[] Pub45Ms = { 1_000, 24_000, 3_000, 31_000, 18_000, 3_000 };          // 80 s

    private static Dictionary<(int, DateTime), ScreenHour> ScreenHours(params DateTime[] hours)
    {
        var map = new Dictionary<(int, DateTime), ScreenHour>();
        foreach (var h in hours)
        {
            map[(Pub15, h)] = new ScreenHour(Pub15, "PUB15", "Ecran pub H15", ScreenLines("PUB15", Pub15Ms));
            map[(Pub45, h)] = new ScreenHour(Pub45, "PUB45", "Ecran pub H45", ScreenLines("PUB45", Pub45Ms));
        }
        return map;
    }

    private static GenerationContext Context(int seed, IReadOnlyDictionary<(int, DateTime), ScreenHour>? screens = null, IReadOnlyList<CampaignBooking>? campaigns = null)
    {
        var baseCtx = AirHourScenario.Context(seed);
        return new GenerationContext
        {
            Catalog = baseCtx.Catalog,
            History = baseCtx.History,
            Rules = baseCtx.Rules,
            CategoryRules = baseCtx.CategoryRules,
            Templates = baseCtx.Templates,
            TimeZone = baseCtx.TimeZone,
            Rng = baseCtx.Rng,
            ScreenHours = screens ?? new Dictionary<(int, DateTime), ScreenHour>(),
            Campaigns = campaigns ?? Array.Empty<CampaignBooking>(),
        };
    }

    /// <summary>Reservations des evenements « Écran PUB15 / PUB45 » (toujours actifs sur le staging) : elles ne doivent pas doubler un ecran integre.</summary>
    private static IReadOnlyList<ScreenBreak> EventReservations() => new[]
    {
        new ScreenBreak(Pub15, "PUB15", "Ecran pub H15", 15 * 60_000, 95_000),
        new ScreenBreak(Pub45, "PUB45", "Ecran pub H45", 45 * 60_000, 80_000),
    };

    private static string T(DateTime utc) => utc.ToString("mm:ss.fff");

    [Theory]
    [InlineData(11)]
    [InlineData(23)]
    [InlineData(37)]
    public void Two_screen_slots_copy_the_screen_lines_in_place_and_the_hour_totals_sixty_minutes(int seed)
    {
        var gen = new LogGenerator(Context(seed, ScreenHours(H0)));
        var plan = gen.GenerateHour(H0, StagingClock(), screens: EventReservations());
        foreach (var e in plan.Entries) _out.WriteLine($"{T(e.ScheduledAtUtc)} {(e.Timing == EntryTiming.Hard ? "H" : " ")} {e.Kind,-6} {e.Title,-24} {e.AirLengthMs / 1000.0,6:0.0} s {e.ScreenName}");
        _out.WriteLine($"graine {seed} : {HourTiming.Fmt(TimeSpan.FromMilliseconds(plan.PlannedMs))} ({plan.DeltaMs / 1000.0:+0.0;-0.0} s)");

        plan.Integrated.Select(x => (x.Code, x.Lines, x.AirMs)).Should().Equal(("PUB15", 7, 95_000), ("PUB45", 6, 80_000));
        var p15 = plan.Entries.Where(e => e.ScreenListId == Pub15).ToList();
        var p45 = plan.Entries.Where(e => e.ScreenListId == Pub45).ToList();
        p15.Select(e => e.Title).Should().Equal(Enumerable.Range(1, 7).Select(i => $"PUB15 {i}"), "les lignes de l'ecran, dans l'ordre");
        p45.Select(e => e.Title).Should().Equal(Enumerable.Range(1, 6).Select(i => $"PUB45 {i}"));
        p15.Should().OnlyContain(e => e.ScreenName == "Ecran pub H15" && e.SourceLabel != null, "groupe nomme ; chaque ligne garde sa source");
        int first15 = plan.Entries.IndexOf(p15[0]), first45 = plan.Entries.IndexOf(p45[0]);
        plan.Entries.Skip(first15).Take(7).Should().OnlyContain(e => e.ScreenListId == Pub15, "un seul bloc d'un tenant");
        plan.Entries[first15 + 7].SourceLabel.Should().Be("JINGLE COURTS", "le jingle du creneau suivant vient juste apres l'ecran");
        plan.Entries.Take(first15).Should().NotContain(e => e.ScreenListId != null);

        p15[0].Timing.Should().Be(EntryTiming.Hard);
        p15[0].FixedTimeUtc.Should().Be(H0.AddMinutes(15));
        p15[0].ScheduledAtUtc.Should().Be(H0.AddMinutes(15), "l'ecran a heure fixe part a 15:00 pile");
        p15.Skip(1).Should().OnlyContain(e => e.Timing == EntryTiming.Normal, "une seule heure fixe par ecran : les lignes suivantes enchainent");
        p45[0].ScheduledAtUtc.Should().Be(H0.AddMinutes(45));
        var before15 = plan.Entries[first15 - 1];
        long end15 = (long)(before15.ScheduledAtUtc - H0).TotalMilliseconds + before15.AirLengthMs;
        end15.Should().BeInRange(900_000 - LogGenerator.FillEarlyMs, 900_000 + LogGenerator.FillLateMs, "le bloc 1 vise 15:00 (et non sa borne de 14:30) : ni trou ni coupure de plus de 10 s devant l'ecran");
        var before45 = plan.Entries[first45 - 1];
        ((long)(before45.ScheduledAtUtc - H0).TotalMilliseconds + before45.AirLengthMs).Should().BeInRange(2_700_000 - LogGenerator.FillEarlyMs, 2_700_000 + LogGenerator.FillLateMs);

        plan.ScreensMs.Should().Be(0, "les ecrans integres ne sont plus reserves : leurs evenements ne les inserent pas");
        plan.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs, "60:00 au total, lignes d'ecran comprises");
        plan.PlannedMs.Should().Be(HourTiming.HourMs + plan.DeltaMs);
        plan.Conflicts.Should().NotContain(c => c.Kind == ScheduleConflictKind.MarkerGap || c.Kind == ScheduleConflictKind.HourUnderrun || c.Kind == ScheduleConflictKind.HourOverrun);
    }

    [Fact]
    public void An_untimed_screen_slot_follows_the_music_block_like_mairlist()
    {
        var gen = new LogGenerator(Context(5, ScreenHours(H0)));
        var plan = gen.GenerateHour(H0, StagingClock(timing: 0));
        var p15 = plan.Entries.Where(e => e.ScreenListId == Pub15).ToList();
        int first = plan.Entries.IndexOf(p15[0]);
        var before = plan.Entries[first - 1];
        p15[0].Timing.Should().Be(EntryTiming.Normal, "enchaine : ni heure fixe ni repere");
        p15[0].ScheduledAtUtc.Should().Be(before.ScheduledAtUtc.AddMilliseconds(before.AirLengthMs), "l'ecran suit le dernier titre du bloc 1");
        ((p15[0].ScheduledAtUtc - H0).TotalMilliseconds).Should().BeInRange(870_000 - LogGenerator.FillEarlyMs, 870_000 + LogGenerator.FillLateMs, "le bloc 1 garde sa borne de 14:30");
        plan.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs, "60:00 au total, lignes d'ecran comprises");
        plan.Entries.Where(e => e.ScreenListId != null).Should().HaveCount(13);
    }

    [Fact]
    public void A_screen_not_generated_is_written_and_keeps_its_event_reservation()
    {
        // PUB15 genere, PUB45 absent : PUB15 integre, PUB45 passe par son evenement (reserve), un avertissement le dit.
        var screens = ScreenHours(H0);
        screens.Remove((Pub45, H0));
        var plan = new LogGenerator(Context(7, screens)).GenerateHour(H0, StagingClock(), screens: EventReservations());
        plan.Integrated.Select(x => x.Code).Should().Equal("PUB15");
        plan.Entries.Should().NotContain(e => e.ScreenListId == Pub45);
        plan.Screens.Select(s => s.Code).Should().Equal(new[] { "PUB45" }, "l'ecran non integre garde sa reservation : son evenement l'inserera");
        plan.ScreensMs.Should().Be(80_000);
        plan.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.ScreenMissing && c.Severity == ConflictSeverity.Warning && c.Message.Contains("Ecran pub H45") && c.Message.Contains("n'est pas généré"));
        plan.Entries.Should().NotContain(e => e.FixedTimeUtc == H0.AddMinutes(45), "aucune heure fixe a 45:00 sans ecran : pas de repere orphelin");
        plan.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs);

        // Heure d'ecran vide : information, pas d'avertissement.
        screens[(Pub45, H0)] = new ScreenHour(Pub45, "PUB45", "Ecran pub H45", Array.Empty<PlannedEntry>());
        var empty = new LogGenerator(Context(7, screens)).GenerateHour(H0, StagingClock());
        empty.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.ScreenMissing && c.Severity == ConflictSeverity.Info && c.Message.Contains("est vide"));
        ScheduleConflictText.Label(ScheduleConflictKind.ScreenMissing, ConflictSeverity.Warning).Should().Be("Écran non généré");
        ScheduleConflictText.Label(ScheduleConflictKind.ScreenMissing, ConflictSeverity.Info).Should().Be("Écran vide");
    }

    [Fact]
    public void A_screen_already_on_air_through_its_event_is_not_copied_again()
    {
        var screens = ScreenHours(H0);
        screens[(Pub15, H0)] = screens[(Pub15, H0)] with { State = 1 };
        var plan = new LogGenerator(Context(3, screens)).GenerateHour(H0, StagingClock());
        plan.Entries.Should().NotContain(e => e.ScreenListId == Pub15);
        plan.Conflicts.Should().NotContain(c => c.Kind == ScheduleConflictKind.ScreenMissing && c.Message.Contains("H15"));
    }

    /// <summary>L'horloge du staging avant conversion : creneaux AdBreak de liste principale a 15:00 et 45:00 en heure fixe, sans campagne.</summary>
    private static Clock StagingClockWithAdBreaks(int? until1 = 870_000, int? until2 = 2_660_000) => Clock("FLUX_GENERAL_SANS_INFO",
        Pick(0, Src(category: AirHourScenario.Tops), "TOP HORAIRE AUTO"), BlockFill(1, until1, "Bloc 1"),
        new ClockSlot { Id = 102, Position = 2, Kind = ClockSlotKind.AdBreak, Timing = 1, OffsetMs = 900_000 }, Pick(3, Src(category: AirHourScenario.Jingles), "JINGLE COURTS"),
        BlockFill(4, until2, "Bloc 2"), new ClockSlot { Id = 105, Position = 5, Kind = ClockSlotKind.AdBreak, Timing = 1, OffsetMs = 2_700_000 }, Pick(6, Src(category: AirHourScenario.Jingles), "JINGLE COURTS"),
        BlockFill(7, null, "Bloc 3 (fin d'heure)"), Marker(8, 3_600_000, 1));

    [Theory]
    [InlineData(870_000, 2_660_000)]
    [InlineData(null, null)]
    public void An_empty_ad_break_at_a_hard_time_leaves_no_orphan_marker(int? until1, int? until2)
    {
        // Ce que Marc avait pose : AdBreak de liste principale a 15:00 / 45:00 heure fixe, aucune campagne (toutes terminees).
        var plan = new LogGenerator(Context(9)).GenerateHour(H0, StagingClockWithAdBreaks(until1, until2));
        plan.Conflicts.Where(c => c.Kind == ScheduleConflictKind.EmptySource && c.Severity == ConflictSeverity.Info).Should().HaveCount(2, "chaque ecran vide est ecrit");
        plan.Entries.Should().NotContain(e => e.Timing != EntryTiming.Normal && (e.FixedTimeUtc == H0.AddMinutes(15) || e.FixedTimeUtc == H0.AddMinutes(45)),
            "aucune ligne ne recoit l'heure fixe d'un ecran vide : rien ne coupe le titre en cours au milieu de l'heure");
        plan.Conflicts.Should().NotContain(c => c.Kind == ScheduleConflictKind.MarkerGap || c.Kind == ScheduleConflictKind.MarkerOverrun);
        plan.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs, "les blocs gardent leur structure (un remplissage sans borne vise l'heure de l'ecran vide, comme avant) et l'heure fait 60:00");
        plan.Conflicts.First(c => c.Kind == ScheduleConflictKind.EmptySource).Advice.Should().Contain("Écran (liste séparée)", "le conseil dit quoi utiliser a la place");
    }

    [Fact]
    public void A_booked_ad_break_at_a_hard_time_gives_its_hour_to_the_first_spot_only()
    {
        // Trois spots reserves dans un ecran de la liste principale a 15:00 : le premier part a 15:00, les suivants enchainent (avant : tous a
        // 15:00, chacun coupait le precedent).
        var spots = AirHourScenario.Library().Where(c => c.Kind == ItemKind.Jingle).Take(3).ToList();
        var local = HourTiming.ToLocal(H0, Paris);
        var bookings = spots.Select((c, i) => new CampaignBooking(i + 1, $"Campagne {i + 1}", c.Id, 10 - i, DateOnly.FromDateTime(local).AddDays(-1), DateOnly.FromDateTime(local).AddDays(1), (int)local.DayOfWeek, local.Hour, 0, 1)).ToList();
        var plan = new LogGenerator(Context(4, campaigns: bookings)).GenerateHour(H0, StagingClockWithAdBreaks());
        var pubs = plan.Entries.Where(e => e.SourceLabel?.StartsWith("PUB · ", StringComparison.Ordinal) == true).ToList();
        pubs.Should().HaveCount(6, "trois spots dans chacun des deux ecrans");
        pubs[0].Timing.Should().Be(EntryTiming.Hard);
        pubs[0].ScheduledAtUtc.Should().Be(H0.AddMinutes(15));
        pubs[1].Timing.Should().Be(EntryTiming.Normal);
        pubs[1].ScheduledAtUtc.Should().Be(pubs[0].ScheduledAtUtc.AddMilliseconds(pubs[0].AirLengthMs), "le deuxieme spot suit le premier");
        pubs[2].Timing.Should().Be(EntryTiming.Normal);
        pubs[3].ScheduledAtUtc.Should().Be(H0.AddMinutes(45));
        plan.Conflicts.Should().NotContain(c => c.Kind == ScheduleConflictKind.MarkerOverrun, "plus aucun spot ne deborde sur l'heure fixe du precedent");
    }

    [Fact]
    public void Screen_plan_does_not_reserve_or_report_an_integrated_screen()
    {
        var plan = new ScreenPlan();
        plan.ByHour[H0] = EventReservations().ToList();
        plan.NotInserted[H0] = new List<ScreenList> { new(3, "PUB50", "Ecran pub H50", 30_000) };
        plan.For(H0).Select(s => s.Code).Should().Equal("PUB15", "PUB45");
        plan.For(H0, new[] { Pub15 }).Select(s => s.Code).Should().Equal("PUB45");
        plan.Conflicts(H0, Paris).Should().ContainSingle();
        plan.Conflicts(H0, Paris, new[] { 3 }).Should().BeEmpty("un ecran sans evenement mais integre par un creneau Écran passe bien a l'antenne");
    }

    [Fact]
    public void Refreshing_the_copies_follows_the_screen_and_never_leaves_an_orphan_hard_time()
    {
        var plan = new LogGenerator(Context(2, ScreenHours(H0))).GenerateHour(H0, StagingClock());
        var lines = plan.Entries.ToList();
        int count = lines.Count;
        var fresh = new ScreenHour(Pub15, "PUB15", "Ecran pub H15", ScreenLines("PUB15", 1_000, 60_000, 3_000));
        ScreenIntegration.Refresh(lines, Pub15, fresh).Should().BeTrue();
        var copies = lines.Where(e => e.ScreenListId == Pub15).ToList();
        copies.Should().HaveCount(3);
        copies[0].Timing.Should().Be(EntryTiming.Hard, "la copie reprend l'heure fixe du creneau");
        copies[0].FixedTimeUtc.Should().Be(H0.AddMinutes(15));
        lines.Count.Should().Be(count - 7 + 3);
        ScreenIntegration.Refresh(lines, Pub15, fresh).Should().BeFalse("deja a jour");

        ScreenIntegration.Refresh(lines, Pub15, null).Should().BeTrue("ecran disparu : copies retirees");
        lines.Should().NotContain(e => e.ScreenListId == Pub15);
        lines.Should().NotContain(e => e.FixedTimeUtc == H0.AddMinutes(15), "l'heure fixe de l'ecran ne passe pas a la ligne suivante");
    }

    // ------------------------------------------------------------------ rejeu d'antenne : ecran integre a heure fixe

    [Theory]
    [InlineData(11)]
    [InlineData(29)]
    public void On_air_a_hard_screen_slot_starts_the_screen_at_15_00_and_the_next_top_on_the_hour(int seed)
    {
        var top = H0.AddHours(1);
        var gen = new LogGenerator(Context(seed, ScreenHours(H0, top)));
        var plan = gen.GenerateHour(H0, StagingClock());
        var next = gen.GenerateHour(top, StagingClock());

        using var sim = new AirSimulation(H0);
        var lines = sim.Playlist.InsertHour(H0, AirHourScenario.ToPlaylist(plan));
        long topLine = 0;
        bool loaded = false;
        sim.BeforeStep = s => { if (!loaded && s.Now >= top.AddMinutes(-15)) { loaded = true; topLine = s.Playlist.InsertHour(top, AirHourScenario.ToPlaylist(next))[0].Id; } };
        sim.Engine.PlayNext();
        sim.RunUntil(top.AddSeconds(20));

        var byLine = lines.Zip(plan.Entries).ToList();
        var first15 = byLine.First(x => x.Second.ScreenListId == Pub15).First;
        var first45 = byLine.First(x => x.Second.ScreenListId == Pub45).First;
        _out.WriteLine($"graine {seed} : PUB15 a {sim.StartOf(first15.Id):HH:mm:ss.fff}, PUB45 a {sim.StartOf(first45.Id):HH:mm:ss.fff}, top a {sim.StartOf(topLine):HH:mm:ss.fff}");
        first15.Timing.Should().Be(EntryTiming.Hard, "la ligne de playlist garde l'heure fixe de l'ecran");
        first15.Screen.Should().Be("Ecran pub H15", "la playlist connait le groupe");
        (sim.StartOf(first15.Id)!.Value - H0.AddMinutes(15)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "l'ecran part a 15:00 pile");
        (sim.StartOf(first45.Id)!.Value - H0.AddMinutes(45)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "l'ecran de 45 part a 45:00 pile");
        byLine.Where(x => x.Second.ScreenListId != null).Should().OnlyContain(x => sim.StartOf(x.First.Id) != null, "toutes les lignes des ecrans passent a l'antenne");
        byLine.Where(x => x.Second.ScreenListId == null).Select(x => sim.StartOf(x.First.Id)).Should().NotContain(t => t != null && t > H0.AddMinutes(15).AddMilliseconds(100) && t < H0.AddMinutes(15).AddSeconds(95).AddMilliseconds(-100), "rien d'autre pendant l'ecran : la suite part a sa fin");
        (sim.StartOf(topLine)!.Value - top).Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top suivant part a HH:00:00");
        sim.Incidents.Should().NotContain(i => i.Message.Contains("depassee"));
    }
}
