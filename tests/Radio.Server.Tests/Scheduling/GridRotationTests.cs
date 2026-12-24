using FluentAssertions;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Scheduling;

/// <summary>Rotations multi-semaines et mensuelles : correspondance par date et priorite de resolution.</summary>
public sealed class GridRotationTests
{
    private static readonly TimeZoneInfo Paris = GridResolver.FindTimeZone("Europe/Paris");

    [Fact]
    public void Week_cycles_are_continuous_across_the_year_change()
    {
        // Lundi 29/12/2025 et lundi 05/01/2026 sont deux semaines consecutives : dans un cycle de 2 elles alternent.
        var last2025 = new DateOnly(2025, 12, 29);
        var first2026 = new DateOnly(2026, 1, 5);
        GridRotation.WeekIndex(first2026).Should().Be(GridRotation.WeekIndex(last2025) + 1);
        GridRotation.Matches("w1of2", last2025).Should().NotBe(GridRotation.Matches("w1of2", first2026));
        GridRotation.Matches("w1of2", last2025).Should().NotBe(GridRotation.Matches("w2of2", last2025), "une seule des deux semaines du cycle");
        // Toute la semaine (lundi -> dimanche) est dans la meme semaine du cycle.
        var monday = new DateOnly(2026, 9, 21);
        for (int d = 0; d < 7; d++) GridRotation.Matches("w1of3", monday.AddDays(d)).Should().Be(GridRotation.Matches("w1of3", monday));
        (GridRotation.Matches("w1of3", monday) && GridRotation.Matches("w1of3", monday.AddDays(7))).Should().BeFalse("deux semaines consecutives ne sont jamais toutes deux la semaine 1 sur 3");
    }

    [Fact]
    public void Exactly_one_week_of_each_cycle_matches_any_date()
    {
        var date = new DateOnly(2026, 9, 21);
        for (int n = 2; n <= 4; n++)
            Enumerable.Range(1, n).Count(k => GridRotation.Matches($"w{k}of{n}", date)).Should().Be(1, $"cycle de {n}");
        GridRotation.Matches(GridRotation.Default, date).Should().BeTrue();
    }

    [Fact]
    public void Month_first_and_last_mean_the_first_and_last_weekday_of_the_month()
    {
        GridRotation.Matches(GridRotation.MonthFirst, new DateOnly(2026, 9, 7)).Should().BeTrue("1er lundi de septembre 2026");
        GridRotation.Matches(GridRotation.MonthFirst, new DateOnly(2026, 9, 14)).Should().BeFalse();
        GridRotation.Matches(GridRotation.MonthLast, new DateOnly(2026, 9, 28)).Should().BeTrue("dernier lundi");
        GridRotation.Matches(GridRotation.MonthLast, new DateOnly(2026, 9, 21)).Should().BeFalse();
        GridRotation.Matches(GridRotation.MonthLast, new DateOnly(2026, 2, 22)).Should().BeTrue("fevrier 2026 a 28 jours : 22..28");
    }

    [Fact]
    public void Keys_are_validated_labelled_and_ordered_by_specificity()
    {
        GridRotation.All.Should().StartWith(GridRotation.Default).And.Contain("w2of3").And.EndWith(GridRotation.MonthLast);
        GridRotation.IsValid("w4of4").Should().BeTrue();
        GridRotation.IsValid("w5of4").Should().BeFalse();
        GridRotation.IsValid("toto").Should().BeFalse();
        GridRotation.Label("w2of3").Should().Be("Semaine 2 sur 3");
        GridRotation.Label(GridRotation.MonthFirst).Should().Be("1er du mois");
        GridRotation.Specificity(GridRotation.Default).Should().Be(0);
        GridRotation.Specificity("w1of2").Should().Be(1);
        GridRotation.Specificity(GridRotation.MonthLast).Should().Be(2);
    }

    [Fact]
    public void Resolver_prefers_month_then_week_cycle_then_default_and_exceptions_still_win()
    {
        var grid = new List<GridAssignment>();
        for (int h = 0; h < 24; h++) grid.Add(new GridAssignment { StationId = 1, DayOfWeek = 1, Hour = h, ClockId = 1 });
        grid.Add(new GridAssignment { StationId = 1, DayOfWeek = 1, Hour = 8, ClockId = 2, Rotation = "w1of2" });
        grid.Add(new GridAssignment { StationId = 1, DayOfWeek = 1, Hour = 8, ClockId = 3, Rotation = "w2of2" });
        grid.Add(new GridAssignment { StationId = 1, DayOfWeek = 1, Hour = 8, ClockId = 4, Rotation = GridRotation.MonthFirst });
        var monday1 = new DateOnly(2026, 9, 7);   // 1er lundi de septembre
        var monday2 = new DateOnly(2026, 9, 14);
        var monday3 = new DateOnly(2026, 9, 21);
        var exceptions = new[] { new GridException { StationId = 1, Date = monday3, Hour = 8, ClockId = 9, Note = "special" } };
        var r = new GridResolver(Paris, grid, exceptions);

        r.Resolve(GridResolver.LocalHourToUtc(monday1, 8, Paris), out _).Should().Be(4, "le 1er lundi du mois bat les cycles de semaines");
        int w2 = r.Resolve(GridResolver.LocalHourToUtc(monday2, 8, Paris), out _)!.Value;
        w2.Should().BeOneOf(2, 3);
        r.Resolve(GridResolver.LocalHourToUtc(monday2.AddDays(14), 8, Paris), out _).Should().Be(w2, "meme semaine du cycle deux semaines plus tard");
        r.Resolve(GridResolver.LocalHourToUtc(monday2.AddDays(7), 8, Paris), out _, out var note).Should().Be(9, "exception de date");
        note.Should().Be("special");
        r.Resolve(GridResolver.LocalHourToUtc(monday2, 9, Paris), out _).Should().Be(1, "pas de rotation posee a 9 h : valeur par defaut");
        r.ResolveGrid(monday2, 1, 8).Should().NotBe(1);
    }
}
