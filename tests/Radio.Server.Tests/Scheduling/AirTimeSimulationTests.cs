using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Xunit;
using Xunit.Abstractions;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Duree d'antenne effective (complement ADR-0011 du 2026-09-29) : une heure generee, passee par le chemin de l'antenne (ligne de log,
/// ligne de playlist, insertion a sa place), est rejouee par le vrai moteur sur une horloge manuelle et un bus sans carte son, du top
/// au top suivant. La fin reelle de l'heure (instant ou l'antenne n'a plus rien a enchainer, ou reste de ce qui deborde au top) doit
/// etre celle du plan, et le plan doit finir dans la fenetre du top : jamais plus de 5 s avant, au plus 10 s apres.
/// </summary>
public sealed class AirTimeSimulationTests
{
    private readonly ITestOutputHelper _out;
    public AirTimeSimulationTests(ITestOutputHelper output) => _out = output;

    /// <summary>Mesure de l'antenne autour d'un top : trou (rien a enchainer avant lui) ou debordement (ce qui restait a jouer de l'heure).</summary>
    private sealed class TopWatch
    {
        private DateTime? _idleSince;
        public Dictionary<DateTime, TimeSpan> EndOffset { get; } = new(); // fin reelle de l'heure precedente moins le top

        public void Observe(AirSimulation s, IReadOnlyCollection<DateTime> tops)
        {
            bool idle = s.Engine.Current is null || s.Engine.CurrentRemaining == TimeSpan.Zero;
            _idleSince = idle ? _idleSince ?? s.Now : null;
            if (!tops.Contains(s.Now)) return;
            var previousHour = s.Now.AddHours(-1);
            if (_idleSince is { } since) EndOffset[s.Now] = since - s.Now;
            else
            {
                var leftover = s.Playlist.With(list => list.Where(e => e.IsPending && e.LogHourUtc == previousHour).Sum(e => e.AirLength.TotalMilliseconds));
                EndOffset[s.Now] = s.Engine.CurrentRemaining + TimeSpan.FromMilliseconds(leftover);
            }
        }
    }

    [Theory]
    [InlineData("MUSIQUE")]
    [InlineData("JOURNEE")]
    [InlineData("ELECTRO")]
    [InlineData("HABILLAGE")]
    public void Generated_hour_ends_on_air_where_it_was_planned_within_the_window_of_the_next_top(string clockName)
    {
        var clock = AirHourScenario.ByName(clockName);
        var gen = new LogGenerator(AirHourScenario.Context());
        var h0 = AirHourScenario.H0;
        var top = h0.AddHours(1);
        var plan = gen.GenerateHour(h0, clock);
        var next = gen.GenerateHour(top, clock);

        using var sim = new AirSimulation(h0);
        var lines = sim.Playlist.InsertHour(h0, AirHourScenario.ToPlaylist(plan));
        sim.Playlist.InsertHour(top, AirHourScenario.ToPlaylist(next));
        var watch = new TopWatch();
        sim.BeforeStep = s => watch.Observe(s, new[] { top });
        sim.Engine.PlayNext();
        sim.RunUntil(top.AddSeconds(20));

        var planned = TimeSpan.FromMilliseconds(plan.PlannedMs - HourTiming.HourMs);
        var real = watch.EndOffset[top];
        var worst = lines.Zip(plan.Entries).Select(x => (Line: x.First, Planned: x.Second.ScheduledAtUtc, Start: sim.StartOf(x.First.Id)))
            .Where(x => x.Planned < top).Select(x => (x.Line, Drift: (x.Start ?? DateTime.MaxValue) - x.Planned)).MaxBy(x => x.Drift.Duration());
        _out.WriteLine($"{clockName} : plan {Signed(planned)}, fin reelle {Signed(real)}, {plan.Entries.Count} lignes, pire ecart d'un depart {worst.Drift.TotalMilliseconds:0} ms ({worst.Line.Kind} {worst.Line.Title})");

        real.Should().BeCloseTo(planned, TimeSpan.FromSeconds(1), "le moteur enchaine au temps d'antenne du plan : la fin reelle de l'heure est celle du generateur");
        real.Should().BeGreaterThanOrEqualTo(TimeSpan.FromSeconds(-5), "jamais plus de 5 s de trou avant le top");
        real.Should().BeLessThanOrEqualTo(TimeSpan.FromSeconds(10), "au plus 10 s coupees en fondu par le top");
        worst.Drift.Duration().Should().BeLessThan(TimeSpan.FromSeconds(1), $"chaque ligne part a son heure planifiee ({worst.Line.Kind} « {worst.Line.Title} »)");
        sim.StartOf(lines[0].Id).Should().BeCloseTo(h0, TimeSpan.FromMilliseconds(50));
    }

    [Fact]
    public void Six_consecutive_hours_leave_no_gap_before_a_top_and_no_top_late()
    {
        var clocks = new[] { "JOURNEE", "JOURNEE", "ELECTRO", "HABILLAGE", "MUSIQUE", "JOURNEE" };
        var gen = new LogGenerator(AirHourScenario.Context(seed: 23));
        var h0 = AirHourScenario.H0;
        var hours = Enumerable.Range(0, clocks.Length + 1).Select(k => (Start: h0.AddHours(k), Plan: gen.GenerateHour(h0.AddHours(k), AirHourScenario.ByName(clocks[Math.Min(k, clocks.Length - 1)])))).ToList();
        var tops = hours.Skip(1).Select(h => h.Start).ToList();

        using var sim = new AirSimulation(h0);
        var topLines = new Dictionary<DateTime, long>();
        void Load(int k)
        {
            var added = sim.Playlist.InsertHour(hours[k].Start, AirHourScenario.ToPlaylist(hours[k].Plan));
            topLines[hours[k].Start] = added[0].Id;
        }
        Load(0);
        var watch = new TopWatch();
        int loaded = 1;
        sim.BeforeStep = s =>
        {
            // Chargeur d'antenne : l'heure suivante entre dans la playlist 15 min avant son top ; les lignes jouees partent de la memoire.
            if (loaded < hours.Count && s.Now >= hours[loaded].Start.AddMinutes(-15)) Load(loaded++);
            if (s.Now.Second == 0 && s.Now.Millisecond == 0 && s.Now.Minute % 10 == 0) s.Playlist.RemovePlayed(e => e.EndedAtUtc < s.Now.AddMinutes(-20));
            watch.Observe(s, tops);
        };
        sim.Engine.PlayNext();
        sim.RunUntil(tops[^1].AddSeconds(20));

        var measures = tops.Select((top, k) => (Top: top, Clock: clocks[k], Planned: TimeSpan.FromMilliseconds(hours[k].Plan.PlannedMs - HourTiming.HourMs),
            Real: watch.EndOffset[top], Late: sim.StartOf(topLines[top]) - top)).ToList();
        foreach (var m in measures) _out.WriteLine($"{m.Clock} {m.Top:HH:mm} UTC : plan {Signed(m.Planned)}, fin reelle {Signed(m.Real)}, top parti a +{m.Late?.TotalMilliseconds:0} ms");
        foreach (var m in measures)
        {
            m.Real.Should().BeGreaterThanOrEqualTo(TimeSpan.FromSeconds(-10), $"aucun trou de plus de 10 s avant le top de {m.Top:HH:mm}");
            m.Real.Should().BeCloseTo(m.Planned, TimeSpan.FromSeconds(1), $"la fin reelle de l'heure {m.Clock} est celle du plan");
            m.Late.Should().NotBeNull($"le top de {m.Top:HH:mm} est parti");
            m.Late!.Value.Should().BeLessThan(TimeSpan.FromMilliseconds(50), $"le top de {m.Top:HH:mm} n'est pas retarde");
        }
    }

    [Fact]
    public void A_condition_slot_at_a_fixed_time_plays_at_its_time_and_leaves_neither_gap_nor_orphan_marker_when_its_case_has_nothing()
    {
        // Creneau Condition a heure fixe 30:00 (complement ADR-0011 du 2026-11-11) : de 08:00 a 09:00 en semaine un jingle, sinon rien. L'heure de
        // 08:00 le joue a 08:30:00 ; l'heure de 09:00 n'a rien a 09:30 : le bloc d'avant finit quand meme a 30:00, la suite enchaine sans attendre
        // un repere que personne ne porte, et les tops suivants partent a l'heure.
        const int WeekDays = SchedulingTestData.WeekDays;
        var clock = SchedulingTestData.Clock("CONDITION", SchedulingTestData.Marker(0, 0, 1), SchedulingTestData.Pick(1, SchedulingTestData.Src(category: AirHourScenario.Tops), "Top"),
            new Radio.Server.Data.ClockSlot { Id = 102, Position = 2, Kind = ClockSlotKind.Fill, Source = new Radio.Server.Data.PickSource(), MusicTemplateId = 1 },
            SchedulingTestData.Condition(3, new[] { SchedulingTestData.When(WeekDays, 8 * 60, 9 * 60, pick: SchedulingTestData.Src(category: AirHourScenario.Jingles)), SchedulingTestData.Otherwise() }, timing: 1, offsetMs: 30 * 60_000, label: "Jingle de la demie"),
            new Radio.Server.Data.ClockSlot { Id = 104, Position = 4, Kind = ClockSlotKind.Fill, Source = new Radio.Server.Data.PickSource(), MusicTemplateId = 1 });
        var gen = new LogGenerator(AirHourScenario.Context(seed: 31));
        var h0 = AirHourScenario.H0; // lundi 08:00 a Paris
        var hours = Enumerable.Range(0, 3).Select(k => (Start: h0.AddHours(k), Plan: gen.GenerateHour(h0.AddHours(k), clock))).ToList();
        hours.SelectMany(h => h.Plan.Conflicts).Where(c => c.Severity != ConflictSeverity.Info).Should().BeEmpty();
        var half = hours[0].Plan.Entries.Single(e => e.Timing == EntryTiming.Hard && e.FixedTimeUtc == h0.AddMinutes(30));
        half.Kind.Should().Be(ItemKind.Jingle, "08:30 : le cas vaut");
        hours[1].Plan.Entries.Where(e => e.Timing != EntryTiming.Normal).Should().ContainSingle("09:30 : rien, et aucune heure fixe laissée à une autre ligne").Which.FixedTimeUtc.Should().Be(h0.AddHours(1));
        hours[1].Plan.Entries.Should().NotContain(e => e.Kind == ItemKind.Jingle);

        using var sim = new AirSimulation(h0);
        var lines = new List<(PlaylistEntry Line, PlannedEntry Planned)>();
        var topLines = new Dictionary<DateTime, long>();
        void Load(int k)
        {
            var added = sim.Playlist.InsertHour(hours[k].Start, AirHourScenario.ToPlaylist(hours[k].Plan));
            topLines[hours[k].Start] = added[0].Id;
            lines.AddRange(added.Zip(hours[k].Plan.Entries));
        }
        Load(0);
        var tops = new[] { h0.AddHours(1), h0.AddHours(2) };
        var watch = new TopWatch();
        int loaded = 1;
        sim.BeforeStep = s =>
        {
            if (loaded < hours.Count && s.Now >= hours[loaded].Start.AddMinutes(-15)) Load(loaded++);
            watch.Observe(s, tops);
        };
        sim.Engine.PlayNext();
        sim.RunUntil(tops[^1].AddSeconds(20));

        var halfLine = lines.Single(x => ReferenceEquals(x.Planned, half)).Line;
        sim.StartOf(halfLine.Id).Should().BeCloseTo(h0.AddMinutes(30), TimeSpan.FromMilliseconds(50), "le jingle du cas part à son heure fixe");
        for (int k = 0; k < tops.Length; k++)
        {
            var planned = TimeSpan.FromMilliseconds(hours[k].Plan.PlannedMs - HourTiming.HourMs);
            _out.WriteLine($"CONDITION {tops[k]:HH:mm} UTC : plan {Signed(planned)}, fin reelle {Signed(watch.EndOffset[tops[k]])}");
            watch.EndOffset[tops[k]].Should().BeCloseTo(planned, TimeSpan.FromSeconds(1), $"la fin réelle de l'heure avant {tops[k]:HH:mm} est celle du plan");
            watch.EndOffset[tops[k]].Should().BeGreaterThanOrEqualTo(TimeSpan.FromSeconds(-5), "jamais plus de 5 s de trou avant le top");
            (sim.StartOf(topLines[tops[k]]) - tops[k]).Should().NotBeNull().And.BeLessThan(TimeSpan.FromMilliseconds(50), $"le top de {tops[k]:HH:mm} n'est pas retardé");
        }
        // L'heure sans contenu a 30:00 : chaque ligne part a son heure planifiee, aucune n'attend.
        var worst = lines.Where(x => x.Planned.ScheduledAtUtc >= h0.AddHours(1) && x.Planned.ScheduledAtUtc < h0.AddHours(2))
            .Select(x => (x.Line, Drift: (sim.StartOf(x.Line.Id) ?? DateTime.MaxValue) - x.Planned.ScheduledAtUtc)).MaxBy(x => x.Drift.Duration());
        worst.Drift.Duration().Should().BeLessThan(TimeSpan.FromSeconds(1), $"« {worst.Line.Title} » part à son heure planifiée");
    }

    // ------------------------------------------------------------------ enchainement manque (moteur)

    private static PlaylistEntry Line(string title, int durMs, int? segueMs = null, int fadeMs = 0, ItemKind kind = ItemKind.Music, EntryTiming timing = EntryTiming.Normal, DateTime? at = null) => new()
    {
        Kind = kind,
        Title = title,
        Artist = "sim",
        FilePath = $"sim:{durMs}",
        DurationMs = durMs,
        Cues = new CuePointsDto(0, durMs, null, null, segueMs, null, fadeMs, 0),
        FadeOutMs = fadeMs,
        Timing = timing,
        FixedTimeUtc = at,
        Origin = EntryOrigin.Log,
    };

    [Fact]
    public void Next_starts_as_soon_as_a_player_frees_up_when_every_player_was_busy_at_the_segue()
    {
        // Titre en fondu de 4 s, puis deux jingles « sur intro » (le suivant part 0,3 s apres eux) : au segue du second, les trois players
        // sont pris (fondu du titre, fondu du premier jingle, second jingle qui joue encore 7,7 s de fin). Le top attendait la fin du
        // second jingle (8 s) ; il part des qu'un player se libere, a la fin du fondu du premier jingle.
        var h0 = AirHourScenario.H0;
        using var sim = new AirSimulation(h0);
        var song = sim.Playlist.Append(Line("Titre", 20_000, segueMs: 16_000, fadeMs: 4_000));
        var j1 = sim.Playlist.Append(Line("Jingle 1", 8_000, segueMs: 300, fadeMs: 1_000, kind: ItemKind.Jingle));
        var j2 = sim.Playlist.Append(Line("Jingle 2", 8_000, segueMs: 300, fadeMs: 0, kind: ItemKind.Jingle));
        var id = sim.Playlist.Append(Line("Top", 5_000, kind: ItemKind.Id));
        sim.Playlist.Append(Line("Suite", 30_000));
        sim.Engine.PlayNext();
        sim.RunUntil(h0.AddSeconds(30));

        var j2Start = sim.StartOf(j2.Id)!.Value;
        j2Start.Should().BeCloseTo(h0.AddMilliseconds(16_300), TimeSpan.FromMilliseconds(50));
        var idStart = sim.StartOf(id.Id)!.Value;
        _out.WriteLine($"segue du jingle 2 a +{(j2Start - h0).TotalSeconds + 0.3:0.000} s, top parti a +{(idStart - h0).TotalSeconds:0.000} s");
        idStart.Should().BeCloseTo(h0.AddMilliseconds(16_000 + 300 + 1_000), TimeSpan.FromMilliseconds(100), "le player du premier jingle se libere a la fin de son fondu : le top part la, pas 7,7 s plus tard");
        sim.StartOf(j1.Id).Should().NotBeNull();
        sim.StartOf(song.Id).Should().BeCloseTo(h0, TimeSpan.FromMilliseconds(50));
    }

    [Fact]
    public void Soft_marker_due_during_the_outro_starts_at_its_time_not_at_the_end_of_the_line()
    {
        // Regle unique (AirTime.NextStartAt) : un repere souple part au segue de la ligne, jamais avant son heure. Segue a +60 s, heure
        // souple a +65 s, fin du titre a +70 s : le repere part a +65 s (il partait a +70 s, a la fin du titre).
        var h0 = AirHourScenario.H0;
        using var sim = new AirSimulation(h0);
        sim.Playlist.Append(Line("Titre", 70_000, segueMs: 60_000, fadeMs: 0));
        var soft = sim.Playlist.Append(Line("Jingle souple", 5_000, kind: ItemKind.Jingle, timing: EntryTiming.Soft, at: h0.AddSeconds(65)));
        var after = sim.Playlist.Append(Line("Suite", 30_000));
        sim.Engine.PlayNext();
        sim.RunUntil(h0.AddSeconds(80));

        sim.StartOf(soft.Id).Should().BeCloseTo(h0.AddSeconds(65), TimeSpan.FromMilliseconds(50));
        sim.StartOf(after.Id).Should().BeCloseTo(h0.AddSeconds(70), TimeSpan.FromMilliseconds(50));
        var expected = AirTime.NextStartAt(h0, TimeSpan.FromSeconds(60), EntryTiming.Soft, h0.AddSeconds(65));
        sim.StartOf(soft.Id).Should().BeCloseTo(expected, TimeSpan.FromMilliseconds(50), "le moteur suit la regle partagee");
    }

    private static string Signed(TimeSpan t) => (t < TimeSpan.Zero ? "-" : "+") + t.Duration().ToString(@"m\:ss\.f");
}
