using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>Renouvellement du bail (ADR-0054) : une ecriture sans lecture avant, detenteur et jeton verifies par la base, au tiers de la duree du bail.</summary>
public sealed class AirLockRenewalTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly int _stationId;

    public AirLockRenewalTests()
    {
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "BAIL", Name = "Bail" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
    }

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => new(_database.Options);

    private sealed class SilentDecoders : IAudioDecoderFactory
    {
        public bool Supports(string path) => false;
        public IAudioDecoder Open(string path, AudioFormat target) => throw new FileNotFoundException(path);
    }

    private async Task<long> RowVersionAsync()
    {
        using var db = Db();
        return (await db.AirLocks.AsNoTracking().SingleAsync(l => l.StationId == _stationId)).RowVersion;
    }

    [Fact]
    public async Task Server_on_air_reads_the_lock_every_tick_but_writes_its_lease_at_a_third_of_its_length()
    {
        var format = new AudioFormat(48000, 2);
        using var audio = new AudioEngine(format, new NullAudioBackend(), new SilentDecoders());
        var bus = audio.CreateBus("ON AIR");
        audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, format, 20));
        await using var writer = new DurableWriter(Db, interval: TimeSpan.FromMilliseconds(50));
        await using var service = new StationPlayoutService(_stationId, "BAIL", Db, audio, bus, new AirLockService(Db), writer, null,
            new StationPlayoutOptions("srv:server", "Serveur", ServerLease: TimeSpan.FromSeconds(6), CheckInterval: TimeSpan.FromMilliseconds(50), Automation: new AutomationOptions(CheckFilesExist: false)));
        await service.StartAsync();
        for (int i = 0; i < 100 && service.State != ServerAirState.OnAir; i++) await Task.Delay(50);
        service.State.Should().Be(ServerAirState.OnAir);

        long first = await RowVersionAsync();
        await Task.Delay(1500);
        (await RowVersionAsync() - first).Should().BeLessThanOrEqualTo(1, "bail de 6 s : une ecriture toutes les 2 s au plus, et plus une par tour (ici 30)");

        await Task.Delay(1500);
        (await RowVersionAsync() - first).Should().BeGreaterThanOrEqualTo(1, "le bail se renouvelle bien, au tiers de sa duree");
        service.LastKnownLock.HolderId.Should().Be("srv:server");
    }

    [Fact]
    public async Task Renewal_is_refused_once_the_lock_changed_hands_and_leaves_the_new_holder_alone()
    {
        var locks = new AirLockService(Db);
        var server = await locks.TryAcquireAsync(_stationId, "srv", "Serveur", LockHolderKind.Server, TimeSpan.FromSeconds(10));
        (await locks.RenewAsync(_stationId, "srv", server.Token!.Value, TimeSpan.FromSeconds(10))).Should().BeTrue();

        var client = await locks.TryAcquireAsync(_stationId, "poste", "Poste", LockHolderKind.Client, TimeSpan.FromSeconds(5));
        client.Granted.Should().BeTrue();
        var before = await locks.GetAsync(_stationId);

        (await locks.RenewAsync(_stationId, "srv", server.Token!.Value, TimeSpan.FromHours(1))).Should().BeFalse("le verrou a change de main");
        (await locks.RenewAsync(_stationId, "poste", Guid.NewGuid(), TimeSpan.FromHours(1))).Should().BeFalse("mauvais jeton");
        (await locks.GetAsync(_stationId)).LeaseUntilUtc.Should().Be(before.LeaseUntilUtc, "un renouvellement refuse n'ecrit rien");
        (await locks.RenewAsync(_stationId, "poste", client.Token!.Value, TimeSpan.FromSeconds(5))).Should().BeTrue();
    }
}

/// <summary>La meme ecriture sur le fournisseur de production (ignore sans MariaDB) : c'est elle qui tient l'antenne.</summary>
[Collection("mariadb")]
public sealed class AirLockRenewalMariaDbTests
{
    private readonly MariaDbFixture _fx;
    public AirLockRenewalMariaDbTests(MariaDbFixture fx) => _fx = fx;

    private RadioDbContext Db() => new(RadioDbOptions.Build(DbProvider.MariaDb, _fx.ConnectionString!));

    [SkippableFact]
    public async Task Renewal_writes_the_lease_and_checks_holder_and_token_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db()) await db.Database.MigrateAsync();
        int stationId;
        using (var db = Db())
        {
            var st = new Station { Code = "BAIL" + Guid.NewGuid().ToString("N")[..6].ToUpperInvariant(), Name = "Bail", TimeZone = "UTC" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            stationId = st.Id;
        }
        var locks = new AirLockService(Db);
        var server = await locks.TryAcquireAsync(stationId, "srv", "Serveur", LockHolderKind.Server, TimeSpan.FromSeconds(10));
        server.Granted.Should().BeTrue();
        var firstLease = (await locks.GetAsync(stationId)).LeaseUntilUtc!.Value;

        (await locks.RenewAsync(stationId, "srv", server.Token!.Value, TimeSpan.FromMinutes(5))).Should().BeTrue();
        (await locks.GetAsync(stationId)).LeaseUntilUtc!.Value.Should().BeAfter(firstLease.AddMinutes(4), "le bail est ecrit");

        (await locks.RenewAsync(stationId, "srv", Guid.NewGuid(), TimeSpan.FromHours(1))).Should().BeFalse("mauvais jeton");
        (await locks.RenewAsync(stationId, "autre", server.Token!.Value, TimeSpan.FromHours(1))).Should().BeFalse("mauvais detenteur");

        // Le jeton de concurrence suit : une prise suivante, qui passe par le suivi d'EF, n'est pas refusee.
        var again = await locks.TryAcquireAsync(stationId, "srv", "Serveur", LockHolderKind.Server, TimeSpan.FromSeconds(10));
        again.Granted.Should().BeTrue();
        again.Token.Should().Be(server.Token);
        (await locks.ReleaseAsync(stationId, "srv", server.Token!.Value)).Should().BeTrue();
    }
}
