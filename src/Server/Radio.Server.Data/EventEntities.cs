using System.ComponentModel.DataAnnotations;

namespace Radio.Server.Data;

/// <summary>Evenement horodate d'une station (event scheduler). Planification en colonnes, actions en XML (Radio.Automation.Actions.ActionList).</summary>
public sealed class EventRow
{
    public long Id { get; set; }
    public int StationId { get; set; }
    [MaxLength(128)] public string Name { get; set; } = "";
    public bool IsEnabled { get; set; } = true;
    /// <summary>Radio.Contracts.ScheduleKind : 0 Once, 1 Daily, 2 Weekly.</summary>
    public int ScheduleKind { get; set; }
    public DateTime? OnceLocal { get; set; }
    public int DaysMask { get; set; }
    public int HoursMask { get; set; }
    [MaxLength(256)] public string Minutes { get; set; } = "0";
    public int Second { get; set; }
    public DateOnly? FromDate { get; set; }
    public DateOnly? ToDate { get; set; }
    public int LeadSeconds { get; set; }
    public string ActionsXml { get; set; } = "<ActionList version=\"1\" />";
    public DateTime? LastFiredUtc { get; set; }
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;
    [MaxLength(128)] public string? UpdatedBy { get; set; }
}

/// <summary>Liaison declencheur -> actions (Radio.Contracts.TriggerKind).</summary>
public sealed class TriggerBindingRow
{
    public long Id { get; set; }
    public int StationId { get; set; }
    public int Kind { get; set; }
    [MaxLength(128)] public string Key { get; set; } = "*";
    [MaxLength(128)] public string? Name { get; set; }
    public bool IsEnabled { get; set; } = true;
    public string ActionsXml { get; set; } = "<ActionList version=\"1\" />";
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;
}

/// <summary>Liste d'actions nommee (RunList).</summary>
public sealed class ActionListRow
{
    public long Id { get; set; }
    public int StationId { get; set; }
    [MaxLength(128)] public string Name { get; set; } = "";
    public string Xml { get; set; } = "<ActionList version=\"1\" />";
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;
}
