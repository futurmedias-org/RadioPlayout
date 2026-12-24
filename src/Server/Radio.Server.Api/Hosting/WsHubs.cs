using Microsoft.Extensions.Logging;
using Radio.Server.Data;

namespace Radio.Server.Api.Hosting;

/// <summary>
/// Un <see cref="WsHub"/> par station a l'antenne dans ce processus (ADR-0049) : cree quand la station demarre, ferme (1001
/// « station_not_hosted ») avant qu'elle ne s'arrete. Le point d'entree /ws/stations/{code} y trouve le hub de la station demandee.
/// </summary>
internal sealed class WsHubs : IStationRuntimeObserver, IAsyncDisposable
{
    private readonly TimeSpan _period;
    private readonly ILoggerFactory? _loggers;
    private readonly Func<RadioDbContext> _db;
    private readonly Dictionary<string, WsHub> _hubs = new(StringComparer.OrdinalIgnoreCase);
    private readonly object _gate = new();
    private bool _started;
    private bool _disposed;

    public WsHubs(TimeSpan period, ILoggerFactory? loggers, Func<RadioDbContext> db)
    {
        _period = period;
        _loggers = loggers;
        _db = db;
    }

    public WsHub? Get(string code)
    {
        lock (_gate) return _hubs.TryGetValue(code ?? "", out var h) ? h : null;
    }

    /// <summary>Le hub de la seule station (mode une station, tests) ; null sinon.</summary>
    public WsHub? Single
    {
        get { lock (_gate) return _hubs.Count == 1 ? _hubs.Values.First() : null; }
    }

    /// <summary>Les hubs ne diffusent qu'une fois l'API a l'ecoute (comme avant : demarrage apres StartAsync de Kestrel).</summary>
    public void Start()
    {
        List<WsHub> hubs;
        lock (_gate) { _started = true; hubs = _hubs.Values.ToList(); }
        foreach (var h in hubs) h.Start();
    }

    public Task OnStartedAsync(StationRuntime runtime)
    {
        var hub = new WsHub(runtime, _period, _loggers?.CreateLogger<WsHub>(), _db);
        WsHub? previous;
        bool start;
        lock (_gate)
        {
            if (_disposed) return hub.DisposeAsync().AsTask();
            _hubs.TryGetValue(runtime.StationCode, out previous);
            _hubs[runtime.StationCode] = hub;
            start = _started;
        }
        if (start) hub.Start();
        return previous is null ? Task.CompletedTask : previous.CloseForStationStopAsync().AsTask();
    }

    public async Task OnStoppingAsync(StationRuntime runtime)
    {
        WsHub? hub;
        lock (_gate)
        {
            if (!_hubs.TryGetValue(runtime.StationCode, out hub) || !ReferenceEquals(hub.Runtime, runtime)) return;
            _hubs.Remove(runtime.StationCode);
        }
        await hub.CloseForStationStopAsync();
    }

    public async ValueTask DisposeAsync()
    {
        List<WsHub> hubs;
        lock (_gate) { _disposed = true; hubs = _hubs.Values.ToList(); _hubs.Clear(); }
        foreach (var h in hubs) await h.DisposeAsync();
    }
}
