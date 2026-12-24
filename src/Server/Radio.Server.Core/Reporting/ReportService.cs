using System.Globalization;
using System.Text;
using System.Xml.Linq;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

namespace Radio.Server.Core.Reporting;

/// <summary>
/// Journal de diffusion (as-run) enrichi de la mediatheque et exporte pour les societes de droits d'auteur.
/// Les formats SACEM / SABAM / SUISA sont des CSV a colonnes fixes (point-virgule, UTF-8 avec BOM, dates locales de la
/// station) documentes dans docs/reporting.md ; les colonnes manquantes (auteur, compositeur, ISRC) sont laissees vides
/// et comptees dans le resume (MissingRightsData) pour que l'exploitant complete la mediatheque.
/// </summary>
public sealed class ReportService
{
    private readonly Func<RadioDbContext> _db;

    public ReportService(Func<RadioDbContext> db) => _db = db;

    public async Task<(TimeZoneInfo TimeZone, List<AsRunReportLineDto> Lines)> QueryAsync(int stationId, DateTime fromUtc, DateTime toUtc, IReadOnlyCollection<ItemKind>? kinds = null, CancellationToken ct = default)
    {
        using var db = _db();
        var station = await db.Stations.AsNoTracking().FirstOrDefaultAsync(s => s.Id == stationId, ct) ?? throw new ArgumentException($"Station #{stationId} inconnue");
        var tz = GridResolver.FindTimeZone(station.TimeZone);
        var q = from a in db.AsRun.AsNoTracking()
                where a.StationId == stationId && a.StartedAtUtc >= fromUtc && a.StartedAtUtc < toUtc
                join m in db.MediaItems.AsNoTracking() on a.MediaItemId equals m.Id into mm
                from m in mm.DefaultIfEmpty()
                orderby a.StartedAtUtc
                select new { a, m };
        var rows = await q.ToListAsync(ct);
        var lines = rows
            .Where(r => kinds is null || kinds.Contains(r.a.Kind))
            // Element supprime de la mediatheque (complement ADR-0035 du 2026-11-07) : titre et artiste viennent toujours de l'as-run, les droits de la copie
            // faite a la suppression.
            .Select(r => new AsRunReportLineDto(r.a.StartedAtUtc, TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(r.a.StartedAtUtc, DateTimeKind.Utc), tz), r.a.Kind, r.a.Title, r.a.Artist,
                r.m?.Author ?? r.a.Author, r.m?.Composer ?? r.a.Composer, r.m?.Publisher ?? r.a.Publisher, r.m?.Label ?? r.a.Label, r.m?.Isrc ?? r.a.Isrc, r.a.PlayedMs,
                r.m?.DurationMs ?? r.a.ItemDurationMs ?? r.a.PlayedMs, r.a.Source, r.a.Note, r.a.ListenersStart, r.a.ListenersEnd))
            .ToList();
        return (tz, lines);
    }

    public async Task<ReportSummaryDto> SummaryAsync(int stationId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default)
    {
        var (_, lines) = await QueryAsync(stationId, fromUtc, toUtc, null, ct);
        var music = lines.Where(l => l.Kind == ItemKind.Music).ToList();
        return new ReportSummaryDto(fromUtc, toUtc, lines.Count, music.Count, music.Sum(l => (long)l.PlayedMs), lines.Sum(l => (long)l.PlayedMs),
            lines.GroupBy(l => l.Kind).ToDictionary(g => g.Key, g => g.Count()),
            music.GroupBy(l => (l.Artist, l.Title)).Select(g => (g.Key.Artist, g.Key.Title, g.Count())).OrderByDescending(t => t.Item3).ThenBy(t => t.Artist).Take(20).ToList(),
            music.GroupBy(l => l.Artist).Select(g => (g.Key, g.Count())).OrderByDescending(t => t.Item2).ThenBy(t => t.Key).Take(20).ToList(),
            music.Count(l => string.IsNullOrEmpty(l.Author) || string.IsNullOrEmpty(l.Composer) || string.IsNullOrEmpty(l.Isrc)));
    }

    public async Task<string> ExportAsync(int stationId, DateTime fromUtc, DateTime toUtc, AsRunExportFormat format, string stationCode, CancellationToken ct = default)
    {
        // Les releves de droits ne portent que la musique ; le CSV et le XML generiques portent tout.
        var kinds = format is AsRunExportFormat.Sacem or AsRunExportFormat.Sabam or AsRunExportFormat.Suisa ? new[] { ItemKind.Music } : null;
        var (tz, lines) = await QueryAsync(stationId, fromUtc, toUtc, kinds, ct);
        return Export(lines, format, stationCode, fromUtc, toUtc, tz);
    }

    /// <summary>Rendu pur (testable sans base).</summary>
    public static string Export(IReadOnlyList<AsRunReportLineDto> lines, AsRunExportFormat format, string stationCode, DateTime fromUtc, DateTime toUtc, TimeZoneInfo tz) => format switch
    {
        AsRunExportFormat.Xml => Xml(lines, stationCode, fromUtc, toUtc, tz),
        AsRunExportFormat.Sacem => Csv(lines, new[] { "Date", "Heure", "Titre", "Interprete", "Auteur", "Compositeur", "Editeur", "Duree", "ISRC", "Label" },
            l => new[] { l.StartedAtLocal.ToString("dd/MM/yyyy", Inv), l.StartedAtLocal.ToString("HH:mm:ss", Inv), l.Title, l.Artist, l.Author ?? "", l.Composer ?? "", l.Publisher ?? "", Hms(l.PlayedMs), l.Isrc ?? "", l.Label ?? "" }),
        AsRunExportFormat.Sabam => Csv(lines, new[] { "Datum/Date", "Uur/Heure", "Titel/Titre", "Uitvoerder/Interprete", "Auteur", "Componist/Compositeur", "Uitgever/Editeur", "Duur/Duree (s)", "ISRC", "Label", "Radio" },
            l => new[] { l.StartedAtLocal.ToString("yyyy-MM-dd", Inv), l.StartedAtLocal.ToString("HH:mm:ss", Inv), l.Title, l.Artist, l.Author ?? "", l.Composer ?? "", l.Publisher ?? "", ((l.PlayedMs + 500) / 1000).ToString(Inv), l.Isrc ?? "", l.Label ?? "", stationCode }),
        AsRunExportFormat.Suisa => Csv(lines, new[] { "Sendedatum", "Sendezeit", "Titel", "Interpret", "Autor", "Komponist", "Verlag", "Dauer", "ISRC", "Label", "Sender" },
            l => new[] { l.StartedAtLocal.ToString("dd.MM.yyyy", Inv), l.StartedAtLocal.ToString("HH:mm:ss", Inv), l.Title, l.Artist, l.Author ?? "", l.Composer ?? "", l.Publisher ?? "", Hms(l.PlayedMs), l.Isrc ?? "", l.Label ?? "", stationCode }),
        _ => Csv(lines, new[] { "DebutUTC", "DebutLocal", "Type", "Titre", "Artiste", "Auteur", "Compositeur", "Editeur", "Label", "ISRC", "DureeJouee", "DureeElement", "Source", "Note", "AuditeursDebut", "AuditeursFin" },
            l => new[] { l.StartedAtUtc.ToString("yyyy-MM-dd HH:mm:ss", Inv), l.StartedAtLocal.ToString("yyyy-MM-dd HH:mm:ss", Inv), l.Kind.ToString(), l.Title, l.Artist, l.Author ?? "", l.Composer ?? "", l.Publisher ?? "", l.Label ?? "", l.Isrc ?? "", Hms(l.PlayedMs), Hms(l.DurationMs), l.Source, l.Note ?? "", l.ListenersStart?.ToString(Inv) ?? "", l.ListenersEnd?.ToString(Inv) ?? "" }),
    };

    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    public static string Hms(int ms)
    {
        var t = TimeSpan.FromMilliseconds(Math.Max(0, ms));
        return $"{(int)t.TotalHours:00}:{t.Minutes:00}:{t.Seconds:00}";
    }

    private static string Csv(IEnumerable<AsRunReportLineDto> lines, string[] header, Func<AsRunReportLineDto, string[]> row)
    {
        var sb = new StringBuilder();
        sb.Append('﻿'); // BOM : Excel FR ouvre l'UTF-8 correctement
        sb.Append(string.Join(';', header)).Append("\r\n");
        foreach (var l in lines) sb.Append(string.Join(';', row(l).Select(Quote))).Append("\r\n");
        return sb.ToString();
    }

    private static string Quote(string s)
    {
        if (s.IndexOfAny(new[] { ';', '"', '\n', '\r' }) < 0) return s;
        return "\"" + s.Replace("\"", "\"\"") + "\"";
    }

    private static string Xml(IEnumerable<AsRunReportLineDto> lines, string stationCode, DateTime fromUtc, DateTime toUtc, TimeZoneInfo tz)
    {
        var root = new XElement("asrun", new XAttribute("version", 1), new XAttribute("station", stationCode), new XAttribute("fromUtc", fromUtc.ToString("u", Inv)), new XAttribute("toUtc", toUtc.ToString("u", Inv)), new XAttribute("timeZone", tz.Id));
        foreach (var l in lines)
        {
            var e = new XElement("entry", new XAttribute("startedUtc", l.StartedAtUtc.ToString("u", Inv)), new XAttribute("startedLocal", l.StartedAtLocal.ToString("s", Inv)), new XAttribute("kind", l.Kind.ToString()),
                new XElement("title", l.Title), new XElement("artist", l.Artist));
            if (l.Author is not null) e.Add(new XElement("author", l.Author));
            if (l.Composer is not null) e.Add(new XElement("composer", l.Composer));
            if (l.Publisher is not null) e.Add(new XElement("publisher", l.Publisher));
            if (l.Label is not null) e.Add(new XElement("label", l.Label));
            if (l.Isrc is not null) e.Add(new XElement("isrc", l.Isrc));
            e.Add(new XElement("playedMs", l.PlayedMs), new XElement("durationMs", l.DurationMs), new XElement("source", l.Source));
            if (l.Note is not null) e.Add(new XElement("note", l.Note));
            if (l.ListenersStart is { } ls) e.Add(new XElement("listenersStart", ls));
            if (l.ListenersEnd is { } le) e.Add(new XElement("listenersEnd", le));
            root.Add(e);
        }
        return new XDocument(new XDeclaration("1.0", "utf-8", null), root).ToString(SaveOptions.None);
    }

    /// <summary>Nom de fichier conventionnel : &lt;station&gt;-&lt;format&gt;-&lt;aaaammjj&gt;-&lt;aaaammjj&gt;.csv|xml</summary>
    public static string FileNameFor(string stationCode, AsRunExportFormat format, DateTime fromLocal, DateTime toLocal)
        => $"{stationCode}-{format.ToString().ToLowerInvariant()}-{fromLocal:yyyyMMdd}-{toLocal.AddSeconds(-1):yyyyMMdd}.{(format == AsRunExportFormat.Xml ? "xml" : "csv")}";
}
