using FluentAssertions;
using Radio.Automation.Actions;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation.Actions;

public sealed class EventScheduleTests
{
    private static readonly TimeZoneInfo Paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");
    private static DateTime Utc(int y, int mo, int d, int h, int mi, int s = 0) => new(y, mo, d, h, mi, s, DateTimeKind.Utc);

    [Fact]
    public void Daily_at_six_local_gives_the_next_occurrence_today_or_tomorrow()
    {
        var s = EventSchedule.DailyAt(6, 0);
        // 21/09/2026 03:00 UTC = 05:00 Paris -> aujourd'hui 06:00 Paris = 04:00 UTC
        s.NextNominalUtc(Utc(2026, 9, 21, 3, 0), Paris).Should().Be(Utc(2026, 9, 21, 4, 0));
        // 04:00 UTC exactement : strictement apres -> demain
        s.NextNominalUtc(Utc(2026, 9, 21, 4, 0), Paris).Should().Be(Utc(2026, 9, 22, 4, 0));
        s.NextNominalUtc(Utc(2026, 9, 21, 4, 0, 1), Paris).Should().Be(Utc(2026, 9, 22, 4, 0));
    }

    [Fact]
    public void Hourly_minutes_list_and_hours_mask_are_honoured()
    {
        var s = new EventSchedule(ScheduleKind.Daily, HoursMask: EventSchedule.HoursMaskOf(6, 7, 8, 9), Minutes: "0,30", Second: 5);
        // 21/09 06:10 Paris (04:10 UTC) -> 06:30:05 Paris
        s.NextNominalUtc(Utc(2026, 9, 21, 4, 10), Paris).Should().Be(Utc(2026, 9, 21, 4, 30, 5));
        // 09:45 Paris -> plus rien aujourd'hui, demain 06:00:05
        s.NextNominalUtc(Utc(2026, 9, 21, 7, 45), Paris).Should().Be(Utc(2026, 9, 22, 4, 0, 5));
        s.MinuteList().Should().Equal(0, 30);
        EventSchedule.Hourly("0,20,40").NextNominalUtc(Utc(2026, 9, 21, 10, 21), Paris).Should().Be(Utc(2026, 9, 21, 10, 40));
    }

    [Fact]
    public void Weekly_mask_skips_days_and_respects_the_date_range()
    {
        var s = new EventSchedule(ScheduleKind.Weekly, DaysMask: EventSchedule.DaysMaskOf(DayOfWeek.Saturday, DayOfWeek.Sunday), HoursMask: 1 << 10, Minutes: "0",
            FromDate: new DateOnly(2026, 10, 1), ToDate: new DateOnly(2026, 10, 4));
        // lundi 21/09 -> premier week-end dans la plage : samedi 03/10 10:00 Paris = 08:00 UTC
        s.NextNominalUtc(Utc(2026, 9, 21, 12, 0), Paris).Should().Be(Utc(2026, 10, 3, 8, 0));
        s.NextNominalUtc(Utc(2026, 10, 3, 8, 0), Paris).Should().Be(Utc(2026, 10, 4, 8, 0));
        s.NextNominalUtc(Utc(2026, 10, 4, 8, 0), Paris).Should().BeNull("plage terminee");
    }

    [Fact]
    public void Once_fires_only_in_the_future_and_lead_moves_the_fire_time_not_the_nominal()
    {
        var s = EventSchedule.Once(new DateTime(2026, 12, 25, 12, 0, 0), leadSeconds: 120);
        var nominal = s.NextNominalUtc(Utc(2026, 12, 1, 0, 0), Paris);
        nominal.Should().Be(Utc(2026, 12, 25, 11, 0));
        s.FireTimeUtc(nominal!.Value).Should().Be(Utc(2026, 12, 25, 10, 58));
        s.NextNominalUtc(Utc(2026, 12, 25, 11, 0), Paris).Should().BeNull();
    }

    [Fact]
    public void Spring_forward_skips_the_missing_hour_and_autumn_fires_the_ambiguous_hour_once()
    {
        var s = EventSchedule.DailyAt(2, 30);
        // 29/03/2026 : 02:30 n'existe pas a Paris -> 30/03 02:30 CEST = 00:30 UTC
        s.NextNominalUtc(Utc(2026, 3, 28, 12, 0), Paris).Should().Be(Utc(2026, 3, 30, 0, 30));
        // 25/10/2026 : 02:30 existe deux fois -> premiere occurrence (CEST, 00:30 UTC), puis le lendemain (CET, 01:30 UTC)
        s.NextNominalUtc(Utc(2026, 10, 24, 12, 0), Paris).Should().Be(Utc(2026, 10, 25, 0, 30));
        s.NextNominalUtc(Utc(2026, 10, 25, 0, 30), Paris).Should().Be(Utc(2026, 10, 26, 1, 30));
    }

    [Fact]
    public void Masks_parse_from_human_text_and_describe_in_french()
    {
        EventSchedule.ParseHoursMask("6-9,12").Should().Be(EventSchedule.HoursMaskOf(6, 7, 8, 9, 12));
        EventSchedule.ParseHoursMask("all").Should().Be(0);
        EventSchedule.ParseDaysMask("lun,mer,ven").Should().Be(EventSchedule.DaysMaskOf(DayOfWeek.Monday, DayOfWeek.Wednesday, DayOfWeek.Friday));
        EventSchedule.ParseDaysMask("we").Should().Be(EventSchedule.DaysMaskOf(DayOfWeek.Saturday, DayOfWeek.Sunday));
        EventSchedule.ParseDaysMask("semaine").Should().Be(0b0111110);
        var act = () => EventSchedule.ParseHoursMask("25");
        act.Should().Throw<FormatException>();
        new EventSchedule(ScheduleKind.Weekly, DaysMask: EventSchedule.DaysMaskOf(DayOfWeek.Monday), HoursMask: 1 << 6, Minutes: "0", LeadSeconds: 30).Describe()
            .Should().Be("les lun., à 6h, minute(s) 00 (avance 30 s)");
        EventSchedule.Hourly("0,20,40").Describe().Should().Be("tous les jours, chaque heure, minute(s) 00,20,40");
    }
}
