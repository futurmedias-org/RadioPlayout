namespace Radio.Contracts;

/// <summary>
/// Etat du traitement Stereo Tool integre au serveur (ADR-0041), tel que l'entendent les encodeurs « traité » :
/// <list type="bullet">
/// <item><see cref="Off"/> : traitement integre desactive (les encodeurs prennent le bus tel quel).</item>
/// <item><see cref="Processed"/> : TRAITÉ, la sortie de Stereo Tool part a l'antenne.</item>
/// <item><see cref="Bypass"/> : BYPASS demande par un operateur, le brut (aligne) part a l'antenne, Stereo Tool continue de tourner.</item>
/// <item><see cref="Failsafe"/> : SECOURS BRUT automatique, Stereo Tool absent, arrete, bloque ou desaligne ; il est relance.</item>
/// <item><see cref="Starting"/> : demarrage ou redemarrage voulu (preset, licence) : brut le temps que Stereo Tool soit pret et mesure.</item>
/// </list>
/// </summary>
public enum ProcessingState { Off = 0, Processed = 1, Bypass = 2, Failsafe = 3, Starting = 4 }

/// <summary>Un preset Stereo Tool (.sts) garde par le serveur : nom d'origine, fichier stocke, depot, taille, empreinte SHA-256.</summary>
public sealed record StereoToolStsDto(string Name, string FileName, DateTime UploadedAtUtc, string? UploadedBy, long SizeBytes, string Sha256, bool IsActive);

/// <summary>
/// Etat du traitement Stereo Tool integre (GET S/stereotool, message WebSocket « stereotool »). La licence n'est jamais renvoyee :
/// <see cref="LicenceSuffix"/> = ses quatre derniers caracteres, <see cref="LicenceText"/> = la phrase a afficher.
/// </summary>
public sealed record StereoToolStatusDto(
    bool Enabled,
    ProcessingState State,
    /// <summary>« TRAITÉ », « BYPASS », « SECOURS BRUT », « DÉMARRAGE », « DÉSACTIVÉ ».</summary>
    string StateLabel,
    /// <summary>Phrase d'explication (« Stereo Tool ne répond plus : redémarrage en cours »).</summary>
    string Detail,
    bool BypassRequested,
    bool ProcessRunning,
    bool BinaryFound,
    string? BinaryPath,
    int? WebPort,
    bool UiAvailable,
    double? LatencyMs,
    double OutputDelayMs,
    double? MarginMs,
    int Restarts,
    DateTime? StateSinceUtc,
    string? LastError,
    StereoToolStsDto? ActiveSts,
    bool LicenceRegistered,
    string? LicenceSuffix,
    DateTime? LicenceUpdatedUtc,
    string LicenceText);

/// <summary>Bypass du traitement (POST S/stereotool/bypass) : vrai = brut a l'antenne, Stereo Tool continue de tourner.</summary>
public sealed record StereoToolBypassRequest(bool Bypass);

/// <summary>Licence Stereo Tool (PUT S/stereotool/licence) : ecriture seule, jamais relue.</summary>
public sealed record StereoToolLicenceRequest(string Key);

/// <summary>Resultat du depot d'un preset : le preset garde, les avertissements de la verification (indulgente), la phrase a afficher.</summary>
public sealed record StereoToolStsUploadResultDto(StereoToolStsDto Sts, IReadOnlyList<string> Warnings, string Message);

/// <summary>
/// Ticket a usage unique de l'interface web de Stereo Tool (POST S/stereotool/ui-ticket) : <see cref="Url"/> (relative a la base de l'API)
/// contient le ticket ; ouverte dans le navigateur integre du poste, elle l'echange contre un cookie de session (HttpOnly, Secure, limite au chemin).
/// </summary>
public sealed record StereoToolUiTicketDto(string Url, DateTime ExpiresUtc);

/// <summary>
/// Une sortie de diffusion (Icecast 2 / SHOUTcast) vue du poste (GET S/outputs) : le profil d'encodeur sans son mot de passe
/// (<see cref="PasswordSet"/> dit seulement s'il y en a un), et l'etat du flux quand le serveur le fait tourner.
/// </summary>
public sealed record BroadcastOutputDto(
    long Id,
    string Name,
    bool IsEnabled,
    StreamServerKind ServerKind,
    string Host,
    int Port,
    string Mount,
    string User,
    bool PasswordSet,
    StreamCodec Codec,
    int BitrateKbps,
    int SampleRate,
    int Channels,
    string? StreamName,
    string? Description,
    string? Genre,
    string? Url,
    bool IsPublic,
    MetadataMode MetadataMode,
    int MetadataDelaySeconds,
    string? MetadataMount,
    EncoderSignalSource SignalSource,
    EncoderStatusDto? Status);

/// <summary>
/// Creation ou modification d'une sortie (PUT S/outputs, POST S/outputs/test) : <see cref="Password"/> null = inchange (ou celui de la sortie
/// <see cref="Id"/> pour un test), sinon remplace. Les reglages avances de la ligne de commande (processeur externe, arguments FFmpeg) sont gardes.
/// </summary>
public sealed record BroadcastOutputUpsertDto(
    long Id,
    string Name,
    bool IsEnabled,
    StreamServerKind ServerKind,
    string Host,
    int Port,
    string Mount,
    string User,
    string? Password,
    StreamCodec Codec,
    int BitrateKbps,
    int SampleRate,
    int Channels,
    string? StreamName,
    string? Description,
    string? Genre,
    string? Url,
    bool IsPublic,
    MetadataMode MetadataMode,
    int MetadataDelaySeconds,
    string? MetadataMount,
    EncoderSignalSource SignalSource);

/// <summary>Issue d'un test de connexion a un serveur de diffusion.</summary>
public enum OutputTestOutcome
{
    Ok = 0,
    AuthRefused = 1,
    MountInUse = 2,
    DnsFailure = 3,
    Timeout = 4,
    ConnectionRefused = 5,
    Rejected = 6,
    Unexpected = 7,
    AlreadyStreaming = 8,
    Invalid = 9,
}

/// <summary>Resultat d'un test de connexion : la phrase a afficher (francais), le detail technique, la duree.</summary>
public sealed record OutputTestResultDto(bool Success, OutputTestOutcome Outcome, string Message, string? Detail, int ElapsedMs);
