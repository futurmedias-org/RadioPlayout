using System.Net.WebSockets;
using System.Text.Json;
using System.Threading.Channels;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Server.Api;

/// <summary>
/// Diffusion de l'etat d'antenne aux clients connectes en WebSocket : l'etat complet quand il change (4 Hz au plus),
/// un battement toutes les 10 s sinon, et des evenements ponctuels (incident, encodeurs, silence, sante ; « sync » depuis le contrat 1.14 :
/// versions de synchronisation des domaines changes, <see cref="SyncBroadcaster"/>). Chaque
/// client a sa file bornee : un client lent perd des etats intermediaires, jamais le dernier. Les niveaux (10 Hz) ont leur propre case
/// (la derniere valeur seulement) : ils ne poussent jamais un incident ou un etat hors de la file. Chaque message est encode une fois
/// pour tous les clients.
/// </summary>
public sealed class WsHub : IAsyncDisposable
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);
    private readonly StationRuntime _runtime;
    private readonly TimeSpan _period;
    private readonly ILogger _log;
    private readonly CancellationTokenSource _cts = new();
    private readonly List<Client> _clients = new();
    private readonly object _gate = new();
    private Task? _loop;
    private string _lastSignature = "";
    private DateTime _lastSentUtc;
    private readonly SyncBroadcaster? _sync;
    private int _disposed;

    private sealed class Client
    {
        public required WebSocket Socket;
        public required string User;
        public readonly Channel<byte[]> Queue = Channel.CreateBounded<byte[]>(new BoundedChannelOptions(32) { FullMode = BoundedChannelFullMode.DropOldest });
        /// <summary>Niveaux : une seule case, la valeur la plus recente remplace celle qui n'est pas encore partie.</summary>
        public readonly Channel<byte[]> Levels = Channel.CreateBounded<byte[]>(new BoundedChannelOptions(1) { FullMode = BoundedChannelFullMode.DropOldest });
        /// <summary>Reveil de l'envoi : ecrit apres chaque message, une case suffit (un reveil en attente couvre tous les messages deposes avant).</summary>
        public readonly Channel<bool> Wake = Channel.CreateBounded<bool>(new BoundedChannelOptions(1) { FullMode = BoundedChannelFullMode.DropWrite });

        public void Post(byte[] message) { Queue.Writer.TryWrite(message); Wake.Writer.TryWrite(true); }
        public void PostLevels(byte[] message) { Levels.Writer.TryWrite(message); Wake.Writer.TryWrite(true); }
    }

    /// <param name="db">Base de la station : versions de synchronisation (contrat 1.14) ; null = pas de message « sync ».</param>
    public WsHub(StationRuntime runtime, TimeSpan period, ILogger? log = null, Func<Radio.Server.Data.RadioDbContext>? db = null)
    {
        _runtime = runtime;
        _period = period;
        _log = log ?? NullLogger.Instance;
        if (db is not null) _sync = new SyncBroadcaster(db, runtime.StationId, runtime.StationCode, v => Publish("sync", v), _log);
        _runtime.Service.IncidentRaised += i => Publish("incident", i);
        if (_runtime.Encoders is not null) _runtime.Encoders.Manager.StatusChanged += s => Publish("encoder", s);
        if (_runtime.Silence is not null)
        {
            _runtime.Silence.SilenceStarted += s => Publish("silence", new { started = true, sinceUtc = s });
            _runtime.Silence.SilenceEnded += (s, d) => Publish("silence", new { started = false, sinceUtc = s, durationMs = (int)d.TotalMilliseconds });
        }
        if (_runtime.Health is not null) _runtime.Health.StatusChanged += r => Publish("health", r);
        // Traitement Stereo Tool integre (contrat 1.7) : TRAITÉ, BYPASS, SECOURS BRUT… a chaque changement.
        if (_runtime.StereoTool is not null) _runtime.StereoTool.StatusChanged += s => Publish("stereotool", s);
        _runtime.Service.StateChanged += _ => ForceState();
    }

    public int ClientCount { get { lock (_gate) return _clients.Count; } }

    /// <summary>La station diffusee par ce hub.</summary>
    public StationRuntime Runtime => _runtime;

    /// <summary>Diffusion des versions de synchronisation (contrat 1.14) ; null sans base.</summary>
    public SyncBroadcaster? Sync => _sync;

    public void Start()
    {
        _loop ??= Task.Run(LoopAsync);
        _levelsLoop ??= Task.Run(LevelsLoopAsync);
        _sync?.Start();
    }

    private Task? _levelsLoop;

    /// <summary>Niveaux a 10 Hz, seulement quand quelqu'un ecoute : ce sont des donnees d'affichage, jamais mises en file.</summary>
    private async Task LevelsLoopAsync()
    {
        while (!_cts.IsCancellationRequested)
        {
            try
            {
                if (ClientCount > 0)
                {
                    var s = _runtime.Levels?.Snapshot ?? Radio.Audio.Mixing.LevelSnapshot.Silent;
                    var (cl, cr) = _runtime.Service.Engine.CurrentPeaks;
                    PublishLevels(new LevelsDto(LevelsDto.Clamp(s.PeakLeftDbfs), LevelsDto.Clamp(s.PeakRightDbfs), LevelsDto.Clamp(s.RmsLeftDbfs), LevelsDto.Clamp(s.RmsRightDbfs),
                        LevelsDto.Clamp(Radio.Audio.Mixing.LevelMeter.Db(cl)), LevelsDto.Clamp(Radio.Audio.Mixing.LevelMeter.Db(cr)), _runtime.Service.Engine.IsPaused));
                }
            }
            catch (Exception ex) { _log.LogDebug("WebSocket : niveaux non diffuses : {Error}", ex.Message); }
            try { await Task.Delay(100, _cts.Token); } catch (OperationCanceledException) { break; }
        }
    }

    private async Task LoopAsync()
    {
        while (!_cts.IsCancellationRequested)
        {
            try
            {
                var state = _runtime.Service.GetState();
                string signature = Signature(state);
                var now = DateTime.UtcNow;
                if (signature != _lastSignature || now - _lastSentUtc > TimeSpan.FromSeconds(10))
                {
                    _lastSignature = signature;
                    _lastSentUtc = now;
                    Publish("state", state);
                }
            }
            catch (Exception ex) { _log.LogWarning("WebSocket : etat non diffuse : {Error}", ex.Message); }
            try { await Task.Delay(_period, _cts.Token); } catch (OperationCanceledException) { break; }
        }
    }

    private void ForceState() => _lastSignature = "";

    /// <summary>Signature de ce qui compte pour l'affichage : version de playlist, element courant, reste (au 1/4 s), mode, verrou, conflits.</summary>
    private static string Signature(StationStateDto s)
        => $"{s.Playlist.Count}|{s.CurrentEntryId}|{s.CurrentRemainingMs / 250}|{s.Mode}|{s.ServerOnAir}|{s.IsPaused}|{s.Lock.HolderKind}:{s.Lock.HolderId}|{s.OffsetMs / 1000}|{s.Conflicts.Count}|{string.Join(',', s.Playlist.Select(e => e.Id + ":" + e.Status))}";

    public void Publish(string type, object? data)
    {
        byte[] utf8 = Encode(type, data);
        lock (_gate) foreach (var c in _clients) c.Post(utf8);
    }

    private void PublishLevels(LevelsDto levels)
    {
        byte[] utf8 = Encode("levels", levels);
        lock (_gate) foreach (var c in _clients) c.PostLevels(utf8);
    }

    private static byte[] Encode(string type, object? data) => JsonSerializer.SerializeToUtf8Bytes(new WsMessageDto(type, DateTime.UtcNow, data), Json);

    /// <summary>
    /// Tient la connexion d'un client jusqu'a sa fermeture : envoie l'etat courant tout de suite, puis la file. <paramref name="watch"/> revoit les droits du compte tant que dure la connexion (ADR-0059) :
    /// au premier passage puis a chaque changement, le poste en est averti (« access ») ; plus le droit de voir l'antenne, la connexion se ferme en 1008 « permission_denied ». Pas pour un poste qui tient l'antenne : <see cref="AccessService.Allows"/> le garde.
    /// </summary>
    public async Task ServeAsync(WebSocket socket, string user, CancellationToken ct, WsAccessWatch? watch = null)
    {
        var client = new Client { Socket = socket, User = user };
        bool joined = false;
        bool denied = false;
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(ct, _cts.Token);
        Task? receive = null;
        Task? watching = null;
        try
        {
            // L'etat courant d'abord, puis (contrat 1.14) les versions de synchronisation completes : le poste compare et recharge ce qui a
            // change pendant une coupure. L'arrivee se fait sous le verrou des diffusions « sync » : aucun changement perdu ni double.
            void Join(SyncVersionsDto? versions)
            {
                lock (_gate) _clients.Add(client);
                joined = true;
                client.Post(Encode("state", _runtime.Service.GetState()));
                if (versions is not null) client.Post(Encode("sync", versions));
            }
            if (_sync is not null) await _sync.JoinAsync(Join);
            else Join(null);
            _log.LogInformation("WebSocket : {User} connecte ({N} client(s))", user, ClientCount);
            if (watch is not null)
                watching = Task.Run(async () =>
                {
                    string? fingerprint = null;
                    while (!linked.IsCancellationRequested)
                    {
                        try
                        {
                            var state = await watch.Read(linked.Token);
                            if (!state.CanWatch)
                            {
                                denied = true;
                                linked.Cancel();
                                return;
                            }
                            // Premier passage : les droits du moment, toujours. Le poste peut avoir garde l'etat d'une connexion precedente : un socket
                            // rouvert entre l'echeance du code du telephone et sa saisie (mise en veille, coupure) ne redisait jamais que les droits etaient revenus, et les
                            // boutons restaient gris. Ensuite, seulement quand ils changent.
                            if (fingerprint is null || fingerprint != state.Fingerprint) client.Post(Encode("access", state.Changed));
                            fingerprint = state.Fingerprint;
                            await Task.Delay(watch.Period, linked.Token);
                        }
                        catch (OperationCanceledException) { return; }
                        catch (Exception ex)
                        {
                            // Base injoignable au premier passage, par exemple : ce n'est pas un retrait de droit.
                            _log.LogDebug("WebSocket : droits de {User} non revus : {Error}", user, ex.Message);
                            try { await Task.Delay(watch.Period, linked.Token); } catch (OperationCanceledException) { return; }
                        }
                    }
                }, CancellationToken.None);
            // Lecture des messages du poste (fermeture) : liee a la seule requete. Annuler une lecture en cours abandonne le WebSocket sans
            // fermeture ; l'arret du hub passe donc par l'envoi d'une fermeture, a laquelle le poste repond (fin de cette lecture).
            receive = Task.Run(async () =>
            {
                var buf = new byte[1024];
                try
                {
                    while (socket.State == WebSocketState.Open && !ct.IsCancellationRequested)
                    {
                        var r = await socket.ReceiveAsync(buf, ct);
                        if (r.MessageType == WebSocketMessageType.Close) break;
                    }
                }
                catch (Exception ex) when (ex is OperationCanceledException or WebSocketException or ObjectDisposedException) { }
            }, CancellationToken.None);
            // Evenements et etats d'abord, puis les niveaux ; on n'attend que s'il n'y a rien a envoyer.
            while (socket.State == WebSocketState.Open && !receive.IsCompleted && !linked.IsCancellationRequested)
            {
                if (client.Queue.Reader.TryRead(out var message) || client.Levels.Reader.TryRead(out message))
                {
                    await socket.SendAsync(message, WebSocketMessageType.Text, true, ct);
                    continue;
                }
                await Task.WhenAny(client.Wake.Reader.ReadAsync(linked.Token).AsTask(), receive);
            }
        }
        catch (OperationCanceledException) { }
        catch (WebSocketException) { }
        finally
        {
            lock (_gate) _clients.Remove(client);
            if (joined) _sync?.Leave();
            // Station arretee (contrat 1.15) : 1001 « station_not_hosted », le poste sait que ce n'est pas une panne du serveur ; sinon « bye ».
            // Fermeture complete (envoi, puis accuse du poste attendu 2 s au plus), aussi quand le poste a ferme le premier.
            var (status, description) = denied ? (WebSocketCloseStatus.PolicyViolation, ApiErrorCodes.PermissionDenied)
                : _stationStopped ? (WebSocketCloseStatus.EndpointUnavailable, ApiErrorCodes.StationNotHosted) : (WebSocketCloseStatus.NormalClosure, "bye");
            try
            {
                if (socket.State is WebSocketState.Open or WebSocketState.CloseReceived)
                {
                    using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(2));
                    await socket.CloseOutputAsync(status, description, timeout.Token);
                    if (receive is not null) await Task.WhenAny(receive, Task.Delay(TimeSpan.FromSeconds(2)));
                }
            }
            catch (Exception) { }
            if (watching is not null) { try { linked.Cancel(); await watching; } catch (Exception) { } }
            _log.LogInformation("WebSocket : {User} deconnecte ({N} client(s))", user, ClientCount);
        }
    }

    private volatile bool _stationStopped;

    /// <summary>
    /// La station s'arrete (contrat 1.15, ADR-0049) : chaque poste connecte recoit la fermeture 1001 « station_not_hosted » au lieu de « bye »
    /// (2 s au plus pour qu'elle parte), puis le hub se libere. Le poste qui se reconnecte recoit 404 avec le meme code tant que la station ne
    /// tourne pas ici.
    /// </summary>
    public async ValueTask CloseForStationStopAsync()
    {
        _stationStopped = true;
        _cts.Cancel();
        var deadline = DateTime.UtcNow.AddSeconds(2);
        while (ClientCount > 0 && DateTime.UtcNow < deadline) await Task.Delay(20);
        await DisposeAsync();
    }

    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) == 1) return;
        _cts.Cancel();
        if (_sync is not null) await _sync.DisposeAsync();
        if (_loop is not null) { try { await _loop; } catch (Exception) { } }
        if (_levelsLoop is not null) { try { await _levelsLoop; } catch (Exception) { } }
        _cts.Dispose();
    }
}

/// <summary>Ce qu'il faut savoir des droits d'un compte connecte en WebSocket : il peut encore voir l'antenne (ou il la tient), empreinte de ses droits, message a envoyer s'ils ont change.</summary>
public sealed record WsAccessState(bool CanWatch, string Fingerprint, AccessChangedDto Changed);

/// <summary>Revue des droits d'un WebSocket ouvert (ADR-0059).</summary>
public sealed record WsAccessWatch(Func<CancellationToken, Task<WsAccessState>> Read, TimeSpan Period);
