using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

/// <summary>
/// Resout l'horloge d'une heure donnee pour une liste de log : exception de date pour l'heure precise, sinon exception
/// pour la journee, sinon la case de grille dont la rotation s'applique a la date (la plus specifique gagne : mensuelle,
/// puis cycle de semaines, puis « default »). Les heures sont parcourues en UTC et converties dans le fuseau de la
/// station : le jour du changement d'heure compte naturellement 23 ou 25 heures.
/// </summary>
public sealed class GridResolver
{
    private readonly TimeZoneInfo _tz;
    private readonly Dictionary<(int Day, int Hour), List<(string Rotation, int ClockId, int? TemplateId, int Specificity)>> _grid = new();
    private readonly Dictionary<(DateOnly Date, int Hour), (int ClockId, int? TemplateId, string? Note)> _hourExceptions = new();
    private readonly Dictionary<DateOnly, (int ClockId, int? TemplateId, string? Note)> _dayExceptions = new();

    /// <summary>Grille et exceptions d'une seule liste (filtrer par LogListId avant l'appel).</summary>
    public GridResolver(TimeZoneInfo tz, IEnumerable<GridAssignment> grid, IEnumerable<GridException> exceptions)
    {
        _tz = tz;
        foreach (var g in grid)
        {
            string rot = string.IsNullOrEmpty(g.Rotation) ? GridRotation.Default : g.Rotation;
            if (!_grid.TryGetValue((g.DayOfWeek, g.Hour), out var list)) _grid[(g.DayOfWeek, g.Hour)] = list = new();
            list.RemoveAll(x => string.Equals(x.Rotation, rot, StringComparison.OrdinalIgnoreCase));
            list.Add((rot, g.ClockId, g.MusicTemplateId, GridRotation.Specificity(rot)));
        }
        foreach (var list in _grid.Values) list.Sort((a, b) => b.Specificity.CompareTo(a.Specificity));
        foreach (var e in exceptions)
        {
            if (e.Hour is { } h) _hourExceptions[(e.Date, h)] = (e.ClockId, e.MusicTemplateId, e.Note);
            else _dayExceptions[e.Date] = (e.ClockId, e.MusicTemplateId, e.Note);
        }
    }

    public TimeZoneInfo TimeZone => _tz;

    public DateTime ToLocal(DateTime utc) => TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), _tz);

    /// <summary>Identifiant d'horloge pour l'heure UTC donnee, ou null (trou de grille).</summary>
    public int? Resolve(DateTime hourStartUtc, out DateTime local) => Resolve(hourStartUtc, out local, out _);

    /// <summary>Comme Resolve, avec la note de l'exception de date appliquee (null si la grille a repondu).</summary>
    public int? Resolve(DateTime hourStartUtc, out DateTime local, out string? exceptionNote) => ResolveBoth(hourStartUtc, out local, out exceptionNote).ClockId;

    /// <summary>Horloge et sequence musicale de l'heure : l'exception d'heure, puis de journee, puis la case de grille (meme priorite pour les deux).</summary>
    public (int? ClockId, int? MusicTemplateId) ResolveBoth(DateTime hourStartUtc, out DateTime local, out string? exceptionNote)
    {
        local = ToLocal(hourStartUtc);
        exceptionNote = null;
        var date = DateOnly.FromDateTime(local);
        if (_hourExceptions.TryGetValue((date, local.Hour), out var hx)) { exceptionNote = hx.Note ?? "exception"; return (hx.ClockId, hx.TemplateId); }
        if (_dayExceptions.TryGetValue(date, out var dx)) { exceptionNote = dx.Note ?? "exception"; return (dx.ClockId, dx.TemplateId); }
        return ResolveGridBoth(date, (int)local.DayOfWeek, local.Hour);
    }

    /// <summary>Case de grille effective pour un jour de semaine et une heure a une date donnee (rotations), sans les exceptions.</summary>
    public int? ResolveGrid(DateOnly date, int dayOfWeek, int hour) => ResolveGridBoth(date, dayOfWeek, hour).ClockId;

    public (int? ClockId, int? MusicTemplateId) ResolveGridBoth(DateOnly date, int dayOfWeek, int hour)
    {
        if (!_grid.TryGetValue((dayOfWeek, hour), out var list)) return (null, null);
        foreach (var (rotation, clockId, templateId, _) in list)
            if (GridRotation.Matches(rotation, date)) return (clockId, templateId);
        return (null, null);
    }

    public static TimeZoneInfo FindTimeZone(string? id)
    {
        if (string.IsNullOrWhiteSpace(id)) return TimeZoneInfo.Utc;
        try { return TimeZoneInfo.FindSystemTimeZoneById(id); }
        catch (Exception) { return TimeZoneInfo.Utc; }
    }

    /// <summary>Debuts d'heure UTC de [from, to[ (from est arrondi a l'heure inferieure).</summary>
    public static IEnumerable<DateTime> HourStarts(DateTime fromUtc, DateTime toUtc)
    {
        var t = FloorHour(fromUtc);
        while (t < toUtc)
        {
            yield return t;
            t = t.AddHours(1);
        }
    }

    public static DateTime FloorHour(DateTime utc) => new(utc.Year, utc.Month, utc.Day, utc.Hour, 0, 0, DateTimeKind.Utc);

    /// <summary>Debut UTC d'une heure locale de la station (heure inexistante au passage a l'heure d'ete : heure suivante ; heure ambigue : premiere occurrence).</summary>
    public static DateTime LocalHourToUtc(DateOnly date, int hour, TimeZoneInfo tz)
    {
        var local = new DateTime(date.Year, date.Month, date.Day, hour, 0, 0, DateTimeKind.Unspecified);
        if (tz.IsInvalidTime(local)) local = local.AddHours(1);
        if (tz.IsAmbiguousTime(local))
        {
            var offsets = tz.GetAmbiguousTimeOffsets(local);
            return DateTime.SpecifyKind(local - offsets.Max(), DateTimeKind.Utc);
        }
        return TimeZoneInfo.ConvertTimeToUtc(local, tz);
    }
}
