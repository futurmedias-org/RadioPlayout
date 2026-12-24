using System.ComponentModel.DataAnnotations;

namespace Radio.Server.Data;

/// <summary>
/// Une pige connue du stockage S3 (ADR-0057) : une ligne par station, journee locale et heure. Le bucket fait foi pour ce qui existe, cette table garde ce que le bucket ne dit pas : que la copie
/// a ete verifiee, sur quel fichier local, et ce qu'on a deja efface localement. <see cref="VerifiedAtUtc"/> null : objet vu dans le bucket mais jamais compare au fichier local, ce qui
/// n'autorise aucune suppression. <see cref="MissingSinceUtc"/> non nul : absent du dernier inventaire du bucket (bucket change, objet efface a la main) ; la ligne reste, l'heure n'est plus listee.
/// </summary>
public sealed class AircheckArchiveRow
{
    public long Id { get; set; }
    [MaxLength(32)] public string StationCode { get; set; } = "";
    public DateOnly LocalDate { get; set; }
    public int Hour { get; set; }
    /// <summary>Taille exacte de l'objet : liste, seuil de plausibilite et reutilisation du cache du poste en dependent.</summary>
    public long SizeBytes { get; set; }
    /// <summary>ETag rendu par le service : relu avant d'effacer le fichier local.</summary>
    [MaxLength(128)] public string? ETag { get; set; }
    /// <summary>SHA-256 du fichier local envoye, en hexadecimal ; null tant qu'il n'a pas ete compare.</summary>
    [MaxLength(64)] public string? Sha256 { get; set; }
    /// <summary>Date du fichier local au moment de la verification : un fichier qui a change depuis est a renvoyer. Sert aussi de Last-Modified une fois le fichier efface.</summary>
    public DateTime? SourceLastWriteUtc { get; set; }
    public DateTime? VerifiedAtUtc { get; set; }
    public DateTime? LocalDeletedAtUtc { get; set; }
    public DateTime? MissingSinceUtc { get; set; }
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;
}
