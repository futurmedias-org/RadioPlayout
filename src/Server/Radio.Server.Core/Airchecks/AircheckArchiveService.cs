using System.Globalization;
using Amazon.Runtime;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Server.Core.Security;
using Radio.Server.Data;
using Radio.Server.Encoders;

namespace Radio.Server.Core.Airchecks;

/// <summary>Reglages du <see cref="AircheckArchiveService"/> ; les valeurs par defaut sont celles de la production, les tests les raccourcissent.</summary>
public sealed record AircheckArchiveOptions
{
    /// <summary>Relecture des reglages en base (ceux changes par un autre processus ; tout de suite apres une modification dans ce processus).</summary>
    public TimeSpan ReloadEvery { get; init; } = TimeSpan.FromSeconds(30);
    /// <summary>Tour de balayage du disque, cale sur les multiples de cette duree : un multiple tombe juste apres chaque heure ronde, dans tous les fuseaux.</summary>
    public TimeSpan ScanEvery { get; init; } = TimeSpan.FromMinutes(5);
    /// <summary>Ecart entre ce multiple et le balayage : le fichier de l'heure a eu le temps de se fermer (vidange de FFmpeg, 3 s au plus).</summary>
    public TimeSpan ScanDelay { get; init; } = TimeSpan.FromSeconds(30);
    /// <summary>Un fichier plus recent que cela n'est jamais pris, meme s'il ne semble plus etre celui de l'heure.</summary>
    public TimeSpan QuietAfterWrite { get; init; } = TimeSpan.FromSeconds(20);
    /// <summary>Purge distante et inventaire du bucket.</summary>
    public TimeSpan PurgeEvery { get; init; } = TimeSpan.FromHours(6);
    /// <summary>Premier inventaire apres le demarrage ou un changement de bucket : le temps de corriger une erreur.</summary>
    public TimeSpan FirstPurgeDelay { get; init; } = TimeSpan.FromMinutes(1);
    /// <summary>Retard a partir duquel une panne devient un incident, une alerte, une metrique.</summary>
    public TimeSpan LateAfter { get; init; } = TimeSpan.FromHours(2);
    /// <summary>Sous cet espace libre, avec des fichiers en attente, on previent : le logger s'arrete de lui-meme sous 2 Go.</summary>
    public long LowDiskBytes { get; init; } = 5L * 1024 * 1024 * 1024;
    /// <summary>Attente apres un echec du service : les essais suivants s'espacent, jusqu'au dernier palier.</summary>
    public IReadOnlyList<TimeSpan> Backoff { get; init; } = new[] { TimeSpan.FromMinutes(1), TimeSpan.FromMinutes(2), TimeSpan.FromMinutes(5), TimeSpan.FromMinutes(10), TimeSpan.FromMinutes(15) };
    /// <summary>Un envoi en parties abandonne plus vieux que cela est rendu au service.</summary>
    public TimeSpan AbortUploadsOlderThan { get; init; } = TimeSpan.FromHours(24);
    /// <summary>A l'arret du serveur : ce qu'on laisse a l'envoi en cours pour se terminer proprement. L'arret de l'antenne n'attend jamais plus.</summary>
    public TimeSpan StopWait { get; init; } = TimeSpan.FromSeconds(3);
    public Func<DateTime> UtcNow { get; init; } = () => DateTime.UtcNow;
    /// <summary>Tests : joindre un faux service sous une adresse quelconque.</summary>
    public HttpClientFactory? HttpClientFactory { get; init; }
}

/// <summary>
/// Ce que le service a besoin de savoir d'une station a l'antenne ici. <paramref name="RetentionDays"/> null : pas de logger (--no-logger) ; ses piges se lisent, mais rien n'est envoye ni efface.
/// <paramref name="Incident"/> : ecrit un incident du logger, ne bloque pas.
/// </summary>
public sealed record ArchiveStation(string Code, AircheckCatalog Catalog, Func<int>? RetentionDays, Action<string>? Incident);

/// <summary>Etat du stockage S3 pour une station, vu de ce processus : page d'administration, alertes, export Prometheus. Jamais de secret, jamais de chemin de bucket dans <see cref="Problem"/>.</summary>
public sealed record AircheckArchiveStatus(string StationCode, bool Active, bool Uploads, int PendingFiles, long PendingBytes, DateTime? OldestPendingUtc, DateTime? LastUploadUtc, string? LastUploadFile,
    DateTime? LastErrorUtc, string? LastError, long FreeBytes, int RemoteHours, long RemoteBytes, int MissingHours, bool Late, bool LowDisk, string? Problem, long UploadedFiles, long UploadedBytes, long Failures,
    DateTime? RetryAtUtc);

/// <summary>Lecture d'une pige distante : flux avec plages, taille exacte, date du fichier d'origine.</summary>
public sealed record AircheckRemoteRead(Stream Body, long SizeBytes, DateTime? LastWriteUtc);

/// <summary>
/// Stockage S3 des piges (ADR-0057) : une tache de fond par processus, a cote de l'antenne, jamais dedans. Elle regarde les dossiers du logger sans lui parler : rien n'a ete ajoute au logger, a sa
/// pompe ni a sa rotation, un service S3 lent ou coupe ne peut donc rien leur faire. Un seul envoi a la fois, a debit plafonne, le plus ancien d'abord, chacun son tour entre les stations.
/// <para>Un fichier local n'est efface que si sa copie a ete verifiee (taille et empreinte), que la duree de conservation est passee, et qu'un dernier HEAD trouve encore l'objet tel qu'on l'a verifie.
/// Au moindre doute, on garde. La purge distante applique la retention du logger, aux seules cles de forme reconnue sous le prefixe de la station.</para>
/// </summary>
public sealed class AircheckArchiveService : IAsyncDisposable
{
    private sealed record ArchivedHour(DateOnly Date, int Hour, long SizeBytes, string? ETag, string? Sha256, DateTime? SourceLastWriteUtc, DateTime? VerifiedAtUtc, DateTime? LocalDeletedAtUtc, DateTime? MissingSinceUtc)
    {
        public static ArchivedHour From(AircheckArchiveRow r) => new(r.LocalDate, r.Hour, r.SizeBytes, r.ETag, r.Sha256, Utc(r.SourceLastWriteUtc), Utc(r.VerifiedAtUtc), Utc(r.LocalDeletedAtUtc), Utc(r.MissingSinceUtc));
        private static DateTime? Utc(DateTime? value) => value is { } v ? DateTime.SpecifyKind(v, DateTimeKind.Utc) : null;
        public bool IsVerifiedCopyOf(AircheckLocalHour local)
            => VerifiedAtUtc is not null && MissingSinceUtc is null && SizeBytes == local.SizeBytes && SourceLastWriteUtc is { } written && (written - local.LastWriteUtc).Duration() < TimeSpan.FromSeconds(1);
    }

    private sealed record FileFailure(int Count, DateTime FirstUtc, DateTime NextUtc);

    private sealed class Station
    {
        public required ArchiveStation Handle;
        public volatile IReadOnlyDictionary<(DateOnly, int), ArchivedHour> Index = new Dictionary<(DateOnly, int), ArchivedHour>();
        public volatile IReadOnlyDictionary<(DateOnly Date, int Hour), long> Visible = new Dictionary<(DateOnly Date, int Hour), long>();
        public bool IndexLoaded;
        public readonly Dictionary<string, FileFailure> FileFailures = new(StringComparer.Ordinal);
        public Queue<AircheckLocalHour> Queue = new();
        public int Pending;
        public long PendingBytes;
        public DateTime? OldestPendingUtc;
        public DateTime? LastUploadUtc;
        public string? LastUploadFile;
        public DateTime? LastErrorUtc;
        public string? LastError;
        /// <summary>Echec du dernier inventaire ou de la derniere purge : a part, un envoi qui reussit n'en dit rien.</summary>
        public string? PurgeError;
        public long FreeBytes = -1;
        public bool Late;
        public bool LowDisk;
        public string? Problem;
        public int ReportedMissing;
        public long UploadedFiles;
        public long UploadedBytes;
        public long Failures;
    }

    private readonly Func<RadioDbContext> _db;
    private readonly AircheckS3SettingsStore _settingsStore;
    private readonly AircheckArchiveOptions _o;
    private readonly ILogger _log;
    private readonly object _gate = new();
    private readonly Dictionary<string, Station> _stations = new(StringComparer.OrdinalIgnoreCase);
    private readonly UploadLimiter _limiter = new();
    private readonly SemaphoreSlim _wake = new(0, 1);
    private readonly CancellationTokenSource _stop = new();
    private readonly HashSet<string> _loggedCauses = new(StringComparer.Ordinal);
    private readonly HashSet<string> _loggedPurgeCauses = new(StringComparer.Ordinal);
    private CancellationTokenSource _transfer = new();
    private volatile AircheckS3Settings? _settings;
    private volatile S3ObjectStore? _store;
    private volatile string? _secretProblem;
    private volatile string? _clientProblem;
    private string? _connectionKey;
    private string? _locationKey;
    private bool _active;
    private DateTime _activatedUtc = DateTime.MinValue;
    private DateTime _nextReloadUtc = DateTime.MinValue;
    private DateTime _nextScanUtc = DateTime.MinValue;
    private DateTime _nextPurgeUtc = DateTime.MinValue;
    private DateTime _retryAtUtc = DateTime.MinValue;
    private int _consecutiveFailures;
    private int _roundSucceeded;
    private bool _roundFailed;
    private int _refresh;
    private bool _settingsUnreadable;
    private bool _indexUnreadable;
    private Task? _loop;
    private int _disposed;

    public AircheckArchiveService(Func<RadioDbContext> db, ServerSecretBox? secrets, AircheckArchiveOptions? options = null, ILogger? log = null)
    {
        _db = db;
        _settingsStore = new AircheckS3SettingsStore(db, secrets);
        _o = options ?? new AircheckArchiveOptions();
        _log = log ?? NullLogger.Instance;
    }

    private DateTime Now => _o.UtcNow();

    public void Start()
    {
        _loop ??= Task.Run(LoopAsync);
    }

    public void Attach(ArchiveStation station)
    {
        lock (_gate) _stations[station.Code] = new Station { Handle = station };
        Wake();
    }

    public void Detach(string code)
    {
        lock (_gate) _stations.Remove(code);
    }

    /// <summary>Relit les reglages tout de suite : modification depuis l'administration de ce processus. Un envoi en cours s'arrete, il reprendra sous les nouveaux reglages.</summary>
    public void Refresh()
    {
        Volatile.Write(ref _refresh, 1);
        CancellationTokenSource transfer;
        lock (_gate) transfer = _transfer;
        try { transfer.Cancel(); } catch (ObjectDisposedException) { }
        Wake();
    }

    private void Wake()
    {
        try { if (_wake.CurrentCount == 0) _wake.Release(); }
        catch (SemaphoreFullException) { }
        catch (ObjectDisposedException) { }
    }

    /// <summary>Heures listables pour le catalogue, en memoire ; null sans emplacement configure : si les reglages sont retires, ces heures ne sont plus accessibles (la page le dit).</summary>
    public IReadOnlyDictionary<(DateOnly Date, int Hour), long>? VisibleHours(string code)
    {
        if (_settings is not { HasLocation: true }) return null;
        lock (_gate) return _stations.TryGetValue(code, out var st) ? st.Visible : null;
    }

    public AircheckArchiveStatus? StatusOf(string code)
    {
        lock (_gate) return _stations.TryGetValue(code, out var st) ? Describe(st) : null;
    }

    public IReadOnlyList<AircheckArchiveStatus> Statuses()
    {
        lock (_gate) return _stations.Values.Select(Describe).OrderBy(s => s.StationCode, StringComparer.Ordinal).ToList();
    }

    private AircheckArchiveStatus Describe(Station st)
    {
        var index = st.Index.Values;
        return new AircheckArchiveStatus(st.Handle.Code, _active, st.Handle.RetentionDays is not null, st.Pending, st.PendingBytes, st.OldestPendingUtc, st.LastUploadUtc, st.LastUploadFile, st.LastErrorUtc, st.LastError ?? st.PurgeError ?? _secretProblem,
            st.FreeBytes, st.Visible.Count, st.Visible.Values.Sum(), index.Count(h => h.MissingSinceUtc is not null), st.Late, st.LowDisk, st.Problem, st.UploadedFiles, st.UploadedBytes, st.Failures,
            _retryAtUtc > Now ? _retryAtUtc : null);
    }

    /// <summary>
    /// Heures restees en base pour lesquelles il n'y a plus de reglages : page d'administration, quand la configuration a ete retiree. Lu en base : aucun etat de ce processus n'est necessaire.
    /// </summary>
    public static async Task<(int Hours, long Bytes)> KnownHoursAsync(Func<RadioDbContext> db, CancellationToken ct = default)
    {
        using var ctx = db();
        var rows = await ctx.AircheckArchive.AsNoTracking().Where(r => r.MissingSinceUtc == null).Select(r => r.SizeBytes).ToListAsync(ct);
        return (rows.Count, rows.Sum());
    }

    // ------------------------------------------------------------------ lecture

    /// <summary>Ouvre une pige distante pour la relayer. Null : objet absent. <see cref="AircheckStoreException"/> : service injoignable. Le corps n'est lu qu'a la demande, avec plages.</summary>
    public async Task<AircheckRemoteRead?> OpenRemoteAsync(string code, DateOnly date, int hour, CancellationToken ct)
    {
        var settings = _settings;
        var store = _store;
        Station? st;
        lock (_gate) _stations.TryGetValue(code, out st);
        if (settings is null || st is null) return null;
        if (store is null) throw new AircheckStoreException(AircheckStoreFailure.Denied, _secretProblem ?? _clientProblem ?? "Clé d'accès ou clé secrète manquante dans les réglages du stockage S3.", "cles");
        string key = settings.KeyFor(st.Handle.Code, date, hour, st.Handle.Catalog.Extension);
        var head = await store.HeadAsync(key, ct);
        if (head is null) return null;
        st.Index.TryGetValue((date, hour), out var known);
        return new AircheckRemoteRead(new S3RangeReadStream(store, key, head.SizeBytes), head.SizeBytes, known?.SourceLastWriteUtc ?? head.LastModifiedUtc);
    }

    // ------------------------------------------------------------------ boucle

    private async Task LoopAsync()
    {
        var ct = _stop.Token;
        while (!ct.IsCancellationRequested)
        {
            try { await CycleAsync(force: false, purge: false, ct); }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception ex) { LogOnce("boucle:" + ex.GetType().Name, LogLevel.Warning, "Piges S3 : tour en échec ({Error})", ex.GetType().Name); }
            var now = Now;
            var wake = Min(now + _o.ReloadEvery, _nextScanUtc > now ? _nextScanUtc : now + _o.ReloadEvery, _retryAtUtc > now ? _retryAtUtc : now + _o.ReloadEvery, _nextPurgeUtc > now ? _nextPurgeUtc : now + _o.ReloadEvery);
            var delay = wake - now;
            if (delay < TimeSpan.FromMilliseconds(50)) delay = TimeSpan.FromMilliseconds(50);
            try { await _wake.WaitAsync(delay, ct); }
            catch (OperationCanceledException) { break; }
        }
    }

    private static DateTime Min(params DateTime[] values) => values.Min();

    /// <summary>Un tour complet, sans attendre : reglages, index, balayage, envois, conservation locale, inventaire et purge distante. <paramref name="force"/> ignore les echeances (tests).</summary>
    internal async Task CycleAsync(bool force, bool purge, CancellationToken ct)
    {
        await ReloadAsync(force || Volatile.Read(ref _refresh) == 1, ct);
        var stations = Snapshot();
        foreach (var st in stations) await EnsureIndexAsync(st, ct);
        var now = Now;
        if (_active)
        {
            // Apres une panne, le nouvel essai n'attend pas le balayage suivant.
            bool retryDue = _retryAtUtc != DateTime.MinValue && now >= _retryAtUtc;
            if (force || retryDue || now >= _nextScanUtc)
            {
                foreach (var st in stations) Scan(st, now);
                if (now >= _nextScanUtc) _nextScanUtc = NextScan(now);
                if (force || now >= _retryAtUtc)
                {
                    var settings = _settings!;
                    if (_store is { } store)
                    {
                        _roundSucceeded = 0;
                        _roundFailed = false;
                        bool completed = await SendQueuesAsync(stations, ct);
                        if (completed && _store == store) await ExpireLocalAsync(stations, settings, store, ct);
                        // Un tour qui n'a rien eu a demander au service ne prouve rien : la panne n'est finie qu'apres une reponse.
                        if (completed && _roundSucceeded > 0 && !_roundFailed) NoteHealthy();
                        // Plus rien a reessayer : retour au rythme du balayage.
                        if (completed && !_roundFailed) _retryAtUtc = DateTime.MinValue;
                        foreach (var st in stations) Scan(st, Now);
                    }
                    else NoteFailure(new AircheckStoreException(AircheckStoreFailure.Denied, _secretProblem ?? _clientProblem ?? "Clé d'accès ou clé secrète manquante : rien ne peut partir.", "cles"), stations);
                }
            }
            if (purge || (now >= _nextPurgeUtc && now >= _retryAtUtc)) await PurgeAsync(stations, ct);
        }
        foreach (var st in stations) Evaluate(st, Now);
    }

    private DateTime NextScan(DateTime now)
    {
        long period = Math.Max(_o.ScanEvery.Ticks, 1);
        return new DateTime((now.Ticks / period + 1) * period, DateTimeKind.Utc) + _o.ScanDelay;
    }

    private List<Station> Snapshot()
    {
        lock (_gate) return _stations.Values.ToList();
    }

    private async Task ReloadAsync(bool force, CancellationToken ct)
    {
        var now = Now;
        if (!force && now < _nextReloadUtc) return;
        _nextReloadUtc = now + _o.ReloadEvery;
        Volatile.Write(ref _refresh, 0);
        AircheckS3Loaded loaded;
        try
        {
            loaded = await _settingsStore.LoadAsync(ct);
            _settingsUnreadable = false;
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            // Base coupee : les reglages connus continuent de servir, l'antenne n'en sait rien.
            if (!_settingsUnreadable) _log.LogWarning("Piges S3 : réglages illisibles ({Error}) ; on garde ceux déjà connus", ex.GetType().Name);
            _settingsUnreadable = true;
            return;
        }
        var settings = loaded.Settings;
        _secretProblem = loaded.SecretProblem;
        string? connection = settings is { HasLocation: true, HasCredentials: true } ? settings.ConnectionKey : null;
        if (connection != _connectionKey)
        {
            _connectionKey = connection;
            var old = _store;
            _clientProblem = null;
            try { _store = connection is null ? null : new S3ObjectStore(settings!, _o.HttpClientFactory); }
            catch (Exception ex) when (ex is not OperationCanceledException)
            {
                _store = null;
                _clientProblem = "La bibliothèque S3 refuse ces réglages : vérifiez l'adresse et la région.";
                _log.LogWarning("Piges S3 : {Problem} ({Error})", _clientProblem, ex.GetType().Name);
            }
            // Un flux de lecture peut etre en cours sur l'ancien client : il finit, puis le client est rendu.
            if (old is not null) _ = Task.Delay(TimeSpan.FromMinutes(10)).ContinueWith(_ => old.Dispose(), TaskScheduler.Default);
            ClearFailures();
        }
        string? location = settings?.LocationKey;
        if (location != _locationKey)
        {
            _locationKey = location;
            _nextPurgeUtc = now + _o.FirstPurgeDelay;
        }
        bool active = settings is { Enabled: true };
        if (active && !_active)
        {
            _activatedUtc = now;
            _nextScanUtc = now;
            _nextPurgeUtc = now + _o.FirstPurgeDelay;
            _log.LogInformation("Piges S3 : envoi actif ({Settings})", settings!.ToString());
        }
        else if (!active && _active) _log.LogInformation("Piges S3 : envoi arrêté ; rien n'est effacé, ni ici ni dans le bucket");
        _active = active;
        _settings = settings;
        if (settings is not null) _limiter.BytesPerSecond = settings.MaxUploadMbps * 125_000L;
        lock (_gate) if (_transfer.IsCancellationRequested) { _transfer.Dispose(); _transfer = new CancellationTokenSource(); }
    }

    private void ClearFailures()
    {
        _consecutiveFailures = 0;
        _retryAtUtc = DateTime.MinValue;
        lock (_gate)
        {
            foreach (var st in _stations.Values)
            {
                st.FileFailures.Clear();
                st.LastError = null;
                st.LastErrorUtc = null;
            }
            _loggedCauses.Clear();
        }
    }

    private async Task EnsureIndexAsync(Station st, CancellationToken ct)
    {
        if (st.IndexLoaded) return;
        try
        {
            using var db = _db();
            string code = st.Handle.Code;
            var rows = await db.AircheckArchive.AsNoTracking().Where(r => r.StationCode == code).ToListAsync(ct);
            SetIndex(st, rows.ToDictionary(r => (r.LocalDate, r.Hour), ArchivedHour.From));
            st.IndexLoaded = true;
            _indexUnreadable = false;
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            if (!_indexUnreadable) _log.LogWarning("Piges S3 : index illisible en base ({Error}) ; rien n'est envoyé ni effacé tant qu'il ne se relit pas", ex.GetType().Name);
            _indexUnreadable = true;
        }
    }

    private void SetIndex(Station st, Dictionary<(DateOnly, int), ArchivedHour> index)
    {
        var visible = new Dictionary<(DateOnly Date, int Hour), long>(index.Count);
        foreach (var (key, hour) in index)
            if (hour.MissingSinceUtc is null) visible[key] = hour.SizeBytes;
        lock (_gate)
        {
            st.Index = index;
            st.Visible = visible;
        }
    }

    // ------------------------------------------------------------------ balayage

    /// <summary>
    /// Ce qui attend d'etre envoye. Un fichier est pris s'il est ferme : ni celui que le logger ecrit, ni celui de l'heure locale en cours, ni un fichier qui vient de bouger. Un fichier plus vieux que la
    /// retention n'est plus envoye : la purge du logger va l'effacer.
    /// </summary>
    private void Scan(Station st, DateTime now)
    {
        var handle = st.Handle;
        if (handle.RetentionDays is not { } retention || !st.IndexLoaded) return;
        var limit = LocalDate(handle, now).AddDays(-retention());
        var queue = new Queue<AircheckLocalHour>();
        var waiting = new HashSet<string>(StringComparer.Ordinal);
        long bytes = 0;
        DateTime? oldest = null;
        string? current = handle.Catalog.CurrentFile;
        foreach (var hour in handle.Catalog.LocalHours())
        {
            if (hour.Date < limit || !IsClosed(handle, hour, now, current)) continue;
            if (st.Index.TryGetValue((hour.Date, hour.Hour), out var known) && known.IsVerifiedCopyOf(hour)) continue;
            queue.Enqueue(hour);
            waiting.Add(hour.Path);
            bytes += hour.SizeBytes;
            if (oldest is null || hour.LastWriteUtc < oldest) oldest = hour.LastWriteUtc;
        }
        lock (_gate)
        {
            st.Queue = queue;
            st.Pending = queue.Count;
            st.PendingBytes = bytes;
            st.OldestPendingUtc = oldest;
            // Un fichier parti entre-temps (purge du logger) n'est plus une panne en cours.
            foreach (string path in st.FileFailures.Keys.Where(p => !waiting.Contains(p)).ToList()) st.FileFailures.Remove(path);
        }
    }

    private bool IsClosed(ArchiveStation station, AircheckLocalHour hour, DateTime now, string? current)
    {
        if (current is not null && AircheckCatalog.SamePath(current, hour.Path)) return false;
        if (now - hour.LastWriteUtc < _o.QuietAfterWrite) return false;
        var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(now, DateTimeKind.Utc), station.Catalog.TimeZone);
        return !(DateOnly.FromDateTime(local) == hour.Date && local.Hour == hour.Hour);
    }

    private static DateOnly LocalDate(ArchiveStation station, DateTime utc) => station.Catalog.LocalDate(utc);

    // ------------------------------------------------------------------ envoi

    /// <summary>Les files, chacune son tour, un fichier a la fois. Faux si le tour s'est interrompu : service en panne, reglages changes.</summary>
    private async Task<bool> SendQueuesAsync(List<Station> stations, CancellationToken ct)
    {
        bool any = true;
        int sent = 0;
        while (any)
        {
            any = false;
            foreach (var st in stations)
            {
                AircheckLocalHour? hour;
                lock (_gate) st.Queue.TryDequeue(out hour);
                if (hour is null) continue;
                any = true;
                // Reglages changes entre deux fichiers (ici ou par un autre processus) : ils s'appliquent tout de suite.
                string? before = _connectionKey;
                await ReloadAsync(Volatile.Read(ref _refresh) == 1, ct);
                if (!_active || _connectionKey != before || _store is null) return false;
                switch (await SendOneAsync(st, hour, _settings!, _store!, ct))
                {
                    case SendOutcome.Sent:
                        sent++;
                        _roundSucceeded++;
                        break;
                    case SendOutcome.Blocked:
                        _roundFailed = true;
                        return false;
                    case SendOutcome.FileFailed:
                        _roundFailed = true;
                        break;
                }
            }
        }
        if (sent > 0) _log.LogInformation("Piges S3 : {Count} fichier(s) envoyé(s) et vérifié(s)", sent);
        return true;
    }

    private enum SendOutcome { Sent, Skipped, FileFailed, Blocked }

    private async Task<SendOutcome> SendOneAsync(Station st, AircheckLocalHour hour, AircheckS3Settings settings, S3ObjectStore store, CancellationToken ct)
    {
        var handle = st.Handle;
        string name = handle.Catalog.DownloadName(hour.Date, hour.Hour);
        if (st.FileFailures.TryGetValue(hour.Path, out var previous) && Now < previous.NextUtc) return SendOutcome.Skipped;
        // Dernier controle : le logger a pu rouvrir ce fichier depuis le balayage (redemarrage dans l'heure).
        if (!IsClosed(handle, hour, Now, handle.Catalog.CurrentFile)) return SendOutcome.Skipped;
        CancellationTokenSource transfer;
        lock (_gate) transfer = _transfer;
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(ct, transfer.Token);
        try
        {
            var verified = await SendAndVerifyAsync(st, hour, settings, store, linked.Token);
            await SaveHourAsync(st, verified, ct);
            lock (_gate)
            {
                st.LastUploadUtc = Now;
                st.LastUploadFile = name;
                st.UploadedFiles++;
                st.UploadedBytes += hour.SizeBytes;
                st.Pending = Math.Max(0, st.Pending - 1);
                st.PendingBytes = Math.Max(0, st.PendingBytes - hour.SizeBytes);
                st.FileFailures.Remove(hour.Path);
            }
            _consecutiveFailures = 0;
            _retryAtUtc = DateTime.MinValue;
            return SendOutcome.Sent;
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { throw; }
        catch (OperationCanceledException) { return SendOutcome.Blocked; } // reglages changes : on reprendra sous les nouveaux
        catch (AircheckStoreException ex) when (ex.BlocksEverything)
        {
            NoteFailure(ex, new[] { st });
            return SendOutcome.Blocked;
        }
        catch (AircheckStoreException ex)
        {
            NoteFileFailure(st, hour, ex);
            return SendOutcome.FileFailed;
        }
        catch (FileNotFoundException) { return SendOutcome.Skipped; } // purge du logger entre-temps
        catch (DirectoryNotFoundException) { return SendOutcome.Skipped; }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            NoteFileFailure(st, hour, new AircheckStoreException(AircheckStoreFailure.Refused, $"Lecture de {name} impossible sur le disque.", "disque:" + ex.GetType().Name));
            return SendOutcome.FileFailed;
        }
        catch (Exception ex) when (ex is DbUpdateException or InvalidOperationException || ex.GetType().Name.Contains("MySql", StringComparison.Ordinal) || ex.GetType().Name.Contains("Sqlite", StringComparison.Ordinal))
        {
            // Copie envoyee mais verification non notee : rien ne sera efface, le tour suivant la retrouvera dans le bucket.
            NoteFailure(new AircheckStoreException(AircheckStoreFailure.Unreachable, "La base de données ne répond pas : la vérification des envois ne peut pas être notée.", "base"), new[] { st });
            return SendOutcome.Blocked;
        }
        catch (Exception ex)
        {
            // Inattendu : ce fichier reste, se signale, et n'empeche pas les autres de partir. Le type seulement : un message pourrait contenir n'importe quoi.
            NoteFileFailure(st, hour, new AircheckStoreException(AircheckStoreFailure.Refused, $"{name} : échec inattendu ({ex.GetType().Name}), le fichier local reste.", "inattendu:" + ex.GetType().Name));
            return SendOutcome.FileFailed;
        }
    }

    /// <summary>
    /// Envoie si besoin, puis verifie. Un objet deja identique dans le bucket (reprise apres un arret entre l'envoi et la note en base) n'est pas renvoye. Un objet plus long que le fichier local n'est jamais
    /// ecrase : on ne remplace pas une copie complete par un fichier qui aurait ete tronque.
    /// </summary>
    private async Task<ArchivedHour> SendAndVerifyAsync(Station st, AircheckLocalHour hour, AircheckS3Settings settings, S3ObjectStore store, CancellationToken ct)
    {
        var handle = st.Handle;
        string name = handle.Catalog.DownloadName(hour.Date, hour.Hour);
        string key = settings.KeyFor(handle.Code, hour.Date, hour.Hour, handle.Catalog.Extension);
        var fingerprint = await LocalFingerprint.ComputeAsync(hour.Path, S3ObjectStore.PartSize, ct);
        var existing = await store.HeadAsync(key, ct);
        if (existing is not null && existing.SizeBytes > fingerprint.SizeBytes)
            throw new AircheckStoreException(AircheckStoreFailure.Refused, $"Le bucket garde une copie de {name} plus longue que le fichier local : rien n'est écrasé.", "plus-longue:" + name);
        bool alreadyThere = existing is not null && existing.SizeBytes == fingerprint.SizeBytes && await ContentMatchesAsync(store, existing, fingerprint, ct);
        var stored = existing;
        if (!alreadyThere)
        {
            await store.UploadAsync(key, hour.Path, fingerprint, handle.Catalog.ContentType, _limiter, ct);
            stored = await store.HeadAsync(key, ct);
            if (stored is null) throw new AircheckStoreException(AircheckStoreFailure.Refused, $"{name} : l'objet est introuvable juste après son envoi.", "absent:" + name);
            if (stored.SizeBytes != fingerprint.SizeBytes)
                throw new AircheckStoreException(AircheckStoreFailure.Refused, $"{name} : taille différente dans le bucket ({stored.SizeBytes} octets pour {fingerprint.SizeBytes}).", "taille:" + name);
            if (!await ContentMatchesAsync(store, stored, fingerprint, ct))
                throw new AircheckStoreException(AircheckStoreFailure.Refused, $"{name} : empreinte différente dans le bucket : la copie n'est pas fiable, le fichier local reste.", "empreinte:" + name);
        }
        var info = new FileInfo(hour.Path);
        if (!info.Exists) throw new FileNotFoundException();
        if (info.Length != fingerprint.SizeBytes || (info.LastWriteTimeUtc - hour.LastWriteUtc).Duration() >= TimeSpan.FromSeconds(1))
            throw new AircheckStoreException(AircheckStoreFailure.Refused, $"{name} a changé pendant l'envoi : il repartira.", "change:" + name);
        return new ArchivedHour(hour.Date, hour.Hour, fingerprint.SizeBytes, stored!.ETag, fingerprint.Sha256Hex, hour.LastWriteUtc, Now, null, null);
    }

    /// <summary>
    /// L'objet a-t-il exactement le contenu du fichier ? L'ETag suffit quand il est l'empreinte attendue (MD5, ou celui des envois en parties). Sinon il ne prouve rien dans un sens ni dans l'autre (chiffrement
    /// cote service, autre convention) : on relit l'objet et on compare son SHA-256, ce qui coute le telechargement, mais ne depend de personne.
    /// </summary>
    private async Task<bool> ContentMatchesAsync(S3ObjectStore store, S3ObjectInfo stored, LocalFingerprint fingerprint, CancellationToken ct)
    {
        if (fingerprint.EtagProves(stored.ETag)) return true;
        return string.Equals(await store.HashObjectAsync(stored.Key, fingerprint.SizeBytes, _limiter, ct), fingerprint.Sha256Hex, StringComparison.OrdinalIgnoreCase);
    }

    private async Task SaveHourAsync(Station st, ArchivedHour hour, CancellationToken ct)
    {
        using var db = _db();
        string code = st.Handle.Code;
        var row = await db.AircheckArchive.FirstOrDefaultAsync(r => r.StationCode == code && r.LocalDate == hour.Date && r.Hour == hour.Hour, ct);
        if (row is null) db.AircheckArchive.Add(row = new AircheckArchiveRow { StationCode = code, LocalDate = hour.Date, Hour = hour.Hour });
        row.SizeBytes = hour.SizeBytes;
        row.ETag = hour.ETag;
        row.Sha256 = hour.Sha256;
        row.SourceLastWriteUtc = hour.SourceLastWriteUtc;
        row.VerifiedAtUtc = hour.VerifiedAtUtc;
        row.LocalDeletedAtUtc = hour.LocalDeletedAtUtc;
        row.MissingSinceUtc = hour.MissingSinceUtc;
        row.UpdatedAtUtc = Now;
        await db.SaveChangesAsync(ct);
        var index = new Dictionary<(DateOnly, int), ArchivedHour>(st.Index) { [(hour.Date, hour.Hour)] = hour };
        SetIndex(st, index);
    }

    // ------------------------------------------------------------------ conservation locale

    /// <summary>
    /// Efface les fichiers dont la copie est verifiee et la conservation passee. Juste avant, un HEAD doit retrouver l'objet tel qu'il a ete verifie (taille et ETag) : un objet disparu ou change remet le fichier
    /// dans la file d'envoi au lieu de l'effacer. Jamais le fichier de l'heure en cours. Service injoignable : on garde, on verra au tour suivant.
    /// </summary>
    private async Task ExpireLocalAsync(List<Station> stations, AircheckS3Settings settings, S3ObjectStore store, CancellationToken ct)
    {
        var keep = TimeSpan.FromHours(settings.LocalKeepHours);
        foreach (var st in stations)
        {
            var handle = st.Handle;
            if (handle.RetentionDays is null || !st.IndexLoaded) continue;
            string? current = handle.Catalog.CurrentFile;
            int deleted = 0;
            foreach (var hour in handle.Catalog.LocalHours())
            {
                var now = Now;
                if (!IsClosed(handle, hour, now, current)) continue;
                if (!st.Index.TryGetValue((hour.Date, hour.Hour), out var known) || !known.IsVerifiedCopyOf(hour) || now - known.VerifiedAtUtc!.Value < keep) continue;
                string key = settings.KeyFor(handle.Code, hour.Date, hour.Hour, handle.Catalog.Extension);
                S3ObjectInfo? head;
                try { head = await store.HeadAsync(key, ct); }
                catch (AircheckStoreException ex)
                {
                    _roundFailed = true;
                    if (ex.BlocksEverything) { NoteFailure(ex, new[] { st }); return; }
                    continue;
                }
                _roundSucceeded++;
                _consecutiveFailures = 0;
                _retryAtUtc = DateTime.MinValue;
                if (head is null || head.SizeBytes != known.SizeBytes || !string.Equals(head.ETag, known.ETag, StringComparison.OrdinalIgnoreCase))
                {
                    LogOnce("disparu:" + key, LogLevel.Warning, "Piges S3 : {File} n'est plus dans le bucket tel qu'il a été vérifié ; le fichier local reste et repart", handle.Catalog.DownloadName(hour.Date, hour.Hour));
                    await TrySaveAsync(st, known with { VerifiedAtUtc = null }, ct);
                    continue;
                }
                if (handle.Catalog.IsCurrent(hour.Path)) continue;
                try { File.Delete(hour.Path); }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { continue; } // lu en ce moment sous Windows : au tour suivant
                deleted++;
                // Note echouee : sans consequence, le fichier n'est plus la et la copie reste connue.
                await TrySaveAsync(st, known with { LocalDeletedAtUtc = now }, ct);
                RemoveEmptyDay(handle, hour.Date, now);
            }
            if (deleted > 0) _log.LogInformation("Piges S3 : {Station} : {Count} fichier(s) effacé(s) du disque, copie vérifiée dans le bucket", handle.Code, deleted);
        }
    }

    private async Task TrySaveAsync(Station st, ArchivedHour hour, CancellationToken ct)
    {
        try { await SaveHourAsync(st, hour, ct); }
        catch (Exception ex) when (ex is not OperationCanceledException) { LogOnce("base-note", LogLevel.Warning, "Piges S3 : note en base impossible ({Error})", ex.GetType().Name); }
    }

    /// <summary>Dossier d'un jour passe devenu vide : retire ; jamais celui d'aujourd'hui, que le logger peut etre en train de creer.</summary>
    private static void RemoveEmptyDay(ArchiveStation station, DateOnly date, DateTime now)
    {
        if (date >= LocalDate(station, now)) return;
        string dir = Path.GetDirectoryName(station.Catalog.PathFor(date, 0))!;
        try { if (Directory.Exists(dir) && !Directory.EnumerateFileSystemEntries(dir).Any()) Directory.Delete(dir); }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
    }

    // ------------------------------------------------------------------ inventaire et purge distante

    /// <summary>
    /// Inventaire du bucket et purge : efface les objets de forme reconnue plus vieux que la retention du logger, jamais plus jeunes, jamais hors du prefixe de la station ; met l'index en accord avec ce qui existe.
    /// Une station a la fois, un echec n'efface rien de plus et ne change rien a ce qu'on sait.
    /// </summary>
    private async Task PurgeAsync(List<Station> stations, CancellationToken ct)
    {
        _nextPurgeUtc = Now + _o.PurgeEvery;
        if (_settings is not { } settings || _store is not { } store) return;
        var purgeRetry = TimeSpan.FromTicks(Math.Min(_o.PurgeEvery.Ticks, TimeSpan.FromMinutes(30).Ticks));
        foreach (var st in stations)
        {
            if (st.Handle.RetentionDays is not { } retention || !st.IndexLoaded) continue;
            try
            {
                await PurgeStationAsync(st, retention(), settings, store, ct);
                lock (_gate)
                {
                    st.PurgeError = null;
                    _loggedPurgeCauses.Clear();
                }
            }
            catch (AircheckStoreException ex)
            {
                bool first;
                lock (_gate)
                {
                    st.PurgeError = ex.Message;
                    st.Failures++;
                    first = _loggedPurgeCauses.Add(ex.Cause);
                }
                if (first) _log.LogWarning("Piges S3 : inventaire ou purge du bucket impossible, rien de plus n'est effacé : {Cause}", ex.Message);
                _nextPurgeUtc = Now + purgeRetry;
                if (ex.BlocksEverything) return;
            }
            catch (Exception ex) when (ex is not OperationCanceledException) { LogOnce("purge-base", LogLevel.Warning, "Piges S3 : inventaire non noté en base ({Error})", ex.GetType().Name); }
        }
    }

    private async Task PurgeStationAsync(Station st, int retentionDays, AircheckS3Settings settings, S3ObjectStore store, CancellationToken ct)
    {
        var handle = st.Handle;
        var started = Now;
        var limit = LocalDate(handle, started).AddDays(-retentionDays);
        var seen = new Dictionary<(DateOnly, int), S3ObjectInfo>();
        int purged = 0;
        string prefix = settings.StationPrefix(handle.Code);
        await foreach (var obj in store.ListAsync(prefix, ct))
        {
            if (!settings.TryParseKey(obj.Key, handle.Code, handle.Catalog.Extension, out var date, out int hour)) continue;
            if (date < limit)
            {
                await store.DeleteAsync(obj.Key, ct);
                purged++;
            }
            else seen[(date, hour)] = obj;
        }
        if (purged > 0) _log.LogInformation("Piges S3 : {Station} : {Count} objet(s) plus vieux que la rétention ({Days} jours) effacé(s) du bucket", handle.Code, purged, retentionDays);
        await store.AbortStaleUploadsAsync(prefix, started - _o.AbortUploadsOlderThan, ct);

        using var db = _db();
        string code = handle.Code;
        var rows = await db.AircheckArchive.Where(r => r.StationCode == code).ToListAsync(ct);
        var known = new HashSet<(DateOnly, int)>();
        foreach (var row in rows)
        {
            var key = (row.LocalDate, row.Hour);
            known.Add(key);
            if (row.LocalDate < limit) { db.AircheckArchive.Remove(row); continue; }
            if (seen.TryGetValue(key, out var obj))
            {
                row.MissingSinceUtc = null;
                // Objet present mais pas celui qu'on a verifie (remplace a la main, autre serveur) : la verification ne vaut plus.
                if (row.VerifiedAtUtc is not null && (row.SizeBytes != obj.SizeBytes || !string.Equals(row.ETag, obj.ETag, StringComparison.OrdinalIgnoreCase))) row.VerifiedAtUtc = null;
                row.SizeBytes = obj.SizeBytes;
                row.ETag = obj.ETag;
            }
            else if (row.MissingSinceUtc is null && (row.VerifiedAtUtc is not { } verified || verified < started)) row.MissingSinceUtc = started;
        }
        foreach (var (key, obj) in seen)
            if (!known.Contains(key)) db.AircheckArchive.Add(new AircheckArchiveRow { StationCode = code, LocalDate = key.Item1, Hour = key.Item2, SizeBytes = obj.SizeBytes, ETag = obj.ETag, SourceLastWriteUtc = obj.LastModifiedUtc, UpdatedAtUtc = started });
        await db.SaveChangesAsync(ct);
        var fresh = await db.AircheckArchive.AsNoTracking().Where(r => r.StationCode == code).ToListAsync(ct);
        SetIndex(st, fresh.ToDictionary(r => (r.LocalDate, r.Hour), ArchivedHour.From));
    }

    // ------------------------------------------------------------------ pannes : une ligne par cause, un incident par episode

    private void Note(Station st, AircheckStoreException ex)
    {
        lock (_gate)
        {
            st.LastError = ex.Message;
            st.LastErrorUtc = Now;
            st.Failures++;
        }
    }

    /// <summary>Le service ne repond pas ou refuse : on attend, de plus en plus longtemps, sans repeter la meme ligne.</summary>
    private void NoteFailure(AircheckStoreException ex, IEnumerable<Station> stations)
    {
        foreach (var st in stations) Note(st, ex);
        var wait = _o.Backoff.Count == 0 ? TimeSpan.FromMinutes(1) : _o.Backoff[Math.Min(_consecutiveFailures, _o.Backoff.Count - 1)];
        _consecutiveFailures++;
        _retryAtUtc = Now + wait;
        LogOnce(ex.Cause, LogLevel.Warning, "Piges S3 : envoi en attente : {Cause}", ex.Message);
    }

    private void NoteFileFailure(Station st, AircheckLocalHour hour, AircheckStoreException ex)
    {
        Note(st, ex);
        lock (_gate)
        {
            st.FileFailures.TryGetValue(hour.Path, out var previous);
            int count = (previous?.Count ?? 0) + 1;
            var wait = _o.Backoff.Count == 0 ? TimeSpan.FromMinutes(1) : _o.Backoff[Math.Min(count - 1, _o.Backoff.Count - 1)];
            st.FileFailures[hour.Path] = new FileFailure(count, previous?.FirstUtc ?? Now, Now + wait);
        }
        LogOnce(ex.Cause, LogLevel.Warning, "Piges S3 : {Cause}", ex.Message);
    }

    /// <summary>Un tour complet sans echec : les pannes passees sont finies, leur prochaine occurrence aura de nouveau sa ligne.</summary>
    private void NoteHealthy()
    {
        bool hadTrouble;
        lock (_gate)
        {
            hadTrouble = _loggedCauses.Count > 0;
            _loggedCauses.Clear();
            foreach (var st in _stations.Values)
            {
                if (st.FileFailures.Count > 0) continue;
                st.LastError = null;
                st.LastErrorUtc = null;
            }
        }
        _consecutiveFailures = 0;
        if (hadTrouble) _log.LogInformation("Piges S3 : envoi rétabli");
    }

    private void LogOnce(string cause, LogLevel level, string message, params object?[] args)
    {
        lock (_gate)
        {
            if (_loggedCauses.Count >= 256) _loggedCauses.Clear();
            if (!_loggedCauses.Add(cause)) return;
        }
#pragma warning disable CA2254 // gabarits constants, passes par cette seule methode
        _log.Log(level, message, args);
#pragma warning restore CA2254
    }

    /// <summary>
    /// Retard significatif : des fichiers attendent depuis plus de <see cref="AircheckArchiveOptions.LateAfter"/> sans qu'aucun envoi n'ait abouti entre-temps (un rattrapage qui avance n'est pas une panne), ou un
    /// fichier echoue depuis aussi longtemps pendant que les autres passent. Fin et debut de l'episode font chacun un incident du logger ; le reste n'est que de l'etat, lu par les alertes et l'export.
    /// </summary>
    private void Evaluate(Station st, DateTime now)
    {
        var handle = st.Handle;
        string? incident = null;
        long free = handle.Catalog.FreeBytes();
        lock (_gate)
        {
            st.FreeBytes = free;
            if (!_active || handle.RetentionDays is null)
            {
                st.Late = false;
                st.LowDisk = false;
                st.Problem = null;
                return;
            }
            var progress = new[] { st.LastUploadUtc, _activatedUtc, st.OldestPendingUtc }.Where(d => d is not null).Max();
            bool stuck = st.Pending > 0 && progress is { } since && now - since > _o.LateAfter;
            bool poison = st.FileFailures.Values.Any(f => now - f.FirstUtc > _o.LateAfter);
            bool late = stuck || poison;
            string cause = st.LastError ?? _secretProblem ?? "cause inconnue";
            st.Problem = late ? $"{st.Pending} fichier(s) de piges en attente d'envoi sur S3, depuis {Age(now - (st.OldestPendingUtc ?? now))} : {cause}" : null;
            if (late && !st.Late) incident = "Piges : envoi S3 en retard. " + st.Problem;
            else if (!late && st.Late) incident = "Piges : envoi S3 rétabli.";
            st.Late = late;
            bool low = st.Pending > 0 && st.FreeBytes >= 0 && st.FreeBytes < _o.LowDiskBytes;
            if (low && !st.LowDisk) incident = (incident is null ? "" : incident + " ") + $"Piges : plus que {st.FreeBytes / (1024 * 1024 * 1024)} Go libres avec {st.Pending} fichier(s) en attente d'envoi : le logger s'arrêtera sous son minimum d'espace libre.";
            st.LowDisk = low;
            int missing = st.Index.Values.Count(h => h.MissingSinceUtc is not null);
            if (missing > 0 && st.ReportedMissing == 0) incident = (incident is null ? "" : incident + " ") + $"Piges : {missing} heure(s) envoyée(s) ne sont plus dans le bucket (bucket changé, ou objets effacés).";
            st.ReportedMissing = missing;
        }
        if (incident is null) return;
        _log.LogWarning("{Station} : {Message}", handle.Code, incident);
        try { handle.Incident?.Invoke(incident); }
        catch (Exception ex) { _log.LogDebug("Piges S3 : incident non transmis : {Error}", ex.GetType().Name); }
    }

    private static string Age(TimeSpan t) => t.TotalDays >= 1 ? $"{(int)t.TotalDays} j {t.Hours} h" : t.TotalHours >= 1 ? $"{(int)t.TotalHours} h {t.Minutes:00} min" : $"{(int)t.TotalMinutes} min";

    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) == 1) return;
        _stop.Cancel();
        if (_loop is not null) await Task.WhenAny(_loop, Task.Delay(_o.StopWait));
        try { _store?.Dispose(); } catch (Exception) { }
        if (_loop is null or { IsCompleted: true })
        {
            _stop.Dispose();
            _wake.Dispose();
        }
    }
}

/// <summary>
/// Objet distant vu comme un fichier : longueur connue, deplacement libre, lecture ouverte a la demande a la position courante. Passe a <c>Results.Stream</c>, il donne aux plages HTTP exactement le traitement d'un
/// fichier local (206, 416, If-Range, Content-Disposition) : le poste ne voit aucune difference et ne parle jamais au bucket.
/// </summary>
internal sealed class S3RangeReadStream : Stream
{
    private readonly S3ObjectStore _store;
    private readonly string _key;
    private readonly long _length;
    private long _position;
    private Stream? _body;

    public S3RangeReadStream(S3ObjectStore store, string key, long length)
    {
        _store = store;
        _key = key;
        _length = length;
    }

    public override bool CanRead => true;
    public override bool CanSeek => true;
    public override bool CanWrite => false;
    public override long Length => _length;

    public override long Position
    {
        get => _position;
        set
        {
            if (value == _position) return;
            _position = value;
            _body?.Dispose();
            _body = null;
        }
    }

    public override long Seek(long offset, SeekOrigin origin)
    {
        Position = origin switch { SeekOrigin.Begin => offset, SeekOrigin.Current => _position + offset, _ => _length + offset };
        return _position;
    }

    public override Task<int> ReadAsync(byte[] buffer, int offset, int count, CancellationToken cancellationToken) => ReadAsync(buffer.AsMemory(offset, count), cancellationToken).AsTask();

    public override async ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancellationToken = default)
    {
        if (_position >= _length || buffer.Length == 0) return 0;
        try
        {
            _body ??= await _store.OpenReadAsync(_key, _position, cancellationToken);
            int n = await _body.ReadAsync(buffer, cancellationToken);
            _position += n;
            return n;
        }
        catch (AircheckStoreException ex) { throw new IOException(ex.Message); }
    }

    public override int Read(byte[] buffer, int offset, int count) => ReadAsync(buffer.AsMemory(offset, count)).AsTask().GetAwaiter().GetResult();
    public override void Flush() { }
    public override void SetLength(long value) => throw new NotSupportedException();
    public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();

    protected override void Dispose(bool disposing)
    {
        if (disposing) _body?.Dispose();
        base.Dispose(disposing);
    }
}
