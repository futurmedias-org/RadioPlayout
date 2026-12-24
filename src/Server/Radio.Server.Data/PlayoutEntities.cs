using System.ComponentModel.DataAnnotations;
using System.ComponentModel.DataAnnotations.Schema;
using Radio.Contracts;

namespace Radio.Server.Data;

/// <summary>Ligne de la playlist (log) d'une station. L'identifiant est celui de la playlist en memoire (pas d'auto-increment) : propre a la station, la cle est (station, identifiant).</summary>
public sealed class PlaylistEntryRow : IVoiceOverlayColumns
{
    [DatabaseGenerated(DatabaseGeneratedOption.None)]
    public long Id { get; set; }
    public int StationId { get; set; }
    public int Sequence { get; set; }
    public long? MediaItemId { get; set; }
    public ItemKind Kind { get; set; }
    [MaxLength(256)] public string Title { get; set; } = "";
    [MaxLength(256)] public string Artist { get; set; } = "";
    [MaxLength(1024)] public string FilePath { get; set; } = "";
    public int DurationMs { get; set; }
    public int CueInMs { get; set; }
    public int? CueOutMs { get; set; }
    public int? SegueMs { get; set; }
    public int? IntroEndMs { get; set; }
    public int? OutroStartMs { get; set; }
    public int FadeOutMs { get; set; } = 3000;
    public float GainDb { get; set; }
    /// <summary>0 Normal, 1 Hard, 2 Soft (Radio.Automation.EntryTiming).</summary>
    public int Timing { get; set; }
    public DateTime? FixedTimeUtc { get; set; }
    /// <summary>0 Queued, 1 Loaded, 2 Playing, 3 Played, 4 Skipped, 5 Error (Radio.Automation.EntryStatus).</summary>
    public int Status { get; set; }
    public DateTime? ScheduledAtUtc { get; set; }
    public DateTime? StartedAtUtc { get; set; }
    public DateTime? EndedAtUtc { get; set; }
    [MaxLength(256)] public string? Note { get; set; }
    /// <summary>0 autre, 1 log, 2 insertion a la main, 3 bouche-trou (Radio.Automation.EntryOrigin).</summary>
    public int Origin { get; set; }
    /// <summary>Debut (UTC) de l'heure de log principale dont vient la ligne ; null hors log.</summary>
    public DateTime? LogHourUtc { get; set; }
    /// <summary>Nom de l'ecran (liste separee) auquel la ligne appartient, « Écran pub H15 » ; null hors ecran (complement ADR-0011 du 2026-09-30).</summary>
    [MaxLength(128)] public string? Screen { get; set; }
    /// <summary>
    /// Reprise apres redemarrage (complement ADR-0008 du 2026-10-03) : instant UTC ou le cue-in de la ligne a l'antenne aurait ete entendu
    /// (position = maintenant - ancre), ecrit a chaque transition ; null hors antenne ou ligne ecrite par un serveur plus ancien (repli : StartedAtUtc).
    /// </summary>
    public DateTime? AirAnchorUtc { get; set; }
    /// <summary>Instant de l'arret propre du serveur pendant que la ligne etait a l'antenne ; null sinon (arret brutal : bail du verrou).</summary>
    public DateTime? AirStoppedAtUtc { get; set; }
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;

    // Voix posee pendant la ligne et baisse sous la voix d'une ligne VT (complement ADR-0014 du 2026-10-01) : voir IVoiceOverlayColumns.
    public long? OverlayMediaItemId { get; set; }
    [MaxLength(1024)] public string? OverlayFilePath { get; set; }
    [MaxLength(256)] public string? OverlayTitle { get; set; }
    public int OverlayDurationMs { get; set; }
    public int OverlayCueInMs { get; set; }
    public int OverlayCueOutMs { get; set; }
    public int OverlayOffsetMs { get; set; }
    public float OverlayDuckDb { get; set; }
    public int OverlayDuckDownMs { get; set; }
    public int OverlayDuckUpMs { get; set; }
    public float OverlayGainDb { get; set; }
    public float? DuckDb { get; set; }
    public int? DuckDownMs { get; set; }
    public int? DuckUpMs { get; set; }
}

/// <summary>Verrou de diffusion par station : un seul detenteur, bail renouvele par heartbeat.</summary>
public sealed class AirLock
{
    public int StationId { get; set; }
    /// <summary>0 aucun, 1 serveur, 2 client (Radio.Contracts.LockHolderKind).</summary>
    public int HolderKind { get; set; }
    [MaxLength(128)] public string? HolderId { get; set; }
    [MaxLength(128)] public string? HolderName { get; set; }
    public Guid Token { get; set; }
    public DateTime? AcquiredAtUtc { get; set; }
    public DateTime? LeaseUntilUtc { get; set; }
    public bool Forced { get; set; }
    /// <summary>Jeton de concurrence incremente a chaque ecriture (portable MariaDB / SQLite).</summary>
    [ConcurrencyCheck] public long RowVersion { get; set; }
}

/// <summary>Journal d'antenne (as-run). ClientKey deduplique les envois differes des clients.</summary>
public sealed class AsRunEntry
{
    public long Id { get; set; }
    public int StationId { get; set; }
    public long? MediaItemId { get; set; }
    public long? PlaylistEntryId { get; set; }
    public ItemKind Kind { get; set; }
    [MaxLength(256)] public string Title { get; set; } = "";
    [MaxLength(256)] public string Artist { get; set; } = "";
    public DateTime StartedAtUtc { get; set; }
    public DateTime? EndedAtUtc { get; set; }
    public int PlayedMs { get; set; }
    /// <summary>"server" ou "client".</summary>
    [MaxLength(16)] public string Source { get; set; } = "server";
    [MaxLength(128)] public string HolderName { get; set; } = "";
    [MaxLength(160)] public string ClientKey { get; set; } = "";
    [MaxLength(256)] public string? Note { get; set; }
    public DateTime ReceivedAtUtc { get; set; } = DateTime.UtcNow;
    /// <summary>Auditeurs connectes au depart et a la fin de l'element (ADR-0031) ; null = inconnu.</summary>
    public int? ListenersStart { get; set; }
    public int? ListenersEnd { get; set; }

    // Droits et duree de l'element, recopies quand il est supprime de la mediatheque (complement ADR-0035 du 2026-11-07) : les releves SACEM, SABAM et SUISA
    // les gardent apres la suppression. Null tant que la fiche existe : les releves la lisent alors directement.
    [MaxLength(256)] public string? Author { get; set; }
    [MaxLength(256)] public string? Composer { get; set; }
    [MaxLength(128)] public string? Publisher { get; set; }
    [MaxLength(128)] public string? Label { get; set; }
    [MaxLength(16)] public string? Isrc { get; set; }
    public int? ItemDurationMs { get; set; }
}

public sealed class IncidentRow
{
    public long Id { get; set; }
    public int StationId { get; set; }
    public DateTime AtUtc { get; set; }
    [MaxLength(32)] public string Kind { get; set; } = "";
    [MaxLength(1024)] public string Message { get; set; } = "";
    public long? EntryId { get; set; }
    [MaxLength(64)] public string Source { get; set; } = "server";
}

/// <summary>Disposition du cartwall d'une station (JSON versionne, voir Radio.Automation.Cartwall.CartwallLayout).</summary>
public sealed class CartwallLayoutRow
{
    public int StationId { get; set; }
    public string Json { get; set; } = "{}";
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;
    [MaxLength(128)] public string? UpdatedBy { get; set; }
}
