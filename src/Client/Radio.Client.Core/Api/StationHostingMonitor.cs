using System.Net;
using System.Text.Json;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Client.Core.Api;

/// <summary>
/// Hebergement de l'antenne d'une station vu du poste (contrat 1.15, ADR-0049 du serveur) : <see cref="State"/> parmi
/// <see cref="StationHostingStates"/> (onAir, starting, stopping, stopped, pending, error), la raison en francais (null a l'antenne) et l'adresse
/// publique du flux quand le serveur la connait.
/// </summary>
public sealed record StationHostingStatus(string State, string? Reason, string? StreamUrl, DateTime CheckedUtc)
{
    /// <summary>L'antenne tourne sur le serveur : etat, commandes et WebSocket y repondent.</summary>
    public bool IsOnAir => State == StationHostingStates.OnAir;

    /// <summary>Etat transitoire (demarrage, arret) : le suivi regarde plus souvent.</summary>
    public bool IsTransient => State is StationHostingStates.Starting or StationHostingStates.Stopping;

    /// <summary>Etat porte par une station de la liste (null : serveur 1.14, qui ne le dit pas).</summary>
    public static StationHostingStatus? From(StationSummaryDto? station, DateTime nowUtc)
        => station?.State is { Length: > 0 } state ? new StationHostingStatus(state, station.StateReason, station.StreamUrl, nowUtc) : null;
}

/// <summary>
/// Suit l'hebergement de l'antenne de la station ouverte (contrat 1.15) et rebranche le poste tout seul quand elle tourne.
/// <list type="bullet">
/// <item>Le poste apprend que l'antenne ne tourne pas sur le serveur par le 404 « station_not_hosted » d'un point d'entree d'antenne
/// (<see cref="ClientSession.AirNotHosted"/>, sondage, commande : <see cref="ReportNotHosted"/>), par le WebSocket refuse en 404 ou ferme en 1001
/// (<see cref="HttpStationLink.AirNotHosted"/>), ou par la liste des stations a la connexion. Ce n'est pas une panne du serveur.</item>
/// <item>Tant que l'antenne ne tourne pas, la liste des stations (GET /api/stations : etat, raison, flux) est relue toutes les
/// <see cref="StartingInterval"/> (5 s) en demarrage ou en arret, toutes les <see cref="IdleInterval"/> (30 s) sinon, et tout de suite sur
/// <see cref="CheckNow"/> (synchronisation : domaine « settings », ADR-0048 du serveur). Une station absente de la liste (desactivee) est lue par
/// son etat d'antenne (GET S/state : 404 « station_not_hosted » et sa raison).</item>
/// <item>Des que l'antenne tourne : la session reprend son heartbeat (<see cref="ClientSession.ResumeAir"/>) et le WebSocket se rouvre
/// (<see cref="HttpStationLink.ResumeWebSocket"/>), sans relancer le poste. Un refus juste apres une reprise attend <see cref="StartingInterval"/>
/// avant la reprise suivante : jamais de boucle rapide. Un refus est verifie tout de suite (une lecture de la liste).</item>
/// <item>Serveur injoignable pendant le suivi : <see cref="IsReachable"/> passe a faux (la perte du serveur reste une perte du serveur).</item>
/// </list>
/// <see cref="Changed"/> et <see cref="ReachabilityChanged"/> sont leves hors de tout verrou, sur le thread du suivi ou de l'appel : les
/// abonnes d'interface basculent sur leur fil.
/// </summary>
public sealed class StationHostingMonitor : IDisposable
{
    public static readonly TimeSpan DefaultStartingInterval = TimeSpan.FromSeconds(5);
    public static readonly TimeSpan DefaultIdleInterval = TimeSpan.FromSeconds(30);

    private readonly ApiClient _api;
    private readonly string _code;
    private readonly HttpStationLink? _link;
    private readonly ClientSession? _session;
    private readonly ILogger _log;
    private readonly Func<DateTime> _utcNow;
    private readonly object _gate = new();
    private readonly CancellationTokenSource _cts = new();
    private readonly SemaphoreSlim _wake = new(0, 1);
    private Task? _loop;
    private StationHostingStatus? _current;
    private bool _hosted = true;
    private bool _reachable = true;
    private DateTime _lastResumeUtc = DateTime.MinValue;
    private string? _lastRefusal;
    private bool _inconclusive;
    private int _checks;
    private volatile bool _disposed;

    /// <param name="initial">Station telle que la liste l'a donnee a la connexion : son etat sert de point de depart (null ou sans etat : antenne supposee a l'antenne).</param>
    public StationHostingMonitor(ApiClient api, string stationCode, HttpStationLink? link = null, ClientSession? session = null, StationSummaryDto? initial = null,
        TimeSpan? startingInterval = null, TimeSpan? idleInterval = null, ILogger? log = null, Func<DateTime>? utcNow = null)
    {
        _api = api;
        _code = stationCode;
        _link = link;
        _session = session;
        _log = log ?? NullLogger.Instance;
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
        StartingInterval = startingInterval ?? DefaultStartingInterval;
        IdleInterval = idleInterval ?? DefaultIdleInterval;
        if (StationHostingStatus.From(initial, _utcNow()) is { } status)
        {
            _current = status;
            _hosted = status.IsOnAir;
        }
        if (link is not null) link.AirNotHosted += OnLinkNotHosted;
        if (session is not null) session.AirNotHosted += OnSessionNotHosted;
    }

    /// <summary>Periode de verification en demarrage, en arret, ou sans etat connu (5 s).</summary>
    public TimeSpan StartingInterval { get; }
    /// <summary>Periode de verification d'une antenne arretee, en attente ou en erreur (30 s).</summary>
    public TimeSpan IdleInterval { get; }
    public string StationCode => _code;

    /// <summary>Dernier etat connu ; null tant que rien n'est connu (antenne supposee a l'antenne, ou serveur 1.14).</summary>
    public StationHostingStatus? Current { get { lock (_gate) return _current; } }

    /// <summary>L'antenne est consideree comme tournant sur le serveur : la session et le WebSocket l'interrogent.</summary>
    public bool IsHosted { get { lock (_gate) return _hosted; } }

    /// <summary>Le serveur a repondu a la derniere verification (faux : reseau coupe, serveur arrete).</summary>
    public bool IsReachable { get { lock (_gate) return _reachable; } }

    /// <summary>Verifications faites (tests, diagnostic).</summary>
    public int Checks => Volatile.Read(ref _checks);

    /// <summary>Etat d'hebergement change (etat, raison ou flux) ; thread du suivi ou de l'appel.</summary>
    public event Action<StationHostingStatus>? Changed;

    /// <summary>Le serveur devient injoignable (faux) ou repond de nouveau (vrai) pendant le suivi.</summary>
    public event Action<bool>? ReachabilityChanged;

    /// <summary>Demarre le suivi ; un etat de depart connu (liste a la connexion) est publie tout de suite.</summary>
    public void Start()
    {
        if (_loop is not null || _disposed) return;
        StationHostingStatus? initial;
        lock (_gate) initial = _current;
        if (initial is not null) RaiseChanged(initial);
        _loop = Task.Run(LoopAsync);
    }

    private void OnLinkNotHosted() => ReportNotHosted();

    private void OnSessionNotHosted(ApiException ex) => ReportNotHosted(ex.NotHostedReason);

    /// <summary>
    /// Un point d'entree d'antenne a repondu 404 « station_not_hosted » (ou le WebSocket a ete refuse) : l'antenne n'est plus consideree comme
    /// tournant, l'etat est relu tout de suite (au plus tot <see cref="StartingInterval"/> apres la derniere reprise). Sans effet si c'est deja
    /// connu : le rythme du suivi continue.
    /// </summary>
    public void ReportNotHosted(string? reason = null)
    {
        lock (_gate)
        {
            if (reason is not null) _lastRefusal = reason;
            if (!_hosted) return;
            _hosted = false;
        }
        Wake();
    }

    /// <summary>Relit l'etat tout de suite (synchronisation « settings », action de l'operateur).</summary>
    public void CheckNow() => Wake();

    private void Wake()
    {
        try { if (_wake.CurrentCount == 0) _wake.Release(); } catch (SemaphoreFullException) { } catch (ObjectDisposedException) { }
    }

    private async Task LoopAsync()
    {
        var ct = _cts.Token;
        while (!ct.IsCancellationRequested)
        {
            try
            {
                bool hosted;
                StationHostingStatus? current;
                lock (_gate) { hosted = _hosted; current = _current; }
                // A l'antenne : rien a relire, on attend un refus ou une demande. Sinon : le rythme de l'etat (ou le reveil).
                if (hosted) await _wake.WaitAsync(ct);
                else await _wake.WaitAsync(IntervalFor(current), ct);
                await CheckAsync(ct);
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (ObjectDisposedException) { break; }
            catch (Exception ex) { _log.LogDebug("Hébergement {Station} : vérification en échec : {Error}", _code, ex.Message); }
        }
    }

    private TimeSpan IntervalFor(StationHostingStatus? status)
    {
        bool reachable, inconclusive;
        lock (_gate) { reachable = _reachable; inconclusive = _inconclusive; }
        if (!reachable) return StartingInterval;
        if (inconclusive) return IdleInterval; // serveur qui ne dit pas l'etat (1.14) : pas d'insistance
        return status is null || status.IsTransient || status.IsOnAir ? StartingInterval : IdleInterval;
    }

    /// <summary>
    /// Une verification : liste des stations (etat, raison, flux), ou etat d'antenne de la station quand la liste ne la donne pas (desactivee,
    /// serveur 1.14). Publie l'etat lu et rebranche le poste s'il est a l'antenne. Rend l'etat, ou null si le serveur n'a pas pu le dire
    /// (injoignable, session expiree, serveur trop ancien).
    /// </summary>
    public async Task<StationHostingStatus?> CheckAsync(CancellationToken ct = default)
    {
        Interlocked.Increment(ref _checks);
        StationHostingStatus? status;
        try
        {
            var list = await _api.StationsAsync(ct);
            var mine = list.FirstOrDefault(s => string.Equals(s.Code, _code, StringComparison.OrdinalIgnoreCase));
            status = StationHostingStatus.From(mine, _utcNow()) ?? await ProbeAsync(ct);
            lock (_gate) _inconclusive = status is null;
            SetReachable(true);
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { throw; }
        catch (ApiException ex) when (ex.IsSessionExpired || ex.IsUnauthorized) { return null; } // la session le dit deja (SESSION EXPIRÉE)
        catch (ApiException ex)
        {
            // Le serveur a repondu (erreur passagere) : joignable, etat inchange.
            SetReachable(true);
            _log.LogDebug("Hébergement {Station} : liste des stations refusée : {Error}", _code, ex.Message);
            return null;
        }
        catch (Exception ex) when (ex is HttpRequestException or IOException or TaskCanceledException or JsonException)
        {
            SetReachable(false);
            _log.LogDebug("Hébergement {Station} : serveur injoignable : {Error}", _code, ex.Message);
            return null;
        }
        if (status is not null) Publish(status);
        return status;
    }

    /// <summary>Etat d'une station que la liste ne decrit pas : GET S/state (200 = a l'antenne ; 404 « station_not_hosted » = arretee, avec la raison).</summary>
    private async Task<StationHostingStatus?> ProbeAsync(CancellationToken ct)
    {
        try
        {
            await _api.GetAsync<StationStateDto>($"/api/stations/{_code}/state", ct);
            return new StationHostingStatus(StationHostingStates.OnAir, null, null, _utcNow());
        }
        catch (ApiException ex) when (ex.IsStationNotHosted)
        {
            return new StationHostingStatus(StationHostingStates.Stopped, ex.NotHostedReason ?? _lastRefusal, null, _utcNow());
        }
        catch (ApiException ex) when (ex.Status == HttpStatusCode.NotFound && ex.Code is null && ex.Error?.Error == "station inconnue")
        {
            return new StationHostingStatus(StationHostingStates.Stopped, "station inconnue sur ce serveur (supprimée ?)", null, _utcNow());
        }
        catch (ApiException ex) when (ex.Status == HttpStatusCode.NotFound)
        {
            // Serveur 1.14 : 404 sans code, rien de sur ; on ne decide rien.
            return null;
        }
    }

    private void SetReachable(bool reachable)
    {
        lock (_gate)
        {
            if (_reachable == reachable) return;
            _reachable = reachable;
        }
        try { ReachabilityChanged?.Invoke(reachable); }
        catch (Exception ex) { _log.LogWarning("Hébergement {Station} : abonné en échec : {Error}", _code, ex.Message); }
    }

    private void Publish(StationHostingStatus status)
    {
        bool resume = false, changed;
        lock (_gate)
        {
            var previous = _current;
            changed = previous is null || previous.State != status.State || previous.Reason != status.Reason || previous.StreamUrl != status.StreamUrl;
            _current = status;
            if (status.IsOnAir)
            {
                // Refus juste apres une reprise alors que la liste dit « à l'antenne » (WebSocket ouvert avant que le serveur ne l'enregistre…) :
                // la reprise suivante attend StartingInterval, la verification suivante la refera (jamais de boucle rapide).
                var now = _utcNow();
                if (!_hosted && now - _lastResumeUtc >= StartingInterval)
                {
                    resume = true;
                    _hosted = true;
                    _lastResumeUtc = now;
                }
            }
            else _hosted = false;
        }
        if (resume)
        {
            _log.LogInformation("Hébergement {Station} : l'antenne tourne, le poste s'y rebranche", _code);
            _session?.ResumeAir();
            _link?.ResumeWebSocket();
        }
        if (changed) RaiseChanged(status);
    }

    private void RaiseChanged(StationHostingStatus status)
    {
        try { Changed?.Invoke(status); }
        catch (Exception ex) { _log.LogWarning("Hébergement {Station} : abonné en échec : {Error}", _code, ex.Message); }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        if (_link is not null) _link.AirNotHosted -= OnLinkNotHosted;
        if (_session is not null) _session.AirNotHosted -= OnSessionNotHosted;
        _cts.Cancel();
    }
}
