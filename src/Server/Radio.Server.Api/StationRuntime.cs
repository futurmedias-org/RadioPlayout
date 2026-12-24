using Radio.Audio.Mixing;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Api.Security;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Health;
using Radio.Server.Data;
using Radio.Server.Encoders;

namespace Radio.Server.Api;

/// <summary>
/// Ce que l'API voit d'une station que ce processus fait tourner : le service d'antenne (etat, verrou, heartbeat), l'hote
/// d'actions (insertion dans la playlist), le moteur d'actions (declencheurs REST / GPIO), les encodeurs, la sante, le
/// silence, le logger d'antenne et ses piges. Un processus tient une station (« run CODE ») ou plusieurs (« run --all », ADR-0049) : une
/// instance par station a l'antenne ici ; les donnees des autres stations restent accessibles par la base.
/// </summary>
public sealed class StationRuntime
{
    public required StationPlayoutService Service { get; init; }
    public required ServerActionHost ActionHost { get; init; }
    public ActionEngine? Actions { get; init; }
    public StationEncoderRunner? Encoders { get; init; }
    public HealthMonitor? Health { get; init; }
    public SilenceDetector? Silence { get; init; }
    /// <summary>Vumetre du bus antenne (crete / RMS), pousse aux clients a 10 Hz.</summary>
    public LevelMeter? Levels { get; init; }
    public Func<AudioLoggerStatusDto?>? AudioLoggerStatus { get; init; }
    /// <summary>Chargement a la demande de la prochaine heure planifiee (bouton de la playlist) ; null quand le chargement automatique est desactive.</summary>
    public Func<CancellationToken, Task<(bool Ok, string Message)>>? LoadNextHour { get; init; }
    /// <summary>« Charger une heure » (contrat 1.16) : debut d'heure UTC, calee sur l'heure ou entiere ; null sans chargement automatique.</summary>
    public Func<DateTime, bool, CancellationToken, Task<(bool Ok, string Message)>>? LoadHour { get; init; }
    /// <summary>Heures a venir retirees par « Vider la playlist », rendues au chargement automatique ; retourne leur nombre.</summary>
    public Func<IReadOnlyCollection<DateTime>, CancellationToken, Task<int>>? ReleaseHours { get; init; }
    /// <summary>
    /// « Régénérer la suite » d'une heure chargee (contrat 1.26, complement ADR-0011 du 2026-11-08) : debut d'heure UTC, confirmation (faux = apercu),
    /// empreinte de l'apercu confirme, auteur et poste pour l'audit de l'heure ; null sans chargement automatique.
    /// </summary>
    public Func<DateTime, bool, string?, string?, string?, CancellationToken, Task<LoadedHourRegenerationDto>>? RegenerateLoadedHour { get; init; }
    /// <summary>
    /// « Recharger l'heure » (contrat 1.35, complement ADR-0011 du 2026-11-17) : debut d'heure UTC, confirmation (faux = apercu), jeton de l'apercu confirme,
    /// ajouts a la main gardes, auteur et poste ; null sans chargement automatique.
    /// </summary>
    public Func<DateTime, bool, string?, bool, string?, string?, CancellationToken, Task<LoadedHourReloadDto>>? ReloadLoadedHour { get; init; }
    /// Heure libre sur une heure deja chargee (contrat 1.31) : debut d'heure UTC, marquer ou demarquer, auteur et poste ; refus ecrit quand un
    /// studio tient l'antenne. Null sans chargement automatique : le refus d'avant.
    /// </summary>
    public Func<DateTime, bool, string?, string?, CancellationToken, Task<Radio.Server.Core.Scheduling.LogLoader.LoadedHourFree>>? SetLoadedHourFree { get; init; }
    /// <summary>Logger d'antenne (retention modifiable a chaud) ; null avec --no-logger.</summary>
    public AudioLogger? AudioLogger { get; init; }
    /// <summary>Catalogue des piges sur le disque (liste, telechargement, occupation) ; null quand aucune racine de logger n'est connue.</summary>
    public AircheckCatalog? Airchecks { get; init; }
    /// <summary>Traitement Stereo Tool integre (ADR-0041) ; null avec --no-encoders.</summary>
    public StereoToolService? StereoTool { get; init; }
    /// <summary>Port local de l'interface web de Stereo Tool pour le mandataire ; par defaut celui du service (null = pas d'interface en ce moment).</summary>
    public Func<int?>? StereoToolUiPort { get; init; }
    /// <summary>Generation automatique de la programmation (alertes, ADR-0053) ; null avec --no-autogenerate.</summary>
    public Radio.Server.Core.Scheduling.AutoGenerationService? AutoGeneration { get; init; }

    public int StationId => Service.StationId;
    public string StationCode => Service.StationCode;
}

/// <summary>Configuration de l'API.</summary>
public sealed record ApiOptions(
    string BindAddress = "0.0.0.0",
    int Port = 8080,
    string? JwtSecret = null,
    TimeSpan? TokenLifetime = null,
    /// <summary>Racine des voice tracks (upload).</summary>
    string? VoiceTrackRoot = null,
    /// <summary>Version affichee (assembly par defaut).</summary>
    string? ServerVersion = null,
    /// <summary>Periode de diffusion de l'etat sur le WebSocket.</summary>
    TimeSpan? WsPeriod = null,
    /// <summary>
    /// TLS (ADR-0039) : « off » (defaut de l'objet : tests, hotes embarques), « auto » (certificat auto-signe dans <see cref="TlsDirectory"/>,
    /// genere s'il manque ; defaut de « radio-server run ») ou le chemin d'un certificat fourni (.pem avec <see cref="TlsKey"/>, ou .pfx avec <see cref="TlsPfxPassword"/>).
    /// </summary>
    string Tls = "off",
    /// <summary>Port HTTPS (8443 ; 0 = attribue par le systeme, tests).</summary>
    int TlsPort = 8443,
    string? TlsKey = null,
    string? TlsPfxPassword = null,
    /// <summary>Dossier du certificat auto-signe (server.crt / server.key) ; requis en mode « auto ».</summary>
    string? TlsDirectory = null,
    /// <summary>
    /// Exposition du HTTP en clair sur <see cref="Port"/> : « public » (adresse de liaison : defaut, un serveur mis a jour continue de servir ses
    /// anciens postes), « local » (127.0.0.1 seulement : sante, watchdog, outils locaux) ou « off ».
    /// </summary>
    string Http = "public",
    /// <summary>
    /// Port des sondes (ADR-0042) : HTTP en clair sur l'adresse de liaison, qui ne sert que /healthz/live et /healthz/ready (kubelet,
    /// repartiteur) ; 0 = pas d'ecouteur dedie (les sondes restent servies sur les autres ecouteurs).
    /// </summary>
    int ProbePort = 0,
    /// <summary>Port de l'export Prometheus (ADR-0052) : HTTP en clair sur l'adresse de liaison, sans authentification, qui ne sert que /metrics ; 0 = pas d'export.</summary>
    int MetricsPort = 0,
    /// <summary>
    /// Mandataires inverses de confiance (ADR-0042) : adresses ou reseaux CIDR separes par des virgules (« 10.42.0.0/16,127.0.0.1 »), dont les
    /// en-tetes X-Forwarded-For / X-Forwarded-Proto sont crus (Ingress qui termine TLS) ; null ou vide = aucun, les en-tetes sont ignores.
    /// </summary>
    string? TrustedProxies = null,
    /// <summary>Seuils de la limitation des tentatives de connexion (poste et administration web, ADR-0044) ; null = defauts.</summary>
    LoginThrottleOptions? LoginThrottle = null,
    /// <summary>Reglages de l'export Prometheus (ADR-0052) ; null = defauts.</summary>
    Metrics.MetricsExporterOptions? Metrics = null,
    /// <summary>Connexion des applications declarees par la session de l'administration web (OpenID Connect) ; null = aucune route, comportement inchange.</summary>
    Oidc.OidcOptions? Oidc = null,
    /// <summary>
    /// Double authentification exigee aux connexions par mot de passe (ADR-0056). Faux par defaut sur l'objet, comme <see cref="Tls"/> (tests, hotes embarques) ; « radio-server run »
    /// l'active sauf RADIO_TOTP=off.
    /// </summary>
    bool Totp = false,
    /// <summary>Horloge de la double authentification (tests : l'anti-rejeu ne laisse pas deux connexions dans le meme pas de 30 s) ; null = l'horloge du systeme.</summary>
    Func<DateTime>? TotpClockForTests = null,
    /// <summary>Duree de vie des droits lus d'un compte, dans ce processus ; null : <see cref="AccessService.DefaultTtl"/> (ADR-0059).</summary>
    TimeSpan? AccessCacheTtl = null,
    /// <summary>Periode de revue des droits d'un WebSocket ouvert ; null : 15 s.</summary>
    TimeSpan? AccessSweep = null,
    /// <summary>
    /// Code du telephone redemande sur une session ouverte, a cet intervalle (contrat 1.23, complement ADR-0056 du 2026-11-07) ; null : jamais, comme en 1.20. Eteint par defaut sur l'objet,
    /// comme <see cref="Totp"/> ; « radio-server run » le met a 2 h sauf RADIO_TOTP_REVERIFY. Sans effet quand <see cref="Totp"/> est eteint.
    /// </summary>
    TimeSpan? TotpReverify = null,
    /// <summary>
    /// Duree d'une session « Rester connecté » sans reprise (contrat 1.23) ; null : <see cref="Security.SessionService.DefaultRemember"/> ; <see cref="TimeSpan.Zero"/> : « Rester connecté »
    /// refuse sur ce serveur (RADIO_SESSION_REMEMBER=off).
    /// </summary>
    TimeSpan? SessionRemember = null)
{
    public TimeSpan WsPeriodValue => WsPeriod ?? TimeSpan.FromMilliseconds(250);
    public TimeSpan AccessSweepValue => AccessSweep ?? TimeSpan.FromSeconds(15);
}

/// <summary>
/// Tout ce dont l'API a besoin pour repondre : fabrique de base, stations a l'antenne dans ce processus (<see cref="Hosting"/> : une seule,
/// plusieurs, ou aucune en mode « donnees seules »), racine des VT.
/// </summary>
public sealed class ApiContext
{
    private readonly StationRuntime? _runtime;
    private Hosting.IStationHosting? _hosting;

    public required Func<RadioDbContext> Db { get; init; }

    /// <summary>
    /// Station unique tenue par ce processus (mode une station, tests) : raccourci de <see cref="Hosting"/> pour une seule station. En mode
    /// plusieurs stations, null : chaque point d'entree trouve sa station par <see cref="Hosting"/>.
    /// </summary>
    public StationRuntime? Runtime
    {
        get => _hosting is null or global::Radio.Server.Api.Hosting.SingleStationHosting ? Hosting.Runtimes.FirstOrDefault() : null;
        init => _runtime = value;
    }

    /// <summary>Stations dont ce processus fait tourner l'antenne (ADR-0049) ; par defaut <see cref="Runtime"/> seule (ou aucune).</summary>
    public Hosting.IStationHosting Hosting
    {
        get => _hosting ??= new global::Radio.Server.Api.Hosting.SingleStationHosting(_runtime);
        init => _hosting = value;
    }

    /// <summary>Tests : un scan lance depuis l'administration attend ceci avant de commencer (pour voir la page pendant qu'il tourne).</summary>
    internal Func<CancellationToken, Task>? BeforeScanForTests { get; init; }

    /// <summary>Icecast maison (RADIO_ICECAST_*, ADR-0049) : adresse publique du flux des stations ; null = inconnu.</summary>
    public Radio.Server.Core.Encoders.HouseIcecastOptions? Icecast { get; init; }
    /// <summary>Stations couvertes par le flux de secours (RADIO_SECOURS_STATIONS, ADR-0051) : le serveur avertit quand l'une d'elles n'a plus de sortie locale active. Aucune par defaut : rien n'en parle.</summary>
    public Radio.Server.Core.Secours.SecoursCoverage SecoursCoverage { get; init; } = Radio.Server.Core.Secours.SecoursCoverage.None;
    private Radio.Server.Core.Secours.SecoursWatch? _secours;
    public Radio.Server.Core.Secours.SecoursWatch Secours => _secours ??= new(Db, SecoursCoverage, Icecast);
    public required string VoiceTrackRoot { get; init; }
    /// <summary>Analyseur audio (ffmpeg) pour la forme d'onde a la demande de l'editeur de cue ; null = seulement ce que le scan a calcule.</summary>
    public Radio.Audio.Analysis.AudioAnalyzer? Analyzer { get; init; }
    public required string ServerVersion { get; init; }
    /// <summary>
    /// Dossier du flux de mise a jour du client Windows (Velopack, ADR-0037 : releases.win.json, RELEASES, paquets .nupkg, Setup.exe),
    /// servi tel quel sous /updates/ sans jeton ni contrat ; null = pas de flux.
    /// </summary>
    public string? UpdatesRoot { get; init; }

    /// <summary>Reprise des versions du poste depuis une source (ADR-0055) ; null = le dossier du flux se remplit a la main.</summary>
    public Radio.Server.Core.Updates.PosteFeedMirror? PosteFeed { get; init; }
    /// <summary>
    /// Mediatheque montee (RADIO_MEDIA_ROOT, ex. /srv/audio) : l'administration web n'accepte de racine de scan que dessous (ADR-0044) ;
    /// null = ajout de racine reserve a la ligne de commande.
    /// </summary>
    public string? MediaRoot { get; init; }
    /// <summary>
    /// Adresse de l'interface Stereo Tool publiee par l'ingress d'administration (RADIO_STEREOTOOL_UI_URL, chart : stereoToolIngress), affichee
    /// par l'administration web en plus du mandataire de l'API ; null = pas d'ingress dedie.
    /// </summary>
    public string? StereoToolUiUrl { get; init; }
    /// <summary>Alertes Discord de ce processus (ADR-0053) ; null quand il ne fait pas tourner d'antenne (ou --no-alerts) : la page se regle quand meme, le serveur d'antenne relit la base.</summary>
    public Radio.Server.Core.Alerts.AlertHub? Alerts { get; init; }
    /// <summary>Client du bouton « Envoyer un test » ; par defaut celui du processus. Injectable : c'est par la que les tests parlent a un faux Discord.</summary>
    public Radio.Server.Core.Alerts.DiscordWebhookClient? AlertClient { get; init; }
    /// <summary>Stockage S3 des piges de ce processus (ADR-0057) ; null quand il ne fait pas tourner d'antenne (ou --no-aircheck-s3) : la page se regle quand meme, le serveur d'antenne relit la base.</summary>
    public Radio.Server.Core.Airchecks.AircheckArchiveService? AircheckArchive { get; init; }
    /// <summary>Chiffrement des secrets gardes en base (RADIO_SECRETS_KEY ou secrets.key, ADR-0057) ; null : aucun secret de ce genre ne peut etre enregistre, la page le dit.</summary>
    public Radio.Server.Core.Security.ServerSecretBox? Secrets { get; init; }
    public DateTime StartedUtc { get; } = DateTime.UtcNow;
    private volatile bool _stopping;
    /// <summary>Arret en cours (ADR-0042) : /healthz/ready repond 503 pour que le repartiteur cesse d'envoyer des postes vers ce processus.</summary>
    public bool IsStopping { get => _stopping; set => _stopping = value; }
}
