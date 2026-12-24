using System.Threading.Channels;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Api;

/// <summary>
/// Diffusion des versions de synchronisation d'une station (contrat 1.14, ADR-0048) aux postes connectes au WebSocket. Deux sources : le signal
/// en memoire quand l'enregistrement vient de ce processus (API, administration web, generation automatique), et une lecture de la
/// table toutes les <see cref="PollInterval"/> pour ce qui vient d'un autre processus (ligne de commande lancee dans le pod). Les changements
/// rapproches sont regroupes (<see cref="Coalesce"/>) : un seul message « sync » avec les domaines changes et leurs versions.
/// La reference (dernieres versions diffusees) n'est tenue que tant qu'un poste ecoute : aucune lecture de la base sans poste connecte. Un poste
/// qui arrive recoit la reference sous le meme verrou que les diffusions : il ne rate aucun changement et n'en recoit aucun en double.
/// </summary>
public sealed class SyncBroadcaster : IAsyncDisposable
{
    public static readonly TimeSpan DefaultPollInterval = TimeSpan.FromSeconds(2);
    public static readonly TimeSpan DefaultCoalesce = TimeSpan.FromMilliseconds(500);

    private readonly Func<RadioDbContext> _db;
    private readonly Action<SyncVersionsDto> _publish;
    private readonly ILogger _log;
    private readonly Channel<bool> _wake = Channel.CreateBounded<bool>(new BoundedChannelOptions(1) { FullMode = BoundedChannelFullMode.DropWrite });
    private readonly CancellationTokenSource _cts = new();
    private readonly object _gate = new();
    private Dictionary<string, long>? _baseline;
    private int _members;
    private Task? _loop;
    private bool _readFailed;

    public SyncBroadcaster(Func<RadioDbContext> db, int stationId, string stationCode, Action<SyncVersionsDto> publish, ILogger? log = null, TimeSpan? pollInterval = null, TimeSpan? coalesce = null)
    {
        _db = db;
        StationId = stationId;
        StationCode = stationCode;
        _publish = publish;
        _log = log ?? NullLogger.Instance;
        PollInterval = pollInterval ?? DefaultPollInterval;
        Coalesce = coalesce ?? DefaultCoalesce;
        SyncSignal.Changed += OnSignal;
    }

    public int StationId { get; }
    public string StationCode { get; }
    public TimeSpan PollInterval { get; }
    public TimeSpan Coalesce { get; }
    /// <summary>Messages « sync » diffuses depuis le demarrage (tests, diagnostic).</summary>
    public int Published { get; private set; }

    private void OnSignal(int stationId)
    {
        if (stationId == StationId) _wake.Writer.TryWrite(true);
    }

    public void Start() => _loop ??= Task.Run(LoopAsync);

    /// <summary>
    /// Un poste arrive : la reference est etablie si besoin (lecture de la base), puis <paramref name="join"/> s'execute sous le verrou des
    /// diffusions avec les versions completes (null si la base ne repond pas) : il ajoute le poste a la diffusion et lui poste ces versions.
    /// </summary>
    public async Task JoinAsync(Action<SyncVersionsDto?> join)
    {
        Dictionary<string, long>? fresh = null;
        bool needRead;
        lock (_gate) needRead = _baseline is null;
        if (needRead) fresh = await TryReadAsync(CancellationToken.None);
        lock (_gate)
        {
            if (_baseline is null && fresh is not null) _baseline = fresh;
            _members++;
            join(_baseline is null ? null : Dto(_baseline, full: true));
        }
    }

    /// <summary>Un poste part ; sans poste, la reference est oubliee (elle sera relue a la prochaine arrivee).</summary>
    public void Leave()
    {
        lock (_gate)
        {
            if (_members > 0) _members--;
            if (_members == 0) _baseline = null;
        }
    }

    /// <summary>Versions completes lues dans la base (GET S/sync) ; null si la base ne repond pas.</summary>
    public async Task<SyncVersionsDto?> ReadFullAsync(CancellationToken ct = default)
        => await TryReadAsync(ct) is { } v ? Dto(v, full: true) : null;

    private SyncVersionsDto Dto(Dictionary<string, long> versions, bool full)
        => new(StationId, StationCode, new Dictionary<string, long>(versions, StringComparer.Ordinal), full, DateTime.UtcNow);

    private async Task<Dictionary<string, long>?> TryReadAsync(CancellationToken ct)
    {
        try
        {
            using var db = _db();
            var v = await SyncVersionStore.ReadAsync(db, StationId, ct);
            if (_readFailed) { _readFailed = false; _log.LogInformation("Synchronisation : versions de nouveau lisibles"); }
            return v;
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { throw; }
        catch (Exception ex)
        {
            // Une seule ligne tant que l'echec dure (base SQLite non migree, base coupee) : la lecture suivante reessaie.
            if (!_readFailed) _log.LogWarning("Synchronisation : versions illisibles ({Error}) ; lancez « radio-server migrate » si la table SyncVersions manque", ex.Message);
            _readFailed = true;
            return null;
        }
    }

    private async Task LoopAsync()
    {
        var ct = _cts.Token;
        while (!ct.IsCancellationRequested)
        {
            try
            {
                bool signaled = await WaitAsync(PollInterval, ct);
                bool active;
                lock (_gate) active = _members > 0;
                if (!active) continue;
                // Regroupement : ce qui arrive pendant ce delai part dans le meme message.
                if (signaled) await Task.Delay(Coalesce, ct);
                while (_wake.Reader.TryRead(out _)) { }
                await CheckAsync(ct);
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception ex) { _log.LogWarning("Synchronisation : diffusion en echec : {Error}", ex.Message); }
        }
    }

    private async Task<bool> WaitAsync(TimeSpan timeout, CancellationToken ct)
    {
        using var timer = CancellationTokenSource.CreateLinkedTokenSource(ct);
        timer.CancelAfter(timeout);
        try
        {
            await _wake.Reader.ReadAsync(timer.Token);
            return true;
        }
        catch (OperationCanceledException) when (!ct.IsCancellationRequested) { return false; }
    }

    /// <summary>Lit la table et diffuse les domaines dont la version a change depuis la reference (aucun message s'il n'y en a pas).</summary>
    public async Task CheckAsync(CancellationToken ct = default)
    {
        var fresh = await TryReadAsync(ct);
        if (fresh is null) return;
        lock (_gate)
        {
            if (_members == 0) return;
            if (_baseline is null) { _baseline = fresh; return; }
            var changed = new Dictionary<string, long>(StringComparer.Ordinal);
            foreach (var (domain, version) in fresh)
                if (!_baseline.TryGetValue(domain, out long known) || known != version) changed[domain] = version;
            if (changed.Count == 0) return;
            foreach (var (domain, version) in changed) _baseline[domain] = version;
            Published++;
            _publish(new SyncVersionsDto(StationId, StationCode, changed, Full: false, DateTime.UtcNow));
        }
    }

    public async ValueTask DisposeAsync()
    {
        SyncSignal.Changed -= OnSignal;
        _cts.Cancel();
        if (_loop is not null) { try { await _loop; } catch (Exception) { } }
        _cts.Dispose();
    }
}
