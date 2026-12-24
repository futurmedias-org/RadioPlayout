using Radio.Contracts;

namespace Radio.Server.Api.Hosting;

/// <summary>Etat d'hebergement d'une station dans ce processus (contrat 1.15, <see cref="StationHostingStates"/>).</summary>
public sealed record StationHostingStatus(string Code, bool Hosted, string State, string? Reason, DateTime? SinceUtc);

/// <summary>
/// Ce que l'API et ses WebSockets suivent : une station qui vient de demarrer dans ce processus, une station qui va s'arreter. L'arret attend
/// l'observateur (le WebSocket de la station se ferme avant que son moteur ne s'arrete).
/// </summary>
public interface IStationRuntimeObserver
{
    Task OnStartedAsync(StationRuntime runtime);
    Task OnStoppingAsync(StationRuntime runtime);
}

/// <summary>
/// Les stations dont ce processus fait tourner l'antenne (ADR-0049) : une seule (<see cref="SingleStationHosting"/>, « run CODE ») ou toutes les
/// stations actives de la base (<see cref="StationHostManager"/>, « run --all »). L'API route chaque point d'entree d'antenne par code vers le
/// bon <see cref="StationRuntime"/>.
/// </summary>
public interface IStationHosting
{
    /// <summary>« single », « all » ou « list ».</summary>
    string Mode { get; }
    /// <summary>Limite de stations hebergees (RADIO_MAX_STATIONS) ; 1 en mode « single ».</summary>
    int MaxStations { get; }
    /// <summary>Stations a l'antenne ici, par code.</summary>
    IReadOnlyList<StationRuntime> Runtimes { get; }
    /// <summary>La station a l'antenne ici, par code (casse ignoree) ; null sinon.</summary>
    StationRuntime? Get(string code);
    /// <summary>Etat d'hebergement d'une station de la base (code, activation).</summary>
    StationHostingStatus Describe(string code, bool isEnabled);
    /// <summary>Suit les stations : <see cref="IStationRuntimeObserver.OnStartedAsync"/> tout de suite pour celles deja a l'antenne.</summary>
    Task ObserveAsync(IStationRuntimeObserver observer);
    void Unobserve(IStationRuntimeObserver observer);
    /// <summary>Nouvel essai d'une station en erreur ou en attente ; InvalidOperationException si ce n'est pas possible (message lisible).</summary>
    Task<StationHostingStatus> RetryAsync(string code, CancellationToken ct = default);
    /// <summary>
    /// Arrete la station si elle tourne ici et l'empeche de redemarrer jusqu'a la liberation du jeton rendu (suppression de la station) ;
    /// InvalidOperationException si ce processus ne peut pas s'en separer (mode une station).
    /// </summary>
    Task<IAsyncDisposable> SuspendAsync(string code, CancellationToken ct = default);
    /// <summary>Demande une relecture des stations sans attendre la suivante (creation, activation dans ce processus).</summary>
    void Refresh();
}

/// <summary>
/// Mode « une station » (« run CODE », RADIO_STATION) : exactement le comportement d'avant le contrat 1.15. La station tenue ne depend pas de
/// son activation en base (elle reste a l'antenne jusqu'a l'arret du processus) ; les autres stations de la base sont tenues ailleurs.
/// Aussi utilise par les tests et les hotes embarques qui fournissent un <see cref="StationRuntime"/> deja demarre (ou aucun : donnees seules).
/// </summary>
public sealed class SingleStationHosting : IStationHosting
{
    private readonly StationRuntime? _runtime;
    private readonly DateTime _sinceUtc = DateTime.UtcNow;

    public SingleStationHosting(StationRuntime? runtime) => _runtime = runtime;

    public string Mode => "single";
    public int MaxStations => 1;
    public IReadOnlyList<StationRuntime> Runtimes => _runtime is null ? Array.Empty<StationRuntime>() : new[] { _runtime };

    public StationRuntime? Get(string code) => _runtime is { } r && string.Equals(r.StationCode, code, StringComparison.OrdinalIgnoreCase) ? r : null;

    public StationHostingStatus Describe(string code, bool isEnabled)
    {
        if (Get(code) is { } r) return new(r.StationCode, true, StationHostingStates.OnAir, null, _sinceUtc);
        string reason = _runtime is null
            ? "ce processus ne fait tourner aucune antenne (données seules)"
            : $"ce serveur ne tient que {_runtime.StationCode} (mode une station) : cette station est tenue par un autre serveur, ou par aucun";
        return new(code, false, StationHostingStates.Stopped, isEnabled ? reason : "station désactivée ; " + reason, null);
    }

    public async Task ObserveAsync(IStationRuntimeObserver observer)
    {
        if (_runtime is not null) await observer.OnStartedAsync(_runtime);
    }

    public void Unobserve(IStationRuntimeObserver observer) { }

    public Task<StationHostingStatus> RetryAsync(string code, CancellationToken ct = default)
        => throw new InvalidOperationException("Ce serveur tient une seule station (radio-server run CODE) : relancez le serveur de cette station, ou passez-le en mode plusieurs stations (run --all).");

    public Task<IAsyncDisposable> SuspendAsync(string code, CancellationToken ct = default)
    {
        if (Get(code) is { } r)
            throw new InvalidOperationException($"La station {r.StationCode} est tenue par ce serveur (mode une station) : arrêtez ce serveur avant de la supprimer.");
        return Task.FromResult<IAsyncDisposable>(NoSuspension.Instance);
    }

    public void Refresh() { }

    private sealed class NoSuspension : IAsyncDisposable
    {
        public static readonly NoSuspension Instance = new();
        public ValueTask DisposeAsync() => ValueTask.CompletedTask;
    }
}
