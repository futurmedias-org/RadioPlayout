namespace Radio.Contracts;

public enum StreamServerKind
{
    /// <summary>Icecast 2 (SOURCE / PUT, authentification Basic, /admin/metadata).</summary>
    Icecast2 = 0,
    /// <summary>SHOUTcast v1 (port + 1, mot de passe puis en-tetes icy-*) et v2 en mode compatible (mot de passe:#id).</summary>
    Shoutcast = 1,
}

/// <summary>
/// Codec du flux. Flac : sans perte, conteneur Ogg, le debit du profil est ignore ; sert a alimenter un traitement externe
/// (Stereo Tool) par un mount Icecast intermediaire, jamais un flux public (ADR-0040).
/// </summary>
public enum StreamCodec { Mp3 = 0, Aac = 1, Opus = 2, Flac = 3 }

public enum EncoderState { Stopped = 0, Connecting = 1, Streaming = 2, Retrying = 3, Failed = 4 }

/// <summary>Quand envoyer le titre au serveur de streaming : jamais, tout de suite, ou apres le delai de mise en memoire tampon.</summary>
public enum MetadataMode { Off = 0, Immediate = 1, Delayed = 2 }

/// <summary>
/// Signal que prend un encodeur quand le traitement Stereo Tool integre est actif (ADR-0041) : traite (sortie de Stereo Tool, ou le brut
/// pendant un bypass ou un secours) ou brut (le bus d'antenne sans traitement, aligne dans le temps). Sans traitement integre, les deux sont le bus.
/// </summary>
public enum EncoderSignalSource { Processed = 0, Dry = 1 }

/// <summary>
/// Profil d'encodeur d'une station. ProcessorCommand : traitement externe en ligne de commande (PCM f32le stdin -> stdout), ex. un traitement en ligne de commande.
/// MetadataMount : point de montage Icecast qui recoit les titres (/admin/metadata) quand ce n'est pas celui que l'encodeur alimente,
/// ex. le mount public /live tenu par un traitement externe alors que l'encodeur lui pousse /live-in en FLAC ; null = le mount alimente.
/// SignalSource (contrat 1.7) : traite ou brut quand Stereo Tool est integre au serveur (ADR-0041) ; traite par defaut.
/// </summary>
public sealed record EncoderProfileDto(
    long Id,
    int StationId,
    string Name,
    bool IsEnabled,
    StreamServerKind ServerKind,
    string Host,
    int Port,
    string Mount,
    string User,
    string Password,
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
    string? ProcessorCommand,
    string? ExtraFfmpegArgs,
    string? MetadataMount = null,
    EncoderSignalSource SignalSource = EncoderSignalSource.Processed);

/// <summary>
/// Etat d'un flux. CurrentKbps (contrat 1.7, facultatif) : debit reellement envoye sur les dernieres secondes. Restarts (contrat 1.8) : relances
/// par le chien de garde (pipeline bloque : nouvel FFmpeg, nouvelle connexion). StalledSeconds (contrat 1.8) : le flux est BLOQUE, aucun octet
/// envoye depuis tant de secondes ; null quand il avance (complement ADR-0013 du 2026-10-08).
/// </summary>
public sealed record EncoderStatusDto(
    string Name,
    EncoderState State,
    string Target,
    string Format,
    DateTime? ConnectedSinceUtc,
    long BytesSent,
    int Reconnects,
    long DroppedBlocks,
    string? LastError,
    string? LastMetadata,
    DateTime? NextRetryUtc,
    double? CurrentKbps = null,
    int Restarts = 0,
    double? StalledSeconds = null);

/// <summary>Titre en cours tel qu'exporte (fichiers now-playing, webhook, metadonnees de flux).</summary>
public sealed record NowPlayingDto(int StationId, string StationCode, DateTime StartedAtUtc, ItemKind Kind, string Title, string Artist, int DurationMs, string Display);
