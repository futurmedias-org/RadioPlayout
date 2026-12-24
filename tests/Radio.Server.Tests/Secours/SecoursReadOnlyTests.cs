using System.Collections.Concurrent;
using System.Diagnostics;
using System.Text;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Secours;
using Radio.Server.Data;
using Radio.Server.Encoders;
using Xunit;
using static Radio.Server.Tests.Secours.SecoursTestData;

namespace Radio.Server.Tests.Secours;

/// <summary>
/// Propriete centrale du secours (ADR-0051) : il n'ecrit jamais en base, il ne peut donc ni gener le serveur, ni lui voler l'antenne. Deux preuves : la garde refuse toute
/// ecriture, et un cycle complet (veille, perte de la source, jeu du moteur, retour) laisse la base identique, octet pour octet, avec des SELECT seulement.
/// </summary>
public sealed class SecoursReadOnlyTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly int _stationId;

    public SecoursReadOnlyTests()
    {
        using var db = _database.Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "UTC" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Guarded(ReadOnlyCommandGuard? guard = null) => new(RadioDbReadOnly.Guarded(_database.Options, guard));

    [Fact]
    public async Task Every_way_of_writing_is_refused()
    {
        using (var db = Guarded())
        {
            db.Stations.Add(new Station { Code = "AUTRE", Name = "Autre" });
            await db.Invoking(d => d.SaveChangesAsync()).Should().ThrowAsync<ReadOnlyViolationException>();
            db.Invoking(d => d.SaveChanges()).Should().Throw<ReadOnlyViolationException>();
        }
        using (var db = Guarded())
        {
            await db.Invoking(d => d.AirLocks.Where(l => l.StationId == 1).ExecuteDeleteAsync()).Should().ThrowAsync<ReadOnlyViolationException>();
            await db.Invoking(d => d.Stations.ExecuteUpdateAsync(s => s.SetProperty(x => x.Name, "x"))).Should().ThrowAsync<ReadOnlyViolationException>();
            await db.Invoking(d => d.Database.ExecuteSqlRawAsync("INSERT INTO Incidents (StationId) VALUES (1)")).Should().ThrowAsync<ReadOnlyViolationException>();
            await db.Invoking(d => d.Database.ExecuteSqlRawAsync("SELECT 1; DELETE FROM Stations")).Should().ThrowAsync<ReadOnlyViolationException>();
        }
        using var check = _database.Db();
        (await check.Stations.CountAsync()).Should().Be(1, "rien n'est passe");
        (await Guarded().Stations.CountAsync()).Should().Be(1, "une lecture passe");
    }

    [Theory]
    [InlineData("SELECT * FROM x", true)]
    [InlineData("  select 1;", true)]
    [InlineData("SELECT 1; SELECT 2;", true)]
    [InlineData("-- commentaire\nSELECT 1", true)]
    [InlineData("/* TagWith */ SELECT 1", true)]
    [InlineData("SHOW TABLES", true)]
    [InlineData("PRAGMA table_info('x')", true)]
    [InlineData("PRAGMA journal_mode = WAL", false)]
    [InlineData("UPDATE x SET y = 1", false)]
    [InlineData("DELETE FROM x", false)]
    [InlineData("INSERT INTO x VALUES (1)", false)]
    [InlineData("REPLACE INTO x VALUES (1)", false)]
    [InlineData("CREATE TABLE x (y int)", false)]
    [InlineData("SELECT 1; DROP TABLE x", false)]
    [InlineData("SELECT * FROM x FOR UPDATE", false)]
    [InlineData("SELECT * FROM x LOCK IN SHARE MODE", false)]
    public void Only_plain_reads_pass(string sql, bool expected) => ReadOnlyCommandGuard.IsReadOnly(sql).Should().Be(expected);

    /// <summary>Tout le contenu de la base, table par table, en texte : la moindre ligne changee (verrou, as-run, incident, version de synchronisation, scan) se voit.</summary>
    private string Dump()
    {
        using var db = _database.Db();
        var connection = db.Database.GetDbConnection();
        connection.Open();
        var tables = new List<string>();
        using (var list = connection.CreateCommand())
        {
            list.CommandText = "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name";
            using var r = list.ExecuteReader();
            while (r.Read()) tables.Add(r.GetString(0));
        }
        var text = new StringBuilder();
        foreach (var table in tables)
        {
            text.Append('[').Append(table).AppendLine("]");
            using var select = connection.CreateCommand();
            select.CommandText = $"SELECT * FROM \"{table}\" ORDER BY 1";
            using var r = select.ExecuteReader();
            while (r.Read())
            {
                for (int i = 0; i < r.FieldCount; i++) text.Append(r.IsDBNull(i) ? "NULL" : Convert.ToString(r.GetValue(i), System.Globalization.CultureInfo.InvariantCulture)).Append('|');
                text.AppendLine();
            }
        }
        return text.ToString();
    }

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(20); }
    }

    [Fact]
    public async Task A_whole_cycle_of_the_service_writes_nothing()
    {
        // Une station avec ce qui attire les ecritures : une ligne a l'antenne, une suite, un verrou expire, une sortie locale, une sortie relayee, une heure de log.
        var now = DateTime.UtcNow;
        var hour = new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc).AddHours(1);
        await using (var writer = new Radio.Server.Core.DurableWriter(_database.Db))
        {
            var pl = await new Radio.Server.Core.PlaylistStore(_stationId, _database.Db, writer).LoadAsync();
            var a = Next("A", 0, ms: 200_000);
            a.Status = EntryStatus.Playing;
            a.StartedAtUtc = now.AddSeconds(-20);
            a.AirAnchorUtc = now.AddSeconds(-20);
            pl.Append(a);
            pl.Append(Next("B", 0));
            (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
        }
        using (var db = _database.Db())
        {
            db.AirLocks.Add(new AirLock { StationId = _stationId, HolderKind = (int)LockHolderKind.Server, HolderId = "ancien:server", HolderName = "Ancien", Token = Guid.NewGuid(), LeaseUntilUtc = now.AddSeconds(-30) });
            db.LogHours.Add(new LogHourRow { StationId = _stationId, HourStartUtc = hour, LogListId = 0, State = 0, ClockName = "Horloge", Entries = { new LogEntryRow { StationId = _stationId, Position = 0, Title = "Du log", Artist = "Artiste", FilePath = "const:480000", DurationMs = 10_000, ScheduledAtUtc = hour } } });
            db.SaveChanges();
        }
        var service = new EncoderProfileService(_database.Db);
        var local = await service.SaveAsync(Local() with { Id = 0, StationId = _stationId });
        await service.SaveAsync(External() with { Id = 0, StationId = _stationId });
        await service.SetRelayAsync(_stationId, "externe", "/radio");
        Radio.Server.Data.SyncVersionStore.Log.Should().NotBeNull();
        string before = Dump();

        var commands = new ConcurrentQueue<string>();
        var guard = new ReadOnlyCommandGuard { Observer = commands.Enqueue };
        var options = new SecoursOptions
        {
            FfmpegPath = "ffmpeg",
            CheckFilesExist = false,
            Icecast = new HouseIcecastOptions("icecast-local"),
            Decoders = new ConstDecoderFactory(),
            Engine = new AudioEngineOptions(PlayerRingSeconds: 2),
            PollInterval = TimeSpan.FromMilliseconds(20),
            SnapshotInterval = TimeSpan.FromMilliseconds(30),
            StationsInterval = TimeSpan.FromMilliseconds(60),
            PlanInterval = TimeSpan.FromMilliseconds(100),
            ReturnDelay = TimeSpan.FromMilliseconds(100),
            ReturnFade = TimeSpan.FromMilliseconds(100),
        };
        var monitor = new FakeMonitor();
        var factory = new WithRealPlayout(options);
        monitor.SourceOn("/radio");
        var readOnly = RadioDbReadOnly.Guarded(_database.Options, guard);
        await using (var secours = new SecoursService(() => new RadioDbContext(readOnly), options, factory, monitor))
        {
            secours.Start();
            await WaitUntil(() => secours.Stations.Count == 1 && secours.Stations[0].State == SecoursState.Standby, 10, "en veille");
            secours.IsReady.Should().BeTrue();
            secours.IsAlive.Should().BeTrue();
            factory.Inner.Relays.Should().ContainSingle().Which.Url.Should().Be("http://icecast-local:8000/radio");
            await Task.Delay(200);

            monitor.SourceOn(); // la source disparait
            await WaitUntil(() => secours.Stations[0].State == SecoursState.OnAir, 5, "le secours prend le relais");
            await WaitUntil(() => secours.Stations[0].Current?.Title == "A", 5, "A reprend");
            secours.Stations[0].Position.TotalSeconds.Should().BeGreaterThan(19.5);
            await Task.Delay(300);

            monitor.SourceOn("/radio"); // elle revient
            await WaitUntil(() => secours.Stations[0].State == SecoursState.Standby, 5, "retour au silence");
            factory.Inner.Outputs.Single().Source.Should().BeNull();
            local.Id.Should().BeGreaterThan(0);
        }

        commands.Should().NotBeEmpty();
        commands.Where(c => !c.TrimStart().StartsWith("SELECT", StringComparison.OrdinalIgnoreCase)).Should().BeEmpty("une lecture seule ne fait que des SELECT");
        Dump().Should().Be(before, "ni verrou, ni as-run, ni incident, ni version de synchronisation, ni playlist : rien ne bouge");
    }

    /// <summary>Faux encodeur et faux relais, vrai moteur : ce qui ecrirait, s'il ecrivait, c'est le moteur et ses abonnes.</summary>
    private sealed class WithRealPlayout : ISecoursFactory
    {
        private readonly SecoursOptions _options;
        public readonly FakeFactory Inner = new();
        public WithRealPlayout(SecoursOptions options) => _options = options;
        public ISecoursOutput CreateOutput(SecoursStationInfo station, EncoderProfileDto secoursProfile) => Inner.CreateOutput(station, secoursProfile);
        public ISecoursPlayout CreatePlayout(SecoursStationInfo station) => new SecoursPlayout(station, _options);
        public IStreamRelay CreateRelay(SecoursStationInfo station, EncoderProfileDto target, string inputUrl) => Inner.CreateRelay(station, target, inputUrl);
    }

    [Fact]
    public async Task A_database_that_disappears_leaves_the_last_snapshot_in_place()
    {
        var now = DateTime.UtcNow;
        await new EncoderProfileService(_database.Db).SaveAsync(Local() with { Id = 0, StationId = _stationId });
        var options = new SecoursOptions
        {
            FfmpegPath = "ffmpeg",
            CheckFilesExist = false,
            Icecast = new HouseIcecastOptions("icecast-local"),
            InitialGrace = TimeSpan.Zero,
            PollInterval = TimeSpan.FromMilliseconds(20),
            SnapshotInterval = TimeSpan.FromMilliseconds(30),
            StationsInterval = TimeSpan.FromMilliseconds(60),
            LossRefreshTimeout = TimeSpan.FromMilliseconds(100),
        };
        await using (var writer = new Radio.Server.Core.DurableWriter(_database.Db))
        {
            var pl = await new Radio.Server.Core.PlaylistStore(_stationId, _database.Db, writer).LoadAsync();
            var a = Next("A", 0);
            a.Status = EntryStatus.Playing;
            a.StartedAtUtc = now;
            pl.Append(a);
            (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
        }
        var monitor = new FakeMonitor();
        monitor.SourceOn("/radio");
        var factory = new FakeFactory();
        bool broken = false;
        var readOnly = RadioDbReadOnly.Guarded(_database.Options);
        await using var secours = new SecoursService(() => broken ? throw new InvalidOperationException("base injoignable") : new RadioDbContext(readOnly), options, factory, monitor);
        secours.Start();
        await WaitUntil(() => secours.Stations.Count == 1 && secours.Stations[0].State == SecoursState.Standby, 10, "en veille");

        broken = true;
        await Task.Delay(150);
        monitor.SourceOn();
        await WaitUntil(() => secours.Stations[0].State == SecoursState.OnAir, 5, "le secours joue sans la base");
        factory.Playouts.Single().StartedWith!.OnAirLine!.Title.Should().Be("A");
        secours.IsAlive.Should().BeTrue("la base absente ne relance pas le pod");
    }

    [Fact]
    public async Task A_disabled_station_is_no_longer_covered()
    {
        await new EncoderProfileService(_database.Db).SaveAsync(Local() with { Id = 0, StationId = _stationId });
        var options = new SecoursOptions
        {
            FfmpegPath = "ffmpeg",
            Icecast = new HouseIcecastOptions("icecast-local"),
            PollInterval = TimeSpan.FromMilliseconds(20),
            SnapshotInterval = TimeSpan.FromMilliseconds(30),
            StationsInterval = TimeSpan.FromMilliseconds(30),
        };
        var monitor = new FakeMonitor();
        monitor.SourceOn("/radio");
        var factory = new FakeFactory();
        var readOnly = RadioDbReadOnly.Guarded(_database.Options);
        await using var secours = new SecoursService(() => new RadioDbContext(readOnly), options, factory, monitor);
        secours.Start();
        await WaitUntil(() => factory.Outputs.Count == 1, 10, "encodeur demarre");
        using (var db = _database.Db())
        {
            (await db.Stations.FirstAsync()).IsEnabled = false;
            await db.SaveChangesAsync();
        }
        await WaitUntil(() => secours.Stations.Count == 0, 5, "station retiree");
        factory.Outputs.Single().Disposed.Should().BeTrue("le serveur l'arrete : sa source disparait et le secours ne doit pas la remplacer");
    }

    [Fact]
    public async Task A_station_outside_the_list_is_not_covered()
    {
        using (var db = _database.Db())
        {
            db.Stations.Add(new Station { Code = "AUTRE", Name = "Autre", TimeZone = "UTC" });
            await db.SaveChangesAsync();
        }
        var readOnly = RadioDbReadOnly.Guarded(_database.Options);
        var reader = new SecoursReader(() => new RadioDbContext(readOnly));
        (await reader.ReadStationsAsync(new[] { "radio" })).Select(s => s.Code).Should().Equal("RADIO");
        (await reader.ReadStationsAsync(null)).Should().HaveCount(2);
    }
}

/// <summary>Sondes du pod : vivant tant que la boucle tourne, pret quand la base a repondu une fois, rien d'autre sur ce port.</summary>
public sealed class SecoursHealthEndpointTests : IDisposable
{
    private readonly TestDatabase _database = new();
    public void Dispose() => _database.Dispose();

    [Fact]
    public async Task Live_and_ready_answer_and_nothing_else_does()
    {
        using (var db = _database.Db()) db.Database.EnsureCreated();
        var readOnly = RadioDbReadOnly.Guarded(_database.Options);
        bool broken = true;
        var options = new SecoursOptions { FfmpegPath = "ffmpeg", SnapshotInterval = TimeSpan.FromMilliseconds(30), StationsInterval = TimeSpan.FromMilliseconds(30) };
        await using var secours = new SecoursService(() => broken ? throw new InvalidOperationException("base injoignable") : new RadioDbContext(readOnly), options, new FakeFactory(), new FakeMonitor());
        secours.Start();
        using var probe = new SecoursHealthEndpoint(0, secours);
        using var http = new HttpClient { BaseAddress = new Uri($"http://127.0.0.1:{probe.Port}") };

        (await http.GetAsync("/healthz/live")).StatusCode.Should().Be(System.Net.HttpStatusCode.OK, "la base absente ne relance jamais le pod");
        (await http.GetAsync("/healthz/ready")).StatusCode.Should().Be(System.Net.HttpStatusCode.ServiceUnavailable, "un pod neuf sans instantane ne remplace pas l'ancien");
        (await http.GetAsync("/")).StatusCode.Should().Be(System.Net.HttpStatusCode.NotFound);

        broken = false;
        var sw = Stopwatch.StartNew();
        while (!secours.IsReady && sw.Elapsed.TotalSeconds < 5) await Task.Delay(20);
        (await http.GetAsync("/healthz/ready")).StatusCode.Should().Be(System.Net.HttpStatusCode.OK);
    }
}
