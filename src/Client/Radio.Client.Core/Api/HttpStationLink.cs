using System.Net;
using System.Net.WebSockets;
using System.Text;
using System.Text.Json;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Client.Core.Api;

/// <summary>
/// Liaison de station sur l'API : commandes et heartbeat en REST, etat pousse par WebSocket (reconnexion automatique,
/// repli sur GET /state tant que le socket est ferme). L'etat le plus recent est toujours disponible sans appel reseau.
/// Jeton (ADR-0016) : chaque ouverture du socket prend le jeton courant (un renouvellement vaut pour la reconnexion suivante) ; une
/// ouverture refusee en 401 tente le renouvellement de l'ApiClient ; session expiree = socket ferme et plus aucune reconnexion
/// jusqu'a la reconnexion du poste (<see cref="ApiClient.SessionRestored"/>).
/// Antenne absente du serveur (contrat 1.15, ADR-0049 du serveur) : un socket refuse en 404 a l'ouverture, ou ferme en 1001
/// « station_not_hosted » quand la station s'arrete, n'est pas une panne du serveur. La boucle ne se reconnecte plus d'elle-meme
/// (<see cref="AirNotHosted"/>, <see cref="IsAirSuspended"/>) : le suivi de l'hebergement (<see cref="StationHostingMonitor"/>) la relance par
/// <see cref="ResumeWebSocket"/> des que l'antenne tourne. Une fermeture 1000 « bye » (arret du serveur) garde la reconnexion habituelle.
/// </summary>
public sealed class HttpStationLink : IStationLink, ISyncSource, IAsyncDisposable
{
    private readonly ApiClient _api;
    private readonly string _code;
    private readonly ILogger _log;
    private readonly CancellationTokenSource _cts = new();
    private readonly object _wsGate = new();
    private Task? _wsLoop;
    private CancellationTokenSource? _wsRun;
    private bool _wsWanted;
    private volatile StationStateDto? _lastState;
    private volatile bool _wsConnected;
    /// <summary>Attente de la reprise de l'antenne (non null tant que le socket est suspendu : station non hebergee).</summary>
    private TaskCompletionSource? _airResume;

    public HttpStationLink(ApiClient api, string stationCode, ILogger? log = null)
    {
        _api = api;
        _code = stationCode;
        _log = log ?? NullLogger.Instance;
        api.SessionExpired += OnSessionExpired;
        api.SessionRestored += OnSessionRestored;
    }

    /// <summary>Client API de la liaison (jeton, expiration de session).</summary>
    public ApiClient Api => _api;
    public string StationCode => _code;
    public StationStateDto? LastState => _lastState;
    public bool IsWebSocketConnected => _wsConnected;
    /// <summary>Etat recu (thread du socket : les abonnes UI doivent basculer sur leur dispatcher).</summary>
    public event Action<StationStateDto>? StateReceived;
    /// <summary>Message autre que l'etat : incident, encoder, silence, health, stereotool, sync (contrat 1.14) (type, JSON brut).</summary>
    public event Action<string, JsonElement>? EventReceived;
    public event Action<bool>? WebSocketChanged;
    /// <summary>
    /// L'antenne de la station ne tourne pas sur ce serveur (contrat 1.15) : WebSocket refuse en 404 a l'ouverture, ou ferme en 1001
    /// « station_not_hosted ». Leve sur le thread du socket ; le socket attend ensuite <see cref="ResumeWebSocket"/>.
    /// </summary>
    public event Action? AirNotHosted;

    /// <summary>Le socket attend la reprise de l'antenne (<see cref="AirNotHosted"/>) : plus aucune tentative d'ouverture jusqu'a <see cref="ResumeWebSocket"/>.</summary>
    public bool IsAirSuspended { get { lock (_wsGate) return _airResume is not null; } }

    /// <summary>L'antenne tourne de nouveau sur le serveur : le socket suspendu se rouvre tout de suite. Sans effet s'il n'est pas suspendu.</summary>
    public void ResumeWebSocket()
    {
        TaskCompletionSource? resume;
        lock (_wsGate)
        {
            resume = _airResume;
            _airResume = null;
        }
        resume?.TrySetResult();
    }

    private string Base => $"/api/stations/{_code}";

    /// <summary>Ouvre le WebSocket (idempotent) ; il se reconnecte seul, sauf session expiree.</summary>
    public void StartWebSocket()
    {
        lock (_wsGate)
        {
            if (_wsWanted) return;
            _wsWanted = true;
            if (!_api.IsSessionExpired) StartRun();
        }
    }

    /// <summary>Nouvelle execution de la boucle du socket (sous <see cref="_wsGate"/>).</summary>
    private void StartRun()
    {
        if (_cts.IsCancellationRequested) return;
        _wsRun = CancellationTokenSource.CreateLinkedTokenSource(_cts.Token);
        var run = _wsRun.Token;
        _wsLoop = Task.Run(() => WsLoopAsync(run));
    }

    /// <summary>Session expiree : le socket ouvert est ferme et la boucle s'arrete (plus de reconnexion avec un jeton refuse).</summary>
    private void OnSessionExpired()
    {
        lock (_wsGate)
        {
            try { _wsRun?.Cancel(); } catch (ObjectDisposedException) { }
        }
    }

    /// <summary>Reconnexion du poste : le socket repart avec le jeton neuf.</summary>
    private void OnSessionRestored()
    {
        lock (_wsGate)
        {
            if (!_wsWanted) return;
            try { _wsRun?.Cancel(); } catch (ObjectDisposedException) { }
            StartRun();
        }
    }

    /// <summary>
    /// Socket pret a se connecter a <see cref="ApiClient.WebSocketUri"/> : contrat en en-tete, keep-alive et, en wss://, le rappel de
    /// validation de la politique de certificat du client API (meme regle TOFU que le REST, ADR-0039). Le code HTTP d'un refus
    /// d'ouverture est conserve (401 : jeton refuse).
    /// </summary>
    public ClientWebSocket CreateSocket()
    {
        var socket = new ClientWebSocket();
        socket.Options.KeepAliveInterval = TimeSpan.FromSeconds(20);
        socket.Options.SetRequestHeader("X-Radio-Contract", ContractVersion.Full);
        socket.Options.CollectHttpResponseDetails = true;
        // permessage-deflate (RFC 7692) : l'etat complet pousse 4 fois par seconde se compresse tres bien ; un serveur qui ne le propose
        // pas repond sans l'extension et rien ne change.
        socket.Options.DangerousDeflateOptions = new WebSocketDeflateOptions();
        var uri = _api.WebSocketUri(_code);
        if (uri.Scheme == "wss" && _api.Certificates is { } policy) socket.Options.RemoteCertificateValidationCallback = policy.CallbackFor(uri.Host, uri.Port);
        return socket;
    }

    private async Task WsLoopAsync(CancellationToken run)
    {
        int failures = 0;
        bool recovered = false;
        while (!run.IsCancellationRequested && !_api.IsSessionExpired)
        {
            using var socket = CreateSocket();
            string? bearer = _api.Token;
            var uri = _api.WebSocketUri(_code);
            bool retryNow = false;
            bool notHosted = false;
            try
            {
                await socket.ConnectAsync(uri, run);
                failures = 0;
                recovered = false;
                ResumeWebSocket(); // ouvert : plus rien a attendre (suspension laissee par une execution annulee)
                SetWs(true);
                var buffer = new byte[64 * 1024];
                // Octets accumules jusqu'a la fin du message, decodes une seule fois : un caractere accentue coupe entre deux fragments
                // (titre, artiste) n'est jamais remplace par « � ».
                var message = new MemoryStream();
                while (socket.State == WebSocketState.Open && !run.IsCancellationRequested)
                {
                    var r = await socket.ReceiveAsync(buffer, run);
                    if (r.MessageType == WebSocketMessageType.Close)
                    {
                        // Station arretee pendant la connexion (contrat 1.15) : 1001 « station_not_hosted » ; « bye » (1000) = arret du serveur.
                        notHosted = IsNotHostedClose(socket.CloseStatus, socket.CloseStatusDescription);
                        await AcknowledgeCloseAsync(socket);
                        break;
                    }
                    message.Write(buffer, 0, r.Count);
                    if (!r.EndOfMessage) continue;
                    Handle(Encoding.UTF8.GetString(message.GetBuffer(), 0, (int)message.Length));
                    message.SetLength(0);
                }
            }
            catch (OperationCanceledException) when (run.IsCancellationRequested) { break; }
            catch (Exception ex) when (socket.HttpStatusCode == HttpStatusCode.NotFound)
            {
                // Ouverture refusee en 404 : la station existe (le poste s'y est connecte), son antenne ne tourne pas ici (contrat 1.15 :
                // « station_not_hosted » ; ClientWebSocket ne rend pas le corps de la reponse). Ce n'est pas une panne du serveur.
                notHosted = true;
                _log.LogInformation("WebSocket {Station} : antenne absente du serveur ({Error})", _code, ex.Message);
            }
            catch (Exception ex)
            {
                failures++;
                if (socket.HttpStatusCode == HttpStatusCode.Unauthorized && bearer is not null)
                {
                    // Jeton refuse a l'ouverture : une tentative de renouvellement ; renouvele = on rouvre tout de suite (une seule fois de
                    // suite : un second refus attend le recul normal), expire = on s'arrete.
                    try { retryNow = !recovered && await _api.TryRecoverAsync(bearer, run); }
                    catch (OperationCanceledException) when (run.IsCancellationRequested) { break; }
                    recovered = retryNow;
                    if (_api.IsSessionExpired) { _log.LogWarning("WebSocket {Station} : session expirée, plus de reconnexion", _code); break; }
                }
                // Un certificat refuse sort de ClientWebSocket sans le pourquoi : la politique garde le message ecrit pour l'operateur.
                _log.LogWarning("WebSocket {Station} : {Error}", _code, _api.Certificates?.LastRefusal(uri.Host, uri.Port) ?? ex.Message);
            }
            SetWs(false);
            if (notHosted)
            {
                // Plus de reconnexion en boucle : le suivi de l'hebergement relance le socket quand l'antenne tourne.
                Task resume;
                lock (_wsGate)
                {
                    _airResume ??= new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
                    resume = _airResume.Task;
                }
                try { AirNotHosted?.Invoke(); }
                catch (Exception ex) { _log.LogWarning("WebSocket {Station} : abonné en échec : {Error}", _code, ex.Message); }
                try { await resume.WaitAsync(run); } catch (OperationCanceledException) { break; }
                failures = 0;
                continue;
            }
            if (retryNow || _api.IsSessionExpired) continue;
            var delay = ReconnectDelay(failures);
            try { await Task.Delay(delay, run); } catch (OperationCanceledException) { break; }
        }
        SetWs(false);
    }

    /// <summary>Fermeture « station non hebergee » du serveur (contrat 1.15) : 1001 (EndpointUnavailable), description « station_not_hosted ».</summary>
    public static bool IsNotHostedClose(WebSocketCloseStatus? status, string? description)
        => status == WebSocketCloseStatus.EndpointUnavailable && string.Equals(description, ApiErrorCodes.StationNotHosted, StringComparison.Ordinal);

    /// <summary>Accuse la fermeture demandee par le serveur (il l'attend 2 s) ; une connexion deja perdue est ignoree.</summary>
    private static async Task AcknowledgeCloseAsync(ClientWebSocket socket)
    {
        if (socket.State != WebSocketState.CloseReceived) return;
        try
        {
            using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(2));
            await socket.CloseOutputAsync(WebSocketCloseStatus.NormalClosure, null, limit.Token);
        }
        catch (Exception) { }
    }

    /// <summary>
    /// Recul avant de rouvrir le WebSocket : 1, 2, 4, 8 puis 10 s au plus, a ±25 % pres. Le plafond court remet les postes en ligne vite
    /// apres un redemarrage du serveur ; l'alea evite qu'ils se reconnectent tous a la meme seconde.
    /// </summary>
    internal static TimeSpan ReconnectDelay(int failures, Random? random = null)
    {
        double seconds = Math.Min(10, Math.Pow(2, Math.Min(failures, 4)));
        double jitter = 0.75 + 0.5 * (random ?? Random.Shared).NextDouble();
        return TimeSpan.FromSeconds(seconds * jitter);
    }

    private void SetWs(bool connected)
    {
        if (_wsConnected == connected) return;
        _wsConnected = connected;
        WebSocketChanged?.Invoke(connected);
    }

    private void Handle(string json)
    {
        try
        {
            using var doc = JsonDocument.Parse(json);
            var root = doc.RootElement;
            string type = root.GetProperty("type").GetString() ?? "";
            if (type == "state")
            {
                var state = root.GetProperty("data").Deserialize(ApiClient.Info<StationStateDto>());
                if (state is not null) { _lastState = state; StateReceived?.Invoke(state); }
            }
            else EventReceived?.Invoke(type, root.TryGetProperty("data", out var d) ? d.Clone() : default);
        }
        catch (Exception ex) { _log.LogWarning("WebSocket {Station} : message illisible : {Error}", _code, ex.Message); }
    }

    // ------------------------------------------------------------------ IStationLink

    public async Task<StationStateDto> GetStateAsync(CancellationToken ct = default)
    {
        var state = await _api.GetAsync<StationStateDto>(Base + "/state", ct);
        _lastState = state;
        return state;
    }

    public Task<HeartbeatResponse> HeartbeatAsync(HeartbeatRequest request, CancellationToken ct = default) => _api.PostAsync<HeartbeatResponse>(Base + "/heartbeat", request, ct);

    public Task<LockResult> RequestControlAsync(string clientId, string clientName, bool force, CancellationToken ct = default)
        => _api.PostAsync<LockResult>(Base + "/control/request", new ControlRequestBody(clientId, clientName, force), ct);

    public Task<bool> ReleaseControlAsync(string clientId, Guid token, CancellationToken ct = default)
        => _api.PostAsync<bool>(Base + "/control/release", new ControlReleaseBody(clientId, token), ct);

    public Task<int> PushAsRunAsync(IReadOnlyList<AsRunDto> items, CancellationToken ct = default) => _api.PostAsync<int>(Base + "/asrun", items, ct);

    // ------------------------------------------------------------------ telecommande

    public Task<AirCommandResultDto> CommandAsync(AirCommandDto command, CancellationToken ct = default) => _api.PostAsync<AirCommandResultDto>(Base + "/air/commands", command, ct);

    public Task ReportIncidentAsync(IncidentDto incident, CancellationToken ct = default) => _api.PostAsync(Base + "/incidents", incident, ct);

    public Task<HealthReportDto> HealthAsync(CancellationToken ct = default) => _api.GetAsync<HealthReportDto>(Base + "/health", ct);

    public Task<List<EncoderStatusDto>> EncoderStatusAsync(CancellationToken ct = default) => _api.GetAsync<List<EncoderStatusDto>>(Base + "/encoders/status", ct);

    /// <summary>Traitement Stereo Tool integre (contrat 1.7) ; un serveur plus ancien repond 404.</summary>
    public Task<StereoToolStatusDto> StereoToolStatusAsync(CancellationToken ct = default) => _api.GetAsync<StereoToolStatusDto>(Base + "/stereotool", ct);

    /// <summary>Versions de synchronisation de la station (contrat 1.14, secours du WebSocket) ; un serveur plus ancien repond 404.</summary>
    public Task<SyncVersionsDto> GetSyncAsync(CancellationToken ct = default) => _api.GetAsync<SyncVersionsDto>(Base + "/sync", ct);

    public async ValueTask DisposeAsync()
    {
        _api.SessionExpired -= OnSessionExpired;
        _api.SessionRestored -= OnSessionRestored;
        Task? loop;
        lock (_wsGate)
        {
            _cts.Cancel();
            loop = _wsLoop;
            _airResume = null;
        }
        if (loop is not null) { try { await loop; } catch (Exception) { } }
        _cts.Dispose();
    }
}
