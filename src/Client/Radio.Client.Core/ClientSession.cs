using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio;
using Radio.Audio.Mixing;
using Radio.Automation;
using Radio.Client.Core.Api;
using Radio.Contracts;

namespace Radio.Client.Core;

public enum LinkState { Connected = 0, Degraded = 1 }
public enum ClientAirMode { Remote = 0, StudioLocal = 1 }

public sealed record ClientSessionOptions(
    string ClientId,
    string ClientName,
    int StationId,
    string CacheDirectory,
    string OfflineQueueFile,
    long CacheBytes = 2L * 1024 * 1024 * 1024,
    int PrefetchCount = 5,
    TimeSpan? HeartbeatInterval = null,
    PathMapping? PathMapping = null,
    AutomationOptions? Automation = null,
    TimeZoneInfo? TimeZone = null)
{
    public TimeSpan Heartbeat => HeartbeatInterval ?? TimeSpan.FromSeconds(1);
    /// <summary>Fuseau de l'heure locale pour la retention des lignes jouees en studio local : celui du poste par defaut (le studio est chez la station).</summary>
    public TimeZoneInfo TimeZoneValue => TimeZone ?? TimeZoneInfo.Local;
}

/// <summary>
/// Session d'un poste client sur UNE antenne (une session = une antenne, par conception).
///  - Telecommande (defaut) : suit l'etat serveur par heartbeat, ne produit aucun son a l'antenne.
///  - Studio local : prend le verrou, joue depuis sa carte son via un AutomationEngine local, journalise
///    l'as-run localement puis le pousse au serveur ; en cas de perte du lien, continue sur le cache.
/// Changer d'antenne = fermer la session (refuse si le poste tient l'antenne).
/// </summary>
public sealed class ClientSession : IAsyncDisposable
{
    private readonly IStationLink _link;
    private readonly ClientSessionOptions _opt;
    private readonly AudioEngine? _audio;
    private readonly MixBus? _bus;
    private readonly IReadOnlyList<MixBus>? _playerBuses;
    private readonly IClock _clock;
    private readonly ILogger _log;
    private readonly CancellationTokenSource _cts = new();
    private Task? _heartbeat;
    private Guid? _token;
    private int _link_state;
    private int _airMode;
    private volatile StationStateDto? _serverState;
    private DateTime _lastContactUtc;
    private int _consecutiveFailures;
    private volatile bool _serverLinkSuspended;
    private DateTime _nextServerCallUtc = DateTime.MinValue;
    private int _unauthorizedStreak;
    private volatile bool _airNotHosted;

    public ClientSession(IStationLink link, ClientSessionOptions options, AudioEngine? audio = null, MixBus? bus = null, IClock? clock = null, ILogger? log = null, IReadOnlyList<MixBus>? playerBuses = null)
    {
        _link = link;
        _opt = options;
        _audio = audio;
        _bus = bus;
        _playerBuses = playerBuses;
        _clock = clock ?? SystemClock.Instance;
        _log = log ?? NullLogger.Instance;
        Cache = new LocalMediaCache(options.CacheDirectory, options.CacheBytes, log);
        OfflineQueue = new OfflineAsRunQueue(options.OfflineQueueFile);
        Mirror = new Playlist();
        // Etat pousse par le WebSocket (4 Hz) : il tient le miroir a jour, le heartbeat ne relit plus l'etat complet tant que le WebSocket vit.
        if (_link is HttpStationLink http) { _push = http; http.StateReceived += OnStatePushed; }
    }

    private readonly HttpStationLink? _push;

    public string ClientId => _opt.ClientId;
    public LocalMediaCache Cache { get; }
    public OfflineAsRunQueue OfflineQueue { get; }
    /// <summary>Playlist telle que vue du serveur (telecommande) ; en studio local, voir <see cref="LocalEngine"/>.</summary>
    public Playlist Mirror { get; }
    public AutomationEngine? LocalEngine { get; private set; }
    public LinkState Link => (LinkState)Volatile.Read(ref _link_state);
    public ClientAirMode AirMode => (ClientAirMode)Volatile.Read(ref _airMode);
    public bool HoldsAir => AirMode == ClientAirMode.StudioLocal && _token is not null;
    public StationStateDto? ServerState => _serverState;
    public DateTime LastContactUtc => _lastContactUtc;
    /// <summary>Session expiree : plus aucune requete vers le serveur (heartbeat, etat, as-run) ; le studio local continue de jouer.</summary>
    public bool IsServerLinkSuspended => _serverLinkSuspended;
    public event Action<LinkState>? LinkChanged;
    public event Action<ClientAirMode>? AirModeChanged;
    public event Action<string>? Notice;

    /// <summary>
    /// L'antenne de la station ne tourne pas sur le serveur (contrat 1.15 : 404 « station_not_hosted » sur l'etat, le heartbeat, le verrou ou
    /// l'as-run). Le serveur a repondu : le lien reste <see cref="LinkState.Connected"/>, et la session n'interroge plus l'antenne jusqu'a
    /// <see cref="ResumeAir"/> (aucune requete refusee par seconde). Leve une fois par passage, sur le thread de l'appel refuse.
    /// </summary>
    public event Action<ApiException>? AirNotHosted;

    /// <summary>L'antenne ne tourne pas sur le serveur (<see cref="AirNotHosted"/>) : heartbeat, etat et as-run sont en pause.</summary>
    public bool IsAirNotHosted => _airNotHosted;

    /// <summary>
    /// L'antenne tourne de nouveau sur le serveur (suivi de l'hebergement) : le heartbeat repart au tic suivant et relit l'etat tant que le
    /// WebSocket ne le pousse pas encore.
    /// </summary>
    public void ResumeAir()
    {
        if (!_airNotHosted) return;
        _nextServerCallUtc = DateTime.MinValue;
        _airNotHosted = false;
        _log.LogInformation("Antenne de nouveau sur le serveur : heartbeat repris");
    }

    /// <summary>Note l'antenne absente du serveur (404 « station_not_hosted ») ; vrai au premier passage.</summary>
    private bool MarkAirNotHosted(ApiException ex)
    {
        _lastContactUtc = _clock.UtcNow;
        _consecutiveFailures = 0;
        SetLink(LinkState.Connected);
        if (_airNotHosted) return false;
        _airNotHosted = true;
        _log.LogInformation("Antenne absente du serveur : {Error}", ex.Message);
        try { AirNotHosted?.Invoke(ex); }
        catch (Exception e) { _log.LogWarning("Antenne absente : abonné en échec : {Error}", e.Message); }
        return true;
    }

    /// <summary>
    /// Premier etat puis heartbeat. Le heartbeat demarre meme si le serveur ne repond pas encore (redemarrage du serveur, pod en cours de
    /// relance) : il relit l'etat des que le lien revient ; l'erreur du premier essai est rendue a l'appelant comme avant. Une antenne qui ne
    /// tourne pas sur le serveur (contrat 1.15) n'est pas une erreur : la session le note (<see cref="AirNotHosted"/>) et attend
    /// <see cref="ResumeAir"/>.
    /// </summary>
    public async Task StartAsync(CancellationToken ct = default)
    {
        try { await RefreshAsync(ct); }
        catch (ApiException ex) when (ex.IsStationNotHosted) { MarkAirNotHosted(ex); }
        finally { _heartbeat ??= Task.Run(() => HeartbeatLoopAsync(_cts.Token)); }
    }

    // ------------------------------------------------------------------
    // Prise / rendu d'antenne
    // ------------------------------------------------------------------

    /// <summary>Passe en studio local : prend le verrou, demarre l'automation locale a l'heure courante avec fondu.</summary>
    public async Task<LockResult> TakeAirAsync(bool force = false, CancellationToken ct = default)
    {
        if (_audio is null || _bus is null) return new LockResult(false, _serverState?.Lock ?? AirLockDto.Free(_opt.StationId), null, "Ce poste n'a pas de sortie audio configuree");
        // Antenne absente du serveur (contrat 1.15) : pas de verrou a prendre, le poste reste en telecommande.
        if (_airNotHosted) return new LockResult(false, AirLockDto.Free(_opt.StationId), null, NotHostedRefusal);
        LockResult result;
        try { result = await _link.RequestControlAsync(_opt.ClientId, _opt.ClientName, force, ct); }
        catch (ApiException ex) when (ex.IsStationNotHosted)
        {
            MarkAirNotHosted(ex);
            return new LockResult(false, AirLockDto.Free(_opt.StationId), null, NotHostedRefusal);
        }
        if (!result.Granted) { Notice?.Invoke(result.Message ?? "Antenne refusee"); return result; }
        _token = result.Token;
        _lastContactUtc = _clock.UtcNow;

        // Playlist locale = copie de l'etat serveur, chemins traduits, premiers elements mis en cache.
        var state = _serverState ?? await _link.GetStateAsync(ct);
        var playlist = new Playlist();
        playlist.Mutate(list =>
        {
            foreach (var d in state.Playlist)
            {
                var e = PlaylistDtoMapping.FromDto(d);
                e.FilePath = _opt.PathMapping?.Map(e.FilePath) ?? e.FilePath;
                // Voix posee pendant la ligne (contrat 1.6) : son fichier suit la meme traduction de chemin et le meme cache que la ligne.
                if (e.Overlay is { } o) e.Overlay = o with { FilePath = _opt.PathMapping?.Map(o.FilePath) ?? o.FilePath };
                list.Add(e);
            }
        });
        var pendingNow = playlist.Snapshot().Where(e => e.IsPending).ToList();
        await Cache.PrefetchAsync(pendingNow.Select(e => e.FilePath).Concat(pendingNow.Where(e => e.Overlay is not null).Select(e => e.Overlay!.FilePath)), _opt.PrefetchCount, ct);
        playlist.Mutate(list =>
        {
            foreach (var e in list.Where(e => e.IsPending && Cache.IsCached(e.FilePath))) e.FilePath = Cache.LocalPathFor(e.FilePath);
            foreach (var e in list.Where(e => e.IsPending && e.Overlay is { } o && Cache.IsCached(o.FilePath))) e.Overlay = e.Overlay! with { FilePath = Cache.LocalPathFor(e.Overlay!.FilePath) };
        });

        LocalEngine?.Dispose();
        // Heures des notes et incidents de l'automation locale : fuseau du poste (le studio est chez la station), sauf reglage explicite.
        var automation = _opt.Automation ?? new AutomationOptions();
        if (automation.TimeZone is null) automation = automation with { TimeZone = _opt.TimeZoneValue };
        LocalEngine = new AutomationEngine(_audio, _bus, playlist, _clock, automation, _log) { Mode = (PlayoutMode)state.Mode, PlayerBuses = _playerBuses };
        LocalEngine.EntryEvent += OnLocalEntryEvent;
        LocalEngine.OverlayEvent += OnLocalOverlayEvent;
        LocalEngine.Start();
        LocalEngine.ResumeAtCurrentTime(TimeSpan.FromSeconds(1));
        SetAirMode(ClientAirMode.StudioLocal);
        Notice?.Invoke("Antenne prise : studio local");
        return result;
    }

    /// <summary>Refus du studio local quand l'antenne ne tourne pas sur le serveur (aucun verrou a prendre).</summary>
    public const string NotHostedRefusal = "l'antenne de cette station ne tourne pas sur le serveur : elle démarre depuis l'administration (Stations)";

    /// <summary>Rend l'antenne au serveur : fondu local, liberation du verrou.</summary>
    public async Task ReleaseAirAsync(CancellationToken ct = default)
    {
        if (!HoldsAir) return;
        var token = _token!.Value;
        try { await _link.ReleaseControlAsync(_opt.ClientId, token, ct); }
        catch (Exception ex) { _log.LogWarning("Rendu d'antenne : serveur injoignable ({Error}) ; le bail expirera", ex.Message); }
        LocalEngine?.FadeCurrent(TimeSpan.FromSeconds(2));
        _token = null;
        SetAirMode(ClientAirMode.Remote);
        _ = Task.Delay(2500, CancellationToken.None).ContinueWith(_ => { LocalEngine?.Stop(); }, TaskScheduler.Default);
        Notice?.Invoke("Antenne rendue au serveur");
    }

    /// <summary>Fermeture de session (changement d'antenne) : refusee si le poste tient l'antenne.</summary>
    public bool CanClose(out string? reason)
    {
        if (HoldsAir) { reason = "Ce poste tient l'antenne en studio local : rendez d'abord la main au serveur."; return false; }
        reason = null;
        return true;
    }

    // ------------------------------------------------------------------
    // Heartbeat / reconnexion
    // ------------------------------------------------------------------

    /// <summary>
    /// Session expiree (jeton refuse et non renouvelable, ADR-0016) : le heartbeat, la relecture de l'etat et l'envoi des as-run s'arretent,
    /// plus aucune requete ne part ; en studio local l'automation du poste continue de jouer (le serveur reprendra a la fin du bail).
    /// </summary>
    public void SuspendServerLink()
    {
        if (_serverLinkSuspended) return;
        _serverLinkSuspended = true;
        _log.LogWarning("Session expiree : heartbeat et relecture de l'etat arretes jusqu'a la reconnexion");
    }

    /// <summary>Reconnexion reussie : le heartbeat repart au tic suivant.</summary>
    public void ResumeServerLink()
    {
        _unauthorizedStreak = 0;
        _nextServerCallUtc = DateTime.MinValue;
        _serverLinkSuspended = false;
    }

    private async Task HeartbeatLoopAsync(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            try { await Task.Delay(_opt.Heartbeat, ct); } catch (OperationCanceledException) { break; }
            // Retention des lignes jouees de la playlist locale (meme regle que le serveur, ADR-0008), une fois par minute, meme sans lien.
            if (HoldsAir && _clock.UtcNow >= _nextPruneUtc)
            {
                _nextPruneUtc = _clock.UtcNow + PlaylistRetention.Period;
                try { PrunePlayed(); } catch (Exception ex) { _log.LogWarning("Retention de la playlist locale : {Error}", ex.Message); }
            }
            // Session expiree : plus rien vers le serveur ; 401 isole : recul (jamais une requete refusee par seconde) ; antenne absente du
            // serveur : rien vers l'antenne jusqu'a ResumeAir (le suivi de l'hebergement interroge la liste des stations a son rythme).
            if (_serverLinkSuspended || _airNotHosted || _clock.UtcNow < _nextServerCallUtc) continue;
            try
            {
                var resp = await _link.HeartbeatAsync(new HeartbeatRequest(_opt.StationId, _opt.ClientId, _opt.ClientName, HoldsAir, _token, ContractVersion.Major), ct);
                _lastContactUtc = _clock.UtcNow;
                _consecutiveFailures = 0;
                if (!resp.Accepted) { Notice?.Invoke(resp.Message ?? "Connexion refusee"); SetLink(LinkState.Degraded); continue; }
                SetLink(LinkState.Connected);
                if (HoldsAir && !resp.LeaseRenewed)
                {
                    // Le serveur (ou un admin) a repris l'antenne : on arrete de diffuser localement.
                    Notice?.Invoke("L'antenne a ete reprise par " + (resp.Lock.HolderName ?? "le serveur"));
                    LocalEngine?.FadeCurrent(TimeSpan.FromSeconds(1.5));
                    _token = null;
                    SetAirMode(ClientAirMode.Remote);
                }
                await FlushOfflineAsync(ct);
                // Telecommande : l'etat complet n'est relu que si le WebSocket ne le pousse pas (coupe, ou lien sans WebSocket).
                if (AirMode == ClientAirMode.Remote && (_push is not { IsWebSocketConnected: true } || _serverState is null)) await RefreshAsync(ct);
                _unauthorizedStreak = 0;
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (ApiException ex) when (ex.IsStationNotHosted)
            {
                // Le serveur repond, l'antenne n'y tourne pas (station arretee, en demarrage…) : un etat de la station, pas une panne.
                _unauthorizedStreak = 0;
                MarkAirNotHosted(ex);
            }
            catch (ApiException ex) when (ex.IsUnauthorized)
            {
                SetLink(LinkState.Degraded);
                if (ex.IsSessionExpired) { SuspendServerLink(); continue; }
                // Jeton refuse sans expiration declaree (renouvellement momentanement impossible) : 2 s, 4 s ... 60 s entre deux essais.
                var backoff = TimeSpan.FromSeconds(Math.Min(60, 2 * Math.Pow(2, Math.Min(_unauthorizedStreak++, 5))));
                _nextServerCallUtc = _clock.UtcNow + backoff;
                _log.LogWarning("Heartbeat refuse ({Error}) : nouvel essai dans {Delay} s", ex.Message, backoff.TotalSeconds);
            }
            catch (Exception ex)
            {
                if (++_consecutiveFailures == 1) _log.LogWarning("Lien serveur perdu : {Error}", ex.Message);
                SetLink(LinkState.Degraded);
            }
        }
    }

    private DateTime _nextPruneUtc = DateTime.MinValue;

    /// <summary>
    /// Studio local : retire de la playlist locale les lignes jouees des heures precedentes (debut de l'heure locale en cours dans le
    /// fuseau des options) et borne les lignes jouees gardees dans l'heure. Rien en telecommande (le serveur tient sa playlist).
    /// </summary>
    public int PrunePlayed(DateTime? nowUtc = null)
    {
        if (!HoldsAir || LocalEngine is not { } engine) return 0;
        int n = PlaylistRetention.Apply(engine.Playlist, nowUtc ?? _clock.UtcNow, _opt.TimeZoneValue);
        if (n > 0) _log.LogInformation("Playlist : {N} élément(s) joué(s) retiré(s)", n);
        return n;
    }

    private async Task RefreshAsync(CancellationToken ct)
    {
        var state = await _link.GetStateAsync(ct);
        ApplyServerState(state);
        SetLink(LinkState.Connected);
    }

    private void OnStatePushed(StationStateDto state)
    {
        if (_serverLinkSuspended) return;
        ApplyServerState(state);
    }

    private void ApplyServerState(StationStateDto state)
    {
        _serverState = state;
        _lastContactUtc = _clock.UtcNow;
        Mirror.Mutate(list =>
        {
            list.Clear();
            foreach (var d in state.Playlist) list.Add(PlaylistDtoMapping.FromDto(d));
        });
    }

    private async Task FlushOfflineAsync(CancellationToken ct)
    {
        var pending = OfflineQueue.Pending();
        if (pending.Count == 0) return;
        await _link.PushAsRunAsync(pending, ct);
        OfflineQueue.Ack(pending.Select(p => p.ClientKey));
        _log.LogInformation("As-run differe pousse : {N} entree(s)", pending.Count);
    }

    private void OnLocalEntryEvent(EntryEvent e)
    {
        if (e.Kind is not (EntryEventKind.Ended or EntryEventKind.Cut)) return;
        if (!HoldsAir) return;
        var entry = e.Entry;
        OfflineQueue.Enqueue(new AsRunDto($"{_opt.ClientId}:{entry.Id}:{entry.StartedAtUtc?.Ticks ?? 0}", entry.MediaItemId, entry.Id, entry.Kind, entry.Title, entry.Artist,
            entry.StartedAtUtc ?? e.AtUtc, e.AtUtc, (int)e.Played.TotalMilliseconds, "client", _opt.ClientName, e.Kind == EntryEventKind.Cut ? "coupe" : null));
    }

    /// <summary>Voix posee pendant une ligne (complement ADR-0014 du 2026-10-01) : une ligne d'historique Voicetrack rattachee a l'hote, en differe.</summary>
    private void OnLocalOverlayEvent(OverlayEvent e)
    {
        if (e.Kind is not (EntryEventKind.Ended or EntryEventKind.Cut)) return;
        if (!HoldsAir) return;
        OfflineQueue.Enqueue(e.ToAsRun(_opt.ClientId, "client", _opt.ClientName));
    }

    private void SetLink(LinkState s)
    {
        if (Link == s) return;
        Volatile.Write(ref _link_state, (int)s);
        LinkChanged?.Invoke(s);
    }

    private void SetAirMode(ClientAirMode m)
    {
        if (AirMode == m) return;
        Volatile.Write(ref _airMode, (int)m);
        AirModeChanged?.Invoke(m);
    }

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        if (_push is not null) _push.StateReceived -= OnStatePushed;
        if (_heartbeat is not null) { try { await _heartbeat; } catch (Exception) { } }
        LocalEngine?.Dispose();
        _cts.Dispose();
    }
}
