using System.Globalization;
using System.Threading.Channels;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

namespace Radio.Server.Core.Alerts;

/// <summary>Reglages du <see cref="AlertHub"/> ; les valeurs par defaut sont celles de la production, les tests les raccourcissent.</summary>
public sealed record AlertHubOptions
{
    /// <summary>Periode de la boucle : lecture des signaux, regroupement.</summary>
    public TimeSpan Tick { get; init; } = TimeSpan.FromSeconds(1);
    /// <summary>Relecture des webhooks (ceux changes par un autre processus).</summary>
    public TimeSpan ReloadEvery { get; init; } = TimeSpan.FromSeconds(30);
    /// <summary>Signaux en attente de la boucle ; au-dela, le plus ancien est ecarte.</summary>
    public int SignalCapacity { get; init; } = 1024;
    /// <summary>Messages en attente par webhook ; au-dela, le plus ancien est ecarte.</summary>
    public int QueueCapacity { get; init; } = 64;
    public int MaxAttempts { get; init; } = 4;
    /// <summary>Attente avant le 2e, le 3e, le 4e essai.</summary>
    public IReadOnlyList<TimeSpan> Backoff { get; init; } = new[] { TimeSpan.FromSeconds(1), TimeSpan.FromSeconds(3), TimeSpan.FromSeconds(10) };
    /// <summary>Un 429 qui demande d'attendre plus longtemps : le message en cours est abandonne, la pause reste respectee.</summary>
    public TimeSpan MaxHoldOnRateLimit { get; init; } = TimeSpan.FromMinutes(2);
    /// <summary>Apres un refus definitif (webhook supprime, jeton faux), silence vers ce webhook pour ne pas insister aupres de Discord.</summary>
    public TimeSpan PauseAfterRejection { get; init; } = TimeSpan.FromMinutes(10);
    /// <summary>Ecart entre deux envois d'un meme webhook.</summary>
    public TimeSpan MinSpacing { get; init; } = TimeSpan.FromMilliseconds(500);
    /// <summary>Embeds par message Discord : quelques-uns restent sous sa limite de 6 000 caracteres.</summary>
    public int MaxEmbedsPerMessage { get; init; } = 5;
    /// <summary>A l'arret du serveur, temps laisse aux messages en attente.</summary>
    public TimeSpan FlushOnStop { get; init; } = TimeSpan.FromSeconds(3);
    /// <summary>Attente de la premiere lecture des webhooks au demarrage ; la boucle continue de toute facon.</summary>
    public TimeSpan FirstLoadWait { get; init; } = TimeSpan.FromSeconds(5);
    /// <summary>Horloge du regroupement.</summary>
    public Func<DateTime> UtcNow { get; init; } = () => DateTime.UtcNow;
}

/// <summary>Etat d'envoi d'un webhook dans ce processus (page d'administration).</summary>
public sealed record AlertWebhookStatus(DateTime? LastSuccessUtc, DateTime? LastFailureUtc, string? LastFailure, long Sent, long Abandoned, int Queued);

/// <summary>
/// Alertes Discord du processus qui fait tourner l'antenne (ADR-0053). <see cref="Raise"/> ne fait qu'une ecriture dans une file bornee : aucun appelant
/// (thread d'automation, detecteur de silence, boucle de station) n'attend jamais le reseau, la base ou Discord. Une boucle de fond lit la file, filtre par
/// webhook, regroupe (<see cref="AlertGrouper"/>) et passe les messages a une tache par webhook, chacune avec sa file bornee : un webhook en panne ne
/// retarde pas les autres. Delai court, respect de 429 et Retry-After, quelques nouveaux essais puis abandon journalise. Les webhooks sont gardes en
/// memoire : une base coupee n'empeche pas d'annoncer qu'elle est coupee. L'adresse d'un webhook ne va jamais au journal : seulement son nom.
/// </summary>
public sealed class AlertHub : IAsyncDisposable
{
    private sealed record Config(IReadOnlyList<(AlertWebhookRow Row, DiscordWebhookUrl? Url)> Webhooks, IReadOnlyDictionary<string, AlertStationInfo> Stations);

    private readonly Func<RadioDbContext> _db;
    private readonly DiscordWebhookClient _client;
    private readonly AlertHubOptions _o;
    private readonly ILogger _log;
    private readonly Channel<AlertSignal> _signals;
    private readonly Dictionary<int, Worker> _workers = new();
    private readonly object _workersGate = new();
    private readonly CancellationTokenSource _stop = new();
    private readonly TaskCompletionSource _firstLoad = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private volatile Config? _config;
    private Config? _applied;
    private Task? _loop;
    private Task? _reload;
    private long _droppedSignals;
    private long _reportedDropped;
    private int _refresh;
    private int _disposed;
    private bool _reloadFailed;
    private readonly HashSet<int> _reportedInvalid = new();

    public AlertHub(Func<RadioDbContext> db, DiscordWebhookClient? client = null, AlertHubOptions? options = null, ILogger? log = null)
    {
        _db = db;
        _client = client ?? DiscordWebhookClient.Shared;
        _o = options ?? new AlertHubOptions();
        _log = log ?? NullLogger.Instance;
        _signals = Channel.CreateBounded<AlertSignal>(new BoundedChannelOptions(_o.SignalCapacity) { FullMode = BoundedChannelFullMode.DropOldest, SingleReader = true },
            _ => Interlocked.Increment(ref _droppedSignals));
    }

    /// <summary>Client d'envoi (bouton « Envoyer un test »).</summary>
    public DiscordWebhookClient Client => _client;

    /// <summary>Signaux ecartes depuis le demarrage : file pleine (tests, diagnostic).</summary>
    public long DroppedSignals => Interlocked.Read(ref _droppedSignals);

    /// <summary>Note un signal. Ne bloque jamais, ne leve jamais : appelable depuis n'importe quel fil.</summary>
    public void Raise(AlertSignal signal)
    {
        if (Volatile.Read(ref _disposed) == 0) _signals.Writer.TryWrite(signal);
    }

    /// <summary>Relit les webhooks au prochain tour (modification depuis l'administration de ce processus).</summary>
    public void Refresh() => Volatile.Write(ref _refresh, 1);

    public AlertWebhookStatus? StatusOf(int webhookId)
    {
        lock (_workersGate) return _workers.TryGetValue(webhookId, out var w) ? w.Status : null;
    }

    /// <summary>Lance la boucle ; attend la premiere lecture des webhooks, le temps d'annoncer le demarrage du serveur, jamais plus de quelques secondes.</summary>
    public async Task StartAsync()
    {
        if (_loop is not null) return;
        _loop = Task.Run(LoopAsync);
        await Task.WhenAny(_firstLoad.Task, Task.Delay(_o.FirstLoadWait));
    }

    /// <summary>
    /// Annonce le demarrage du serveur (une fois par demarrage). Un serveur qui redemarre en boucle ne fait pas un message par redemarrage : la date du dernier
    /// message est gardee en base, les redemarrages de moins de <see cref="RestartWindow"/> sont comptes et resumes au message suivant. Ne leve jamais.
    /// </summary>
    public async Task RaiseServerStartedAsync(string? stationCode, string version, int stationsOnAir, CancellationToken ct = default)
    {
        var now = _o.UtcNow();
        int skipped = 0;
        try
        {
            var store = new ServerSettingsStore(_db);
            string key = ServerSettingsStore.AlertsLastStartKey(stationCode);
            var parts = (await store.GetAsync(key, ct))?.Split('|');
            if (parts is { Length: 2 } && DateTime.TryParse(parts[0], CultureInfo.InvariantCulture, DateTimeStyles.AdjustToUniversal | DateTimeStyles.AssumeUniversal, out var last)
                && int.TryParse(parts[1], NumberStyles.Integer, CultureInfo.InvariantCulture, out skipped) && now - last < RestartWindow)
            {
                await store.SetAsync(key, $"{parts[0]}|{(skipped + 1).ToString(CultureInfo.InvariantCulture)}", ct);
                _log.LogInformation("Alertes : redémarrage rapproché, pas d'annonce ({Count} depuis la dernière)", skipped + 1);
                return;
            }
            await store.SetAsync(key, $"{now.ToString("O", CultureInfo.InvariantCulture)}|0", ct);
        }
        catch (OperationCanceledException) { return; }
        catch (Exception ex) { _log.LogDebug("Alertes : date du dernier démarrage illisible ({Error}), annonce quand même", ex.GetType().Name); }
        string stations = stationCode is not null ? "" : $" {stationsOnAir} station(s) à l'antenne.";
        string others = skipped > 0 ? $" {skipped} autre(s) redémarrage(s) depuis le message précédent." : "";
        Raise(AlertSignal.Occurred(AlertEvents.ServerStarted, stationCode, $"Serveur démarré, version {version}.{stations}{others}", now));
    }

    /// <summary>Ecart sous lequel deux demarrages ne font qu'un message.</summary>
    public static readonly TimeSpan RestartWindow = TimeSpan.FromMinutes(5);

    // ------------------------------------------------------------------ boucle

    private async Task LoopAsync()
    {
        var ct = _stop.Token;
        var nextReload = DateTime.MinValue;
        while (!ct.IsCancellationRequested)
        {
            try
            {
                if ((DateTime.UtcNow >= nextReload || Volatile.Read(ref _refresh) == 1) && _reload is null or { IsCompleted: true })
                {
                    Volatile.Write(ref _refresh, 0);
                    nextReload = DateTime.UtcNow + _o.ReloadEvery;
                    // Hors de la boucle : une base lente ne retarde pas les alertes.
                    _reload = Task.Run(() => ReloadAsync(ct));
                }
                Turn();
            }
            catch (Exception ex) { _log.LogWarning("Alertes : tour en échec : {Error}", ex.GetType().Name); }
            try { await Task.Delay(_o.Tick, ct); } catch (OperationCanceledException) { break; }
        }
    }

    /// <summary>Un tour : webhooks a jour, signaux distribues, messages dus mis en file. Tant que les webhooks ne sont pas connus, les signaux attendent.</summary>
    private void Turn()
    {
        if (_config is not { } config) return;
        Apply(config);
        while (_signals.Reader.TryRead(out var signal))
        {
            foreach (var w in WorkersSnapshot())
                if (w.Rule.Matches(signal.Event, signal.StationCode)) w.Grouper.Feed(signal);
        }
        var now = _o.UtcNow();
        foreach (var w in WorkersSnapshot())
        {
            foreach (var notice in w.Grouper.Tick(now))
            {
                config.Stations.TryGetValue(notice.StationCode ?? "", out var station);
                w.Enqueue(DiscordAlertMessage.Build(notice, station));
            }
        }
        long dropped = DroppedSignals;
        if (dropped != _reportedDropped)
        {
            _log.LogWarning("Alertes : {Count} signal(aux) écarté(s), file pleine", dropped - _reportedDropped);
            _reportedDropped = dropped;
        }
    }

    private List<Worker> WorkersSnapshot() { lock (_workersGate) return _workers.Values.ToList(); }

    private async Task ReloadAsync(CancellationToken ct)
    {
        try
        {
            using var db = _db();
            var rows = await db.AlertWebhooks.AsNoTracking().Where(w => w.IsEnabled).ToListAsync(ct);
            var stations = await db.Stations.AsNoTracking().Select(s => new { s.Code, s.Name, s.TimeZone }).ToListAsync(ct);
            var infos = new Dictionary<string, AlertStationInfo>(StringComparer.OrdinalIgnoreCase);
            foreach (var s in stations) infos[s.Code] = new AlertStationInfo(s.Code, s.Name, GridResolver.FindTimeZone(s.TimeZone));
            var webhooks = rows.Select(r => (r, DiscordWebhookUrl.TryParse(r.Url, out var url) ? url : null)).ToList();
            _config = new Config(webhooks, infos);
            if (_reloadFailed) _log.LogInformation("Alertes : webhooks de nouveau lisibles");
            _reloadFailed = false;
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { }
        catch (Exception ex)
        {
            // Base coupee, migration pas encore passee : les webhooks connus continuent de servir, l'antenne n'en sait rien.
            if (!_reloadFailed) _log.LogWarning("Alertes : webhooks illisibles ({Error}) ; on garde ceux déjà connus", ex.GetType().Name);
            _reloadFailed = true;
        }
        finally { _firstLoad.TrySetResult(); }
    }

    /// <summary>Met les taches d'envoi en accord avec les webhooks actifs ; l'etat de regroupement d'un webhook modifie est garde.</summary>
    private void Apply(Config config)
    {
        if (ReferenceEquals(config, _applied)) return;
        _applied = config;
        var wanted = new HashSet<int>();
        foreach (var (row, url) in config.Webhooks)
        {
            if (url is null)
            {
                if (_reportedInvalid.Add(row.Id)) _log.LogWarning("Alertes : webhook « {Name} » ignoré, son adresse enregistrée n'est pas valide", row.Name);
                continue;
            }
            wanted.Add(row.Id);
            lock (_workersGate)
            {
                if (_workers.TryGetValue(row.Id, out var existing)) existing.Update(row, url);
                else _workers[row.Id] = new Worker(this, row, url);
            }
        }
        List<Worker> gone;
        lock (_workersGate)
        {
            gone = _workers.Where(p => !wanted.Contains(p.Key)).Select(p => p.Value).ToList();
            foreach (var w in gone) _workers.Remove(w.Id);
        }
        foreach (var w in gone) w.Cancel();
    }

    /// <summary>
    /// Arret : plus aucun signal accepte, un dernier tour, puis quelques secondes pour ce qui est en file. L'arret de l'antenne n'est jamais retenu plus que
    /// <see cref="AlertHubOptions.FlushOnStop"/> par Discord.
    /// </summary>
    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) == 1) return;
        _stop.Cancel();
        if (_loop is not null) { try { await _loop; } catch (Exception) { } }
        try { Turn(); } catch (Exception ex) { _log.LogDebug("Alertes : dernier tour : {Error}", ex.GetType().Name); }
        var workers = WorkersSnapshot();
        foreach (var w in workers) w.Complete();
        var all = Task.WhenAll(workers.Select(w => w.Run));
        await Task.WhenAny(all, Task.Delay(_o.FlushOnStop));
        foreach (var w in workers) w.Cancel();
        await Task.WhenAny(all, Task.Delay(TimeSpan.FromMilliseconds(500)));
        if (_reload is not null) await Task.WhenAny(_reload, Task.Delay(TimeSpan.FromMilliseconds(500)));
        _stop.Dispose();
    }

    // ------------------------------------------------------------------ envoi d'un webhook

    private sealed class Worker
    {
        private readonly AlertHub _hub;
        private readonly Channel<DiscordAlertMessage.Embed> _queue;
        private readonly CancellationTokenSource _cts = new();
        private readonly object _gate = new();
        private volatile DiscordWebhookUrl _url;
        private string _name;
        private DateTime _pausedUntilUtc = DateTime.MinValue;
        private DateTime? _lastSuccess;
        private DateTime? _lastFailure;
        private string? _lastError;
        private long _sent;
        private long _abandoned;
        private int _queued;

        public Worker(AlertHub hub, AlertWebhookRow row, DiscordWebhookUrl url)
        {
            _hub = hub;
            Id = row.Id;
            _url = url;
            _name = row.Name;
            Rule = AlertRule.From(row);
            Grouper = new AlertGrouper(Rule.GroupDelay);
            _queue = Channel.CreateBounded<DiscordAlertMessage.Embed>(new BoundedChannelOptions(hub._o.QueueCapacity) { FullMode = BoundedChannelFullMode.DropOldest, SingleReader = true }, OnDropped);
            Run = Task.Run(RunAsync);
        }

        public int Id { get; }
        public volatile AlertRule Rule;
        public AlertGrouper Grouper { get; }
        public Task Run { get; }

        public AlertWebhookStatus Status
        {
            get { lock (_gate) return new AlertWebhookStatus(_lastSuccess, _lastFailure, _lastError, _sent, _abandoned, Volatile.Read(ref _queued)); }
        }

        public void Update(AlertWebhookRow row, DiscordWebhookUrl url)
        {
            Rule = AlertRule.From(row);
            Grouper.Delay = Rule.GroupDelay;
            lock (_gate)
            {
                _name = row.Name;
                // Nouvelle adresse : la pause d'un refus portait sur l'ancienne.
                if (url.Secret != _url.Secret) _pausedUntilUtc = DateTime.MinValue;
            }
            _url = url;
        }

        public void Enqueue(DiscordAlertMessage.Embed embed)
        {
            if (_queue.Writer.TryWrite(embed)) Interlocked.Increment(ref _queued);
        }

        private void OnDropped(DiscordAlertMessage.Embed embed)
        {
            Interlocked.Decrement(ref _queued);
            NoteAbandon(1, "file pleine");
        }

        public void Complete() => _queue.Writer.TryComplete();

        public void Cancel()
        {
            _queue.Writer.TryComplete();
            try { _cts.Cancel(); } catch (ObjectDisposedException) { }
        }

        private void NoteAbandon(int messages, string reason)
        {
            string name;
            lock (_gate)
            {
                _abandoned += messages;
                _lastFailure = DateTime.UtcNow;
                _lastError = reason;
                name = _name;
            }
            _hub._log.LogWarning("Alertes : {Count} message(s) abandonné(s) pour le webhook « {Name} » : {Reason}", messages, name, reason);
        }

        private async Task RunAsync()
        {
            var ct = _cts.Token;
            var batch = new List<DiscordAlertMessage.Embed>();
            try
            {
                while (await _queue.Reader.WaitToReadAsync(ct))
                {
                    batch.Clear();
                    int size = 0;
                    // Plusieurs embeds dans un message : moins de requetes dans une rafale, sous la limite de taille de Discord.
                    while (batch.Count < _hub._o.MaxEmbedsPerMessage && _queue.Reader.TryPeek(out var next) && (batch.Count == 0 || size + next.Size <= DiscordAlertMessage.MaxMessageSize)
                        && _queue.Reader.TryRead(out var embed))
                    {
                        Interlocked.Decrement(ref _queued);
                        batch.Add(embed);
                        size += embed.Size;
                    }
                    if (batch.Count == 0) continue;
                    await SendAsync(batch, ct);
                    await Task.Delay(_hub._o.MinSpacing, ct);
                }
            }
            catch (OperationCanceledException) { }
            catch (Exception ex) { _hub._log.LogWarning("Alertes : tâche d'envoi arrêtée : {Error}", ex.GetType().Name); }
        }

        private async Task SendAsync(List<DiscordAlertMessage.Embed> batch, CancellationToken ct)
        {
            var o = _hub._o;
            string json = DiscordAlertMessage.Payload(batch);
            string reason = "aucun essai";
            for (int attempt = 1; attempt <= o.MaxAttempts; attempt++)
            {
                await WaitPauseAsync(ct);
                var result = await _hub._client.SendAsync(_url, json, ct);
                reason = result.Reason;
                switch (result.Outcome)
                {
                    case DiscordSendOutcome.Sent:
                        lock (_gate)
                        {
                            _sent += batch.Count;
                            _lastSuccess = DateTime.UtcNow;
                            if (result.QuietFor is { } quiet) _pausedUntilUtc = DateTime.UtcNow + quiet;
                        }
                        return;
                    case DiscordSendOutcome.Rejected:
                        lock (_gate) _pausedUntilUtc = DateTime.UtcNow + o.PauseAfterRejection;
                        NoteAbandon(batch.Count, reason);
                        return;
                    case DiscordSendOutcome.RateLimited:
                        var wait = result.RetryAfter ?? TimeSpan.FromSeconds(5);
                        lock (_gate) _pausedUntilUtc = DateTime.UtcNow + wait;
                        if (wait > o.MaxHoldOnRateLimit)
                        {
                            NoteAbandon(batch.Count, reason);
                            return;
                        }
                        break; // l'attente est celle de la pause, au tour suivant
                    default:
                        if (attempt < o.MaxAttempts && o.Backoff.Count > 0) await Task.Delay(o.Backoff[Math.Min(attempt - 1, o.Backoff.Count - 1)], ct);
                        break;
                }
            }
            NoteAbandon(batch.Count, $"après {o.MaxAttempts} essais : {reason}");
        }

        private async Task WaitPauseAsync(CancellationToken ct)
        {
            while (true)
            {
                TimeSpan wait;
                lock (_gate) wait = _pausedUntilUtc - DateTime.UtcNow;
                if (wait <= TimeSpan.Zero) return;
                // Par petites tranches : une nouvelle adresse leve la pause d'un refus sans attendre sa fin.
                await Task.Delay(wait < TimeSpan.FromSeconds(1) ? wait : TimeSpan.FromSeconds(1), ct);
            }
        }
    }
}
