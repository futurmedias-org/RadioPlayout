using System.Security.Cryptography;
using System.Text;
using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Creneau d'horloge « Condition » dans le generateur (contrat 1.30, complement ADR-0011 du 2026-11-11) : le cas est juge a la
/// position prevue du creneau dans l'horloge, en heure locale de la station, avant de derouler l'heure ; le creneau se comporte alors comme un
/// element fixe ou un titre tire ordinaire ; un cas « rien » ne place rien et ne pose aucune heure ; une condition abimee est ecrite en erreur ; une
/// horloge sans condition tire exactement ce qu'elle tirait.
/// </summary>
public sealed class LogGeneratorConditionTests
{
    private const long JingleA = 9000, JingleB = 9001, Flash = 9100, TwoMinutes = 9200, FiveMinutes = 9201;
    private const int Liners = 6;
    private const int Friday = 1 << (int)DayOfWeek.Friday;
    private const int Sunday = 1 << (int)DayOfWeek.Sunday;

    private static List<Candidate> Lib(int titles = 300)
    {
        var lib = Library(titles);
        lib.Add(Cand(JingleA, "", "Jingle A", seconds: 8, category: 3, kind: ItemKind.Jingle));
        lib.Add(Cand(JingleB, "", "Jingle B", seconds: 6, category: 3, kind: ItemKind.Jingle));
        lib.Add(Cand(Flash, "", "Flash info", seconds: 60, category: 5, kind: ItemKind.News));
        for (int i = 0; i < 10; i++) lib.Add(Cand(9300 + i, "", $"Liner {i}", seconds: 12 + i, category: Liners, kind: ItemKind.Sweeper));
        lib.Add(Cand(TwoMinutes, "Invité", "Deux minutes", seconds: 120, category: 7));
        lib.Add(Cand(FiveMinutes, "Invité", "Cinq minutes", seconds: 300, category: 7));
        return lib;
    }

    /// <summary>Debut (UTC) de l'heure locale de Paris donnee, en septembre 2026 (lundi 21, vendredi 25, samedi 26).</summary>
    private static DateTime Hour(int day, int localHour) => TimeZoneInfo.ConvertTimeToUtc(new DateTime(2026, 9, day, localHour, 0, 0, DateTimeKind.Unspecified), Paris);

    private static int Min(int minutes, int seconds = 0) => minutes * 60_000 + seconds * 1000;

    private static ClockSlotBranch[] Morning(long then = JingleA, long? otherwise = JingleB)
        => new[] { When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, item: then), Otherwise(item: otherwise) };

    private static HourPlan Generate(Clock clock, DateTime hourUtc, int seed = 42, ResumePoint? resume = null, List<Candidate>? lib = null)
        => new LogGenerator(Context(lib ?? Lib(), seed: seed)).GenerateHour(hourUtc, clock, resume: resume);

    private static string Errors(HourPlan plan) => string.Join(" | ", plan.Conflicts.Where(c => c.Severity != ConflictSeverity.Info).Select(c => $"{c.Kind} {c.Message}"));

    private static void ShouldBeFull(HourPlan plan)
    {
        plan.Conflicts.Where(c => c.Severity != ConflictSeverity.Info).Should().BeEmpty(Errors(plan));
        plan.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs, "l'heure finit dans la fenêtre du remplissage");
    }

    // ------------------------------------------------------------------ cas retenu selon l'heure

    [Fact]
    public void The_case_is_chosen_by_the_local_day_and_time_of_the_hour()
    {
        var clock = Clock("JOUR", Marker(0, 0, 1),
            Condition(1, new[] { When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, item: JingleA), When(ClockConditions.AllDays, 12 * 60, 14 * 60, pick: Src(category: Liners), label: "Liner de midi"), Otherwise(item: JingleB) }, label: "Selon l'heure"),
            Fill(2, Src()));

        // Lundi 07:00 : le matin en semaine, l'element fixe du premier cas, au top (heure fixe du repere).
        var seven = Generate(clock, Hour(21, 7));
        ShouldBeFull(seven);
        (seven.Entries[0].MediaItemId, seven.Entries[0].Timing, seven.Entries[0].FixedTimeUtc, seven.Entries[0].SourceLabel, seven.Entries[0].ClockSlotId).Should().Be(((long?)JingleA, EntryTiming.Hard, (DateTime?)Hour(21, 7), "Selon l'heure", (int?)101));
        seven.Entries.Skip(1).Should().OnlyContain(e => e.Kind == ItemKind.Music);

        // Lundi 12:00 : le deuxieme cas, un titre tire dans sa source, avec le libelle du cas.
        var noon = Generate(clock, Hour(21, 12));
        ShouldBeFull(noon);
        (noon.Entries[0].Kind, noon.Entries[0].CategoryId, noon.Entries[0].Timing, noon.Entries[0].SourceLabel, noon.Entries[0].ClockSlotId).Should().Be((ItemKind.Sweeper, (int?)Liners, EntryTiming.Hard, "Liner de midi", (int?)101));
        noon.Entries.Count(e => e.CategoryId == Liners).Should().Be(1, "un seul titre tiré, comme un créneau « titre »");

        // Lundi 18:00 : aucun cas ne correspond, « Sinon ».
        var evening = Generate(clock, Hour(21, 18));
        ShouldBeFull(evening);
        evening.Entries[0].MediaItemId.Should().Be(JingleB);
        // Samedi 07:00 : le matin n'est coche qu'en semaine.
        Generate(clock, Hour(26, 7)).Entries[0].MediaItemId.Should().Be(JingleB);
    }

    [Fact]
    public void A_slot_is_judged_where_the_clock_places_it_at_the_top_or_after_a_soft_marker()
    {
        // La meme horloge a 06:00 et a 09:00 : au top il est 06:00 puis 09:00 ; apres le repere souple de 30:00 il est 06:30 puis 09:30.
        var clock = Clock("JOUR", Marker(0, 0, 1), Condition(1, Morning()), Fill(2, Src()), Marker(3, Min(30), 2), Condition(4, Morning()), Fill(5, Src()));

        var six = Generate(clock, Hour(21, 6));
        ShouldBeFull(six);
        six.Entries[0].MediaItemId.Should().Be(JingleB, "06:00 est avant 06:30");
        var sixHalf = six.Entries.Single(e => e.Timing == EntryTiming.Soft);
        (sixHalf.MediaItemId, sixHalf.FixedTimeUtc).Should().Be(((long?)JingleA, (DateTime?)Hour(21, 6).AddMinutes(30)), "06:30 ouvre la plage");

        var nine = Generate(clock, Hour(21, 9));
        ShouldBeFull(nine);
        nine.Entries[0].MediaItemId.Should().Be(JingleA, "09:00 est avant 09:15");
        nine.Entries.Single(e => e.Timing == EntryTiming.Soft).MediaItemId.Should().Be(JingleB, "09:30 est après 09:15");
    }

    [Fact]
    public void A_chained_slot_is_judged_at_the_time_that_opens_its_block_whatever_the_titles_before_it_last()
    {
        // Le creneau suit un titre de 2:00 ou de 5:00 : il part a 12:02 ou a 12:05, de part et d'autre de la borne 12:03. Juge au top (12:00) dans les
        // deux cas : le cas ne depend pas du tirage, et le remplissage a reserve la bonne duree.
        ClockSlot[] Slots(long first) => new[] { Marker(0, 0, 1), Item(1, first), Condition(2, new[] { When(WeekDays, 12 * 60, 12 * 60 + 3, item: JingleA), Otherwise(item: Flash) }), Fill(3, Src()) };
        var shortFirst = Generate(Clock("A", Slots(TwoMinutes)), Hour(21, 12));
        var longFirst = Generate(Clock("B", Slots(FiveMinutes)), Hour(21, 12));
        ShouldBeFull(shortFirst);
        ShouldBeFull(longFirst);
        (shortFirst.Entries[1].MediaItemId, shortFirst.Entries[1].ScheduledAtUtc).Should().Be(((long?)JingleA, Hour(21, 12).AddMinutes(2)));
        (longFirst.Entries[1].MediaItemId, longFirst.Entries[1].ScheduledAtUtc).Should().Be(((long?)JingleA, Hour(21, 12).AddMinutes(5)), "même cas, départ différent");
        // Pour le juger a sa propre minute : une heure souple. A 12:05 souple, la plage 12:00–12:03 est passee.
        var soft = Generate(Clock("C", Marker(0, 0, 1), Item(1, TwoMinutes), Fill(2, Src(), untilMs: Min(5)), Condition(3, new[] { When(WeekDays, 12 * 60, 12 * 60 + 3, item: JingleA), Otherwise(item: Flash) }, timing: 2, offsetMs: Min(5)), Fill(4, Src())), Hour(21, 12));
        soft.Entries.Single(e => e.Timing == EntryTiming.Soft).MediaItemId.Should().Be(Flash);
    }

    [Fact]
    public void After_a_fill_until_a_given_minute_the_slot_is_judged_at_that_minute()
    {
        ClockSlot[] Slots(int from, int to) => new[] { Marker(0, 0, 1), Fill(1, Src(), untilMs: Min(14, 30)), Condition(2, new[] { When(WeekDays, from, to, item: JingleA), Otherwise(item: JingleB) }), Fill(3, Src()) };
        // « jusqu'à 14:30 » : juge a 12:14:30.
        var inside = Generate(Clock("A", Slots(12 * 60 + 14, 12 * 60 + 15)), Hour(21, 12));
        ShouldBeFull(inside);
        inside.Entries.Single(e => e.Kind == ItemKind.Jingle).MediaItemId.Should().Be(JingleA);
        Generate(Clock("B", Slots(12 * 60 + 15, 12 * 60 + 16)), Hour(21, 12)).Entries.Single(e => e.Kind == ItemKind.Jingle).MediaItemId.Should().Be(JingleB, "12:14:30 est avant 12:15");
        Generate(Clock("C", Slots(12 * 60, 12 * 60 + 14)), Hour(21, 12)).Entries.Single(e => e.Kind == ItemKind.Jingle).MediaItemId.Should().Be(JingleB, "la fin 12:14 est exclue");
    }

    [Fact]
    public void After_a_fill_to_the_end_of_the_hour_the_slot_belongs_to_the_hour_that_ends_and_its_time_is_reserved()
    {
        ClockSlot[] Slots(int from, int to) => new[] { Marker(0, 0, 1), Fill(1, Src()), Condition(2, new[] { When(WeekDays, from, to, item: Flash), Otherwise() }) };
        // Juge a 07:59:59,999 : dans 07:00–08:00, le flash d'une minute est place ; le remplissage lui a garde sa minute, l'heure finit dans la fenetre.
        var seven = Generate(Clock("A", Slots(7 * 60, 8 * 60)), Hour(21, 7));
        ShouldBeFull(seven);
        seven.Entries[^1].MediaItemId.Should().Be(Flash);
        (seven.Entries[^1].ScheduledAtUtc - Hour(21, 7)).TotalSeconds.Should().BeInRange(3600 - 60 - 5, 3600 - 60 + 10, "le flash finit l'heure");
        // 08:00–09:00 : la plage commence a l'heure suivante, le creneau de fin d'heure n'y est pas ; rien n'est place, le remplissage va au bout.
        var next = Generate(Clock("B", Slots(8 * 60, 9 * 60)), Hour(21, 7));
        ShouldBeFull(next);
        next.Entries.Should().OnlyContain(e => e.Kind == ItemKind.Music);
        // Devant un repere : juge 1 ms avant lui.
        var before = Generate(Clock("C", Marker(0, 0, 1), Fill(1, Src()), Condition(2, new[] { When(WeekDays, 7 * 60 + 29, 7 * 60 + 30, item: JingleA), Otherwise(item: JingleB) }), Marker(3, Min(30), 2), Fill(4, Src())), Hour(21, 7));
        ShouldBeFull(before);
        before.Entries.Single(e => e.Kind == ItemKind.Jingle).MediaItemId.Should().Be(JingleA, "07:29:59,999 : avant le repère de 07:30");
    }

    [Fact]
    public void A_range_over_midnight_belongs_to_the_day_it_starts()
    {
        var clock = Clock("NUIT", Marker(0, 0, 1), Condition(1, new[] { When(Friday, 23 * 60, 2 * 60, item: JingleA), Otherwise(item: JingleB) }), Fill(2, Src()));
        Generate(clock, Hour(25, 22)).Entries[0].MediaItemId.Should().Be(JingleB, "vendredi 22:00");
        Generate(clock, Hour(25, 23)).Entries[0].MediaItemId.Should().Be(JingleA, "vendredi 23:00");
        Generate(clock, Hour(26, 0)).Entries[0].MediaItemId.Should().Be(JingleA, "samedi 00:00 : la nuit de vendredi");
        Generate(clock, Hour(26, 1)).Entries[0].MediaItemId.Should().Be(JingleA, "samedi 01:00");
        Generate(clock, Hour(26, 2)).Entries[0].MediaItemId.Should().Be(JingleB, "samedi 02:00 : la fin est exclue");
        Generate(clock, Hour(25, 1)).Entries[0].MediaItemId.Should().Be(JingleB, "vendredi 01:00 : la nuit de jeudi, pas cochée");
        Generate(clock, Hour(26, 23)).Entries[0].MediaItemId.Should().Be(JingleB, "samedi 23:00");
    }

    [Fact]
    public void Clock_change_nights_are_generated_hour_by_hour_without_surprise()
    {
        var clock = Clock("NUIT", Marker(0, 0, 1), Condition(1, new[] { When(Sunday, 2 * 60, 3 * 60, item: JingleA), Otherwise(item: JingleB) }), Fill(2, Src()));
        var gen = new LogGenerator(Context(Lib(600)));
        long?[] Night(DateTime fromUtc, int hours) => Enumerable.Range(0, hours).Select(h => gen.GenerateHour(fromUtc.AddHours(h), clock).Entries[0].MediaItemId).ToArray();

        // Nuit du 25 octobre 2026 (Europe/Paris) : 00:00, 01:00, 02:00 (heure d'ete), 02:00 (heure d'hiver), 03:00. La plage 02:00–03:00 est jugee deux fois.
        Night(new DateTime(2026, 10, 24, 22, 0, 0, DateTimeKind.Utc), 5).Should().Equal(JingleB, JingleB, JingleA, JingleA, JingleB);
        // Nuit du 28 mars 2027 : 00:00, 01:00, 03:00, 04:00. Aucune heure ne porte 02:00–03:00.
        Night(new DateTime(2027, 3, 27, 23, 0, 0, DateTimeKind.Utc), 4).Should().Equal(JingleB, JingleB, JingleB, JingleB);
    }

    // ------------------------------------------------------------------ cas « rien », heure dite

    [Fact]
    public void A_case_with_nothing_places_no_line_writes_no_conflict_and_changes_nothing_to_the_draw()
    {
        var with = Clock("AVEC", Marker(0, 0, 1), Condition(1, new[] { When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, item: JingleA), Otherwise() }), Fill(2, Src()), Marker(3, Min(30), 2), Item(4, JingleB), Fill(5, Src()));
        var without = Clock("SANS", Marker(0, 0, 1), Fill(1, Src()), Marker(2, Min(30), 2), Item(3, JingleB), Fill(4, Src()));

        var evening = Generate(with, Hour(21, 18));
        evening.Conflicts.Should().BeEmpty("« Sinon : rien » ne se signale pas");
        evening.Entries.Should().NotContain(e => e.MediaItemId == JingleA);
        (evening.Entries[0].Kind, evening.Entries[0].Timing, evening.Entries[0].FixedTimeUtc).Should().Be((ItemKind.Music, EntryTiming.Hard, (DateTime?)Hour(21, 18)), "le repère du top passe au titre suivant, comme sans le créneau");
        ShouldBeFull(evening);

        // A graine egale, exactement le tirage de la meme horloge sans le creneau.
        var same = Generate(without, Hour(21, 18));
        evening.Entries.Select(e => (e.MediaItemId, e.ScheduledAtUtc, e.Timing, e.FixedTimeUtc)).Should().Equal(same.Entries.Select(e => (e.MediaItemId, e.ScheduledAtUtc, e.Timing, e.FixedTimeUtc)));
        (evening.PlannedMs, evening.DeltaMs).Should().Be((same.PlannedMs, same.DeltaMs));
    }

    [Fact]
    public void A_timed_slot_is_placed_at_its_time_when_its_case_has_content()
    {
        var clock = Clock("FLASH", Marker(0, 0, 1), Fill(1, Src()), Condition(2, new[] { When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, item: Flash), Otherwise() }, timing: 1, offsetMs: Min(30), label: "Flash"), Fill(3, Src()));
        var plan = Generate(clock, Hour(21, 7));
        ShouldBeFull(plan);
        var flash = plan.Entries.Single(e => e.MediaItemId == Flash);
        (flash.Timing, flash.FixedTimeUtc, flash.SourceLabel).Should().Be((EntryTiming.Hard, (DateTime?)Hour(21, 7).AddMinutes(30), "Flash"));
        (flash.ScheduledAtUtc - Hour(21, 7)).TotalMilliseconds.Should().BeInRange(Min(30), Min(30) + LogGenerator.FillLateMs);
        var before = plan.Entries[plan.Entries.IndexOf(flash) - 1];
        ((before.ScheduledAtUtc - Hour(21, 7)).TotalMilliseconds + before.AirLengthMs).Should().BeInRange(Min(30) - LogGenerator.FillEarlyMs, Min(30) + LogGenerator.FillLateMs, "le remplissage d'avant vise l'heure du créneau");
        plan.Entries.Count(e => e.Timing != EntryTiming.Normal).Should().Be(2, "le top et le flash");
    }

    [Fact]
    public void A_timed_slot_whose_case_has_nothing_stays_the_target_of_the_fill_before_it_and_sets_no_time()
    {
        var clock = Clock("FLASH", Marker(0, 0, 1), Fill(1, Src()), Condition(2, new[] { When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, item: Flash), Otherwise() }, timing: 1, offsetMs: Min(30), label: "Flash"), Fill(3, Src()));
        var plan = Generate(clock, Hour(21, 18));
        plan.Conflicts.Should().BeEmpty();
        ShouldBeFull(plan);
        plan.Entries.Should().OnlyContain(e => e.Kind == ItemKind.Music);
        // Jamais de repere orphelin : aucune ligne ne recoit l'heure fixe de 30:00 (elle couperait le titre en cours au milieu de l'heure).
        plan.Entries.Where(e => e.Timing != EntryTiming.Normal).Select(e => e.FixedTimeUtc).Should().Equal(new DateTime?[] { Hour(21, 18) });
        // Le bloc d'avant garde sa structure : un titre finit a 30:00, dans la fenetre du remplissage.
        double early = Min(30) - LogGenerator.FillEarlyMs, late = Min(30) + LogGenerator.FillLateMs;
        plan.Entries.Select(e => (e.ScheduledAtUtc - Hour(21, 18)).TotalMilliseconds + e.AirLengthMs).Should().Contain(end => end >= early && end <= late);
    }

    // ------------------------------------------------------------------ conflits : jamais de condition muette

    [Fact]
    public void A_case_whose_content_fails_writes_the_usual_conflict_with_the_case_in_its_detail()
    {
        var lib = Lib();
        lib.Add(Cand(9400, "", "Jingle du soir", seconds: 8, category: 3, kind: ItemKind.Jingle, weekMask: new string('0', 168)));
        lib.Add(Cand(9401, "", "Jingle perdu", seconds: 8, category: 3, kind: ItemKind.Jingle, missing: true));
        HourPlan At(ClockSlotBranch then) => Generate(Clock("X", Marker(0, 0, 1), Condition(1, new[] { then, Otherwise() }, label: "Selon l'heure"), Fill(2, Src())), Hour(21, 7), lib: lib);
        const string Note = "condition : cas 1 (lun–ven 06:30–09:15), jugée lun. 21/09 à 07:00:00 (à +00:00 de l'heure)";

        // Source vide.
        var empty = At(When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, pick: Src(category: 42)));
        empty.Conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.EmptySource && c.Severity == ConflictSeverity.Error).Which.Detail.Should().EndWith(Note);
        // Element hors de son masque de diffusion a l'heure du creneau.
        var masked = At(When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, item: 9400));
        var maskedConflict = masked.Conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.ItemUnavailable && c.Severity == ConflictSeverity.Error).Which;
        maskedConflict.Message.Should().Contain("n'est pas diffusable");
        maskedConflict.Detail.Should().EndWith(Note);
        // Element inconnu, fichier manquant.
        At(When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, item: 987_654)).Conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.ItemUnavailable && c.Severity == ConflictSeverity.Error).Which.Detail.Should().EndWith(Note);
        At(When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, item: 9401)).Conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.MissingFile).Which.Detail.Should().EndWith(Note);
        // Dans tous les cas l'heure est remplie par le reste de l'horloge, et le cas fautif ne place rien.
        foreach (var plan in new[] { empty, masked })
        {
            plan.Entries.Should().OnlyContain(e => e.Kind == ItemKind.Music);
            plan.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs);
        }
        // Le cas « Sinon » se nomme.
        var otherwise = Generate(Clock("X", Marker(0, 0, 1), Condition(1, new[] { When(WeekDays, 6 * 60 + 30, 9 * 60 + 15), Otherwise(pick: Src(category: 42)) }), Fill(2, Src())), Hour(21, 18), lib: lib);
        otherwise.Conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.EmptySource).Which.Detail.Should().EndWith("condition : cas « Sinon », jugée lun. 21/09 à 18:00:00 (à +00:00 de l'heure)");
    }

    [Fact]
    public void A_damaged_condition_is_written_as_an_error_never_silent()
    {
        HourPlan At(ClockSlot condition, DateTime? hour = null) => Generate(Clock("ABIME", Marker(0, 0, 1), condition, Fill(2, Src())), hour ?? Hour(21, 7));
        void ShouldSayIt(HourPlan plan, string reason)
        {
            var conflict = plan.Conflicts.Should().ContainSingle(c => c.Severity == ConflictSeverity.Error).Which;
            (conflict.Kind, conflict.Position).Should().Be((ScheduleConflictKind.ItemUnavailable, (int?)0));
            conflict.Message.Should().Contain(reason).And.Contain("rien n'a été programmé pour ce créneau");
            conflict.Advice.Should().Contain("HORLOGES");
            conflict.Detail.Should().Contain("créneau 2").And.Contain("horloge ABIME");
            plan.Entries.Should().OnlyContain(e => e.Kind == ItemKind.Music, "le reste de l'heure est programmé");
            plan.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs);
        }

        // Aucun cas en base (lignes perdues).
        ShouldSayIt(At(Condition(1, Array.Empty<ClockSlotBranch>())), "n'a aucun cas");
        ShouldSayIt(At(Condition(1, Array.Empty<ClockSlotBranch>(), label: "Selon l'heure")), "Le créneau « Selon l'heure » (condition) n'a aucun cas");
        // Des cas, mais plus de « Sinon », et aucun ne correspond a cette heure : jamais un cas pris au hasard.
        ShouldSayIt(At(Condition(1, new[] { When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, item: JingleA) }), Hour(21, 18)), "aucun cas ne correspond");
        // Un cas « titre tiré » sans source : jamais un tirage dans toute la mediatheque.
        ShouldSayIt(At(Condition(1, new[] { new ClockSlotBranch { DaysMask = WeekDays, FromMinute = 0, ToMinute = 1440, Kind = ClockSlotKind.Pick }, Otherwise() })), "n'a pas de contenu utilisable");
        // Un contenu d'une nature que le serveur ne sait pas placer dans un cas.
        ShouldSayIt(At(Condition(1, new[] { new ClockSlotBranch { DaysMask = WeekDays, FromMinute = 0, ToMinute = 1440, Kind = ClockSlotKind.Fill, Source = Src() }, Otherwise() })), "n'a pas de contenu utilisable");
        // Tant qu'un cas correspond, la meme condition sans « Sinon » fonctionne.
        At(Condition(1, new[] { When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, item: JingleA) })).Entries[0].MediaItemId.Should().Be(JingleA);
    }

    [Fact]
    public void A_condition_in_the_clock_of_a_screen_plays_nothing_and_is_written_as_an_error()
    {
        // Relecture : l'heure d'un ecran ne passe pas a son debut mais a la minute d'insertion de sa liste ; une condition y serait jugee au debut de
        // l'heure (09:00, le cas du matin) alors que l'ecran passe a 09:45 (« Sinon »). Refusee a l'enregistrement ; une base qui en contient deja
        // une ne joue rien pour ce creneau et le dit en erreur.
        var clock = Clock("ECRAN45", Condition(0, new[] { When(WeekDays, 9 * 60, 9 * 60 + 30, item: JingleA), Otherwise(item: JingleB) }), Fill(1, Src()));
        clock.LogListId = 2;
        var plan = new LogGenerator(Context(Lib())).GenerateHour(Hour(21, 9), clock, null, logListId: 2, targetMs: 180_000);

        plan.Entries.Should().NotContain(e => e.MediaItemId == JingleA || e.MediaItemId == JingleB, "aucun cas n'est joué dans l'horloge d'un écran");
        plan.Entries.Should().OnlyContain(e => e.Kind == ItemKind.Music, "le reste de l'horloge de l'écran est programmé");
        var conflict = plan.Conflicts.Should().ContainSingle(c => c.Severity == ConflictSeverity.Error).Which;
        (conflict.Kind, conflict.Position).Should().Be((ScheduleConflictKind.ItemUnavailable, (int?)0));
        conflict.Message.Should().StartWith(ClockConditions.MainListOnly).And.EndWith("Rien n'a été programmé pour ce créneau.");
        conflict.Advice.Should().Contain("HORLOGES");
        conflict.Detail.Should().Contain("créneau 1").And.Contain("horloge ECRAN45").And.Contain("liste 2");
        plan.Slots.Single(s => s.Position == 0).Kind.Should().Be(ClockSlotKind.Condition, "le créneau n'est pas remplacé par un cas");
    }

    // ------------------------------------------------------------------ reprise d'une heure (« Régénérer la suite »)

    [Fact]
    public void A_resumed_hour_judges_the_same_case_as_the_whole_hour_and_exposes_the_resolved_slots()
    {
        var clock = Clock("FLASH", Marker(0, 0, 1), Fill(1, Src()), Condition(2, new[] { When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, item: Flash), Otherwise(item: JingleB) }, timing: 1, offsetMs: Min(10), label: "Flash"), Fill(3, Src()));
        var hour = Hour(21, 7);
        var whole = Generate(clock, hour);
        whole.Entries.Single(e => e.Timing == EntryTiming.Hard && e.FixedTimeUtc == hour.AddMinutes(10)).MediaItemId.Should().Be(Flash);

        // Quel que soit le point de reprise avant 10:00, le flash est replace par son creneau, a son heure.
        foreach (int atMs in new[] { 0, Min(2, 13), Min(7, 41), Min(9, 30) })
        {
            var tail = Generate(clock, hour, seed: 7, resume: new ResumePoint(atMs));
            var flash = tail.Entries.Single(e => e.MediaItemId == Flash);
            (flash.Timing, flash.FixedTimeUtc).Should().Be((EntryTiming.Hard, (DateTime?)hour.AddMinutes(10)), $"reprise à {atMs} ms");
            tail.Entries.Should().NotContain(e => e.MediaItemId == JingleB, "le cas ne dépend pas du point de reprise");
        }
        // Reprise apres 10:00 : le flash est du passe (deroule a blanc), sauf s'il doit etre garde ; alors il ouvre la suite.
        Generate(clock, hour, resume: new ResumePoint(Min(20))).Entries.Should().NotContain(e => e.MediaItemId == Flash);
        var kept = Generate(clock, hour, resume: new ResumePoint(Min(20), MustKeep: e => e.MediaItemId == Flash));
        (kept.Entries[0].MediaItemId, kept.Entries[0].Timing, kept.Entries[0].ScheduledAtUtc).Should().Be(((long?)Flash, EntryTiming.Normal, hour.AddMinutes(20)));

        // Les creneaux tels que l'heure les a deroules : la condition y est l'element fixe de son cas (c'est ce que « Régénérer la suite » lit pour
        // savoir ce que l'horloge place a coup sur) ; une horloge sans condition rend ses creneaux tels quels.
        whole.Slots.Select(s => (s.Kind, s.MediaItemId, s.Position, s.Timing, s.OffsetMs)).Should().Equal(
            (ClockSlotKind.Marker, null, 0, 1, 0), (ClockSlotKind.Fill, null, 1, 0, 0), (ClockSlotKind.Item, Flash, 2, 1, Min(10)), (ClockSlotKind.Fill, null, 3, 0, 0));
        Generate(clock, Hour(21, 18)).Slots[2].MediaItemId.Should().Be(JingleB);
        var plain = StandardClock(JingleA, Src());
        Generate(plain, hour).Slots.Should().Equal(plain.Slots.OrderBy(s => s.Position), "mêmes créneaux, mêmes instances");
        clock.Slots[2].Kind.Should().Be(ClockSlotKind.Condition, "l'horloge elle-même n'est pas modifiée");
    }

    // ------------------------------------------------------------------ non-regression : meme tirage a graine egale

    [Fact]
    public void A_condition_draws_exactly_what_the_ordinary_slot_of_its_case_draws()
    {
        // La meme horloge ecrite avec des creneaux ordinaires a la place des conditions : a graine egale, exactement les memes lignes.
        var liners = Src(category: Liners);
        var conditional = Clock("COND", Marker(0, 0, 1), Condition(1, Morning(), label: "Habillage"), Fill(2, Src()),
            Marker(3, Min(30), 2), Condition(4, new[] { When(WeekDays, 7 * 60, 8 * 60, pick: liners), Otherwise(item: JingleB) }), Fill(5, Src()),
            Condition(6, new[] { When(WeekDays, 7 * 60, 8 * 60, item: Flash), Otherwise() }));
        var ordinary = Clock("ORD", Marker(0, 0, 1), Item(1, JingleA, "Habillage"), Fill(2, Src()),
            Marker(3, Min(30), 2), Pick(4, liners), Fill(5, Src()),
            Item(6, Flash));
        foreach (int seed in new[] { 1, 42, 2026 })
        {
            var a = new LogGenerator(Context(Lib(), seed: seed));
            var b = new LogGenerator(Context(Lib(), seed: seed));
            for (int h = 0; h < 2; h++)
            {
                var hour = Hour(21, 7).AddHours(h * 24); // lundi puis mardi, 07:00
                var x = a.GenerateHour(hour, conditional);
                var y = b.GenerateHour(hour, ordinary);
                x.Entries.Select(e => (e.MediaItemId, e.ScheduledAtUtc, e.Timing, e.FixedTimeUtc, e.SourceLabel, e.ClockSlotId, e.Note))
                    .Should().Equal(y.Entries.Select(e => (e.MediaItemId, e.ScheduledAtUtc, e.Timing, e.FixedTimeUtc, e.SourceLabel, e.ClockSlotId, e.Note)), $"graine {seed}, heure {h}");
                (x.PlannedMs, x.DeltaMs, x.Conflicts.Count).Should().Be((y.PlannedMs, y.DeltaMs, y.Conflicts.Count));
                x.Entries.Should().Contain(e => e.MediaItemId == Flash).And.Contain(e => e.CategoryId == Liners);
            }
        }
    }

    [Fact]
    public void The_effective_slot_of_the_contract_is_the_slot_the_generator_unrolls()
    {
        var clock = Clock("COND", Marker(0, 0, 1), Condition(1, Morning(), timing: 2, offsetMs: Min(1), label: "Habillage"), Fill(2, Src()),
            Condition(3, new[] { When(WeekDays, 7 * 60, 8 * 60, pick: Src(category: Liners), label: "Liner"), Otherwise() }), Condition(4, new[] { When(Sunday, 0, 60, item: Flash), Otherwise() }));
        var dtos = clock.Slots.OrderBy(s => s.Position).Select(SchedulingMapping.ToDto).ToList();
        var judged = ClockConditions.Resolve(dtos, Hour(21, 7), Paris);
        var unrolled = Generate(clock, Hour(21, 7)).Slots;
        for (int i = 0; i < dtos.Count; i++)
        {
            var expected = judged[i] is { } j ? ClockConditions.Effective(dtos[i], j.Branch) : dtos[i];
            var actual = SchedulingMapping.ToDto(unrolled[i]);
            (actual.Kind, actual.Id, actual.Position, actual.Label, actual.OffsetMs, actual.Timing, actual.MediaItemId, actual.Source).Should()
                .Be((expected.Kind, expected.Id, expected.Position, expected.Label, expected.OffsetMs, expected.Timing, expected.MediaItemId, expected.Source), $"créneau {i + 1}");
        }
        unrolled.Select(s => s.Kind).Should().Equal(ClockSlotKind.Marker, ClockSlotKind.Item, ClockSlotKind.Fill, ClockSlotKind.Pick, ClockSlotKind.Condition);
    }

    [Fact]
    public void A_clock_without_condition_draws_exactly_what_it_drew_before_condition_slots_existed()
    {
        // Empreinte du tirage de l'horloge standard (graine 42, trois heures), relevee sur le generateur d'avant le contrat 1.30 : identites, heures,
        // heures fixes et notes de chaque ligne, durees et conflits de chaque heure. Si elle change, le chemin d'une horloge sans condition a bouge.
        var lib = Library(300);
        lib.Add(Cand(JingleA, "", "Jingle station", seconds: 8, category: 3, kind: ItemKind.Jingle));
        var gen = new LogGenerator(Context(lib, seed: 42));
        var clock = StandardClock(JingleA, Src());
        var text = new StringBuilder();
        for (int h = 0; h < 3; h++)
        {
            var plan = gen.GenerateHour(T0.AddHours(h), clock);
            foreach (var e in plan.Entries) text.Append(e.MediaItemId).Append('@').Append((long)(e.ScheduledAtUtc - T0).TotalMilliseconds).Append('/').Append((int)e.Timing).Append('/').Append(e.FixedTimeUtc?.Ticks).Append('/').Append(e.Note).Append(';');
            text.Append(plan.PlannedMs).Append('|').Append(plan.DeltaMs).Append('|').Append(string.Join(",", plan.Conflicts.Select(c => $"{c.Kind}:{c.Severity}:{c.Position}"))).Append('\n');
        }
        string print = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(text.ToString())));
        print.Should().Be(GoldenStandardClock, text.ToString());
    }

    private const string GoldenStandardClock = "E7EB902DC69A2C70C6BE0ED2CFC8625F4C2E14B557CE62C3232AEA03EDB15970";
}
