using FluentAssertions;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Scheduling;

public sealed class GridResolverTests
{
    private static readonly TimeZoneInfo Paris = GridResolver.FindTimeZone("Europe/Paris");

    private static GridResolver Resolver(IEnumerable<GridException>? exceptions = null)
    {
        var grid = new List<GridAssignment>();
        for (int d = 0; d < 7; d++) for (int h = 0; h < 24; h++) grid.Add(new GridAssignment { StationId = 1, DayOfWeek = d, Hour = h, ClockId = d is 0 or 6 ? 2 : (h < 6 ? 3 : 1) });
        return new GridResolver(Paris, grid, exceptions ?? Array.Empty<GridException>());
    }

    [Fact]
    public void Weekly_grid_uses_local_day_and_hour_of_the_station()
    {
        var r = Resolver();
        // Dimanche 20/09/2026 23:30 UTC = lundi 21/09 01:30 Paris -> lundi, 1 h -> horloge nuit (3)
        r.Resolve(new DateTime(2026, 9, 20, 23, 0, 0, DateTimeKind.Utc), out var local).Should().Be(3);
        local.DayOfWeek.Should().Be(DayOfWeek.Monday);
        local.Hour.Should().Be(1);
        // Samedi 26/09 10:00 UTC = 12:00 Paris -> week-end (2)
        r.Resolve(new DateTime(2026, 9, 26, 10, 0, 0, DateTimeKind.Utc), out _).Should().Be(2);
        // Lundi 12:00 Paris -> semaine journee (1)
        r.Resolve(new DateTime(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc), out _).Should().Be(1);
    }

    [Fact]
    public void Exceptions_take_precedence_hour_over_day_over_grid()
    {
        var xmas = new DateOnly(2026, 12, 25);
        var r = Resolver(new[]
        {
            new GridException { StationId = 1, Date = xmas, Hour = null, ClockId = 20 },
            new GridException { StationId = 1, Date = xmas, Hour = 12, ClockId = 21 },
        });
        var utc11 = GridResolver.LocalHourToUtc(xmas, 11, Paris);
        var utc12 = GridResolver.LocalHourToUtc(xmas, 12, Paris);
        r.Resolve(utc11, out _).Should().Be(20, "journee entiere");
        r.Resolve(utc12, out _).Should().Be(21, "heure precise prioritaire");
        r.Resolve(GridResolver.LocalHourToUtc(new DateOnly(2026, 12, 26), 12, Paris), out _).Should().Be(2, "le lendemain est un samedi ordinaire");
    }

    [Fact]
    public void Autumn_dst_day_has_25_hours_and_the_repeated_2am_uses_the_same_clock()
    {
        // 25/10/2026 : 03:00 CEST -> 02:00 CET. Journee locale = 25 heures UTC.
        var from = GridResolver.LocalHourToUtc(new DateOnly(2026, 10, 25), 0, Paris);
        var to = GridResolver.LocalHourToUtc(new DateOnly(2026, 10, 26), 0, Paris);
        var hours = GridResolver.HourStarts(from, to).ToList();
        hours.Should().HaveCount(25);
        var r = Resolver();
        var twoAm = hours.Where(h => { r.Resolve(h, out var l); return l.Hour == 2; }).ToList();
        twoAm.Should().HaveCount(2, "02:00 existe deux fois");
        twoAm.Select(h => r.Resolve(h, out _)).Distinct().Should().ContainSingle();
    }

    [Fact]
    public void Spring_dst_day_has_23_hours_and_no_2am()
    {
        // 29/03/2026 : 02:00 CET -> 03:00 CEST.
        var from = GridResolver.LocalHourToUtc(new DateOnly(2026, 3, 29), 0, Paris);
        var to = GridResolver.LocalHourToUtc(new DateOnly(2026, 3, 30), 0, Paris);
        var hours = GridResolver.HourStarts(from, to).ToList();
        hours.Should().HaveCount(23);
        var r = Resolver();
        hours.Select(h => { r.Resolve(h, out var l); return l.Hour; }).Should().NotContain(2);
        // Demander 02:00 (inexistante) donne 03:00
        var utc = GridResolver.LocalHourToUtc(new DateOnly(2026, 3, 29), 2, Paris);
        TimeZoneInfo.ConvertTimeFromUtc(utc, Paris).Hour.Should().Be(3);
    }

    [Fact]
    public void Missing_grid_cell_yields_no_clock()
    {
        var r = new GridResolver(Paris, new[] { new GridAssignment { DayOfWeek = 1, Hour = 12, ClockId = 1 } }, Array.Empty<GridException>());
        r.Resolve(new DateTime(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc), out _).Should().Be(1);
        r.Resolve(new DateTime(2026, 9, 21, 11, 0, 0, DateTimeKind.Utc), out _).Should().BeNull();
    }

    [Fact]
    public void Unknown_time_zone_falls_back_to_utc()
    {
        GridResolver.FindTimeZone("Mars/Olympus").Should().Be(TimeZoneInfo.Utc);
        GridResolver.FindTimeZone("Europe/Paris").BaseUtcOffset.Should().Be(TimeSpan.FromHours(1));
    }

    [Fact]
    public void Sequence_follows_the_same_precedence_as_the_clock()
    {
        var grid = new List<GridAssignment>();
        for (int d = 0; d < 7; d++) for (int h = 0; h < 24; h++) grid.Add(new GridAssignment { StationId = 1, DayOfWeek = d, Hour = h, ClockId = 1, MusicTemplateId = h < 6 || h >= 20 ? 19 : 18 });
        var xmas = new DateOnly(2026, 12, 25);
        var r = new GridResolver(Paris, grid, new[]
        {
            new GridException { StationId = 1, Date = xmas, Hour = null, ClockId = 20, MusicTemplateId = 30 },
            new GridException { StationId = 1, Date = xmas, Hour = 12, ClockId = 21, MusicTemplateId = null },
        });
        r.ResolveBoth(new DateTime(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc), out _, out _).Should().Be((1, 18), "journee");
        r.ResolveBoth(new DateTime(2026, 9, 21, 22, 0, 0, DateTimeKind.Utc), out _, out _).Should().Be((1, 19), "nuit (minuit a Paris)");
        r.ResolveBoth(new DateTime(2026, 12, 25, 8, 0, 0, DateTimeKind.Utc), out _, out _).Should().Be((20, 30), "exception de journee : horloge et sequence");
        r.ResolveBoth(new DateTime(2026, 12, 25, 11, 0, 0, DateTimeKind.Utc), out _, out _).Should().Be((21, null), "exception d'heure sans sequence : aucune, pas celle de la grille");
        r.Resolve(new DateTime(2026, 12, 25, 11, 0, 0, DateTimeKind.Utc), out _).Should().Be(21);
    }
}
