using System.Threading.Channels;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Core.Administration;
using Radio.Server.Data;

namespace Radio.Server.Api.Hosting;

/// <summary>Reglages du mode plusieurs stations (ADR-0049).</summary>
public sealed record StationHostingOptions
{
    /// <summary>« all » (toutes les stations actives) ou « list » (seulement <see cref="Codes"/>).</summary>
    public string Mode { get; init; } = "all";
    /// <summary>Codes hebergees en mode « list » (RADIO_STATIONS=A,B) ; ignore en mode « all ».</summary>
    public IReadOnlyList<string> Codes { get; init; } = Array.Empty<string>();
    /// <summary>Limite (RADIO_MAX_STATIONS, 10 par defaut) : au-dela, une station active reste en attente.</summary>
    public int MaxStations { get; init; } = DefaultMaxStations;
    /// <summary>Relecture de la table des stations (creation ou activation par un autre processus, la ligne de commande) : 3 s par defaut.</summary>
    public TimeSpan PollInterval { get; init; } = TimeSpan.FromSeconds(3);
    /// <summary>
    /// Une station dont la sante reste « en panne » (horloge audio figee) aussi longtemps est redemarree seule, sans toucher aux autres ; null =
    /// jamais. En mode une station, c'est le watchdog systemd ou la sonde du cluster qui relance le processus entier.
    /// </summary>
    public TimeSpan? RestartFailedAfter { get; init; } = TimeSpan.FromSeconds(60);

    public const int DefaultMaxStations = 10;

    /// <summary>
    /// Lit RADIO_STATIONS : « * » ou « all » = toutes les stations actives ; « A,B » = ces codes ; vide = null (mode une station).
    /// </summary>
    public static StationHostingOptions? Parse(string? stations, string? maxStations)
    {
        if (string.IsNullOrWhiteSpace(stations)) return null;
        int max = int.TryParse(maxStations, System.Globalization.NumberStyles.Integer, System.Globalization.CultureInfo.InvariantCulture, out int m) ? m : DefaultMaxStations;
        if (max < 1) throw new ArgumentException($"RADIO_MAX_STATIONS : {maxStations} (1 au moins)");
        string v = stations.Trim();
        if (v is "*" || v.Equals("all", StringComparison.OrdinalIgnoreCase)) return new StationHostingOptions { Mode = "all", MaxStations = max };
        var codes = v.Split(new[] { ',', ';', ' ' }, StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).Distinct(StringComparer.OrdinalIgnoreCase).ToList();
        return new StationHostingOptions { Mode = "list", Codes = codes, MaxStations = max };
    }
}

/// <summary>
/// Hebergement de plusieurs stations dans un processus (ADR-0049, « run --all », RADIO_STATIONS) : un <see cref="StationHost"/> par station
/// active, dans l'ordre de creation, jusqu'a la limite. La table des stations est relue toutes les quelques secondes (et tout de suite quand ce
/// processus cree, modifie ou supprime une station) : une station creee ou activee demarre a chaud, desactivee elle s'arrete proprement (verrou
/// rendu, encodeurs fermes), supprimee elle s'arrete puis disparait. Une station qui ne demarre pas reste « en erreur » avec la raison, sans
/// toucher aux autres, jusqu'a un nouvel essai (<see cref="RetryAsync"/>) ou un changement de son activation. Au-dela de la limite, une station
/// reste « en attente » et demarre des qu'une place se libere.
/// </summary>
public sealed class StationHostManager : IStationHosting, IAsyncDisposable
{
    /// <summary>Demarre une station (une station de la base, jeton d'annulation) ; leve une exception si elle ne demarre pas.</summary>
    public delegate Task<StationHost> StationStarter(Station station, CancellationToken ct);

    private sealed class Slot
    {
        public required string Code;
        public int StationId;
        public string State = StationHostingStates.Stopped;
        public string? Reason;
        public DateTime SinceUtc = DateTime.UtcNow;
        public StationHost? Host;
        public bool RetryRequested;
        public DateTime? FailedSinceUtc;
    }

    private readonly Func<RadioDbContext> _db;
    private readonly StationStarter _start;
    private readonly StationHostingOptions _o;
    private readonly ILogger _log;
    private readonly SemaphoreSlim _gate = new(1, 1);
    private readonly object _slotsLock = new();
    private readonly Dictionary<string, Slot> _slots = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _suspended = new(StringComparer.OrdinalIgnoreCase);
    private readonly List<IStationRuntimeObserver> _observers = new();
    private readonly Channel<bool> _wake = Channel.CreateBounded<bool>(new BoundedChannelOptions(1) { FullMode = BoundedChannelFullMode.DropWrite });
    private readonly CancellationTokenSource _cts = new();
    private Task? _loop;
    private bool _readFailed;

    public StationHostManager(Func<RadioDbContext> db, StationStarter start, StationHostingOptions options, ILogger? log = null)
    {
        _db = db;
        _start = start;
        _o = options;
        _log = log ?? NullLogger.Instance;
        StationChanges.Changed += OnStationChanged;
    }

    public string Mode => _o.Mode;
    public int MaxStations => _o.MaxStations;
    /// <summary>Tours de relecture faits (tests, diagnostic).</summary>
    public int Reconciliations { get; private set; }

    public IReadOnlyList<StationRuntime> Runtimes
    {
        get { lock (_slotsLock) return _slots.Values.Where(s => s.Host is not null && s.State == StationHostingStates.OnAir).OrderBy(s => s.StationId).Select(s => s.Host!.Runtime).ToList(); }
    }

    /// <summary>Stations a l'antenne ici (sante, watchdog).</summary>
    public IReadOnlyList<StationHost> Hosts
    {
        get { lock (_slotsLock) return _slots.Values.Where(s => s.Host is not null).OrderBy(s => s.StationId).Select(s => s.Host!).ToList(); }
    }

    public StationRuntime? Get(string code)
    {
        lock (_slotsLock) return _slots.TryGetValue(code ?? "", out var s) && s.Host is not null && s.State == StationHostingStates.OnAir ? s.Host.Runtime : null;
    }

    public StationHostingStatus Describe(string code, bool isEnabled)
    {
        lock (_slotsLock)
        {
            if (_slots.TryGetValue(code ?? "", out var s) && s.State != StationHostingStates.Stopped)
                return new(s.Code, s.Host is not null && s.State == StationHostingStates.OnAir, s.State, s.Reason, s.SinceUtc);
        }
        if (!isEnabled) return new(code ?? "", false, StationHostingStates.Stopped, "station désactivée", null);
        if (!Selected(code ?? "")) return new(code ?? "", false, StationHostingStates.Stopped, $"hors de la liste des stations de ce serveur (RADIO_STATIONS={string.Join(",", _o.Codes)})", null);
        if (IsSuspended(code ?? "")) return new(code ?? "", false, StationHostingStates.Stopping, "suppression en cours", null);
        // Station active que la relecture n'a pas encore vue (creee il y a moins de quelques secondes par un autre processus).
        return new(code ?? "", false, StationHostingStates.Starting, "démarrage dans quelques secondes", null);
    }

    private bool Selected(string code) => _o.Mode != "list" || _o.Codes.Contains(code, StringComparer.OrdinalIgnoreCase);

    private bool IsSuspended(string code) { lock (_slotsLock) return _suspended.Contains(code); }

    private void OnStationChanged(string code) => Refresh();

    public void Refresh() => _wake.Writer.TryWrite(true);

    public async Task ObserveAsync(IStationRuntimeObserver observer)
    {
        await _gate.WaitAsync();
        try
        {
            lock (_observers) _observers.Add(observer);
            foreach (var r in Runtimes) await observer.OnStartedAsync(r);
        }
        finally { _gate.Release(); }
    }

    public void Unobserve(IStationRuntimeObserver observer)
    {
        lock (_observers) _observers.Remove(observer);
    }

    /// <summary>Premiere relecture (stations actives demarrees), puis relecture periodique en tache de fond.</summary>
    public async Task StartAsync(CancellationToken ct = default)
    {
        await ReconcileAsync(ct);
        _loop ??= Task.Run(() => LoopAsync(_cts.Token));
    }

    private async Task LoopAsync(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            try
            {
                using (var timer = CancellationTokenSource.CreateLinkedTokenSource(ct))
                {
                    timer.CancelAfter(_o.PollInterval);
                    try { await _wake.Reader.ReadAsync(timer.Token); }
                    catch (OperationCanceledException) when (!ct.IsCancellationRequested) { }
                }
                await ReconcileAsync(ct);
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception ex) { _log.LogWarning("Hebergement des stations : relecture en echec : {Error}", ex.Message); }
        }
    }

    private sealed record Row(int Id, string Code, string Name, string TimeZone, bool IsEnabled);

    /// <summary>Relit la table des stations et met l'hebergement en accord : arrets d'abord (places liberees), puis demarrages dans l'ordre de creation.</summary>
    public async Task ReconcileAsync(CancellationToken ct = default)
    {
        await _gate.WaitAsync(ct);
        try
        {
            List<Row> rows;
            try
            {
                using var db = _db();
                rows = await db.Stations.AsNoTracking().OrderBy(s => s.Id).Select(s => new Row(s.Id, s.Code, s.Name, s.TimeZone, s.IsEnabled)).ToListAsync(ct);
                if (_readFailed) { _readFailed = false; _log.LogInformation("Hebergement des stations : base de nouveau lisible"); }
            }
            catch (Exception ex) when (ex is not OperationCanceledException)
            {
                // Base coupee : les stations a l'antenne continuent (elles rejouent leurs ecritures) ; rien n'est arrete sur une lecture manquee.
                if (!_readFailed) _log.LogWarning("Hebergement des stations : table des stations illisible ({Error}) ; les stations a l'antenne continuent", ex.Message);
                _readFailed = true;
                return;
            }
            Reconciliations++;
            var byCode = rows.ToDictionary(r => r.Code, StringComparer.OrdinalIgnoreCase);
            bool Wanted(Row r) => r.IsEnabled && Selected(r.Code) && !IsSuspended(r.Code);

            // 1. Arrets : desactivee, supprimee (ou recreee sous le meme code), retiree de la liste ; une station en erreur ou en attente qui n'est
            //    plus voulue redevient simplement arretee.
            foreach (var slot in SlotsSnapshot())
            {
                byCode.TryGetValue(slot.Code, out var row);
                bool gone = row is null || row.Id != slot.StationId;
                if (row is not null && !gone && Wanted(row)) continue;
                string reason = gone ? "station supprimée" : !row!.IsEnabled ? "station désactivée" : IsSuspended(slot.Code) ? "suppression en cours" : "hors de la liste des stations de ce serveur";
                if (slot.Host is not null) await StopAsync(slot, reason);
                if (gone) { lock (_slotsLock) _slots.Remove(slot.Code); }
                else SetState(slot, StationHostingStates.Stopped, reason);
            }

            // 2. Sante : une station dont l'horloge audio reste figee est redemarree seule.
            if (_o.RestartFailedAfter is { } restartAfter)
            {
                foreach (var slot in SlotsSnapshot().Where(s => s.Host is not null && s.State == StationHostingStates.OnAir))
                {
                    bool failed = slot.Host!.Health.Evaluate().Status == HealthStatus.Failed;
                    if (!failed) { slot.FailedSinceUtc = null; continue; }
                    slot.FailedSinceUtc ??= DateTime.UtcNow;
                    if (DateTime.UtcNow - slot.FailedSinceUtc < restartAfter) continue;
                    _log.LogError("Station {Code} : santé en panne depuis {Seconds:F0} s, redémarrage de cette station seulement", slot.Code, (DateTime.UtcNow - slot.FailedSinceUtc.Value).TotalSeconds);
                    await StopAsync(slot, "redémarrage après une panne de santé");
                    slot.FailedSinceUtc = null;
                    slot.RetryRequested = true;
                    SetState(slot, StationHostingStates.Stopped, "redémarrage après une panne de santé");
                }
            }

            // 3. Demarrages, dans l'ordre de creation, tant qu'il reste de la place ; au-dela : en attente.
            foreach (var row in rows.Where(Wanted))
            {
                Slot slot;
                lock (_slotsLock)
                {
                    if (!_slots.TryGetValue(row.Code, out slot!)) { slot = new Slot { Code = row.Code, StationId = row.Id }; _slots[row.Code] = slot; }
                }
                slot.StationId = row.Id;
                if (slot.Host is not null) continue;
                if (slot.State == StationHostingStates.Error && !slot.RetryRequested) continue;
                int running;
                lock (_slotsLock) running = _slots.Values.Count(s => s.Host is not null);
                if (running >= _o.MaxStations)
                {
                    slot.RetryRequested = false;
                    if (slot.State != StationHostingStates.Pending)
                        _log.LogWarning("Station {Code} en attente : limite de {Max} station(s) atteinte (RADIO_MAX_STATIONS)", row.Code, _o.MaxStations);
                    SetState(slot, StationHostingStates.Pending, $"limite de {_o.MaxStations} station(s) hébergée(s) atteinte (RADIO_MAX_STATIONS) : elle démarrera dès qu'une place se libère");
                    continue;
                }
                slot.RetryRequested = false;
                await StartSlotAsync(slot, row, ct);
            }
        }
        finally { _gate.Release(); }
    }

    private List<Slot> SlotsSnapshot() { lock (_slotsLock) return _slots.Values.ToList(); }

    private void SetState(Slot slot, string state, string? reason)
    {
        lock (_slotsLock)
        {
            if (slot.State != state || slot.Reason != reason) slot.SinceUtc = DateTime.UtcNow;
            slot.State = state;
            slot.Reason = reason;
        }
    }

    private async Task StartSlotAsync(Slot slot, Row row, CancellationToken ct)
    {
        SetState(slot, StationHostingStates.Starting, null);
        _log.LogInformation("Station {Code} : démarrage", row.Code);
        StationHost host;
        try
        {
            host = await _start(new Station { Id = row.Id, Code = row.Code, Name = row.Name, TimeZone = row.TimeZone, IsEnabled = row.IsEnabled }, ct);
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { SetState(slot, StationHostingStates.Stopped, "arrêt du serveur"); throw; }
        catch (Exception ex)
        {
            string reason = ex is ArgumentException or InvalidOperationException or IOException ? ex.Message : $"{ex.GetType().Name} : {ex.Message}";
            _log.LogError("Station {Code} en erreur au démarrage : {Reason}", row.Code, reason);
            SetState(slot, StationHostingStates.Error, "démarrage en échec : " + reason);
            return;
        }
        lock (_slotsLock) slot.Host = host;
        SetState(slot, StationHostingStates.OnAir, null);
        foreach (var o in Observers())
        {
            try { await o.OnStartedAsync(host.Runtime); }
            catch (Exception ex) { _log.LogWarning("Station {Code} : abonné au démarrage en échec : {Error}", row.Code, ex.Message); }
        }
        _log.LogInformation("Station {Code} à l'antenne ({Count}/{Max} station(s) hébergée(s))", row.Code, Hosts.Count, _o.MaxStations);
    }

    private List<IStationRuntimeObserver> Observers() { lock (_observers) return _observers.ToList(); }

    /// <summary>Arret propre : WebSocket de la station ferme, puis la station (verrou rendu, encodeurs fermes).</summary>
    private async Task StopAsync(Slot slot, string reason)
    {
        var host = slot.Host;
        if (host is null) return;
        SetState(slot, StationHostingStates.Stopping, reason);
        _log.LogInformation("Station {Code} : arrêt ({Reason})", slot.Code, reason);
        foreach (var o in Observers())
        {
            try { await o.OnStoppingAsync(host.Runtime); }
            catch (Exception ex) { _log.LogWarning("Station {Code} : abonné à l'arrêt en échec : {Error}", slot.Code, ex.Message); }
        }
        lock (_slotsLock) slot.Host = null;
        try { await host.DisposeAsync(); }
        catch (Exception ex) { _log.LogWarning("Station {Code} : arrêt incomplet : {Error}", slot.Code, ex.Message); }
        _log.LogInformation("Station {Code} arrêtée", slot.Code);
    }

    public async Task<StationHostingStatus> RetryAsync(string code, CancellationToken ct = default)
    {
        Station? row;
        using (var db = _db()) row = (await db.Stations.AsNoTracking().ToListAsync(ct)).FirstOrDefault(s => s.Code.Equals(code?.Trim(), StringComparison.OrdinalIgnoreCase));
        if (row is null) throw new InvalidOperationException($"Station inconnue : {code}");
        if (!row.IsEnabled) throw new InvalidOperationException($"La station {row.Code} est désactivée : activez-la pour la démarrer.");
        if (!Selected(row.Code)) throw new InvalidOperationException($"La station {row.Code} n'est pas dans la liste des stations de ce serveur (RADIO_STATIONS).");
        await _gate.WaitAsync(ct);
        try
        {
            lock (_slotsLock)
            {
                if (_slots.TryGetValue(row.Code, out var slot))
                {
                    if (slot.Host is not null) throw new InvalidOperationException($"La station {row.Code} est déjà à l'antenne.");
                    slot.RetryRequested = true;
                }
            }
        }
        finally { _gate.Release(); }
        _log.LogInformation("Station {Code} : nouvel essai demandé", row.Code);
        // Sans le jeton de la requete : un navigateur ferme pendant l'essai n'interrompt pas le demarrage de la station.
        await ReconcileAsync(CancellationToken.None);
        return Describe(row.Code, row.IsEnabled);
    }

    public async Task<IAsyncDisposable> SuspendAsync(string code, CancellationToken ct = default)
    {
        await _gate.WaitAsync(ct);
        try
        {
            lock (_slotsLock) _suspended.Add(code);
            Slot? slot;
            lock (_slotsLock) _slots.TryGetValue(code, out slot);
            if (slot?.Host is not null) await StopAsync(slot, "suppression en cours");
            if (slot is not null) SetState(slot, StationHostingStates.Stopping, "suppression en cours");
        }
        finally { _gate.Release(); }
        return new Suspension(this, code);
    }

    private sealed class Suspension : IAsyncDisposable
    {
        private readonly StationHostManager _owner;
        private readonly string _code;
        private int _done;
        public Suspension(StationHostManager owner, string code) { _owner = owner; _code = code; }

        public async ValueTask DisposeAsync()
        {
            if (Interlocked.Exchange(ref _done, 1) == 1) return;
            await _owner._gate.WaitAsync();
            try { lock (_owner._slotsLock) _owner._suspended.Remove(_code); }
            finally { _owner._gate.Release(); }
            await _owner.ReconcileAsync();
        }
    }

    /// <summary>Arret du processus : toutes les stations s'arretent en parallele (positions notees, verrous rendus).</summary>
    public async ValueTask DisposeAsync()
    {
        StationChanges.Changed -= OnStationChanged;
        _cts.Cancel();
        if (_loop is not null) { try { await _loop; } catch (Exception) { } }
        await _gate.WaitAsync();
        try
        {
            await Task.WhenAll(SlotsSnapshot().Where(s => s.Host is not null).Select(s => StopAsync(s, "arrêt du serveur")));
        }
        finally { _gate.Release(); }
        _cts.Dispose();
    }
}
