namespace Radio.Contracts;

/// <summary>Etat de la detection de silence sur un bus.</summary>
public sealed record SilenceStateDto(bool IsSilent, DateTime? SilentSinceUtc, double LevelDbfs, double ThresholdDbfs, int TriggerSeconds, int Episodes);

/// <summary>Un controle de sante nomme : OK, degrade (l'antenne tourne mais quelque chose cloche) ou en panne.</summary>
public enum HealthStatus { Ok = 0, Degraded = 1, Failed = 2 }

public sealed record HealthCheckDto(string Name, HealthStatus Status, string Message, DateTime CheckedAtUtc);

/// <summary>Rapport de sante global (watchdog, API, barre d'etat).</summary>
public sealed record HealthReportDto(HealthStatus Status, DateTime AtUtc, IReadOnlyList<HealthCheckDto> Checks, TimeSpan Uptime)
{
    public bool IsHealthy => Status != HealthStatus.Failed;
}

/// <summary>
/// Etat de l'enregistreur d'antenne (audio logger). Restarts (contrat 1.8) : relances de l'enregistrement par le chien de garde ; StalledSeconds
/// (contrat 1.8) : le fichier de l'heure n'avance plus depuis tant de secondes, null quand il avance (complement ADR-0013 du 2026-10-08).
/// </summary>
public sealed record AudioLoggerStatusDto(bool IsRecording, string? CurrentFile, DateTime? CurrentFileStartedUtc, long BytesWritten, int FilesKept, long FreeDiskBytes, string? LastError,
    int Restarts = 0, double? StalledSeconds = null);

/// <summary>Format d'export du journal de diffusion.</summary>
public enum AsRunExportFormat
{
    /// <summary>CSV generique point-virgule, UTF-8 avec BOM (Excel FR).</summary>
    Csv = 0,
    /// <summary>XML du produit (schema documente dans docs/reporting.md).</summary>
    Xml = 1,
    /// <summary>Relevé SACEM (France) : colonnes date, heure, titre, interprete, auteur, compositeur, editeur, duree, ISRC, label.</summary>
    Sacem = 2,
    /// <summary>Playlist SABAM (Belgique) : memes donnees, entetes et ordre attendus par la SABAM.</summary>
    Sabam = 3,
    /// <summary>Relevé SUISA (Suisse).</summary>
    Suisa = 4,
}

/// <summary>Une ligne de journal de diffusion enrichie de la mediatheque (droits d'auteur).</summary>
public sealed record AsRunReportLineDto(
    DateTime StartedAtUtc,
    DateTime StartedAtLocal,
    ItemKind Kind,
    string Title,
    string Artist,
    string? Author,
    string? Composer,
    string? Publisher,
    string? Label,
    string? Isrc,
    int PlayedMs,
    int DurationMs,
    string Source,
    string? Note,
    int? ListenersStart = null,
    int? ListenersEnd = null);

/// <summary>Resume d'une periode : temps de musique, nombre de titres, repartition par type, titres les plus diffuses.</summary>
public sealed record ReportSummaryDto(
    DateTime FromUtc,
    DateTime ToUtc,
    int Entries,
    int MusicEntries,
    long MusicMs,
    long TotalMs,
    IReadOnlyDictionary<ItemKind, int> ByKind,
    IReadOnlyList<(string Artist, string Title, int Plays)> TopTitles,
    IReadOnlyList<(string Artist, int Plays)> TopArtists,
    int MissingRightsData);
