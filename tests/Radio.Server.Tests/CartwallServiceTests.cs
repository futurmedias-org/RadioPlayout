using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation.Cartwall;
using Radio.Server.Core;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

public sealed class CartwallServiceTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;

    public CartwallServiceTests()
    {
        _options = _database.Options;
        using var db = new RadioDbContext(_options);
        db.Database.EnsureCreated();
    }

    public void Dispose() => _database.Dispose();

    private CartwallService Service() => new(() => new RadioDbContext(_options));

    [Fact]
    public async Task Default_layout_when_nothing_is_stored_then_round_trip_per_station()
    {
        var svc = Service();
        var def = await svc.GetAsync(1);
        def.Pages.Should().HaveCount(2);
        def.Pages[0].Capacity.Should().Be(12);

        var layout = CartwallLayout.Default(3, 6, 4);
        layout.Mode = CartwallMode.Mix;
        layout.Pages[2].Name = "EFFETS";
        layout.Pages[2].Set(CartCell.Empty(7) with { Label = "Klaxon", FilePath = "/srv/audio/klaxon.wav", Color = "#E5322D", FadeOutMs = 0 });
        await svc.SaveAsync(1, layout, "marc");
        await svc.SaveAsync(2, CartwallLayout.Default(1, 2, 2), "julie");

        var back = await svc.GetAsync(1);
        back.Mode.Should().Be(CartwallMode.Mix);
        back.Pages.Should().HaveCount(3);
        back.Pages[2].Cell(7).Label.Should().Be("Klaxon");
        (await svc.GetAsync(2)).Pages[0].Capacity.Should().Be(4, "chaque station a sa disposition");

        using var db = new RadioDbContext(_options);
        (await db.CartwallLayouts.SingleAsync(r => r.StationId == 1)).UpdatedBy.Should().Be("marc");
    }

    [Fact]
    public async Task Corrupted_json_falls_back_to_default_instead_of_blocking_the_studio()
    {
        using (var db = new RadioDbContext(_options))
        {
            db.CartwallLayouts.Add(new CartwallLayoutRow { StationId = 9, Json = "{not json" });
            await db.SaveChangesAsync();
        }
        var layout = await Service().GetAsync(9);
        layout.Pages.Should().HaveCount(2);
    }
}
