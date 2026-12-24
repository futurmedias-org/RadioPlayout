using System.Net;
using System.Net.Sockets;
using System.Text;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Server.Data;

namespace Radio.Server.Core.Secours;

/// <summary>
/// Le processus de secours (« radio-server secours », ADR-0051) : un <see cref="SecoursStation"/> par station couverte, deux boucles qui ne s'attendent pas. Boucle des lectures :
/// instantane toutes les secondes, stations toutes les 3 s, heures du log toutes les 30 s ; une base lente ou absente n'y coute qu'un avertissement, le dernier instantane
/// reste. Boucle des decisions : un tour par station au rythme du sondage d'Icecast. Le contexte fourni est en lecture seule (<see cref="RadioDbReadOnly"/>).
/// </summary>
public sealed class SecoursService : IAsyncDisposable
{
    private readonly SecoursReader _reader;
    private readonly SecoursOptions _o;
    private readonly ISecoursFactory _factory;
    private readonly ISourceMonitor _monitor;
    private readonly IClock _clock;
    private readonly Func<string, ILoggerFactory> _loggers;
    private readonly ILogger _log;
    private readonly CancellationTokenSource _cts = new();
    private readonly object _gate = new();
    private readonly Dictionary<int, SecoursStation> _stations = new();
    private Task? _readLoop;
    private Task? _tickLoop;
    private long _tickBeat;
    private volatile bool _ready;
    private string? _lastReadError;

    public SecoursService(Func<RadioDbContext> readOnlyDb, SecoursOptions options, ISecoursFactory? factory = null, ISourceMonitor? monitor = null, IClock? clock = null,
        ILoggerFactory? loggers = null, Func<string, ILoggerFactory>? stationLoggers = null)
    {
        _reader = new SecoursReader(readOnlyDb);
        _o = options;
        _clock = clock ?? SystemClock.Instance;
        _loggers = stationLoggers ?? (_ => loggers ?? NullLoggerFactory.Instance);
        _factory = factory ?? new SecoursFactory(options, _clock, _loggers);
        _monitor = monitor ?? new IcecastStatusMonitor(options.PollInterval, loggers?.CreateLogger<IcecastStatusMonitor>());
        _log = (ILogger?)loggers?.CreateLogger<SecoursService>() ?? NullLogger.Instance;
    }

    public IReadOnlyList<SecoursStation> Stations { get { lock (_gate) return _stations.Values.ToList(); } }

    /// <summary>Faux tant que la base n'a jamais repondu : un pod neuf sans instantane ne remplace pas l'ancien (sonde /healthz/ready).</summary>
    public bool IsReady => _ready;

    /// <summary>Vrai tant que la boucle des decisions tourne (sonde /healthz/live). Une base absente ne compte pas : le secours sert justement a ce moment-la.</summary>
    public bool IsAlive => DateTime.UtcNow.Ticks - Interlocked.Read(ref _tickBeat) < TimeSpan.FromSeconds(30).Ticks;

    public void Start()
    {
        Interlocked.Exchange(ref _tickBeat, DateTime.UtcNow.Ticks);
        _readLoop = Task.Run(() => ReadLoopAsync(_cts.Token));
        _tickLoop = Task.Run(() => TickLoopAsync(_cts.Token));
    }

    // ------------------------------------------------------------------ lectures

    private async Task ReadLoopAsync(CancellationToken ct)
    {
        var nextStations = DateTime.MinValue;
        var nextPlan = DateTime.MinValue;
        var nextReport = DateTime.UtcNow.AddMinutes(1);
        while (!ct.IsCancellationRequested)
        {
            var now = DateTime.UtcNow;
            try
            {
                if (now >= nextStations)
                {
                    nextStations = now + _o.StationsInterval;
                    await RefreshStationsAsync(ct);
                }
                bool planDue = now >= nextPlan;
                if (planDue) nextPlan = now + _o.PlanInterval;
                foreach (var station in Stations)
                {
                    station.Update(await ReadBoundedAsync(token => _reader.ReadLiveAsync(station.Info.Id, _clock.UtcNow, token), ct));
                    if (planDue) station.Update(await ReadBoundedAsync(token => _reader.ReadPlanAsync(station.Info, _clock.UtcNow, _o.LogHours, token), ct));
                }
                _ready = true;
                if (_lastReadError is not null) { _log.LogInformation("Secours : base de nouveau lisible"); _lastReadError = null; }
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception ex)
            {
                // Base absente ou schema plus ancien que cette image (migration pas encore passee) : on garde le dernier instantane, et on le dit une fois.
                if (_lastReadError != ex.Message) _log.LogWarning("Secours : base illisible, dernier instantane garde : {Error}", ex.Message);
                _lastReadError = ex.Message;
            }
            if (DateTime.UtcNow >= nextReport)
            {
                nextReport = DateTime.UtcNow.AddMinutes(1);
                foreach (var station in Stations) _log.LogInformation("Secours {Code} : {State}, encodeur {Encoder}{Relays}", station.Info.Code, station.State, station.OutputStatus?.State.ToString() ?? "aucun",
                    string.Concat(station.RelayStatuses.Select(r => $", relais {r.Name} {r.State}")));
            }
            try { await Task.Delay(_o.SnapshotInterval, ct); } catch (OperationCanceledException) { break; }
        }
    }

    /// <summary>Une lecture a la fois et jamais plus de 5 s : la boucle reprend vite si la base s'est figee.</summary>
    private static async Task<T> ReadBoundedAsync<T>(Func<CancellationToken, Task<T>> read, CancellationToken ct)
    {
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        cts.CancelAfter(TimeSpan.FromSeconds(5));
        return await read(cts.Token);
    }

    private async Task RefreshStationsAsync(CancellationToken ct)
    {
        var infos = await ReadBoundedAsync(token => _reader.ReadStationsAsync(_o.StationCodes, token), ct);
        var wanted = infos.ToDictionary(i => i.Id);
        List<SecoursStation> gone;
        lock (_gate)
        {
            gone = _stations.Values.Where(s => !wanted.ContainsKey(s.Info.Id)).ToList();
            foreach (var s in gone) _stations.Remove(s.Info.Id);
        }
        foreach (var station in gone)
        {
            _log.LogInformation("Secours {Code} : station desactivee ou retiree, secours arrete", station.Info.Code);
            await WaitTickAsync(station);
            await station.DisposeAsync();
        }
        foreach (var info in infos)
        {
            lock (_gate) { if (_stations.ContainsKey(info.Id)) continue; }
            var station = new SecoursStation(info, _o, _factory, _clock, _loggers(info.Code).CreateLogger<SecoursStation>(),
                refresh: token => _reader.ReadLiveAsync(info.Id, _clock.UtcNow, token));
            station.Update(await ReadBoundedAsync(token => _reader.ReadLiveAsync(info.Id, _clock.UtcNow, token), ct));
            station.Update(await ReadBoundedAsync(token => _reader.ReadPlanAsync(info, _clock.UtcNow, _o.LogHours, token), ct));
            lock (_gate) _stations[info.Id] = station;
            _log.LogInformation("Secours {Code} : station couverte", info.Code);
        }
    }

    private static async Task WaitTickAsync(SecoursStation station)
    {
        if (station.TickTask is { } task) { try { await task; } catch (Exception) { } }
    }

    // ------------------------------------------------------------------ decisions

    private async Task TickLoopAsync(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            Interlocked.Exchange(ref _tickBeat, DateTime.UtcNow.Ticks);
            foreach (var station in Stations)
            {
                if (station.TickTask is { IsCompleted: false }) continue; // son tour precedent tourne encore : aucune station n'attend une autre
                var primary = station.Primary;
                // Pas encore de sortie locale connue : le tour la cherche dans l'instantane ; rien d'autre ne se decide sans releve.
                var sample = primary is null ? IcecastStatusSample.Unreachable(_clock.UtcNow, "pas de sortie locale") : _monitor.Latest(primary.Host, primary.Port);
                station.TickTask = Task.Run(() => TickOneAsync(station, sample, ct), CancellationToken.None);
            }
            try { await Task.Delay(TickPeriod, ct); } catch (OperationCanceledException) { break; }
        }
    }

    /// <summary>Un peu plus vite que le sondage : un releve neuf est vu tout de suite.</summary>
    private TimeSpan TickPeriod => TimeSpan.FromTicks(Math.Max(TimeSpan.FromMilliseconds(10).Ticks, _o.PollInterval.Ticks / 5));

    private async Task TickOneAsync(SecoursStation station, IcecastStatusSample sample, CancellationToken ct)
    {
        try { await station.TickAsync(sample, ct); }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { }
        catch (Exception ex) { _log.LogError(ex, "Secours {Code} : tour en echec", station.Info.Code); }
    }

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        if (_readLoop is not null) { try { await _readLoop; } catch (Exception) { } }
        if (_tickLoop is not null) { try { await _tickLoop; } catch (Exception) { } }
        foreach (var station in Stations)
        {
            await WaitTickAsync(station);
            try { await station.DisposeAsync(); }
            catch (Exception ex) { _log.LogWarning("Secours {Code} : arret : {Error}", station.Info.Code, ex.Message); }
        }
        if (_monitor is IAsyncDisposable monitor) await monitor.DisposeAsync();
        _cts.Dispose();
    }
}

/// <summary>Sondes du pod de secours : /healthz/live et /healthz/ready, rien d'autre (HTTP/1.0 minimal, pas de serveur web dans ce processus).</summary>
public sealed class SecoursHealthEndpoint : IDisposable
{
    private readonly TcpListener _listener;
    private readonly SecoursService _service;
    private readonly CancellationTokenSource _cts = new();

    public SecoursHealthEndpoint(int port, SecoursService service)
    {
        _service = service;
        _listener = new TcpListener(IPAddress.Any, port);
        _listener.Start();
        _ = Task.Run(AcceptLoopAsync);
    }

    public int Port => ((IPEndPoint)_listener.LocalEndpoint).Port;

    private async Task AcceptLoopAsync()
    {
        while (!_cts.IsCancellationRequested)
        {
            TcpClient client;
            try { client = await _listener.AcceptTcpClientAsync(_cts.Token); }
            catch (Exception) { break; }
            _ = Task.Run(() => ServeAsync(client));
        }
    }

    private async Task ServeAsync(TcpClient client)
    {
        using (client)
        {
            try
            {
                using var cts = CancellationTokenSource.CreateLinkedTokenSource(_cts.Token);
                cts.CancelAfter(TimeSpan.FromSeconds(2));
                var stream = client.GetStream();
                var buffer = new byte[1024];
                int n = await stream.ReadAsync(buffer, cts.Token);
                string first = Encoding.ASCII.GetString(buffer, 0, n).Split('\n')[0];
                string[] parts = first.Split(' ');
                string path = parts.Length >= 2 ? parts[1] : "";
                (int code, string body) = path switch
                {
                    "/healthz/live" => _service.IsAlive ? (200, "ok") : (503, "boucle figee"),
                    "/healthz/ready" => _service.IsReady ? (200, "ok") : (503, "base jamais lue"),
                    _ => (404, "introuvable"),
                };
                string status = code switch { 200 => "OK", 503 => "Service Unavailable", _ => "Not Found" };
                await stream.WriteAsync(Encoding.ASCII.GetBytes($"HTTP/1.0 {code} {status}\r\nContent-Type: text/plain\r\nContent-Length: {body.Length}\r\nConnection: close\r\n\r\n{body}"), cts.Token);
            }
            catch (Exception) { }
        }
    }

    public void Dispose()
    {
        _cts.Cancel();
        try { _listener.Stop(); } catch (Exception) { }
        _cts.Dispose();
    }
}
