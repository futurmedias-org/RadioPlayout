namespace Radio.Contracts;

public enum LockHolderKind { None = 0, Server = 1, Client = 2 }

/// <summary>Etat du verrou d'antenne d'une station.</summary>
public sealed record AirLockDto(int StationId, LockHolderKind HolderKind, string? HolderId, string? HolderName, DateTime? LeaseUntilUtc, bool Forced)
{
    public bool IsHeldAt(DateTime utc) => HolderKind != LockHolderKind.None && LeaseUntilUtc is { } l && l > utc;
    public static AirLockDto Free(int stationId) => new(stationId, LockHolderKind.None, null, null, null, false);
}

public sealed record HeartbeatRequest(int StationId, string ClientId, string ClientName, bool HoldsAir, Guid? LockToken, int ContractMajor);

public sealed record HeartbeatResponse(bool Accepted, DateTime ServerUtc, AirLockDto Lock, bool LeaseRenewed, string? Message);

public sealed record LockResult(bool Granted, AirLockDto Lock, Guid? Token, string? Message);

/// <summary>Ligne d'as-run. ClientKey est unique par station (deduplication des envois differes).</summary>
public sealed record AsRunDto(
    string ClientKey,
    long? MediaItemId,
    long? PlaylistEntryId,
    ItemKind Kind,
    string Title,
    string Artist,
    DateTime StartedAtUtc,
    DateTime? EndedAtUtc,
    int PlayedMs,
    string Source,
    string HolderName,
    string? Note,
    /// <summary>Auditeurs connectes au depart et a la fin de l'element (ADR-0031) ; null = inconnu.</summary>
    int? ListenersStart = null,
    int? ListenersEnd = null);

public sealed record IncidentDto(DateTime AtUtc, string Kind, string Message, long? EntryId, string Source);

/// <summary>
/// Ligne de playlist telle qu'echangee. Timing : 0 Normal, 1 Hard, 2 Soft. Status : 0 Queued .. 5 Error.
/// Contrat 1.4 (ajouts compatibles) : Origin (0 autre, 1 log, 2 insertion a la main, 3 bouche-trou) et LogHourUtc (heure de log d'origine).
/// Contrat 1.5 : Screen, nom de l'ecran (liste separee) auquel la ligne appartient (« Écran pub H15 ») ; le poste groupe ses lignes sous un
/// en-tete. Absent (serveur plus ancien) : lignes affichees sans groupe.
/// Contrat 1.6 (complement ADR-0014 du 2026-10-01) : Overlay, voix posee pendant la ligne (aucun temps d'antenne) ; Duck, baisse de ce
/// qui joue sous la voix d'une ligne voice track. Absents : rien de pose.
/// </summary>
public sealed record PlaylistEntryDto(
    long Id,
    long? MediaItemId,
    ItemKind Kind,
    string Title,
    string Artist,
    string FilePath,
    int DurationMs,
    CuePointsDto Cues,
    int Timing,
    DateTime? FixedTimeUtc,
    int FadeOutMs,
    int Status,
    DateTime? ScheduledAtUtc,
    DateTime? StartedAtUtc,
    DateTime? EndedAtUtc,
    string? Note,
    int Origin = 0,
    DateTime? LogHourUtc = null,
    string? Screen = null,
    VoiceOverlayDto? Overlay = null,
    VoiceDuckDto? Duck = null);

/// <summary>Etat d'antenne d'une station vu par un client. Mode : 0 Auto, 1 Assist, 2 Live.</summary>
public sealed record StationStateDto(
    int StationId,
    string StationCode,
    DateTime ServerUtc,
    AirLockDto Lock,
    int Mode,
    bool ServerOnAir,
    IReadOnlyList<PlaylistEntryDto> Playlist,
    long? CurrentEntryId,
    int CurrentRemainingMs,
    int CurrentPositionMs,
    int OffsetMs,
    IReadOnlyList<string> Conflicts,
    /// <summary>Antenne en pause (players figes) ; ajout compatible du contrat 1.0.</summary>
    bool IsPaused = false);

/// <summary>Niveaux pousses sur le WebSocket (10 Hz) : bus antenne (crete et RMS par canal) et player a l'antenne (crete), en dBFS ; -200 = silence.</summary>
public sealed record LevelsDto(double PeakLeft, double PeakRight, double RmsLeft, double RmsRight, double CurrentLeft, double CurrentRight, bool IsPaused)
{
    public const double Floor = -200;
    public static double Clamp(double db) => double.IsFinite(db) ? Math.Max(Floor, db) : Floor;
}
