using System.ComponentModel.DataAnnotations;

namespace Radio.Server.Data;

/// <summary>Gravite d'un evenement d'alerte (ADR-0053) : un webhook ne recoit que ce qui atteint sa gravite minimale.</summary>
public enum AlertSeverity { Info = 0, Warning = 1, Critical = 2 }

/// <summary>
/// Webhook Discord des alertes (ADR-0053), regle depuis l'administration web. <see cref="Url"/> est un secret : quiconque la connait ecrit dans le
/// salon ; elle ne sort d'ici que vers Discord, jamais vers une page, un journal ou l'audit.
/// </summary>
public sealed class AlertWebhookRow
{
    public int Id { get; set; }
    [MaxLength(128)] public string Name { get; set; } = "";
    [MaxLength(512)] public string Url { get; set; } = "";
    public bool IsEnabled { get; set; } = true;
    /// <summary>Codes des stations concernees, separes par des virgules ; vide = toutes, y compris celles creees plus tard.</summary>
    [MaxLength(2048)] public string Stations { get; set; } = "";
    /// <summary>Cles des evenements choisis (catalogue <c>AlertEvents</c>), separees par des virgules.</summary>
    [MaxLength(2048)] public string Events { get; set; } = "";
    public AlertSeverity MinSeverity { get; set; } = AlertSeverity.Info;
    /// <summary>Delai de regroupement par (station, evenement), en secondes.</summary>
    public int GroupSeconds { get; set; } = 300;
    public DateTime CreatedAtUtc { get; set; } = DateTime.UtcNow;
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;
}
