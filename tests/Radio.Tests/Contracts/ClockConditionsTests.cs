using FluentAssertions;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Contracts;

/// <summary>
/// Regle des creneaux Condition (contrat 1.30, complement ADR-0011 du 2026-11-11) : instant juge, cas retenu, forme enregistree,
/// refus, mots. Le serveur (generation, validation) et le poste (editeur, apercu) appellent ce meme code : ce fichier est le meme dans les deux depots.
/// </summary>
public sealed class ClockConditionsTests
{
    private static readonly PickSourceDto None = new(null, null, null, null, null, null, null, null);
    private static readonly PickSourceDto Category7 = new(7, null, null, null, null, null, null, null);

    private const int WeekDays = 0b0111110; // lundi a vendredi
    private const int Friday = 1 << (int)DayOfWeek.Friday;
    private const int Sunday = 1 << (int)DayOfWeek.Sunday;

    // Semaine du lundi 9 novembre 2026.
    private static DateTime Monday(int h, int m, int s = 0, int ms = 0) => new(2026, 11, 9, h, m, s, ms);
    private static DateTime FridayAt(int h, int m) => new(2026, 11, 13, h, m, 0);
    private static DateTime SaturdayAt(int h, int m) => new(2026, 11, 14, h, m, 0);

    private static ClockSlotBranchDto Case(int days, int from, int to, long? item = 100) => new(days, from, to, item is null ? null : ClockSlotKind.Item, item, null);

    private static ClockSlotDto Slot(ClockSlotKind kind, int offsetMs = 0, int timing = 0, int? fillUntilMs = null)
        => new(0, 0, kind, null, offsetMs, timing, null, null, None, fillUntilMs, null);

    private static ClockSlotDto Condition(int offsetMs = 0, int timing = 0, params ClockSlotBranchDto[] branches)
        => new(0, 0, ClockSlotKind.Condition, "Selon l'heure", offsetMs, timing, null, null, None, null, null, 1, null, null, branches);

    private static int Min(int minutes, int seconds = 0) => minutes * 60_000 + seconds * 1000;

    private static TimeZoneInfo Paris()
    {
        try { return TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris"); }
        catch (TimeZoneNotFoundException) { return TimeZoneInfo.FindSystemTimeZoneById("Romance Standard Time"); }
    }

    // ------------------------------------------------------------------ cas retenu

    [Fact]
    public void A_range_includes_its_start_and_excludes_its_end_to_the_millisecond()
    {
        var morning = Case(WeekDays, 6 * 60 + 30, 9 * 60 + 15);
        ClockConditions.Covers(morning, Monday(6, 29, 59, 999)).Should().BeFalse("06:29:59 est avant le début");
        ClockConditions.Covers(morning, Monday(6, 30)).Should().BeTrue("le début est inclus");
        ClockConditions.Covers(morning, Monday(9, 14, 59, 999)).Should().BeTrue("09:14:59 est encore dans la plage");
        ClockConditions.Covers(morning, Monday(9, 15)).Should().BeFalse("la fin est exclue");
        ClockConditions.Covers(morning, SaturdayAt(7, 0)).Should().BeFalse("le samedi n'est pas coché");
        ClockConditions.Covers(morning with { DaysMask = 0 }, Monday(7, 0)).Should().BeFalse();
        ClockConditions.Covers(morning with { ToMinute = morning.FromMinute }, Monday(6, 30)).Should().BeFalse("une plage vide ne couvre rien");
    }

    [Fact]
    public void A_whole_day_and_an_end_at_midnight_cover_until_the_last_instant_of_the_day()
    {
        var allDay = Case(WeekDays, 0, ClockConditions.DayMinutes);
        ClockConditions.Covers(allDay, Monday(0, 0)).Should().BeTrue();
        ClockConditions.Covers(allDay, Monday(23, 59, 59, 999)).Should().BeTrue();
        ClockConditions.Covers(allDay, SaturdayAt(12, 0)).Should().BeFalse();

        var evening = Case(WeekDays, 22 * 60, ClockConditions.DayMinutes);
        ClockConditions.Covers(evening, Monday(21, 59, 59, 999)).Should().BeFalse();
        ClockConditions.Covers(evening, Monday(22, 0)).Should().BeTrue();
        ClockConditions.Covers(evening, Monday(23, 59, 59, 999)).Should().BeTrue("1440 : jusqu'à minuit, sans passer au lendemain");
        ClockConditions.Covers(evening, new DateTime(2026, 11, 10, 0, 0, 0)).Should().BeFalse("mardi 00:00 n'est plus le lundi soir");

        ClockConditions.IsAlways(ClockConditions.Otherwise()).Should().BeTrue();
        ClockConditions.IsAlways(allDay).Should().BeFalse("tous les jours seulement");
        for (int day = 0; day < 7; day++)
            ClockConditions.Covers(ClockConditions.Otherwise(), new DateTime(2026, 11, 8 + day, 3, 17, 0)).Should().BeTrue();
    }

    [Fact]
    public void A_range_over_midnight_belongs_to_the_day_it_starts()
    {
        var fridayNight = Case(Friday, 23 * 60, 2 * 60);
        ClockConditions.Covers(fridayNight, FridayAt(23, 0)).Should().BeTrue("vendredi 23:00 : le début");
        ClockConditions.Covers(fridayNight, SaturdayAt(1, 59)).Should().BeTrue("samedi 01:59 : la nuit de vendredi continue");
        ClockConditions.Covers(fridayNight, SaturdayAt(2, 0)).Should().BeFalse("samedi 02:00 : la fin est exclue");
        ClockConditions.Covers(fridayNight, FridayAt(1, 0)).Should().BeFalse("vendredi 01:00 appartient à la nuit de jeudi, pas cochée");
        ClockConditions.Covers(fridayNight, FridayAt(22, 59)).Should().BeFalse();
        ClockConditions.Covers(fridayNight, SaturdayAt(23, 30)).Should().BeFalse("samedi soir n'est pas coché");
        // Samedi a dimanche : le bit 6 (samedi) puis le bit 0 (dimanche), la veille du dimanche est le samedi.
        var saturdayNight = Case(1 << (int)DayOfWeek.Saturday, 23 * 60, 2 * 60);
        ClockConditions.Covers(saturdayNight, new DateTime(2026, 11, 15, 1, 0, 0)).Should().BeTrue("dimanche 01:00 : la nuit de samedi");
        ClockConditions.Covers(saturdayNight, new DateTime(2026, 11, 9, 1, 0, 0)).Should().BeFalse("lundi 01:00 : la nuit de dimanche");
    }

    [Fact]
    public void The_first_case_that_covers_the_instant_wins_and_otherwise_is_the_last()
    {
        var branches = new[] { Case(WeekDays, 6 * 60, 10 * 60, 1), Case(WeekDays, 7 * 60, 8 * 60, 2), Case(ClockConditions.AllDays, 20 * 60, 22 * 60, 3), ClockConditions.Otherwise() };
        ClockConditions.Match(branches, Monday(7, 30)).Should().Be(0, "le cas 2 est couvert par le cas 1, placé avant");
        ClockConditions.Match(branches, Monday(20, 0)).Should().Be(2);
        ClockConditions.Match(branches, SaturdayAt(7, 30)).Should().Be(3, "sinon");
        ClockConditions.Match(branches.Take(3).ToArray(), SaturdayAt(7, 30)).Should().Be(-1, "sans « Sinon » : aucun cas, jamais un cas au hasard");
        ClockConditions.Match(Array.Empty<ClockSlotBranchDto>(), Monday(7, 30)).Should().Be(-1);
        ClockConditions.Match(null, Monday(7, 30)).Should().Be(-1);
    }

    // ------------------------------------------------------------------ instant juge

    [Fact]
    public void A_slot_is_judged_at_its_own_time_else_at_the_last_reference_before_it_else_at_the_top()
    {
        // Rien avant lui : le top.
        ClockConditions.JudgedOffsetsMs(new[] { Condition() }).Should().Equal(0);
        // Son heure fixe ou souple, quoi qu'il y ait avant.
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Marker, 0, 1), Slot(ClockSlotKind.Fill), Condition(Min(30), 2) }).Should().Equal(0, 0, Min(30));
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Fill), Condition(Min(10), 1) })[1].Should().Be(Min(10));
        // Le repere qui precede, sans compter la duree des elements places entre les deux.
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Marker, Min(20), 2), Slot(ClockSlotKind.Item), Slot(ClockSlotKind.Pick), Condition() }).Should().Equal(Min(20), Min(20), Min(20), Min(20));
        // Le creneau a heure dite qui precede.
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Item, Min(15), 1), Condition() }).Should().Equal(Min(15), Min(15));
    }

    [Fact]
    public void After_a_fill_a_slot_is_judged_at_the_end_of_the_fill()
    {
        // « jusqu'à 14:30 ».
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Fill, fillUntilMs: Min(14, 30)), Condition() }).Should().Equal(0, Min(14, 30));
        // Sans borne : le prochain repere, moins 1 ms (le creneau joue juste avant lui).
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Fill), Condition(), Slot(ClockSlotKind.Marker, Min(30), 2) }).Should().Equal(0, Min(30) - 1, Min(30));
        // Sans borne, en fin d'heure : hh:59:59,999, encore dans l'heure.
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Marker, 0, 1), Slot(ClockSlotKind.Fill), Condition() }).Should().Equal(0, 0, Min(60) - 1);
        // Sans borne, devant un creneau a heure dite (pas seulement un repere).
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Fill), Condition(), Slot(ClockSlotKind.Item, Min(45), 1) })[1].Should().Be(Min(45) - 1);
        // Un remplissage a heure dite : juge a son heure, puis sa fin sert de repere a la suite.
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Fill, Min(10), 2, Min(25)), Condition() }).Should().Equal(Min(10), Min(25));
    }

    [Fact]
    public void The_last_reference_before_the_slot_counts_whatever_comes_earlier()
    {
        var clock = new[]
        {
            Slot(ClockSlotKind.Marker, 0, 1), Slot(ClockSlotKind.Fill, fillUntilMs: Min(10)), Slot(ClockSlotKind.Marker, Min(20), 2), Slot(ClockSlotKind.Item), Slot(ClockSlotKind.Fill),
            Condition(), Slot(ClockSlotKind.Marker, Min(40), 2), Condition(), Slot(ClockSlotKind.Fill), Condition(),
        };
        var judged = ClockConditions.JudgedOffsetsMs(clock);
        judged[5].Should().Be(Min(40) - 1, "après le remplissage qui vise le repère de 40:00");
        judged[7].Should().Be(Min(40), "juste après le repère de 40:00");
        judged[9].Should().Be(Min(60) - 1, "après le dernier remplissage de l'heure");
    }

    [Fact]
    public void A_timed_slot_stays_a_reference_even_when_it_places_nothing()
    {
        // Ecran pub a heure dite (vide ou non), condition a heure dite dont le cas serait « rien » : la structure seule compte.
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.AdBreak, Min(15), 1), Condition() }).Should().Equal(Min(15), Min(15));
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.ListInsert, Min(45), 2), Slot(ClockSlotKind.Item), Condition() })[2].Should().Be(Min(45));
        ClockConditions.JudgedOffsetsMs(new[] { Condition(Min(10), 2, ClockConditions.Otherwise()), Condition() }).Should().Equal(Min(10), Min(10));
        // Un remplissage vise le creneau a heure dite, meme vide.
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Fill), Condition(), Slot(ClockSlotKind.AdBreak, Min(15), 1) })[1].Should().Be(Min(15) - 1);
    }

    [Fact]
    public void A_screen_clock_is_judged_on_its_target_and_a_slot_at_sixty_minutes_at_sixty_minutes()
    {
        // Horloge d'un ecran de 2 minutes : la fin du remplissage est la cible de la liste, pas l'heure.
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Fill), Condition() }, targetMs: 120_000).Should().Equal(0, 119_999);
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Fill), Condition() }).Should().Equal(0, Min(60) - 1);
        // Un creneau a 60:00 est juge a 60:00 : le debut de l'heure suivante.
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Fill), Condition(Min(60), 1) }, targetMs: 120_000).Should().Equal(0, Min(60));
        // Horloge degeneree (repere a 0 apres un remplissage) : jamais de position negative.
        ClockConditions.JudgedOffsetsMs(new[] { Slot(ClockSlotKind.Fill), Condition(), Slot(ClockSlotKind.Marker, 0, 1) })[1].Should().Be(0);
    }

    [Fact]
    public void Resolving_an_hour_converts_the_judged_instant_from_utc_to_the_station_time()
    {
        var tz = Paris();
        var morning = Case(WeekDays, 6 * 60 + 30, 9 * 60 + 15);
        var clock = new[] { Condition(0, 0, morning, ClockConditions.Otherwise()), Slot(ClockSlotKind.Marker, Min(30), 2), Slot(ClockSlotKind.Item), Condition(0, 0, morning, ClockConditions.Otherwise()), Slot(ClockSlotKind.Fill) };

        // Lundi 9 novembre 2026, 06:00 a Paris (05:00 UTC, heure d'hiver) : au top il est 06:00 (sinon), a +30:00 il est 06:30 (le matin).
        var six = ClockConditions.Resolve(clock, new DateTime(2026, 11, 9, 5, 0, 0, DateTimeKind.Utc), tz);
        six.Select(v => v?.Branch).Should().Equal(1, null, null, 0, null);
        six[0]!.Value.Local.Should().Be(new DateTime(2026, 11, 9, 6, 0, 0));
        (six[3]!.Value.OffsetMs, six[3]!.Value.Local).Should().Be((Min(30), new DateTime(2026, 11, 9, 6, 30, 0)));

        // 09:00 a Paris : au top 09:00 (le matin), a +30:00 il est 09:30 (sinon).
        ClockConditions.Resolve(clock, new DateTime(2026, 11, 9, 8, 0, 0, DateTimeKind.Utc), tz).Select(v => v?.Branch).Should().Equal(0, null, null, 1, null);
        // Un samedi : sinon partout. Une horloge sans condition : rien a juger.
        ClockConditions.Resolve(clock, new DateTime(2026, 11, 14, 6, 0, 0, DateTimeKind.Utc), tz).Select(v => v?.Branch).Should().Equal(1, null, null, 1, null);
        ClockConditions.Resolve(new[] { Slot(ClockSlotKind.Marker), Slot(ClockSlotKind.Fill) }, new DateTime(2026, 11, 9, 5, 0, 0, DateTimeKind.Utc), tz).Should().OnlyContain(v => v == null);
        // Sans cas (donnee abimee) : -1, jamais un cas invente.
        ClockConditions.Resolve(new[] { Condition() }, new DateTime(2026, 11, 9, 5, 0, 0, DateTimeKind.Utc), tz)[0]!.Value.Branch.Should().Be(-1);
        // Une heure dont le genre n'est pas precise est lue en UTC.
        ClockConditions.LocalAt(new DateTime(2026, 11, 9, 5, 0, 0, DateTimeKind.Unspecified), Min(30), tz).Should().Be(new DateTime(2026, 11, 9, 6, 30, 0));
    }

    [Fact]
    public void Clock_change_nights_judge_the_doubled_hour_twice_and_never_the_missing_hour()
    {
        var tz = Paris();
        var night = Case(Sunday, 2 * 60, 3 * 60); // dimanche 02:00–03:00
        var clock = new[] { Condition(0, 0, night, ClockConditions.Otherwise()) };

        // Nuit du 25 octobre 2026 : 02:00 a 03:00 passe deux fois (00:00 UTC en heure d'ete, 01:00 UTC en heure d'hiver).
        ClockConditions.Resolve(clock, new DateTime(2026, 10, 24, 23, 0, 0, DateTimeKind.Utc), tz)[0]!.Value.Branch.Should().Be(1, "01:00, avant la plage");
        ClockConditions.Resolve(clock, new DateTime(2026, 10, 25, 0, 0, 0, DateTimeKind.Utc), tz)[0]!.Value.Branch.Should().Be(0, "02:00, heure d'été");
        ClockConditions.Resolve(clock, new DateTime(2026, 10, 25, 1, 0, 0, DateTimeKind.Utc), tz)[0]!.Value.Branch.Should().Be(0, "02:00 une seconde fois, heure d'hiver");
        ClockConditions.Resolve(clock, new DateTime(2026, 10, 25, 2, 0, 0, DateTimeKind.Utc), tz)[0]!.Value.Branch.Should().Be(1, "03:00");

        // Un creneau a 60:00 de l'heure de 00:00 UTC est juge a 01:00 UTC, soit 02:00 (heure d'hiver) : jamais « 02:00 heure locale + 60 minutes = 03:00 ».
        var atSixty = ClockConditions.Resolve(new[] { Condition(Min(60), 1, night, ClockConditions.Otherwise()) }, new DateTime(2026, 10, 25, 0, 0, 0, DateTimeKind.Utc), tz)[0]!.Value;
        (atSixty.Branch, atSixty.Local).Should().Be((0, new DateTime(2026, 10, 25, 2, 0, 0)));

        // Nuit du 28 mars 2027 : 02:00 a 03:00 n'existe pas (01:00 puis 03:00) ; aucun instant ne porte la plage, aucune exception.
        ClockConditions.Resolve(clock, new DateTime(2027, 3, 28, 0, 0, 0, DateTimeKind.Utc), tz)[0]!.Value.Should().Be(new JudgedCondition(1, 0, new DateTime(2027, 3, 28, 1, 0, 0)));
        ClockConditions.Resolve(clock, new DateTime(2027, 3, 28, 1, 0, 0, DateTimeKind.Utc), tz)[0]!.Value.Should().Be(new JudgedCondition(1, 0, new DateTime(2027, 3, 28, 3, 0, 0)));
        var end = ClockConditions.Resolve(new[] { Slot(ClockSlotKind.Fill), Condition(0, 0, night, ClockConditions.Otherwise()) }, new DateTime(2027, 3, 28, 0, 0, 0, DateTimeKind.Utc), tz)[1]!.Value;
        (end.Branch, end.Local).Should().Be((1, new DateTime(2027, 3, 28, 1, 59, 59, 999)), "la fin de l'heure de 01:00 reste à 01:59");
    }

    [Fact]
    public void Hits_count_the_hours_of_the_week_each_case_takes_at_the_judged_position()
    {
        var morning = Case(WeekDays, 6 * 60 + 30, 9 * 60 + 15, 1);
        var halfHour = Case(WeekDays, 6 * 60 + 30, 7 * 60, 2);
        // Au top : 07:00, 08:00 et 09:00 du lundi au vendredi ; la demi-heure 06:30–07:00 ne contient jamais une heure pleine.
        var top = new[] { Condition(0, 0, morning, ClockConditions.Otherwise()) };
        ClockConditions.Hits(top, 0).Should().Equal(15, 153);
        ClockConditions.Hits(new[] { Condition(0, 0, halfHour, ClockConditions.Otherwise()) }, 0).Should().Equal(0, 168);
        // Apres un repere a 30:00 : 06:30, 07:30 et 08:30 ; la demi-heure est atteinte a 06:30.
        var half = new[] { Slot(ClockSlotKind.Marker, Min(30), 2), Condition(0, 0, morning, ClockConditions.Otherwise()), Condition(0, 0, halfHour, ClockConditions.Otherwise()) };
        ClockConditions.Hits(half, 1).Should().Equal(15, 153);
        ClockConditions.Hits(half, 2).Should().Equal(5, 163);
        // Un cas entierement couvert par celui du dessus n'est jamais atteint ; la somme fait toujours 168 avec « Sinon ».
        var shadowed = new[] { Condition(0, 0, Case(WeekDays, 0, ClockConditions.DayMinutes, 1), Case(1 << (int)DayOfWeek.Monday, 6 * 60, 10 * 60, 2), ClockConditions.Otherwise()) };
        ClockConditions.Hits(shadowed, 0).Should().Equal(120, 0, 48);
        // Une plage qui passe minuit : vendredi 23:00, samedi 00:00 et 01:00.
        ClockConditions.Hits(new[] { Condition(0, 0, Case(Friday, 23 * 60, 2 * 60), ClockConditions.Otherwise()) }, 0).Should().Equal(3, 165);
        // Creneau sans cas, ou d'une autre nature : rien a compter.
        ClockConditions.Hits(new[] { Condition() }, 0).Should().BeEmpty();
        ClockConditions.Hits(new[] { Slot(ClockSlotKind.Fill) }, 0).Should().BeEmpty();
    }

    // ------------------------------------------------------------------ forme enregistree, refus

    [Fact]
    public void Normalizing_keeps_the_order_closes_at_midnight_cleans_the_content_and_adds_otherwise()
    {
        var sent = new[]
        {
            new ClockSlotBranchDto(WeekDays, 22 * 60, 0, ClockSlotKind.Item, 12, Category7, "  Flash  "),
            new ClockSlotBranchDto(Sunday, 0, 0, ClockSlotKind.Pick, 12, Category7, " "),
            new ClockSlotBranchDto(Friday, 60, 120, null, 12, Category7),
        };
        var stored = ClockConditions.Normalize(sent);
        stored.Should().HaveCount(4, "« Sinon » est ajouté quand il manque");
        stored[0].Should().Be(new ClockSlotBranchDto(WeekDays, 22 * 60, 1440, ClockSlotKind.Item, 12, null, "Flash"), "une fin saisie 00:00 vaut minuit ; un élément fixe n'a pas de source");
        stored[1].Should().Be(new ClockSlotBranchDto(Sunday, 0, 1440, ClockSlotKind.Pick, null, Category7, null), "de 00:00 à 00:00 : toute la journée ; un titre tiré n'a pas d'élément");
        stored[2].Should().Be(new ClockSlotBranchDto(Friday, 60, 120, null, null, null, null), "« rien » ne garde ni élément ni source");
        stored[3].Should().Be(ClockConditions.Otherwise());

        // Deja en forme : rien ne change, rien ne s'ajoute.
        var again = ClockConditions.Normalize(stored);
        again.Should().Equal(stored);
        var withContent = new[] { Case(WeekDays, 60, 120), ClockConditions.Otherwise(ClockSlotKind.Pick, null, Category7, "Fond") };
        ClockConditions.Normalize(withContent).Should().Equal(withContent);
        // Sans aucun cas : rien n'est invente (un poste ancien renvoie le creneau ainsi : il sera refuse).
        ClockConditions.Normalize(null).Should().BeEmpty();
        ClockConditions.Normalize(Array.Empty<ClockSlotBranchDto>()).Should().BeEmpty();
    }

    [Fact]
    public void A_valid_condition_has_no_problem_and_other_kinds_are_not_judged()
    {
        ClockConditions.Problem(Condition(0, 0, Case(WeekDays, 6 * 60 + 30, 9 * 60 + 15), ClockConditions.Otherwise())).Should().BeNull();
        ClockConditions.Problem(Condition(0, 0, ClockConditions.Otherwise())).Should().BeNull("« Sinon » seul suffit");
        ClockConditions.Problem(Condition(0, 0, Case(Friday, 23 * 60, 2 * 60))).Should().BeNull("« Sinon » manquant : il sera ajouté");
        ClockConditions.Problem(Condition(0, 0, Case(WeekDays, 22 * 60, 0))).Should().BeNull("fin à 00:00 : minuit");
        ClockConditions.Problem(Condition(0, 0, new ClockSlotBranchDto(WeekDays, 60, 120, ClockSlotKind.Pick, null, Category7), ClockConditions.Otherwise(ClockSlotKind.Item, 5))).Should().BeNull();
        ClockConditions.Problem(Condition(0, 0, new ClockSlotBranchDto(WeekDays, 60, 120, ClockSlotKind.Pick, null, new PickSourceDto(null, null, null, null, null, null, "Rock", null)))).Should().BeNull("un filtre seul est une source");
        ClockConditions.Problem(Slot(ClockSlotKind.Fill)).Should().BeNull();
        ClockConditions.Problem(Slot(ClockSlotKind.Item) with { Branches = Array.Empty<ClockSlotBranchDto>() }).Should().BeNull();
    }

    [Fact]
    public void Every_refusal_names_the_case_and_says_what_to_do()
    {
        string? P(params ClockSlotBranchDto[] branches) => ClockConditions.Problem(Condition(0, 0, branches));

        // Sans cas : ce qu'un poste de moins de 1.30 renverrait.
        P().Should().Contain("aucun cas").And.Contain("1.30");
        ClockConditions.Problem(Condition() with { Branches = null }).Should().Contain("aucun cas");
        // Jours.
        P(Case(0, 60, 120)).Should().Be("cas 1 : cochez au moins un jour");
        P(Case(128, 60, 120)).Should().StartWith("cas 1 : jours invalides");
        P(Case(-1, 60, 120)).Should().StartWith("cas 1 : jours invalides");
        // Plage.
        P(Case(WeekDays, 60, 120), Case(WeekDays, 300, 300)).Should().Be("cas 2 : la fin doit différer du début");
        P(Case(WeekDays, -1, 120)).Should().Be("cas 1 : les heures vont de 00:00 à minuit");
        P(Case(WeekDays, 1440, 120)).Should().Be("cas 1 : les heures vont de 00:00 à minuit");
        P(Case(WeekDays, 60, 1441)).Should().Be("cas 1 : les heures vont de 00:00 à minuit");
        P(Case(WeekDays, 60, -5)).Should().Be("cas 1 : les heures vont de 00:00 à minuit");
        // Un cas toujours vrai ailleurs qu'en dernier rendrait la suite inutile.
        P(ClockConditions.Otherwise(), Case(WeekDays, 60, 120)).Should().StartWith("cas 1 : un cas valable tous les jours, toute la journée");
        P(Case(ClockConditions.AllDays, 0, 0), Case(WeekDays, 60, 120), ClockConditions.Otherwise()).Should().StartWith("cas 1 : un cas valable tous les jours", "de 00:00 à 00:00 tous les jours, c'est toujours");
        // Contenu.
        P(new ClockSlotBranchDto(WeekDays, 60, 120, ClockSlotKind.Item, null, null)).Should().Be("cas 1 : choisissez un élément");
        P(new ClockSlotBranchDto(WeekDays, 60, 120, ClockSlotKind.Item, 0, null)).Should().Be("cas 1 : choisissez un élément");
        P(new ClockSlotBranchDto(WeekDays, 60, 120, ClockSlotKind.Pick, null, null)).Should().Be("cas 1 : choisissez une catégorie");
        P(new ClockSlotBranchDto(WeekDays, 60, 120, ClockSlotKind.Pick, null, None)).Should().Be("cas 1 : choisissez une catégorie");
        P(new ClockSlotBranchDto(WeekDays, 60, 120, ClockSlotKind.Fill, null, Category7)).Should().StartWith("cas 1 : contenu non pris en charge");
        P(new ClockSlotBranchDto(WeekDays, 60, 120, ClockSlotKind.Condition, null, null)).Should().StartWith("cas 1 : contenu non pris en charge", "pas de condition dans une condition");
        P(Case(WeekDays, 60, 120), ClockConditions.Otherwise(ClockSlotKind.Item)).Should().Be("cas « Sinon » : choisissez un élément");
        P(Case(WeekDays, 60, 120) with { Label = new string('x', 65) }).Should().Be("cas 1 : libellé de 64 caractères au plus");
        // Nombre de cas, « Sinon » compris.
        var eleven = Enumerable.Range(0, 11).Select(i => Case(WeekDays, i * 60, i * 60 + 30)).ToArray();
        P(eleven).Should().BeNull("11 cas et « Sinon » : 12");
        P(eleven.Append(Case(WeekDays, 700, 710)).ToArray()).Should().StartWith("12 cas au plus");
    }

    // ------------------------------------------------------------------ en mots, contenu effectif, compatibilite

    [Fact]
    public void A_case_reads_in_a_few_words()
    {
        ClockConditions.Describe(Case(WeekDays, 6 * 60 + 30, 9 * 60 + 15)).Should().Be("lun–ven 06:30–09:15");
        ClockConditions.Describe(Case(Sunday | 1 << (int)DayOfWeek.Saturday, 0, 1440)).Should().Be("sam, dim toute la journée");
        ClockConditions.Describe(Case(Friday, 23 * 60, 2 * 60)).Should().Be("ven 23:00–02:00");
        ClockConditions.Describe(Case(WeekDays, 22 * 60, 1440)).Should().Be("lun–ven 22:00–00:00");
        ClockConditions.Describe(Case(ClockConditions.AllDays, 12 * 60, 14 * 60)).Should().Be("tous les jours 12:00–14:00");
        ClockConditions.Describe(ClockConditions.Otherwise()).Should().Be("sinon");
        ClockConditions.Days(0b0101010).Should().Be("lun, mer, ven");
        ClockConditions.Days(0b1111111).Should().Be("tous les jours");
        ClockConditions.Days(0b1000011).Should().Be("lun, sam, dim", "la semaine commence le lundi");
        ClockConditions.Days(0b1111110).Should().Be("lun–sam");
        ClockConditions.Days(0).Should().Be("aucun jour");
        ClockConditions.Time(0).Should().Be("00:00");
        ClockConditions.Time(1439).Should().Be("23:59");
        ClockConditions.Offset(Min(30)).Should().Be("+30:00");
        ClockConditions.Offset(Min(60) - 1).Should().Be("+59:59");
        ClockConditions.Offset(0).Should().Be("+00:00");
    }

    [Fact]
    public void The_effective_slot_is_a_fixed_item_or_a_pick_at_the_same_place_and_time()
    {
        var slot = Condition(Min(30), 2,
            new ClockSlotBranchDto(WeekDays, 60, 120, ClockSlotKind.Item, 42, null, "Flash"),
            new ClockSlotBranchDto(Friday, 60, 120, ClockSlotKind.Pick, null, Category7),
            ClockConditions.Otherwise()) with
        { Id = 9, Position = 3 };

        var item = ClockConditions.Effective(slot, 0);
        (item.Kind, item.MediaItemId, item.Label, item.Id, item.Position, item.OffsetMs, item.Timing).Should().Be((ClockSlotKind.Item, (long?)42, "Flash", 9, 3, Min(30), 2));
        item.Branches.Should().BeNull("le créneau effectif est un créneau ordinaire");
        var pick = ClockConditions.Effective(slot, 1);
        (pick.Kind, pick.Source, pick.Label, pick.OffsetMs, pick.Timing).Should().Be((ClockSlotKind.Pick, Category7, "Selon l'heure", Min(30), 2));
        pick.MediaItemId.Should().BeNull();
        ClockConditions.Effective(slot, 2).Should().BeSameAs(slot, "« rien » : le créneau reste une condition, qui ne place rien");
        ClockConditions.Effective(slot, -1).Should().BeSameAs(slot);
        ClockConditions.Effective(slot, 7).Should().BeSameAs(slot);
        var fill = Slot(ClockSlotKind.Fill);
        ClockConditions.Effective(fill, 0).Should().BeSameAs(fill);
    }

    [Theory]
    [InlineData(null, false)]
    [InlineData("", false)]
    [InlineData("1", false)]
    [InlineData("1.abc", false)]
    [InlineData("1.0", false)]
    [InlineData("1.28", false)]
    [InlineData("1.29", false)]
    [InlineData("1.30", true)]
    [InlineData("1.31", true)]
    [InlineData(" 1.30 ", true)]
    [InlineData("2.0", true)]
    public void Only_a_caller_announcing_1_30_knows_condition_slots(string? announced, bool expected)
    {
        ClockConditions.Understands(announced).Should().Be(expected);
        ClockConditions.FirstContractMinor.Should().Be(30);
        ContractVersion.Minor.Should().BeGreaterThanOrEqualTo(ClockConditions.FirstContractMinor);
    }

    [Fact]
    public void A_clock_has_a_condition_when_one_of_its_slots_is_one()
    {
        ClockConditions.HasCondition(new[] { Slot(ClockSlotKind.Fill), Condition() }).Should().BeTrue();
        ClockConditions.HasCondition(new[] { Slot(ClockSlotKind.Fill) }).Should().BeFalse();
        ClockConditions.HasCondition(null).Should().BeFalse();
        // Un poste de moins de 1.30 construit toujours ses creneaux sans cas.
        new ClockSlotDto(0, 0, ClockSlotKind.Pick, null, 0, 0, null, null, None, null, null).Branches.Should().BeNull();
        ((int)ClockSlotKind.Condition).Should().Be(9);
    }
}
