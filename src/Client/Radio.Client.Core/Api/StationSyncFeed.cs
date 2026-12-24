using System.Net;
using System.Text.Json;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Client.Core.Api;

/// <summary>
/// Ce dont le flux de synchronisation a besoin de la liaison de station : les messages du WebSocket, son etat, et la lecture des versions
/// par l'API (GET S/sync). <see cref="HttpStationLink"/> l'implemente ; les tests le simulent.
/// </summary>
public interface ISyncSource
{
    /// <summary>Message autre que l'etat (type, JSON brut), sur le thread du socket.</summary>
    event Action<string, JsonElement>? EventReceived;
    event Action<bool>? WebSocketChanged;
    bool IsWebSocketConnected { get; }
    /// <summary>Versions completes de la station (contrat 1.14) ; un serveur 1.13 repond 404.</summary>
    Task<SyncVersionsDto> GetSyncAsync(CancellationToken ct = default);
}

/// <summary>
/// Flux de synchronisation du poste (contrat 1.14, ADR-0048 du serveur) : le serveur tient une version par domaine (catégories, médiathèque,
/// horloges…) ; le poste garde celles qu'il connait et signale les domaines dont la version differe (<see cref="Changed"/>), pour que les ecrans
/// concernes se rechargent.
/// <list type="bullet">
/// <item>WebSocket ouvert : message « sync » (versions completes a l'ouverture, puis domaines changes) ; la reconnexion apres une coupure
/// compare donc tout de suite ce qui a change pendant la coupure.</item>
/// <item>WebSocket coupe : lecture de GET S/sync toutes les <see cref="FallbackInterval"/> (30 s) ; un serveur sans le point d'entree (404)
/// n'est plus interroge jusqu'a la prochaine ouverture du socket.</item>
/// <item>Premiere version connue d'un domaine : reference, sans rechargement (les ecrans lisent leurs donnees a l'ouverture). Le flux lit les
/// versions des son demarrage pour que cette reference precede les ecrans.</item>
/// </list>
/// Une version differente dans un sens ou dans l'autre (base restauree) compte comme un changement. <see cref="Changed"/> est leve hors de tout
/// verrou, sur le thread du socket ou du minuteur : les abonnes d'interface basculent sur leur fil.
/// </summary>
public sealed class StationSyncFeed : IAsyncDisposable
{
    public static readonly TimeSpan DefaultFallbackInterval = TimeSpan.FromSeconds(30);

    private readonly ISyncSource _source;
    private readonly ILogger _log;
    private readonly Dictionary<string, long> _known = new(StringComparer.Ordinal);
    private readonly object _gate = new();
    private readonly CancellationTokenSource _cts = new();
    private readonly SemaphoreSlim _pollWake = new(0, 1);
    private Task? _loop;
    private volatile bool _unsupported;

    public StationSyncFeed(ISyncSource source, ILogger? log = null, TimeSpan? fallbackInterval = null)
    {
        _source = source;
        _log = log ?? NullLogger.Instance;
        FallbackInterval = fallbackInterval ?? DefaultFallbackInterval;
        source.EventReceived += OnEvent;
        source.WebSocketChanged += OnWebSocketChanged;
    }

    /// <summary>Periode de lecture de GET S/sync tant que le WebSocket est coupe.</summary>
    public TimeSpan FallbackInterval { get; }

    /// <summary>Domaines dont la version vient de changer (au moins un).</summary>
    public event Action<IReadOnlyCollection<string>>? Changed;

    /// <summary>Le serveur ne connait pas la synchronisation (contrat 1.13 : GET S/sync en 404) : plus de lecture jusqu'a la prochaine ouverture du socket.</summary>
    public bool IsUnsupported => _unsupported;

    /// <summary>Lectures de GET S/sync faites (tests, diagnostic).</summary>
    public int Polls { get; private set; }

    /// <summary>Versions connues (copie).</summary>
    public IReadOnlyDictionary<string, long> Known
    {
        get { lock (_gate) return new Dictionary<string, long>(_known, StringComparer.Ordinal); }
    }

    /// <summary>Demarre la lecture de secours et lit tout de suite les versions de reference (sauf si le socket les a deja donnees).</summary>
    public void Start()
    {
        if (_loop is not null) return;
        _loop = Task.Run(LoopAsync);
    }

    private void OnWebSocketChanged(bool connected)
    {
        // Socket rouvert : le serveur envoie les versions completes, qui rattrapent la coupure ; un serveur 1.13 peut avoir ete mis a jour.
        if (connected) _unsupported = false;
        else WakePoll();
    }

    private void WakePoll()
    {
        try { if (_pollWake.CurrentCount == 0) _pollWake.Release(); } catch (SemaphoreFullException) { } catch (ObjectDisposedException) { }
    }

    private void OnEvent(string type, JsonElement data)
    {
        if (type != "sync" || data.ValueKind != JsonValueKind.Object) return;
        try
        {
            var dto = data.Deserialize(ApiClient.Info<SyncVersionsDto>());
            if (dto is not null) Apply(dto);
        }
        catch (Exception ex) when (ex is JsonException or NotSupportedException or InvalidOperationException)
        {
            _log.LogWarning("Synchronisation : message illisible : {Error}", ex.Message);
        }
    }

    /// <summary>Compare les versions recues a celles connues, les retient et signale les domaines changes. Rend ces domaines.</summary>
    public IReadOnlyCollection<string> Apply(SyncVersionsDto dto)
    {
        var changed = new List<string>();
        lock (_gate)
        {
            foreach (var (domain, version) in dto.Versions)
            {
                if (_known.TryGetValue(domain, out long known))
                {
                    if (known != version) changed.Add(domain);
                }
                // Premiere version connue : reference seulement.
                _known[domain] = version;
            }
        }
        if (changed.Count > 0)
        {
            try { Changed?.Invoke(changed); }
            catch (Exception ex) { _log.LogWarning("Synchronisation : rechargement en echec : {Error}", ex.Message); }
        }
        return changed;
    }

    /// <summary>Une lecture de GET S/sync ; faux si le serveur ne repond pas (ou ne connait pas la synchronisation).</summary>
    public async Task<bool> PollAsync(CancellationToken ct = default)
    {
        if (_unsupported) return false;
        try
        {
            Polls++;
            Apply(await _source.GetSyncAsync(ct));
            return true;
        }
        catch (ApiException ex) when (ex.Status == HttpStatusCode.NotFound)
        {
            _unsupported = true;
            _log.LogInformation("Synchronisation : serveur sans GET S/sync (contrat 1.13) ; les ecrans se relisent a la main");
            return false;
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { throw; }
        catch (Exception ex) when (ex is ApiException or HttpRequestException or IOException or JsonException or TaskCanceledException)
        {
            _log.LogDebug("Synchronisation : versions non lues : {Error}", ex.Message);
            return false;
        }
    }

    private async Task LoopAsync()
    {
        var ct = _cts.Token;
        // Reference au demarrage, sauf si le socket l'a deja apportee.
        bool known;
        lock (_gate) known = _known.Count > 0;
        if (!known && !_source.IsWebSocketConnected) { try { await PollAsync(ct); } catch (OperationCanceledException) { return; } }
        while (!ct.IsCancellationRequested)
        {
            try
            {
                if (_source.IsWebSocketConnected) { await _pollWake.WaitAsync(ct); continue; } // rien a lire : le socket pousse
                await Task.Delay(FallbackInterval, ct);
                if (!_source.IsWebSocketConnected) await PollAsync(ct);
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception ex) { _log.LogDebug("Synchronisation : lecture de secours en echec : {Error}", ex.Message); }
        }
    }

    public async ValueTask DisposeAsync()
    {
        _source.EventReceived -= OnEvent;
        _source.WebSocketChanged -= OnWebSocketChanged;
        _cts.Cancel();
        if (_loop is not null) { try { await _loop; } catch (Exception) { } }
        _cts.Dispose();
        _pollWake.Dispose();
    }
}
