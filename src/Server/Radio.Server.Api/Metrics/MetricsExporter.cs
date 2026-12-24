using System.Diagnostics;
using System.Globalization;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.AspNetCore.Http;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Api.Hosting;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;

namespace Radio.Server.Api.Metrics;

/// <summary>Reglages de l'export (ADR-0052) ; null = defauts, les tests les raccourcissent.</summary>
public sealed record MetricsExporterOptions(
    /// <summary>Duree de vie des valeurs lues en base.</summary>
    TimeSpan? DatabaseCache = null,
    /// <summary>Delai avant un nouvel essai apres une lecture en base ratee.</summary>
    TimeSpan? DatabaseRetry = null,
    /// <summary>Attente maximale d'une lecture en base par un releve : au-dela, il repond avec les dernieres valeurs connues.</summary>
    TimeSpan? DatabaseWait = null,
    /// <summary>Duree maximale d'une lecture en base.</summary>
    TimeSpan? DatabaseTimeout = null,
    /// <summary>Un releve est calcule au plus une fois par intervalle, quel que soit le nombre de requetes (port sans authentification).</summary>
    TimeSpan? MinRenderInterval = null)
{
    public TimeSpan DatabaseCacheValue => DatabaseCache ?? TimeSpan.FromSeconds(60);
    public TimeSpan DatabaseRetryValue => DatabaseRetry ?? TimeSpan.FromSeconds(15);
    public TimeSpan DatabaseWaitValue => DatabaseWait ?? TimeSpan.FromSeconds(2);
    public TimeSpan DatabaseTimeoutValue => DatabaseTimeout ?? TimeSpan.FromSeconds(10);
    public TimeSpan MinRenderIntervalValue => MinRenderInterval ?? TimeSpan.FromSeconds(1);
}

/// <summary>
/// Metriques du serveur pour Prometheus (ADR-0052), servies par GET /metrics sur leur port dedie (RADIO_METRICS_PORT), sans authentification : les
/// etiquettes ne portent jamais que des codes de station, des noms de sortie choisis par l'exploitant et des constantes du code ; jamais un
/// titre, un artiste, un chemin, un identifiant d'element, une adresse de serveur de flux, un message d'erreur ou un secret.
/// L'antenne n'attend jamais cet export : les valeurs en memoire sont lues directement (les memes lectures que le WebSocket et les sondes) ; les
/// lectures en base partent en tache de fond, une seule a la fois, avec un delai, et leurs valeurs servent ~60 s ; un releve les attend au plus
/// 2 s puis repond avec les dernieres connues, base injoignable comprise. Une section en erreur n'empeche pas les autres de sortir.
/// </summary>
public sealed class MetricsExporter : IStationRuntimeObserver, IDisposable
{
    /// <summary>Natures d'incident du code, comptees a 0 des le demarrage : un compteur qui n'existe qu'apres son premier incident cache cet incident a increase().</summary>
    internal static readonly string[] KnownIncidentKinds =
    {
        "action", "antenne", "audio", "automation", "commande", "console", "encodeur", "evenement-rate", "fichier", "gpio", "hook", "logger", "playlist", "programmation", "reprise",
        "silence", "silence-action", "silence-fin", "silence-secours", "traitement", "voicetrack",
    };
    private const string OtherIncidentKind = "autre";
    private const int MaxIncidentKinds = 40;
    private const int HorizonLookDays = 31;
    private static readonly Regex IncidentKind = new("^[a-z0-9_-]{1,32}$", RegexOptions.Compiled | RegexOptions.CultureInvariant);

    private sealed record StationDatabaseValues(DateTime HorizonUtc, int MissingItems);
    private sealed record DatabaseSnapshot(DateTime ReadUtc, IReadOnlyList<string> EnabledStations, IReadOnlyDictionary<string, StationDatabaseValues> Stations, IReadOnlyDictionary<string, bool> SecoursReady);
    private sealed record Rendered(DateTime AtUtc, byte[] Body);

    private readonly ApiContext _context;
    private readonly ILogger _log;
    private readonly MetricsExporterOptions _o;
    private readonly object _refreshGate = new();
    private readonly Dictionary<string, Dictionary<string, long>> _incidents = new(StringComparer.Ordinal);
    private readonly Dictionary<string, (StationPlayoutService Service, Action<IncidentDto> Handler)> _subscriptions = new(StringComparer.Ordinal);
    private Task? _refresh;
    private DateTime _refreshStartedUtc;
    private DateTime _nextRefreshUtc = DateTime.MinValue;
    private volatile DatabaseSnapshot? _database;
    private volatile bool _databaseReadFailed;
    private volatile Rendered? _last;
    private long _collectErrors;
    private DateTime _nextWarningUtc = DateTime.MinValue;

    public MetricsExporter(ApiContext context, ILogger log, MetricsExporterOptions? options = null)
    {
        _context = context;
        _log = log;
        _o = options ?? new MetricsExporterOptions();
    }

    /// <summary>
    /// Port d'ecoute utilisable, sinon 0 : un export mal regle (meme port que l'API ou les sondes, port pris) ne doit jamais empecher l'API de
    /// demarrer, ni donc coucher une antenne qui tourne ; il est signale au journal et l'API demarre sans lui.
    /// </summary>
    internal static int UsablePort(ApiOptions options, IPAddress bind, bool tls, ILogger log)
    {
        int port = options.MetricsPort;
        if (port <= 0) return 0;
        if (port == options.Port || port == options.ProbePort || (tls && port == options.TlsPort))
        {
            log.LogError("RADIO_METRICS_PORT : le port {Port} est deja celui de l'API ou des sondes ; export Prometheus desactive", port);
            return 0;
        }
        try
        {
            var probe = new TcpListener(bind, port);
            probe.Start();
            probe.Stop();
            return port;
        }
        catch (Exception ex) when (ex is SocketException or ArgumentOutOfRangeException)
        {
            log.LogError("RADIO_METRICS_PORT : port {Port} inutilisable ({Error}) ; export Prometheus desactive", port, ex.Message);
            return 0;
        }
    }

    /// <summary>Le port de l'export ne sert que GET (ou HEAD) /metrics : tout le reste en 404 ou 405, sans passer par le reste du pipeline.</summary>
    internal async Task ServeAsync(HttpContext ctx)
    {
        if (ctx.Request.Path != "/metrics") { ctx.Response.StatusCode = StatusCodes.Status404NotFound; return; }
        bool head = HttpMethods.IsHead(ctx.Request.Method);
        if (!head && !HttpMethods.IsGet(ctx.Request.Method))
        {
            ctx.Response.StatusCode = StatusCodes.Status405MethodNotAllowed;
            ctx.Response.Headers.Allow = "GET, HEAD";
            return;
        }
        byte[] body = await RenderAsync();
        ctx.Response.ContentType = PrometheusExposition.ContentType;
        ctx.Response.ContentLength = body.Length;
        ctx.Response.Headers.CacheControl = "no-store";
        if (!head) await ctx.Response.Body.WriteAsync(body, ctx.RequestAborted);
    }

    internal async Task<byte[]> RenderAsync()
    {
        var last = _last;
        if (last is not null && DateTime.UtcNow - last.AtUtc < _o.MinRenderIntervalValue) return last.Body;
        await WaitForDatabaseValuesAsync();
        var now = DateTime.UtcNow;
        var x = new PrometheusExposition();
        var database = _database;
        bool databaseOk = DatabaseReadOk(now);
        Section("processus", () => CollectProcess(x, now, database));
        IReadOnlyList<StationRuntime> runtimes = Array.Empty<StationRuntime>();
        Section("stations", () => runtimes = _context.Hosting.Runtimes);
        foreach (var r in runtimes) Section("station", () => CollectStation(x, r, now, database, databaseOk));
        Section("hebergement", () => CollectNotHosted(x, runtimes, database));
        Section("secours", () => CollectSecours(x, database));
        Section("incidents", () => CollectIncidents(x));
        x.Counter("radio_metrics_collect_errors_total", "Sections de l'export en erreur depuis le démarrage (leurs valeurs manquent au relevé).", Interlocked.Read(ref _collectErrors));
        byte[] body = Encoding.UTF8.GetBytes(x.Render());
        _last = new Rendered(now, body);
        return body;
    }

    private void Section(string name, Action collect)
    {
        try { collect(); }
        catch (Exception ex)
        {
            Interlocked.Increment(ref _collectErrors);
            Warn("Export Prometheus : section {Section} en erreur ({Error})", name, ex.Message);
        }
    }

    /// <summary>Au plus un avertissement toutes les 5 minutes : Prometheus releve toutes les 15 a 60 s.</summary>
    private void Warn(string message, string subject, string error)
    {
        if (DateTime.UtcNow < _nextWarningUtc) return;
        _nextWarningUtc = DateTime.UtcNow.AddMinutes(5);
        _log.LogWarning(message, subject, error);
    }

    // ------------------------------------------------------------------ lectures en base

    private Task WaitForDatabaseValuesAsync()
    {
        Task? refresh;
        DateTime started;
        lock (_refreshGate)
        {
            var now = DateTime.UtcNow;
            if (_refresh is not { IsCompleted: false } && now >= _nextRefreshUtc)
            {
                _nextRefreshUtc = now + _o.DatabaseCacheValue;
                _refreshStartedUtc = now;
                _refresh = Task.Run(RefreshDatabaseAsync);
            }
            refresh = _refresh;
            started = _refreshStartedUtc;
        }
        // Une lecture qui traine n'est attendue qu'une fois : au releve suivant, le delai est deja ecoule et la reponse part tout de suite.
        var remaining = started + _o.DatabaseWaitValue - DateTime.UtcNow;
        return refresh is null || refresh.IsCompleted || remaining <= TimeSpan.Zero ? Task.CompletedTask : Task.WhenAny(refresh, Task.Delay(remaining));
    }

    /// <summary>Lecture ratee, ou encore en cours apres le delai d'attente d'un releve : la base n'est pas consideree comme accessible.</summary>
    private bool DatabaseReadOk(DateTime now)
    {
        lock (_refreshGate)
        {
            if (_refresh is { IsCompleted: false } && now - _refreshStartedUtc >= _o.DatabaseWaitValue) return false;
        }
        return !_databaseReadFailed;
    }

    private async Task RefreshDatabaseAsync()
    {
        try
        {
            using var cts = new CancellationTokenSource(_o.DatabaseTimeoutValue);
            var ct = cts.Token;
            var now = DateTime.UtcNow;
            List<(int Id, string Code)> enabled;
            using (var db = _context.Db()) enabled = (await db.Stations.AsNoTracking().Where(s => s.IsEnabled).Select(s => new { s.Id, s.Code }).ToListAsync(ct)).Select(s => (s.Id, s.Code)).ToList();
            var values = new Dictionary<string, StationDatabaseValues>(StringComparer.Ordinal);
            foreach (var r in _context.Hosting.Runtimes)
            {
                int id = r.StationId;
                var horizon = await AutoGenerationService.HorizonAsync(_context.Db, id, now, HorizonLookDays, ct);
                using var db = _context.Db();
                values[r.StationCode] = new StationDatabaseValues(horizon, await db.MediaItems.AsNoTracking().CountAsync(m => m.StationId == id && m.IsMissing, ct));
            }
            // En mode une station, les autres stations de la base sont tenues ailleurs, comme pour « hors antenne ».
            var covered = _context.Hosting.Mode == "single" ? _context.Hosting.Runtimes.Select(r => (r.StationId, r.StationCode)) : enabled;
            var secours = (await _context.Secours.ReadAsync(covered, ct)).ToDictionary(s => s.Key, s => s.Value.CanTakeOver, StringComparer.Ordinal);
            _database = new DatabaseSnapshot(now, enabled.Select(s => s.Code).ToList(), values, secours);
            _databaseReadFailed = false;
        }
        catch (Exception ex)
        {
            _databaseReadFailed = true;
            lock (_refreshGate) _nextRefreshUtc = DateTime.UtcNow + _o.DatabaseRetryValue;
            Warn("Export Prometheus : {Subject} illisible ({Error}), dernieres valeurs servies", "base", ex.Message);
        }
    }

    // ------------------------------------------------------------------ processus

    private void CollectProcess(PrometheusExposition x, DateTime now, DatabaseSnapshot? database)
    {
        x.Gauge("radio_server_info", "Version du serveur et contrat de l'API du poste (toujours 1).", 1, ("version", _context.ServerVersion), ("contract", ContractVersion.Full));
        x.Gauge("radio_server_uptime_seconds", "Durée de fonctionnement du serveur.", (now - _context.StartedUtc).TotalSeconds);
        if (database is not null) x.Gauge("radio_server_database_cache_age_seconds", "Âge des valeurs lues en base par l'export (monte quand la base ne répond plus).", (now - database.ReadUtc).TotalSeconds);
        x.Gauge("dotnet_total_memory_bytes", "Tas géré (.NET).", GC.GetTotalMemory(false));
        x.Gauge("dotnet_threadpool_threads", "Fils du pool de threads (.NET).", ThreadPool.ThreadCount);
        for (int generation = 0; generation <= GC.MaxGeneration; generation++)
            x.Counter("dotnet_gc_collections_total", "Passages du ramasse-miettes, par génération.", GC.CollectionCount(generation), ("generation", generation.ToString(CultureInfo.InvariantCulture)));
        x.Counter("dotnet_gc_pause_seconds_total", "Temps total de pause du ramasse-miettes.", GC.GetTotalPauseDuration().TotalSeconds);
        using var process = Process.GetCurrentProcess();
        x.Gauge("process_start_time_seconds", "Démarrage du processus, en secondes depuis l'époque Unix.", new DateTimeOffset(process.StartTime.ToUniversalTime()).ToUnixTimeMilliseconds() / 1000.0);
        x.Counter("process_cpu_seconds_total", "Temps processeur consommé par le processus.", process.TotalProcessorTime.TotalSeconds);
        x.Gauge("process_resident_memory_bytes", "Mémoire résidente du processus.", process.WorkingSet64);
        x.Gauge("process_num_threads", "Fils du processus.", process.Threads.Count);
    }

    // ------------------------------------------------------------------ station

    private void CollectStation(PrometheusExposition x, StationRuntime r, DateTime now, DatabaseSnapshot? database, bool databaseOk)
    {
        var station = ("station", r.StationCode);
        var service = r.Service;
        bool serverOnAir = service.State == ServerAirState.OnAir;
        var airLock = service.LastKnownLock;
        x.Gauge(Hosted, HostedHelp, 1, station);
        x.Gauge(OnAir, OnAirHelp, serverOnAir ? 1 : 0, station);
        x.Gauge(StudioOnAir, StudioOnAirHelp, airLock.HolderKind == LockHolderKind.Client && airLock.IsHeldAt(now) ? 1 : 0, station);

        var snapshot = service.Engine.Snapshot();
        foreach (var mode in Enum.GetValues<PlayoutMode>())
            x.Gauge("radio_station_mode", "Mode d'automation : 1 pour le mode en cours.", snapshot.Mode == mode ? 1 : 0, station, ("mode", mode.ToString().ToLowerInvariant()));
        x.Gauge("radio_station_item_remaining_seconds", "Reste de l'élément à l'antenne ; 0 si rien ne joue.", snapshot.Current is null ? 0 : Math.Max(0, snapshot.CurrentRemaining.TotalSeconds), station);
        x.Gauge("radio_station_schedule_offset_seconds", "Décalage du départ de l'élément à l'antenne sur la grille (positif : en retard).", snapshot.OffsetFromSchedule.TotalSeconds, station);
        x.Gauge("radio_station_pending_items", "Éléments à venir dans la playlist.", snapshot.Entries.Count(e => e.IsPending), station);
        if (service.ListenerCount?.Invoke() is int listeners) x.Gauge("radio_station_listeners", "Auditeurs connectés aux flux, quand le sondage les connaît.", listeners, station);

        if (r.Health?.Evaluate() is { } report)
        {
            x.Gauge("radio_station_health_status", "Santé de la station : 0 ok, 1 dégradée, 2 en panne.", (int)report.Status, station);
            foreach (var check in report.Checks)
                x.Gauge("radio_station_health_check_status", "Santé par contrôle : 0 ok, 1 dégradé, 2 en panne.", (int)check.Status, station, ("check", check.Name));
        }
        if (r.Silence is { } silence)
        {
            // Comme le controle de sante : en veille chaude, un studio tient l'antenne et le bus du serveur est muet, ce n'est pas un silence d'antenne.
            bool silent = silence.IsSilent && serverOnAir;
            x.Gauge("radio_station_silence_active", "1 si le serveur tient l'antenne et que son bus est en silence.", silent ? 1 : 0, station);
            x.Gauge("radio_station_silence_duration_seconds", "Durée du silence d'antenne en cours ; 0 sinon.", silent ? silence.CurrentSilenceDuration.TotalSeconds : 0, station);
        }
        if (r.Levels is { } levels)
        {
            var l = levels.Snapshot;
            const string note = " sur la dernière fenêtre de 50 ms au moment du relevé, en dBFS (-200 : silence).";
            x.Gauge("radio_station_air_peak_dbfs", "Crête du bus d'antenne" + note, LevelsDto.Clamp(l.PeakLeftDbfs), station, ("channel", "left"));
            x.Gauge("radio_station_air_peak_dbfs", "Crête du bus d'antenne" + note, LevelsDto.Clamp(l.PeakRightDbfs), station, ("channel", "right"));
            x.Gauge("radio_station_air_rms_dbfs", "RMS du bus d'antenne" + note, LevelsDto.Clamp(l.RmsLeftDbfs), station, ("channel", "left"));
            x.Gauge("radio_station_air_rms_dbfs", "RMS du bus d'antenne" + note, LevelsDto.Clamp(l.RmsRightDbfs), station, ("channel", "right"));
        }

        var writer = service.Writer;
        x.Gauge("radio_station_database_up", "1 si la base répond : écritures différées de la station à jour et dernière lecture de l'export réussie.", !writer.IsDegraded && databaseOk ? 1 : 0, station);
        x.Gauge("radio_station_database_pending_writes", "Écritures différées en attente de la base.", writer.PendingCount, station);
        if (database is not null && database.Stations.TryGetValue(r.StationCode, out var read))
        {
            x.Gauge("radio_station_scheduled_ahead_seconds", "Programmation générée d'avance, sans trou, sur la liste principale (lue en base, ~60 s).", Math.Max(0, (read.HorizonUtc - now).TotalSeconds), station);
            x.Gauge("radio_station_media_missing_items", "Éléments de la médiathèque dont le fichier manque (lu en base, ~60 s).", read.MissingItems, station);
        }

        if (r.Encoders is { } encoders)
        {
            foreach (var s in encoders.Statuses)
            {
                var labels = new[] { station, ("encoder", s.Name) };
                x.Gauge("radio_encoder_connected", "1 si la sortie est connectée et que ses octets avancent.", s.State == EncoderState.Streaming && s.StalledSeconds is null ? 1 : 0, labels);
                x.Counter("radio_encoder_sent_bytes_total", "Octets envoyés au serveur de flux depuis le démarrage de la sortie.", s.BytesSent, labels);
                x.Counter("radio_encoder_reconnects_total", "Reconnexions de la sortie.", s.Reconnects, labels);
                x.Counter("radio_encoder_restarts_total", "Relances de la sortie par son chien de garde.", s.Restarts, labels);
                x.Counter("radio_encoder_dropped_blocks_total", "Blocs audio perdus par la sortie.", s.DroppedBlocks, labels);
            }
        }
        if (r.StereoTool is { } stereoTool)
        {
            var e = stereoTool.Engine.Status;
            foreach (var state in Enum.GetValues<ProcessingState>())
                x.Gauge("radio_processing_state", "État du traitement Stereo Tool : 1 pour l'état en cours.", e.State == state ? 1 : 0, station, ("state", state.ToString().ToLowerInvariant()));
            x.Gauge("radio_processing_output_level_db", "Niveau du traité servi aux sorties, en dB (0 à -24).", stereoTool.OutputGainDb, station);
            x.Counter("radio_processing_restarts_total", "Relances de Stereo Tool.", e.Restarts, station);
        }
        // Stockage S3 des piges (ADR-0057), lu en memoire. Series seulement si l'envoi est actif ; jamais d'adresse, de bucket ni de cle dans les etiquettes.
        if (_context.AircheckArchive?.StatusOf(r.StationCode) is { Active: true, Uploads: true } archive)
        {
            x.Gauge("radio_aircheck_s3_pending_files", "Piges fermées en attente d'envoi vers S3.", archive.PendingFiles, station);
            x.Gauge("radio_aircheck_s3_pending_bytes", "Octets en attente d'envoi vers S3.", archive.PendingBytes, station);
            x.Gauge("radio_aircheck_s3_oldest_pending_age_seconds", "Âge de la plus ancienne pige en attente ; 0 sans attente.", archive.OldestPendingUtc is { } oldest ? Math.Max(0, (now - oldest).TotalSeconds) : 0, station);
            x.Gauge("radio_aircheck_s3_late", "1 si l'envoi vers S3 est en retard significatif.", archive.Late ? 1 : 0, station);
            x.Gauge("radio_aircheck_s3_low_disk", "1 si l'espace libre baisse avec des piges en attente d'envoi.", archive.LowDisk ? 1 : 0, station);
            x.Gauge("radio_aircheck_s3_remote_files", "Heures de piges connues dans le bucket.", archive.RemoteHours, station);
            x.Gauge("radio_aircheck_s3_missing_files", "Heures envoyées absentes du dernier inventaire du bucket.", archive.MissingHours, station);
            x.Counter("radio_aircheck_s3_uploaded_files_total", "Piges envoyées et vérifiées depuis le démarrage.", archive.UploadedFiles, station);
            x.Counter("radio_aircheck_s3_uploaded_bytes_total", "Octets envoyés et vérifiés depuis le démarrage.", archive.UploadedBytes, station);
            x.Counter("radio_aircheck_s3_failures_total", "Échecs d'envoi, de vérification ou d'inventaire depuis le démarrage.", archive.Failures, station);
            if (archive.LastUploadUtc is { } last) x.Gauge("radio_aircheck_s3_last_upload_timestamp_seconds", "Dernier envoi vérifié, en secondes depuis l'époque Unix.", new DateTimeOffset(DateTime.SpecifyKind(last, DateTimeKind.Utc)).ToUnixTimeMilliseconds() / 1000.0, station);
            if (archive.FreeBytes >= 0) x.Gauge("radio_aircheck_local_free_bytes", "Espace libre du volume des piges.", archive.FreeBytes, station);
        }
    }

    private const string Hosted = "radio_station_hosted";
    private const string HostedHelp = "1 si le moteur de la station tourne dans ce processus ; 0 si elle devrait y tourner (démarrage, attente, erreur).";
    private const string OnAir = "radio_station_on_air";
    private const string OnAirHelp = "1 si le serveur tient l'antenne de la station.";
    private const string StudioOnAir = "radio_station_studio_on_air";
    private const string StudioOnAirHelp = "1 si un poste studio tient l'antenne (serveur en veille chaude).";

    /// <summary>
    /// Plusieurs stations (ADR-0049) : une station active qui ne tourne pas ici (en erreur, en attente) sort a 0 au lieu de disparaitre, sinon son alerte
    /// « hors antenne » s'eteindrait d'elle-meme. En mode une station, les autres stations de la base sont tenues ailleurs : rien.
    /// </summary>
    private void CollectNotHosted(PrometheusExposition x, IReadOnlyList<StationRuntime> runtimes, DatabaseSnapshot? database)
    {
        if (database is null || _context.Hosting.Mode == "single") return;
        var hosted = runtimes.Select(r => r.StationCode).ToHashSet(StringComparer.OrdinalIgnoreCase);
        foreach (string code in database.EnabledStations)
        {
            if (hosted.Contains(code) || _context.Hosting.Describe(code, true).State == StationHostingStates.Stopped) continue;
            var station = ("station", code);
            x.Gauge(Hosted, HostedHelp, 0, station);
            x.Gauge(OnAir, OnAirHelp, 0, station);
            x.Gauge(StudioOnAir, StudioOnAirHelp, 0, station);
        }
    }

    /// <summary>Par station couverte seulement : sans flux de secours, la serie n'existe pas. Lu en base (~60 s) ; base muette : la derniere valeur connue.</summary>
    private static void CollectSecours(PrometheusExposition x, DatabaseSnapshot? database)
    {
        if (database is null) return;
        foreach (var (code, ready) in database.SecoursReady)
            x.Gauge("radio_station_secours_ready", "1 si le flux de secours peut prendre le relais de cette station couverte (une sortie locale active l'alimente) ; 0 s'il n'a pas de source.", ready ? 1 : 0, ("station", code));
    }

    // ------------------------------------------------------------------ incidents

    private void CollectIncidents(PrometheusExposition x)
    {
        lock (_incidents)
        {
            foreach (var (station, kinds) in _incidents)
                foreach (var (kind, count) in kinds)
                    x.Counter("radio_incidents_total", "Incidents d'antenne par nature, depuis le démarrage de l'API ou de la station.", count, ("station", station), ("kind", kind));
        }
    }

    private void CountIncident(string station, string? kind)
    {
        try
        {
            string label = kind is not null && IncidentKind.IsMatch(kind) ? kind : OtherIncidentKind;
            lock (_incidents)
            {
                if (!_incidents.TryGetValue(station, out var kinds)) return;
                // Cardinalite bornee : une nature hors du code ne cree pas de serie sans fin.
                if (!kinds.ContainsKey(label) && kinds.Count >= MaxIncidentKinds) label = OtherIncidentKind;
                kinds[label] = kinds.GetValueOrDefault(label) + 1;
            }
        }
        catch (Exception) { /* appele par le moteur d'antenne : jamais d'exception */ }
    }

    public Task OnStartedAsync(StationRuntime runtime)
    {
        string station = runtime.StationCode;
        void Handler(IncidentDto i) => CountIncident(station, i.Kind);
        lock (_incidents)
        {
            Unsubscribe(station);
            _incidents[station] = KnownIncidentKinds.ToDictionary(k => k, _ => 0L, StringComparer.Ordinal);
            _subscriptions[station] = (runtime.Service, Handler);
            runtime.Service.IncidentRaised += Handler;
        }
        return Task.CompletedTask;
    }

    public Task OnStoppingAsync(StationRuntime runtime)
    {
        lock (_incidents)
        {
            Unsubscribe(runtime.StationCode);
            _incidents.Remove(runtime.StationCode);
        }
        return Task.CompletedTask;
    }

    private void Unsubscribe(string station)
    {
        if (_subscriptions.Remove(station, out var s)) s.Service.IncidentRaised -= s.Handler;
    }

    public void Dispose()
    {
        lock (_incidents)
        {
            foreach (string station in _subscriptions.Keys.ToList()) Unsubscribe(station);
        }
    }
}
