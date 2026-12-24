using System.Globalization;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Mixing;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Administration;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Health;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.VoiceTracking;
using Radio.Server.Data;
using Radio.Server.Encoders;

namespace Radio.Server.Api.Hosting;

/// <summary>
/// Reglages communs a toutes les stations d'un processus « radio-server run » (options de la ligne de commande et variables RADIO_*). En mode
/// une station, ce sont exactement ceux de l'ancienne boucle de « run » ; <see cref="MultiStation"/> ajuste ce qui ne peut pas etre partage
/// (port de l'interface Stereo Tool, categorie de secours de la ligne de commande, dossier de mediatheque par station).
/// </summary>
public sealed record StationHostOptions
{
    public required string FfmpegPath { get; init; }
    /// <summary>Identite du serveur dans le verrou d'antenne (RADIO_INSTANCE_ID, sinon le nom de la machine).</summary>
    public required string InstanceId { get; init; }
    /// <summary>Racine des piges (RADIO_LOGGER_ROOT, --logger-root) : un sous-dossier par code de station.</summary>
    public required string LoggerRoot { get; init; }
    /// <summary>Racine des voice tracks (RADIO_VT_ROOT) : un sous-dossier par code de station.</summary>
    public required string VoiceTrackRoot { get; init; }
    /// <summary>Racine des presets et licences Stereo Tool (RADIO_STEREOTOOL_DIR) : un sous-dossier par code de station.</summary>
    public required string StereoToolRoot { get; init; }
    public int SampleRate { get; init; } = 48000;
    public bool Actions { get; init; } = true;
    public bool Encoders { get; init; } = true;
    public bool AudioLogger { get; init; } = true;
    public bool AutoLoad { get; init; } = true;
    public bool AutoGenerate { get; init; } = true;
    public int HorizonMinutes { get; init; } = (int)LogLoader.DefaultHorizon.TotalMinutes;
    public double SilenceThresholdDbfs { get; init; } = -50;
    public int SilenceSeconds { get; init; } = 10;
    /// <summary>--emergency-category : en mode une station, une categorie inconnue arrete le demarrage ; sinon, elle est ignoree pour cette station.</summary>
    public string? EmergencyCategory { get; init; }
    public int? LoggerDays { get; init; }
    public int? LoggerBitrateKbps { get; init; }
    public int VoiceTrackRetentionDays { get; init; } = 30;
    /// <summary>RADIO_STEREOTOOL_CMD : en mode une station, active le traitement integre ; en mode plusieurs stations, chemin du binaire seulement.</summary>
    public string? StereoToolCommand { get; init; }
    /// <summary>Icecast maison (RADIO_ICECAST_*) : encodeur « web » automatique vers /&lt;code&gt;.</summary>
    public HouseIcecastOptions? Icecast { get; init; }
    /// <summary>
    /// Stations couvertes par le flux de secours (RADIO_SECOURS_STATIONS, ADR-0051) : au redemarrage, une station couverte et alimentee reprend la suite la ou le
    /// secours l'a menee pendant l'arret (complement du 2026-11-08). Aucune par defaut : regle d'avant.
    /// </summary>
    public Radio.Server.Core.Secours.SecoursCoverage SecoursCoverage { get; init; } = Radio.Server.Core.Secours.SecoursCoverage.None;
    /// <summary>Mediatheque montee (RADIO_MEDIA_ROOT) : en mode plusieurs stations, une station sans racine recoit &lt;mediatheque&gt;/&lt;CODE&gt;.</summary>
    public string? MediaRoot { get; init; }
    public bool MultiStation { get; init; }
    /// <summary>Dossier des extraits a venir rendus par ffmpeg ; null = radio-hooks sous le dossier temporaire.</summary>
    public string? HookDirectory { get; init; }
    public TimeSpan StatusLineEvery { get; init; } = TimeSpan.FromMinutes(1);
    /// <summary>Tests : options du moteur audio, controle des fichiers, delais du service d'antenne et des encodeurs.</summary>
    public AudioEngineOptions? Engine { get; init; }
    public bool CheckFilesExist { get; init; } = true;
    public TimeSpan? EncoderReloadEvery { get; init; }
    public Radio.Server.Encoders.Processing.SignalRouterOptions? EncoderRouter { get; init; }
    public TimeSpan? ServerLease { get; init; }

    /// <summary>Port par defaut de l'interface web de Stereo Tool : 8091 en mode une station ; 8091 + (id - 1) sinon (un port par station).</summary>
    public int StereoToolDefaultWebPort(int stationId)
        => !MultiStation ? 8091 : 8091 + stationId - 1 is var p && p is > 0 and < 65536 ? p : 0;
}

/// <summary>
/// Une station a l'antenne dans ce processus (ADR-0049) : son propre moteur audio (horloge logicielle, bus ON AIR), service d'antenne et verrou,
/// moteur d'actions, encodeurs et Icecast maison, Stereo Tool, silence et securite d'antenne, logger de piges, sante, chargement du log,
/// generation automatique et purge des voice tracks, avec sa boucle de fond. Construite par <see cref="StartAsync"/> (en cas d'echec, tout ce qui
/// avait demarre est arrete et l'exception remonte), arretee par <see cref="DisposeAsync"/> : position de la ligne a l'antenne notee, encodeurs
/// fermes, verrou d'antenne rendu. Le moteur temps reel de chaque station est independant : aucune station n'attend une autre.
/// </summary>
public sealed class StationHost : IAsyncDisposable
{
    private readonly Station _station;
    private readonly StationHostOptions _o;
    private readonly Func<RadioDbContext> _db;
    private readonly ILoggerFactory _loggers;
    private readonly ILogger _log;
    private readonly CancellationTokenSource _stop = new();
    private AudioEngine? _audio;
    private MixBus? _bus;
    private DurableWriter? _writer;
    private StationPlayoutService? _service;
    private StationActionsRunner? _actions;
    private StationEncoderRunner? _encoders;
    private ListenerPoller? _listeners;
    private StereoToolService? _stereoTool;
    private LevelMeter? _levels;
    private SilenceDetector? _silence;
    private AirSafetyMonitor? _safety;
    private AudioLogger? _audioLogger;
    private LogLoader? _loader;
    private AutoGenerationService? _autoGen;
    private Task? _autoGenTask;
    private Task? _loop;
    private VoiceTrackService? _vtPurge;
    private int _disposed;

    private StationHost(Station station, StationHostOptions options, Func<RadioDbContext> db, ILoggerFactory loggers)
    {
        _station = station;
        _o = options;
        _db = db;
        _loggers = loggers;
        _log = loggers.CreateLogger("Radio.Server.Station");
        Health = new HealthMonitor(loggers.CreateLogger<HealthMonitor>());
    }

    public int StationId => _station.Id;
    public string StationCode => _station.Code;
    public StationRuntime Runtime { get; private set; } = null!;
    public HealthMonitor Health { get; }
    public StationPlayoutService Service => _service!;
    public MixBus Bus => _bus!;
    public DateTime StartedUtc { get; } = DateTime.UtcNow;

    /// <summary>Demarre la station ; en cas d'echec, arrete ce qui avait demarre (verrou rendu) et laisse remonter l'erreur.</summary>
    public static async Task<StationHost> StartAsync(Station station, StationHostOptions options, Func<RadioDbContext> db, ILoggerFactory? loggers = null, CancellationToken ct = default)
    {
        var host = new StationHost(station, options, db, loggers ?? NullLoggerFactory.Instance);
        try
        {
            await host.StartCoreAsync(ct);
            return host;
        }
        catch
        {
            await host.DisposeAsync();
            throw;
        }
    }

    private async Task StartCoreAsync(CancellationToken ct)
    {
        var st = _station;
        var tz = GridResolver.FindTimeZone(st.TimeZone);
        string ffmpeg = _o.FfmpegPath;
        var format = new AudioFormat(_o.SampleRate, 2);
        _audio = new AudioEngine(format, new NullAudioBackend(), new FfmpegDecoderFactory(ffmpeg), _o.Engine);
        var bus = _bus = _audio.CreateBus("ON AIR");
        _audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, format, 20));
        _writer = new DurableWriter(_db, _loggers.CreateLogger<DurableWriter>());
        var locks = new AirLockService(_db, log: _loggers.CreateLogger<AirLockService>());
        bool secours = await SecoursHeldTheAirAsync(st, ct);
        var service = _service = new StationPlayoutService(st.Id, st.Code, _db, _audio, bus, locks, _writer,
            // Retention des lignes jouees : l'heure locale en cours seulement (fuseau de la station), 40 lignes jouees au plus.
            options: new StationPlayoutOptions(_o.InstanceId + ":server", "Serveur " + _o.InstanceId, ServerLease: _o.ServerLease,
                Automation: new Radio.Automation.AutomationOptions(CheckFilesExist: _o.CheckFilesExist,
                    HookRenderer: new Radio.Audio.Rendering.FfmpegHookRenderer(ffmpeg, _o.HookDirectory ?? Path.Combine(Path.GetTempPath(), "radio-hooks"))),
                TimeZone: tz, SecoursCovers: secours),
            log: _loggers.CreateLogger<StationPlayoutService>());
        service.StateChanged += s => _log.LogInformation("Etat serveur : {State}", s);
        await service.StartAsync(ct);

        // Icecast maison (ADR-0049) : sortie « web » vers /<code> si la station n'en a pas encore ; avant les encodeurs, qui la lisent au demarrage.
        if (_o.Icecast is { } house && _o.Encoders)
        {
            try
            {
                var (outcome, profile) = await new HouseIcecast(_db, house).EnsureEncoderAsync(st.Id, st.Code, st.Name, ct);
                switch (outcome)
                {
                    case HouseEncoderOutcome.Created: _log.LogInformation("Icecast maison : sortie « {Name} » creee vers {Host}:{Port}{Mount}", profile!.Name, profile.Host, profile.Port, profile.Mount); break;
                    case HouseEncoderOutcome.Refreshed: _log.LogInformation("Icecast maison : sortie « {Name} » mise a jour ({Host}:{Port})", profile!.Name, profile.Host, profile.Port); break;
                    case HouseEncoderOutcome.NoPassword: _log.LogWarning("Icecast maison {Icecast} : aucun mot de passe source (RADIO_ICECAST_SOURCE_PASSWORD), sortie automatique non creee", house); break;
                }
            }
            catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Icecast maison : sortie automatique non verifiee ({Error})", ex.Message); }
        }
        // Mediatheque propre a la station (ADR-0049, plusieurs stations) : <mediatheque>/<CODE> pour une station qui n'a encore aucune racine.
        if (_o.MultiStation && _o.MediaRoot is { } mediaRoot)
        {
            try
            {
                var (root, reason) = await new MediaAdminService(_db).EnsureStationRootAsync(st.Id, st.Code, mediaRoot, ct);
                if (root is not null) _log.LogInformation("Mediatheque : racine {Path} creee pour la station", root.Path);
                else if (reason is not null && !reason.StartsWith("la station a déjà", StringComparison.Ordinal)) _log.LogWarning("Mediatheque : pas de dossier par defaut ({Reason})", reason);
            }
            catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Mediatheque : dossier par defaut non cree ({Error})", ex.Message); }
        }

        _actions = !_o.Actions ? null
            : new StationActionsRunner(service, new EventService(_db, _loggers.CreateLogger<EventService>()), new ServerActionHost(service, _db, _loggers.CreateLogger<ServerActionHost>()),
                tz, log: _loggers.CreateLogger<StationActionsRunner>(),
                // Heure libre : un evenement tire a son heure ne la coupe jamais. Le chargeur est cree plus loin : lu au moment du tir.
                freeHourOnAir: _o.AutoLoad ? token => _loader is { } l ? l.FreeHourOnAirAsync(st.Id, service.Store, token) : Task.FromResult<DateTime?>(null) : null);
        if (_actions is { } actionsRunner)
        {
            actionsRunner.Engine.Executed += r => _log.LogInformation("Actions {List} ({Trigger} {Key}) : {N} executee(s){Errors}", r.ListName ?? r.Context.SourceName, r.Context.Trigger, r.Context.Key, r.Executed, r.Errors.Count == 0 ? "" : " ; erreurs : " + string.Join(" | ", r.Errors));
            // Lignes « Commande » de la playlist (ADR-0030) : le texte d'actions passe par le meme moteur que les evenements.
            service.Engine.CommandRunner = (text, token) => actionsRunner.Engine.RunAsync(ActionList.ParseText(text, "commande"),
                new ActionContext(TriggerKind.ItemStart, "commande", DateTime.UtcNow, DateTime.UtcNow, "commande de playlist"), token);
            await actionsRunner.StartAsync();
            foreach (var (ev, _, fire) in actionsRunner.Engine.Upcoming().Take(3)) _log.LogInformation("Prochain evenement : {Name} a {Fire:HH:mm:ss} UTC", ev.Name, fire);
        }
        var profileService = new EncoderProfileService(_db);
        _encoders = !_o.Encoders ? null : new StationEncoderRunner(service, profileService, ffmpeg, bus, _loggers, _o.EncoderReloadEvery, routerOptions: _o.EncoderRouter);
        // Auditeurs (ADR-0031) : sondage des serveurs de flux toutes les 15 s, releve au debut et a la fin de chaque element dans l'as-run.
        _listeners = new ListenerPoller(token => profileService.GetAsync(st.Id, token), log: _loggers.CreateLogger<ListenerPoller>(),
            // Un relais (ADR-0051) est un auditeur du montage local : pas un auditeur de la radio.
            internalListeners: token => profileService.CountActiveRelaysAsync(st.Id, token));
        service.ListenerCount = () => _listeners.Current;
        _listeners.Start();
        if (_encoders is { } encoderRunner)
        {
            encoderRunner.Manager.StatusChanged += s => _log.LogInformation("Encodeur {Name} : {State} {Target}{Error}", s.Name, s.State, s.Target, s.LastError is null ? "" : " (" + s.LastError + ")");

            // Traitement Stereo Tool integre (ADR-0041) : rattache au routeur des encodeurs ; desactive tant que ni RADIO_STEREOTOOL_CMD (une station)
            // ni « stereotool enable » ne l'activent. Plusieurs stations : RADIO_STEREOTOOL_CMD donne seulement le binaire, chaque station s'active
            // a part (deux cœurs par instance) et a son propre port d'interface web.
            // Avant le routeur (complement ADR-0051 du 2026-11-05) : ses premiers blocs ont ainsi le retard commun et le niveau de la station. Lances apres, le retard
            // tombait une fois le routeur en marche : le son revenait 2 s en arriere, sur un historique vide, et les sorties connectees n'avaient que du silence.
            var stOptions = _o.MultiStation
                ? new StereoToolServiceOptions(_o.StereoToolRoot, EnvCommand: null, DefaultCommand: string.IsNullOrWhiteSpace(_o.StereoToolCommand) ? "/opt/stereotool/stereo_tool_cmd" : _o.StereoToolCommand!.Trim(),
                    DefaultWebPort: _o.StereoToolDefaultWebPort(st.Id))
                : new StereoToolServiceOptions(_o.StereoToolRoot, _o.StereoToolCommand);
            _stereoTool = new StereoToolService(st.Id, st.Code, _db, encoderRunner.Router, stOptions, service.RaiseIncident, _loggers);
            await _stereoTool.StartAsync(ct);
            _log.LogInformation("Traitement Stereo Tool : {State} (presets et licence : {Dir})", _stereoTool.Status.StateLabel, _stereoTool.Store.StationDirectory);

            await encoderRunner.StartAsync(ct);
            // La premiere prise d'antenne (reprise apres redemarrage comprise) a pu partir avant l'abonnement des encodeurs : titre publie ici.
            if (service.State == ServerAirState.OnAir && service.Engine.Current is { } onAir)
                encoderRunner.Manager.SetNowPlaying(onAir.Kind, onAir.Artist, onAir.Title, (int)onAir.AirLength.TotalMilliseconds, onAir.StartedAtUtc ?? DateTime.UtcNow);
            _log.LogInformation("{N} encodeur(s) actif(s)", encoderRunner.Statuses.Count);
        }

        // --- Securite d'antenne : detection de silence sur le bus ON AIR, escalade bornee, declencheur Silence des actions ---
        int? emergencyCategoryId = null;
        if (_o.EmergencyCategory is { } emergencyCode)
        {
            using var db = _db();
            emergencyCategoryId = (await db.Categories.FirstOrDefaultAsync(c => c.StationId == st.Id && c.Code == emergencyCode, ct))?.Id;
            if (emergencyCategoryId is null)
            {
                if (!_o.MultiStation) throw new ArgumentException($"Catégorie de secours inconnue : {emergencyCode}");
                _log.LogWarning("--emergency-category {Code} : categorie inconnue pour cette station, reglage de la station utilise", emergencyCode);
            }
        }
        var silenceTap = bus.AddTap("silence", 2);
        var levelsTap = bus.AddTap("levels", 2);
        _levels = new LevelMeter(levelsTap);
        _levels.Start();
        var silence = _silence = new SilenceDetector(silenceTap, new SilenceDetectorOptions(_o.SilenceThresholdDbfs, TimeSpan.FromSeconds(_o.SilenceSeconds)));
        // Bouche-trous et secours (complements ADR-0011 / ADR-0015 du 2026-09-29) : reglages serveur lus a chaque demande (station set),
        // --emergency-category l'emporte sur « emergencyCategory:<STATION> ».
        var airFill = new AirFillService(st.Id, st.Code, service.Store.Playlist, _db, new AirFillOptions(emergencyCategoryId), _loggers.CreateLogger<AirFillService>());
        var safetyActions = new ServerAirSafetyActions(service, airFill, _actions?.Engine);
        var safety = _safety = new AirSafetyMonitor(safetyActions, log: _loggers.CreateLogger<AirSafetyMonitor>());
        // Trou avant une heure fixe : comblages courts, musique de l'heure, secours ; plusieurs titres si besoin, le dernier coupe en fondu par l'heure fixe.
        service.Engine.GapFiller = safetyActions.PickGapFillerAsync;
        try { foreach (var line in await AirFillSettings.DescribeAsync(_db, st, emergencyCategoryId is null ? null : _o.EmergencyCategory, ct)) _log.LogInformation("Bouche-trous {Code} : {Line}", st.Code, line); }
        catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Reglages des bouche-trous illisibles pour l'instant : {Error}", ex.Message); }
        silence.SilenceStarted += safety.OnSilenceStarted;
        silence.SilenceEnded += safety.OnSilenceEnded;
        silence.SilenceStarted += s => _log.LogWarning("SILENCE a l'antenne depuis {Since:HH:mm:ss} UTC", s);
        silence.SilenceEnded += (_, d) => _log.LogInformation("Retour du son apres {Duration:mm\\:ss} de silence", d);
        silence.Start();

        // --- Logger d'antenne : un fichier par heure locale, retention (reglage serveur modifiable depuis le client), disque ---
        var serverSettings = new ServerSettingsStore(_db);
        string retentionKey = ServerSettingsStore.LoggerRetentionKey(st.Code);
        int? storedRetention = null;
        try { storedRetention = await serverSettings.GetIntAsync(retentionKey, ct); }
        catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Retention du logger illisible en base ({Error}) : valeur de la ligne de commande ou par defaut", ex.Message); }
        // --logger-days l'emporte pour ce lancement ; sans reglage en base, il (ou le defaut de 30 jours) l'initialise. Ensuite le client regle la retention (Piges).
        int retentionDays = _o.LoggerDays ?? storedRetention ?? AudioLoggerOptions.DefaultRetentionDays;
        if (!AircheckConventions.IsValidRetention(retentionDays)) throw new ArgumentException($"Rétention du logger hors bornes : {retentionDays} ({AircheckConventions.MinRetentionDays} à {AircheckConventions.MaxRetentionDays} jours)");
        if (storedRetention is null)
        {
            try { await serverSettings.SetIntAsync(retentionKey, retentionDays, ct); }
            catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Retention du logger non enregistree en base : {Error}", ex.Message); }
        }
        // Meme regle pour la qualite (debit MP3 des piges) : --logger-bitrate l'emporte pour ce lancement et initialise la cle si elle manque ;
        // sinon la valeur en base ; sinon 128 kb/s. Ensuite le client la regle (Piges) ; le fichier suivant la prend, jamais celui en cours.
        string bitrateKey = ServerSettingsStore.LoggerBitrateKey(st.Code);
        int? storedBitrate = null;
        try { storedBitrate = await serverSettings.GetIntAsync(bitrateKey, ct); }
        catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Qualite du logger illisible en base ({Error}) : valeur de la ligne de commande ou par defaut", ex.Message); }
        int bitrateKbps = _o.LoggerBitrateKbps ?? storedBitrate ?? AircheckConventions.DefaultBitrateKbps;
        if (!AircheckConventions.IsValidBitrate(bitrateKbps)) throw new ArgumentException($"Qualité du logger inconnue : {bitrateKbps} kb/s (choix : {string.Join(", ", AircheckConventions.BitrateChoices)})");
        if (storedBitrate is null)
        {
            try { await serverSettings.SetIntAsync(bitrateKey, bitrateKbps, ct); }
            catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Qualite du logger non enregistree en base : {Error}", ex.Message); }
        }
        if (_o.AudioLogger)
        {
            var loggerTap = bus.AddTap("logger", 4);
            _audioLogger = new AudioLogger(new AudioLoggerOptions(_o.LoggerRoot, st.Code, BitrateKbps: bitrateKbps, RetentionDays: retentionDays, TimeZone: tz),
                ffmpeg, new TapPcmSource(loggerTap), _loggers.CreateLogger<AudioLogger>());
            _audioLogger.Incident += m => service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "logger", m, null, "server"));
            _audioLogger.Start();
            _log.LogInformation("Logger d'antenne : {File} (retention {Days} jours, {Bitrate} kb/s)", _audioLogger.Status.CurrentFile, retentionDays, bitrateKbps);
        }
        // Catalogue des piges : lisible meme sans logger (fichiers des lancements precedents) ; l'heure en cours vient du logger.
        var airchecks = new AircheckCatalog(_o.LoggerRoot, st.Code, tz, status: () => _audioLogger?.Status);

        // --- Sante (sondes, /api/health) ---
        var writer = _writer;
        Health.Register("audio", HealthMonitor.Progress("audio", () => bus.Stats.Snapshot().Callbacks, TimeSpan.FromSeconds(5)));
        Health.Register("base", () => (writer.IsDegraded ? HealthStatus.Degraded : HealthStatus.Ok,
            writer.IsDegraded ? $"dégradée, {writer.PendingCount} écriture(s) en attente" : writer.Dropped > 0 ? $"ok, {writer.Dropped} écriture(s) refusée(s) depuis le démarrage (voir le journal)" : "ok"));
        Health.Register("silence", () => (silence.IsSilent && service.State == ServerAirState.OnAir ? HealthStatus.Degraded : HealthStatus.Ok, silence.IsSilent ? $"silence depuis {silence.CurrentSilenceDuration:mm\\:ss}" : Radio.Server.Core.Health.AudioLevelText.Describe(silence.LevelDbfs)));
        // Sorties (complement ADR-0013 du 2026-10-08) : un flux BLOQUÉ, en reconnexion ou une prise du routeur saturee degradent la sante.
        if (_encoders is not null) Health.Register("encodeurs", _encoders.Health);
        if (_stereoTool is { } stt) Health.Register("traitement", () =>
        {
            var ps = stt.Engine.Status;
            // Secours brut = degrade (l'antenne continue, sans traitement) ; bypass voulu par un operateur = ok, mais ecrit.
            return (ps.State == ProcessingState.Failsafe ? HealthStatus.Degraded : HealthStatus.Ok, $"{Radio.Server.Encoders.Processing.StereoToolEngine.Label(ps.State)} : {ps.Detail}");
        });
        if (_audioLogger is { } al) Health.Register("logger", () => AudioLogger.Health(al.Status));

        // Chargeur du log : l'API s'en sert pour le bouton « Charger l'heure suivante » de la playlist.
        // Une heure vide (generee avant la grille) est regeneree juste avant son chargement.
        _loader = !_o.AutoLoad ? null : new LogLoader(_db, _loggers.CreateLogger<LogLoader>(), service.RaiseIncident,
            new SchedulingService(_db, _loggers.CreateLogger<SchedulingService>()));
        // Heure libre : la marque des heures deja chargees entre en memoire au demarrage, en une lecture (connue en ASSIST aussi, sans lecture
        // au moment d'un evenement). Base injoignable : la garde la lira plus tard.
        if (_loader is { } warm)
        {
            try { await warm.WarmFreeHoursAsync(st.Id, service.Store, ct); }
            catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Heures libres non lues au demarrage : {Error}", ex.Message); }
        }
        // Generation automatique de la programmation (complement ADR-0011 du 2026-09-30) : tache de fond, jamais dans la boucle de l'antenne.
        _autoGen = !_o.AutoGenerate ? null
            : new AutoGenerationService(st.Id, st.Code, tz, _db, new SchedulingService(_db, _loggers.CreateLogger<SchedulingService>()),
                raiseIncident: service.RaiseIncident, log: _loggers.CreateLogger<AutoGenerationService>());
        _vtPurge = new VoiceTrackService(_db, _o.VoiceTrackRoot, _loggers.CreateLogger<VoiceTrackService>());

        var loader = _loader;
        Runtime = new StationRuntime
        {
            Service = service,
            ActionHost = new ServerActionHost(service, _db, _loggers.CreateLogger<ServerActionHost>()),
            Actions = _actions?.Engine,
            Encoders = _encoders,
            StereoTool = _stereoTool,
            Health = Health,
            Silence = silence,
            Levels = _levels,
            AudioLoggerStatus = () => _audioLogger?.Status,
            LoadNextHour = loader is null ? null : async token =>
            {
                // Bouton « Charger l'heure suivante » : la prochaine heure planifiee entre dans la playlist tout de suite (sinon vers H:45, LogLoader.DefaultHorizon).
                var res = await loader.LoadNextHourAsync(st.Id, service.Store, DateTime.UtcNow, token);
                if (res.HourStartUtc is null) return (false, "aucune heure planifiée dans les deux prochaines heures : générez d'abord la programmation");
                var local = TimeZoneInfo.ConvertTimeFromUtc(res.HourStartUtc.Value, tz);
                return (true, res.Added == 0 ? $"heure {local:HH:mm} déjà chargée" : $"heure {local:HH:mm} chargée dans la playlist ({res.Added} élément(s))");
            },
            LoadHour = loader is null ? null : async (hourUtc, atCurrentTime, token) =>
            {
                // « Charger une heure » (contrat 1.16) : l'heure en cours remplace ce qui reste a venir, une autre part en suivant.
                var now = DateTime.UtcNow;
                var res = await loader.LoadHourAsync(st.Id, service.Store, hourUtc, now, atCurrentTime, token);
                var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(hourUtc, DateTimeKind.Utc), tz);
                if (!res.Ok) return (false, $"heure {local:HH}h : {res.Refusal}");
                string expired = res.Expired == 0 ? "" : $", {res.Expired} expiré(s)";
                string replaced = res.Replaced == 0 ? "" : $" ; {res.Replaced} élément(s) à venir remplacé(s)";
                return (true, (atCurrentTime
                    ? $"heure {local:HH}h calée sur l'heure : {res.Added} élément(s) à jouer{expired}"
                    : $"heure {local:HH}h chargée en entier ({res.Added} élément(s))") + replaced);
            },
            ReleaseHours = loader is null ? null : (hours, token) => loader.ReleaseRemovedHoursAsync(st.Id, service.Store, hours, DateTime.UtcNow, token),
            // « Régénérer la suite » (contrat 1.26) : la suite d'une heure chargee, tiree a nouveau dans la playlist de ce serveur ; refus si un studio local
            // prend l'antenne pendant le tirage (relu au remplacement).
            RegenerateLoadedHour = loader is null ? null : (hourUtc, confirmed, previewToken, by, from, token) =>
                loader.RegenerateLoadedHourAsync(st.Id, service.Store, hourUtc, () => DateTime.UtcNow, confirmed, previewToken, by, from,
                    airHeldBy: async c => await service.Locks.GetAsync(st.Id, c) is { } l && l.IsHeldAt(DateTime.UtcNow) && l.HolderKind == Radio.Contracts.LockHolderKind.Client ? l.HolderName ?? "?" : null,
                    ct: token),
            // « Recharger l'heure » (contrat 1.35) : la playlist de ce serveur rapprochee du log ; refus si un studio local tient l'antenne (relu avant le rapprochement).
            ReloadLoadedHour = loader is null ? null : (hourUtc, confirmed, previewToken, keepManual, by, from, token) =>
                loader.ReloadLoadedHourAsync(st.Id, service.Store, hourUtc, () => DateTime.UtcNow, confirmed, previewToken, keepManual, by, from,
                    airHeldBy: async c => await service.Locks.GetAsync(st.Id, c) is { } l && l.IsHeldAt(DateTime.UtcNow) && l.HolderKind == Radio.Contracts.LockHolderKind.Client ? l.HolderName ?? "?" : null,
                    ct: token),
            // Heure libre sur une heure deja chargee (contrat 1.31) : la regle s'applique a ses lignes en attente dans la playlist de ce serveur ;
            // refus quand un studio local tient l'antenne (sa playlist est sur son poste).
            SetLoadedHourFree = loader is null ? null : async (hourUtc, isFree, by, from, token) =>
                await service.Locks.GetAsync(st.Id, token) is { } held && held.IsHeldAt(DateTime.UtcNow) && held.HolderKind == Radio.Contracts.LockHolderKind.Client
                    ? new LogLoader.LoadedHourFree(false, $"l'antenne est tenue par le studio « {held.HolderName ?? "?"} » : sa playlist d'antenne est sur son poste, le serveur ne peut "
                        + "pas y marquer l'heure. Rendez l'antenne au serveur, puis réessayez.")
                    : await loader.SetLoadedHourFreeAsync(st.Id, service.Store, hourUtc, isFree, () => DateTime.UtcNow, service.Engine.EditContext, by, from, token),
            AudioLogger = _audioLogger,
            Airchecks = airchecks,
            AutoGeneration = _autoGen,
        };
        _loop = Task.Run(() => LoopAsync(_stop.Token));
    }

    /// <summary>
    /// Le flux de secours a-t-il pu tenir l'antenne pendant l'arret de ce processus (complement ADR-0051 du 2026-11-08) ? Station couverte par le chart, sortie locale qui
    /// l'alimente, et le secours en marche : sa source tient son montage sur l'Icecast local (<see cref="Radio.Server.Core.Secours.SecoursWatch.HeldTheAirAsync"/>, 1,5 s au
    /// plus). Le serveur ne parle jamais au secours : c'est tout ce qu'il peut savoir. Dans le doute (base illisible, Icecast muet), non : la regle d'avant.
    /// </summary>
    private async Task<bool> SecoursHeldTheAirAsync(Station st, CancellationToken ct)
    {
        if (!_o.SecoursCoverage.Covers(st.Code)) return false;
        var (held, why) = await new Radio.Server.Core.Secours.SecoursWatch(_db, _o.SecoursCoverage, _o.Icecast).HeldTheAirAsync(st.Id, st.Code, TimeSpan.FromSeconds(1.5), ct);
        if (held) _log.LogInformation("Flux de secours en marche ({Why}) : apres un arret, la suite reprend la ou elle en est", why);
        else _log.LogWarning("Flux de secours sans effet sur la reprise ({Why}) : apres un arret, la suite repart de maintenant", why);
        return held;
    }


    /// <summary>
    /// Boucle de fond de la station (anciennement celle de « run ») : securite d'antenne (1 s), purge des voice tracks (par jour), chargement du
    /// log (30 s), generation automatique (30 s, tache a part) et ligne d'etat (1 min : chaque titre a deja sa ligne, le temps reel passe par l'API et /metrics).
    /// </summary>
    private async Task LoopAsync(CancellationToken ct)
    {
        var service = _service!;
        var nextSafetyTick = DateTime.UtcNow;
        var nextVtPurge = DateTime.UtcNow.AddMinutes(5);
        var nextLoad = DateTime.MinValue;
        int guardVersion = -1;
        var nextAutoGen = DateTime.UtcNow.AddSeconds(20); // l'antenne demarre d'abord
        var nextStatusLine = DateTime.UtcNow;
        // Horizon de chargement : l'heure suivante entre dans la playlist peu avant son debut (complement ADR-0011 du 2026-09-27 : 15 min).
        var loadHorizon = TimeSpan.FromMinutes(Math.Clamp(_o.HorizonMinutes, 1, 180));
        while (!ct.IsCancellationRequested)
        {
            try
            {
                if (DateTime.UtcNow >= nextSafetyTick) { nextSafetyTick = DateTime.UtcNow.AddSeconds(1); await _safety!.TickAsync(DateTime.UtcNow); }
                if (DateTime.UtcNow >= nextVtPurge)
                {
                    nextVtPurge = DateTime.UtcNow.AddDays(1);
                    try { int n = await _vtPurge!.PurgeAsync(StationId, TimeSpan.FromDays(_o.VoiceTrackRetentionDays), ct); if (n > 0) _log.LogInformation("{N} voice track(s) purge(s)", n); }
                    catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Purge des voice tracks impossible : {Error}", ex.Message); }
                }
                if (_loader is { } loader && DateTime.UtcNow >= nextLoad)
                {
                    nextLoad = DateTime.UtcNow.AddSeconds(30);
                    try { await loader.LoadDueHoursAsync(StationId, service.Store, DateTime.UtcNow, loadHorizon, ct); }
                    catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Chargement du log impossible pour l'instant : {Error}", ex.Message); }
                    guardVersion = -1; // la garde de l'heure libre passe aussi a chaque chargement
                }
                // Garde de l'heure libre (relecture du 2026-11-11) : peu apres chaque changement de la playlist et a chaque chargement, en AUTO,
                // hors pause, quand le serveur tient l'antenne. Sans heure libre connue dans la playlist : une lecture en memoire, ni verrou ni requete. Le verrou
                // du chargeur n'est jamais attendu ici : pris, la garde repasse au tour suivant.
                if (_loader is { } guard && service.Store.Playlist.Version != guardVersion && service.State == ServerAirState.OnAir
                    && service.Engine.Mode == Radio.Automation.PlayoutMode.Auto && !service.Engine.IsPaused)
                {
                    guardVersion = service.Store.Playlist.Version;
                    try
                    {
                        int realigned = await guard.RealignAfterFreeHoursAsync(StationId, service.Store, DateTime.UtcNow, ct);
                        if (realigned == LogLoader.RealignBusy) guardVersion = -1;
                        else if (realigned > 0) guardVersion = service.Store.Playlist.Version;
                    }
                    catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Recalage de l'heure libre impossible pour l'instant : {Error}", ex.Message); }
                }
                if (_autoGen is { } autoGen && DateTime.UtcNow >= nextAutoGen && (_autoGenTask is null || _autoGenTask.IsCompleted))
                {
                    nextAutoGen = DateTime.UtcNow.AddSeconds(30);
                    _autoGenTask = Task.Run(async () =>
                    {
                        try { await autoGen.TickAsync(ct); }
                        catch (OperationCanceledException) { }
                        catch (Exception ex) { _log.LogWarning("Generation automatique : {Error}", ex.Message); }
                    });
                }
                await Task.Delay(1000, ct);
                if (DateTime.UtcNow < nextStatusLine) continue;
                nextStatusLine = DateTime.UtcNow + _o.StatusLineEvery;
                StatusLine();
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception ex) { _log.LogWarning("Boucle de la station : {Error}", ex.Message); }
        }
    }

    private void StatusLine()
    {
        var service = _service!;
        var writer = _writer!;
        var snap = service.Engine.Snapshot();
        var cur = snap.Current;
        string offset = (snap.OffsetFromSchedule < TimeSpan.Zero ? "-" : "+") + snap.OffsetFromSchedule.Duration().ToString(@"mm\:ss", CultureInfo.InvariantCulture);
        _log.LogInformation("{State} | {Mode} | {Current} reste {Remaining} | decalage {Offset} | a venir {Pending} | base {Db} ({Pending2} en attente){Conflicts}{Encoders}{Processing}",
            service.State, snap.Mode, cur is null ? "—" : $"{cur.Artist} - {cur.Title}", snap.CurrentRemaining.ToString(@"mm\:ss", CultureInfo.InvariantCulture), offset,
            snap.Entries.Count(e => e.IsPending), writer.IsDegraded ? "DEGRADEE" : "ok", writer.PendingCount,
            snap.Conflicts.Count == 0 ? "" : $" | conflits : {string.Join(" ; ", snap.Conflicts.Take(2).Select(c => c.Message))}",
            // Sorties : « flux : icecast BLOQUÉ (aucun octet depuis 12 s) », et le logger seulement quand il ne va pas (complement ADR-0013 du 2026-10-08).
            (_encoders?.OutputsLine() ?? "") + (_audioLogger is not null && AudioLogger.Problem(_audioLogger.Status) is { } loggerProblem ? " | logger : " + loggerProblem : ""),
            _stereoTool?.StatusLine() is { Length: > 0 } processing ? " | " + processing : "");
    }

    /// <summary>
    /// Arret propre : boucle et generation automatique arretees (une generation en cours est annulee, transaction non validee), moteur arrete avant
    /// les encodeurs (la ligne a l'antenne garde la position du dernier son diffuse, complement ADR-0008 du 2026-10-03), logger, Stereo Tool,
    /// encodeurs et actions fermes, verrou d'antenne rendu, ecritures en attente rejouees, moteur audio libere.
    /// </summary>
    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) == 1) return;
        _stop.Cancel();
        if (_loop is not null) { try { await _loop; } catch (Exception) { } }
        if (_autoGenTask is not null) await Task.WhenAny(_autoGenTask, Task.Delay(TimeSpan.FromSeconds(5)));
        try { _service?.PrepareShutdown(); } catch (Exception ex) { _log.LogWarning("Arret du moteur : {Error}", ex.Message); }
        // Moteur arrete, bus muet : les sources se ferment tout de suite, Icecast passe les auditeurs au flux de secours (ADR-0051) sans attendre la vidange du logger.
        await Safe(() => _encoders is { } encoders ? new ValueTask(encoders.CloseOutputsAsync()) : ValueTask.CompletedTask, "sorties");
        await Safe(() => _audioLogger?.DisposeAsync() ?? ValueTask.CompletedTask, "logger");
        await Safe(() => _stereoTool?.DisposeAsync() ?? ValueTask.CompletedTask, "Stereo Tool");
        await Safe(() => _encoders?.DisposeAsync() ?? ValueTask.CompletedTask, "encodeurs");
        await Safe(() => _actions?.DisposeAsync() ?? ValueTask.CompletedTask, "actions");
        try { _silence?.Dispose(); _levels?.Dispose(); } catch (Exception) { }
        await Safe(() => _listeners?.DisposeAsync() ?? ValueTask.CompletedTask, "auditeurs");
        await Safe(() => _service?.DisposeAsync() ?? ValueTask.CompletedTask, "service d'antenne");
        await Safe(() => _writer?.DisposeAsync() ?? ValueTask.CompletedTask, "ecritures en attente");
        try { _audio?.Dispose(); } catch (Exception) { }
        _stop.Dispose();
    }

    private async Task Safe(Func<ValueTask> dispose, string what)
    {
        try { await dispose(); }
        catch (Exception ex) { _log.LogWarning("Arret ({What}) : {Error}", what, ex.Message); }
    }
}
