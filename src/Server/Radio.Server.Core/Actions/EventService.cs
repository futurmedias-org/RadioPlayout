using System.Globalization;
using System.Xml.Linq;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

namespace Radio.Server.Core.Actions;

/// <summary>Definitions chargees pour le moteur d'une station.</summary>
public sealed record StationActionDefinitions(TimeZoneInfo TimeZone, IReadOnlyList<ScheduledEvent> Events, IReadOnlyList<TriggerBinding> Bindings, IReadOnlyList<ActionList> Lists);

/// <summary>
/// Referentiel des evenements, liaisons et listes d'actions d'une station : CRUD valide (XML et planification
/// verifies avant ecriture), chargement pour le moteur, import / export XML complet.
/// </summary>
public sealed class EventService
{
    public const string ExportRoot = "RadioEvents";
    private readonly Func<RadioDbContext> _db;
    private readonly ILogger _log;

    public EventService(Func<RadioDbContext> db, ILogger? log = null)
    {
        _db = db;
        _log = log ?? NullLogger.Instance;
    }

    // ------------------------------------------------------------------
    // Evenements
    // ------------------------------------------------------------------

    public async Task<EventDto> SaveEventAsync(EventDto dto, string? updatedBy = null, CancellationToken ct = default)
    {
        Validate(dto.ActionsXml, dto.Name);
        var schedule = EventSchedule.From(dto.Schedule);
        schedule.MinuteList();
        if (schedule.Kind == ScheduleKind.Once && schedule.OnceLocal is null) throw new ArgumentException("Un événement unique doit avoir une date et une heure.");
        using var db = _db();
        var row = dto.Id > 0
            ? await db.Events.FirstOrDefaultAsync(e => e.Id == dto.Id && e.StationId == dto.StationId, ct)
            : await db.Events.FirstOrDefaultAsync(e => e.StationId == dto.StationId && e.Name == dto.Name, ct);
        if (row is null) { row = new EventRow { StationId = dto.StationId }; db.Events.Add(row); }
        row.Name = dto.Name; row.IsEnabled = dto.IsEnabled; row.ScheduleKind = (int)schedule.Kind; row.OnceLocal = schedule.OnceLocal; row.DaysMask = schedule.DaysMask;
        row.HoursMask = schedule.HoursMask; row.Minutes = schedule.Minutes; row.Second = schedule.Second; row.FromDate = schedule.FromDate; row.ToDate = schedule.ToDate;
        row.LeadSeconds = schedule.LeadSeconds; row.ActionsXml = ActionList.FromXml(dto.ActionsXml).ToXml(); row.UpdatedAtUtc = DateTime.UtcNow; row.UpdatedBy = updatedBy;
        await db.SaveChangesAsync(ct);
        return ToDto(row, await TimeZoneAsync(db, dto.StationId, ct));
    }

    public async Task<List<EventDto>> GetEventsAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var tz = await TimeZoneAsync(db, stationId, ct);
        return (await db.Events.AsNoTracking().Where(e => e.StationId == stationId).OrderBy(e => e.Name).ToListAsync(ct)).Select(r => ToDto(r, tz)).ToList();
    }

    public async Task<bool> DeleteEventAsync(int stationId, string name, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.Events.FirstOrDefaultAsync(e => e.StationId == stationId && e.Name == name, ct);
        if (row is null) return false;
        db.Events.Remove(row);
        await db.SaveChangesAsync(ct);
        return true;
    }

    public async Task MarkFiredAsync(long eventId, DateTime nominalUtc, CancellationToken ct = default)
    {
        try
        {
            using var db = _db();
            await db.Events.Where(e => e.Id == eventId).ExecuteUpdateAsync(s => s.SetProperty(e => e.LastFiredUtc, nominalUtc), ct);
        }
        catch (Exception ex) { _log.LogWarning("LastFired non enregistre pour l'evenement {Id} : {Error}", eventId, ex.Message); }
    }

    // ------------------------------------------------------------------
    // Liaisons et listes
    // ------------------------------------------------------------------

    public async Task<TriggerBindingDto> SaveBindingAsync(TriggerBindingDto dto, CancellationToken ct = default)
    {
        Validate(dto.ActionsXml, dto.Name ?? dto.Key);
        if (string.IsNullOrWhiteSpace(dto.Key)) throw new ArgumentException("Clé de déclencheur obligatoire (« * » = toutes).");
        using var db = _db();
        var row = dto.Id > 0
            ? await db.TriggerBindings.FirstOrDefaultAsync(b => b.Id == dto.Id && b.StationId == dto.StationId, ct)
            : await db.TriggerBindings.FirstOrDefaultAsync(b => b.StationId == dto.StationId && b.Kind == (int)dto.Kind && b.Key == dto.Key && b.Name == dto.Name, ct);
        if (row is null) { row = new TriggerBindingRow { StationId = dto.StationId }; db.TriggerBindings.Add(row); }
        row.Kind = (int)dto.Kind; row.Key = dto.Key; row.Name = dto.Name; row.IsEnabled = dto.IsEnabled; row.ActionsXml = ActionList.FromXml(dto.ActionsXml).ToXml(); row.UpdatedAtUtc = DateTime.UtcNow;
        await db.SaveChangesAsync(ct);
        return ToDto(row);
    }

    public async Task<List<TriggerBindingDto>> GetBindingsAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        return (await db.TriggerBindings.AsNoTracking().Where(b => b.StationId == stationId).OrderBy(b => b.Kind).ThenBy(b => b.Key).ToListAsync(ct)).Select(ToDto).ToList();
    }

    public async Task<bool> DeleteBindingAsync(int stationId, long id, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.TriggerBindings.FirstOrDefaultAsync(b => b.Id == id && b.StationId == stationId, ct);
        if (row is null) return false;
        db.TriggerBindings.Remove(row);
        await db.SaveChangesAsync(ct);
        return true;
    }

    public async Task<ActionListDto> SaveListAsync(ActionListDto dto, CancellationToken ct = default)
    {
        if (string.IsNullOrWhiteSpace(dto.Name)) throw new ArgumentException("Nom de liste obligatoire.");
        Validate(dto.Xml, dto.Name);
        using var db = _db();
        var row = await db.ActionLists.FirstOrDefaultAsync(l => l.StationId == dto.StationId && l.Name == dto.Name, ct);
        if (row is null) { row = new ActionListRow { StationId = dto.StationId, Name = dto.Name }; db.ActionLists.Add(row); }
        var list = ActionList.FromXml(dto.Xml);
        list.Name = dto.Name;
        row.Xml = list.ToXml();
        row.UpdatedAtUtc = DateTime.UtcNow;
        await db.SaveChangesAsync(ct);
        return new ActionListDto(row.Id, row.StationId, row.Name, row.Xml);
    }

    public async Task<List<ActionListDto>> GetListsAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        return await db.ActionLists.AsNoTracking().Where(l => l.StationId == stationId).OrderBy(l => l.Name).Select(l => new ActionListDto(l.Id, l.StationId, l.Name, l.Xml)).ToListAsync(ct);
    }

    public async Task<bool> DeleteListAsync(int stationId, string name, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.ActionLists.FirstOrDefaultAsync(l => l.StationId == stationId && l.Name == name, ct);
        if (row is null) return false;
        db.ActionLists.Remove(row);
        await db.SaveChangesAsync(ct);
        return true;
    }

    // ------------------------------------------------------------------
    // Chargement pour le moteur
    // ------------------------------------------------------------------

    public async Task<StationActionDefinitions> LoadDefinitionsAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var tz = await TimeZoneAsync(db, stationId, ct);
        var events = (await db.Events.AsNoTracking().Where(e => e.StationId == stationId).ToListAsync(ct)).Select(ToEvent).ToList();
        var bindings = (await db.TriggerBindings.AsNoTracking().Where(b => b.StationId == stationId).ToListAsync(ct)).Select(ToBinding).ToList();
        var lists = (await db.ActionLists.AsNoTracking().Where(l => l.StationId == stationId).ToListAsync(ct)).Select(l => { var a = ActionList.FromXml(l.Xml); a.Name = l.Name; return a; }).ToList();
        return new StationActionDefinitions(tz, events, bindings, lists);
    }

    // ------------------------------------------------------------------
    // Import / export XML
    // ------------------------------------------------------------------

    public async Task<string> ExportXmlAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var station = await db.Stations.AsNoTracking().FirstOrDefaultAsync(s => s.Id == stationId, ct) ?? throw new ArgumentException($"Station #{stationId} inconnue");
        var root = new XElement(ExportRoot, new XAttribute("version", 1), new XAttribute("station", station.Code), new XAttribute("exportedUtc", DateTime.UtcNow.ToString("u", CultureInfo.InvariantCulture)));
        foreach (var e in await db.Events.AsNoTracking().Where(x => x.StationId == stationId).OrderBy(x => x.Name).ToListAsync(ct))
        {
            var el = new XElement("Event", new XAttribute("name", e.Name), new XAttribute("enabled", e.IsEnabled ? "true" : "false"), new XAttribute("kind", ((ScheduleKind)e.ScheduleKind).ToString()));
            if (e.OnceLocal is { } once) el.Add(new XAttribute("once", once.ToString("s", CultureInfo.InvariantCulture)));
            if (e.DaysMask != 0) el.Add(new XAttribute("days", e.DaysMask));
            if (e.HoursMask != 0) el.Add(new XAttribute("hours", e.HoursMask));
            el.Add(new XAttribute("minutes", e.Minutes));
            if (e.Second != 0) el.Add(new XAttribute("second", e.Second));
            if (e.FromDate is { } f) el.Add(new XAttribute("from", f.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture)));
            if (e.ToDate is { } t) el.Add(new XAttribute("to", t.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture)));
            if (e.LeadSeconds != 0) el.Add(new XAttribute("lead", e.LeadSeconds));
            el.Add(ActionList.FromXml(e.ActionsXml).ToXElement());
            root.Add(el);
        }
        foreach (var b in await db.TriggerBindings.AsNoTracking().Where(x => x.StationId == stationId).OrderBy(x => x.Kind).ThenBy(x => x.Key).ToListAsync(ct))
        {
            var el = new XElement("Binding", new XAttribute("kind", ((TriggerKind)b.Kind).ToString()), new XAttribute("key", b.Key), new XAttribute("enabled", b.IsEnabled ? "true" : "false"));
            if (!string.IsNullOrEmpty(b.Name)) el.Add(new XAttribute("name", b.Name));
            el.Add(ActionList.FromXml(b.ActionsXml).ToXElement());
            root.Add(el);
        }
        foreach (var l in await db.ActionLists.AsNoTracking().Where(x => x.StationId == stationId).OrderBy(x => x.Name).ToListAsync(ct))
        {
            var list = ActionList.FromXml(l.Xml);
            list.Name = l.Name;
            root.Add(new XElement("List", new XAttribute("name", l.Name), list.ToXElement()));
        }
        return new XDocument(new XDeclaration("1.0", "utf-8", null), root).ToString(SaveOptions.None);
    }

    /// <summary>Importe un export complet. replace = true : les definitions existantes de la station sont supprimees d'abord. Tout ou rien.</summary>
    public async Task<(int Events, int Bindings, int Lists)> ImportXmlAsync(int stationId, string xml, bool replace = false, CancellationToken ct = default)
    {
        var root = XDocument.Parse(xml).Root ?? throw new FormatException("Document vide");
        if (root.Name.LocalName != ExportRoot) throw new FormatException($"Racine attendue : {ExportRoot}");
        int version = (int?)root.Attribute("version") ?? 1;
        if (version > 1) throw new FormatException($"Version d'export {version} non prise en charge");

        var events = new List<EventRow>();
        var bindings = new List<TriggerBindingRow>();
        var lists = new List<ActionListRow>();
        foreach (var el in root.Elements())
        {
            var actionsEl = el.Element("ActionList") ?? throw new FormatException($"{el.Name} sans ActionList");
            string actionsXml = ActionList.FromXElement(actionsEl).ToXml();
            switch (el.Name.LocalName)
            {
                case "Event":
                    events.Add(new EventRow
                    {
                        StationId = stationId,
                        Name = (string?)el.Attribute("name") ?? throw new FormatException("Event sans nom"),
                        IsEnabled = ((string?)el.Attribute("enabled") ?? "true") == "true",
                        ScheduleKind = (int)Enum.Parse<ScheduleKind>((string?)el.Attribute("kind") ?? "Daily", true),
                        OnceLocal = (string?)el.Attribute("once") is { } o ? DateTime.Parse(o, CultureInfo.InvariantCulture, DateTimeStyles.None) : null,
                        DaysMask = (int?)el.Attribute("days") ?? 0,
                        HoursMask = (int?)el.Attribute("hours") ?? 0,
                        Minutes = (string?)el.Attribute("minutes") ?? "0",
                        Second = (int?)el.Attribute("second") ?? 0,
                        FromDate = (string?)el.Attribute("from") is { } f ? DateOnly.ParseExact(f, "yyyy-MM-dd", CultureInfo.InvariantCulture) : null,
                        ToDate = (string?)el.Attribute("to") is { } t ? DateOnly.ParseExact(t, "yyyy-MM-dd", CultureInfo.InvariantCulture) : null,
                        LeadSeconds = (int?)el.Attribute("lead") ?? 0,
                        ActionsXml = actionsXml,
                        UpdatedBy = "import",
                    });
                    break;
                case "Binding":
                    bindings.Add(new TriggerBindingRow
                    {
                        StationId = stationId,
                        Kind = (int)Enum.Parse<TriggerKind>((string?)el.Attribute("kind") ?? throw new FormatException("Binding sans kind"), true),
                        Key = (string?)el.Attribute("key") ?? "*",
                        Name = (string?)el.Attribute("name"),
                        IsEnabled = ((string?)el.Attribute("enabled") ?? "true") == "true",
                        ActionsXml = actionsXml,
                    });
                    break;
                case "List":
                    lists.Add(new ActionListRow { StationId = stationId, Name = (string?)el.Attribute("name") ?? throw new FormatException("List sans nom"), Xml = actionsXml });
                    break;
                default:
                    throw new FormatException($"Élément inconnu dans l'export : {el.Name.LocalName}");
            }
        }
        foreach (var e in events) new EventSchedule((ScheduleKind)e.ScheduleKind, e.OnceLocal, e.DaysMask, e.HoursMask, e.Minutes, e.Second, e.FromDate, e.ToDate, e.LeadSeconds).MinuteList();

        using var db = _db();
        // MariaDB : transaction explicite sous la strategie de reprise (EnableRetryOnFailure).
        await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
        {
            await using var tx = await db.Database.BeginTransactionAsync(ct);
            if (replace)
            {
                await db.Events.Where(e => e.StationId == stationId).ExecuteDeleteAsync(ct);
                await db.TriggerBindings.Where(b => b.StationId == stationId).ExecuteDeleteAsync(ct);
                await db.ActionLists.Where(l => l.StationId == stationId).ExecuteDeleteAsync(ct);
            }
            else
            {
                var names = events.Select(e => e.Name).ToList();
                await db.Events.Where(e => e.StationId == stationId && names.Contains(e.Name)).ExecuteDeleteAsync(ct);
                var listNames = lists.Select(l => l.Name).ToList();
                await db.ActionLists.Where(l => l.StationId == stationId && listNames.Contains(l.Name)).ExecuteDeleteAsync(ct);
            }
            db.Events.AddRange(events);
            db.TriggerBindings.AddRange(bindings);
            db.ActionLists.AddRange(lists);
            await db.SaveChangesAsync(ct);
            await tx.CommitAsync(ct);
        });
        return (events.Count, bindings.Count, lists.Count);
    }

    // ------------------------------------------------------------------

    private static void Validate(string xml, string? what)
    {
        try { ActionList.FromXml(xml); }
        catch (Exception ex) when (ex is FormatException or System.Xml.XmlException) { throw new ArgumentException($"Actions de « {what} » invalides : {ex.Message}"); }
    }

    private static async Task<TimeZoneInfo> TimeZoneAsync(RadioDbContext db, int stationId, CancellationToken ct)
        => GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));

    public static ScheduledEvent ToEvent(EventRow r) => new()
    {
        Id = r.Id,
        Name = r.Name,
        IsEnabled = r.IsEnabled,
        Schedule = new EventSchedule((ScheduleKind)r.ScheduleKind, r.OnceLocal, r.DaysMask, r.HoursMask, r.Minutes, r.Second, r.FromDate, r.ToDate, r.LeadSeconds),
        Actions = Parse(r.ActionsXml, r.Name),
    };

    public static TriggerBinding ToBinding(TriggerBindingRow r) => new() { Id = r.Id, Kind = (TriggerKind)r.Kind, Key = r.Key, Name = r.Name, IsEnabled = r.IsEnabled, Actions = Parse(r.ActionsXml, r.Name ?? r.Key) };

    private static ActionList Parse(string xml, string name)
    {
        var list = ActionList.FromXml(xml);
        list.Name ??= name;
        return list;
    }

    public static EventDto ToDto(EventRow r, TimeZoneInfo tz)
    {
        var e = ToEvent(r);
        var next = e.IsEnabled ? e.Schedule.NextNominalUtc(DateTime.UtcNow, tz) : null;
        return new EventDto(r.Id, r.StationId, r.Name, r.IsEnabled, e.Schedule.ToDto(), r.ActionsXml, r.LastFiredUtc, next);
    }

    public static TriggerBindingDto ToDto(TriggerBindingRow r) => new(r.Id, r.StationId, (TriggerKind)r.Kind, r.Key, r.Name, r.IsEnabled, r.ActionsXml);
}
