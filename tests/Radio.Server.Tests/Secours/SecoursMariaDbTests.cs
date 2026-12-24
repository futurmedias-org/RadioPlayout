using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Secours;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Secours.SecoursTestData;

namespace Radio.Server.Tests.Secours;

/// <summary>Le secours sur le fournisseur de production (ignore sans MariaDB) : migration de la colonne, lectures passees par la garde, ecritures refusees.</summary>
[Collection("mariadb")]
public sealed class SecoursMariaDbTests
{
    private readonly MariaDbFixture _fx;
    public SecoursMariaDbTests(MariaDbFixture fx) => _fx = fx;

    private RadioDbContext Db() => new(RadioDbOptions.Build(DbProvider.MariaDb, _fx.ConnectionString!));

    [SkippableFact]
    public async Task Reads_pass_the_guard_and_writes_do_not_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db()) await db.Database.MigrateAsync();
        string code = "SEC" + Guid.NewGuid().ToString("N")[..6].ToUpperInvariant();
        int stationId;
        var now = DateTime.UtcNow;
        var hour = new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc).AddHours(1);
        using (var db = Db())
        {
            var st = new Station { Code = code, Name = "Secours", TimeZone = "UTC" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            stationId = st.Id;
            db.AirLocks.Add(new AirLock { StationId = stationId, HolderKind = (int)LockHolderKind.Server, HolderId = "srv", HolderName = "Serveur", Token = Guid.NewGuid(), LeaseUntilUtc = now.AddSeconds(10) });
            db.PlaylistEntries.Add(new PlaylistEntryRow { Id = Random.Shared.NextInt64(1, long.MaxValue / 2), StationId = stationId, Sequence = 0, Title = "A", Artist = "Artiste", FilePath = "a.mp3", DurationMs = 100_000, Status = (int)EntryStatus.Playing, StartedAtUtc = now, AirAnchorUtc = now.AddSeconds(-5) });
            db.LogHours.Add(new LogHourRow { StationId = stationId, HourStartUtc = hour, LogListId = 0, State = 0, ClockName = "Horloge", Entries = { new LogEntryRow { StationId = stationId, Position = 0, Title = "Du log", Artist = "Artiste", FilePath = "b.mp3", DurationMs = 10_000, ScheduledAtUtc = hour } } });
            await db.SaveChangesAsync();
        }
        var service = new EncoderProfileService(Db);
        await service.SaveAsync(Local() with { Id = 0, StationId = stationId });
        await service.SaveAsync(External() with { Id = 0, StationId = stationId });
        (await service.SetRelayAsync(stationId, "externe", "/radio")).Should().Be("/radio", "la colonne de la migration existe");
        (await service.GetServerEncodersAsync(stationId)).Select(p => p.Name).Should().Equal("web");

        var readOnly = RadioDbReadOnly.Build(DbProvider.MariaDb, _fx.ConnectionString!);
        var reader = new SecoursReader(() => new RadioDbContext(readOnly));
        var stations = await reader.ReadStationsAsync(new[] { code });
        var info = stations.Should().ContainSingle().Subject;
        var live = await reader.ReadLiveAsync(stationId, now);
        live.OnAirLine!.Title.Should().Be("A");
        live.OnAirLine.AirAnchorUtc.Should().BeCloseTo(now.AddSeconds(-5), TimeSpan.FromSeconds(1));
        live.OnAirLine.AirAnchorUtc!.Value.Kind.Should().Be(DateTimeKind.Utc);
        live.LockKind.Should().Be(LockHolderKind.Server);
        live.Relays.Values.Should().Equal("/radio");
        var plan = await reader.ReadPlanAsync(info, now, 3);
        plan.Hours.Should().ContainSingle().Which.Entries.Should().ContainSingle().Which.Timing.Should().Be(EntryTiming.Hard, "la premiere ligne d'une heure part a son top, comme au chargement");

        using (var guarded = new RadioDbContext(readOnly))
        {
            await guarded.Invoking(d => d.AirLocks.Where(l => l.StationId == stationId).ExecuteDeleteAsync()).Should().ThrowAsync<ReadOnlyViolationException>();
            guarded.Stations.Add(new Station { Code = code + "X", Name = "Non" });
            await guarded.Invoking(d => d.SaveChangesAsync()).Should().ThrowAsync<ReadOnlyViolationException>();
        }
        using (var db = Db())
        {
            (await db.AirLocks.CountAsync(l => l.StationId == stationId)).Should().Be(1);
            (await db.Stations.CountAsync(s => s.Code == code + "X")).Should().Be(0);
        }
    }
}
