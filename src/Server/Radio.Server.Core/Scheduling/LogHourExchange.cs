using System.Globalization;
using System.Text;
using System.Xml.Linq;
using Radio.Automation;
using Radio.Contracts;

namespace Radio.Server.Core.Scheduling;

/// <summary>Ligne lue d'un fichier importe ; les heures fixes sont relatives au debut de l'heure cible (portable d'un jour a l'autre).</summary>
public sealed record ImportedEntry(long? MediaItemId, ItemKind Kind, string Title, string Artist, string FilePath, int DurationMs, EntryTiming Timing, int OffsetMs, string? SourceLabel);

/// <summary>
/// Import / export d'une heure de log. XML Radio (version 1, reimportable sans perte utile) et M3U etendu (chemins et titres,
/// pour echanger avec un autre logiciel). Pur : aucune base.
/// </summary>
public static class LogHourExchange
{
    public const int XmlVersion = 1;

    public static string Export(LogHourDto hour, string format)
        => format.Equals("m3u", StringComparison.OrdinalIgnoreCase) ? ToM3u(hour)
         : format.Equals("xml", StringComparison.OrdinalIgnoreCase) ? ToXml(hour)
         : throw new ArgumentException($"Format d'export inconnu : {format} (xml ou m3u)");

    public static string ToXml(LogHourDto hour)
    {
        var root = new XElement("LogHour",
            new XAttribute("version", XmlVersion),
            new XAttribute("stationId", hour.StationId),
            new XAttribute("hourStartUtc", hour.HourStartUtc.ToString("O", CultureInfo.InvariantCulture)),
            new XAttribute("logListId", hour.LogListId));
        if (hour.ClockName is { } cn) root.Add(new XAttribute("clock", cn));
        foreach (var e in hour.Entries.OrderBy(e => e.Position))
        {
            var x = new XElement("Entry",
                new XAttribute("kind", e.Kind.ToString()),
                new XAttribute("title", e.Title),
                new XAttribute("artist", e.Artist),
                new XAttribute("filePath", e.FilePath),
                new XAttribute("durationMs", e.DurationMs),
                new XAttribute("timing", ((EntryTiming)e.Timing).ToString()));
            if (e.MediaItemId is { } id) x.Add(new XAttribute("mediaItemId", id));
            if (e.Timing != 0 && e.FixedTimeUtc is { } f) x.Add(new XAttribute("offsetMs", (long)(f - hour.HourStartUtc).TotalMilliseconds));
            if (e.SourceLabel is { } s) x.Add(new XAttribute("source", s));
            if (e.Note is { } n) x.Add(new XAttribute("note", n));
            root.Add(x);
        }
        return new XDocument(new XDeclaration("1.0", "utf-8", null), root).ToString(SaveOptions.None);
    }

    public static string ToM3u(LogHourDto hour)
    {
        var sb = new StringBuilder();
        sb.Append("#EXTM3U\n");
        sb.Append(CultureInfo.InvariantCulture, $"#PLAYLIST:{hour.HourStartUtc:yyyy-MM-dd HH:mm} UTC {hour.ClockName}\n");
        foreach (var e in hour.Entries.OrderBy(e => e.Position))
        {
            string label = string.IsNullOrEmpty(e.Artist) ? e.Title : $"{e.Artist} - {e.Title}";
            sb.Append(CultureInfo.InvariantCulture, $"#EXTINF:{Math.Max(0, e.DurationMs) / 1000},{label}\n");
            if (e.Timing != 0 && e.FixedTimeUtc is { } f) sb.Append(CultureInfo.InvariantCulture, $"#EXT-X-RADIO-TIMING:{(EntryTiming)e.Timing},{(long)(f - hour.HourStartUtc).TotalMilliseconds}\n");
            sb.Append(e.FilePath).Append('\n');
        }
        return sb.ToString();
    }

    /// <summary>Detecte le format (XML Radio ou M3U) et lit les lignes.</summary>
    public static List<ImportedEntry> Import(string content, DateTime hourStartUtc)
    {
        string trimmed = content.TrimStart('﻿', ' ', '\t', '\r', '\n');
        if (trimmed.StartsWith('<')) return FromXml(trimmed);
        if (trimmed.StartsWith("#EXTM3U", StringComparison.OrdinalIgnoreCase)) return FromM3u(trimmed);
        throw new FormatException("Fichier non reconnu : XML Radio (<LogHour>) ou M3U (#EXTM3U) attendu");
    }

    public static List<ImportedEntry> FromXml(string xml)
    {
        var root = XDocument.Parse(xml).Root ?? throw new FormatException("XML vide");
        if (root.Name.LocalName != "LogHour") throw new FormatException($"Racine attendue : LogHour, trouvé : {root.Name.LocalName}");
        int version = (int?)root.Attribute("version") ?? 1;
        if (version > XmlVersion) throw new FormatException($"Version {version} non prise en charge (max {XmlVersion})");
        var list = new List<ImportedEntry>();
        foreach (var x in root.Elements("Entry"))
        {
            var kind = Enum.TryParse<ItemKind>((string?)x.Attribute("kind"), true, out var k) ? k : ItemKind.Other;
            var timing = Enum.TryParse<EntryTiming>((string?)x.Attribute("timing"), true, out var t) ? t : EntryTiming.Normal;
            list.Add(new ImportedEntry((long?)x.Attribute("mediaItemId"), kind, (string?)x.Attribute("title") ?? "", (string?)x.Attribute("artist") ?? "",
                (string?)x.Attribute("filePath") ?? "", (int?)x.Attribute("durationMs") ?? 0, timing, (int?)x.Attribute("offsetMs") ?? 0, (string?)x.Attribute("source")));
        }
        return list;
    }

    public static List<ImportedEntry> FromM3u(string text)
    {
        var list = new List<ImportedEntry>();
        string? title = null, artist = null;
        int duration = 0;
        EntryTiming timing = EntryTiming.Normal;
        int offset = 0;
        foreach (var raw in text.Split('\n'))
        {
            string line = raw.TrimEnd('\r').Trim();
            if (line.Length == 0) continue;
            if (line.StartsWith("#EXTINF:", StringComparison.OrdinalIgnoreCase))
            {
                string rest = line[8..];
                int comma = rest.IndexOf(',');
                string secs = comma >= 0 ? rest[..comma] : rest;
                duration = double.TryParse(secs, NumberStyles.Float, CultureInfo.InvariantCulture, out var d) && d > 0 ? (int)(d * 1000) : 0;
                string label = comma >= 0 ? rest[(comma + 1)..].Trim() : "";
                int dash = label.IndexOf(" - ", StringComparison.Ordinal);
                if (dash > 0) { artist = label[..dash].Trim(); title = label[(dash + 3)..].Trim(); } else { artist = ""; title = label; }
                continue;
            }
            if (line.StartsWith("#EXT-X-RADIO-TIMING:", StringComparison.OrdinalIgnoreCase))
            {
                var parts = line[20..].Split(',');
                if (Enum.TryParse<EntryTiming>(parts[0], true, out var t)) timing = t;
                if (parts.Length > 1 && int.TryParse(parts[1], NumberStyles.Integer, CultureInfo.InvariantCulture, out var o)) offset = o;
                continue;
            }
            if (line.StartsWith('#')) continue;
            list.Add(new ImportedEntry(null, ItemKind.Music, title ?? Path.GetFileNameWithoutExtension(line), artist ?? "", line, duration, timing, offset, "m3u"));
            title = null; artist = null; duration = 0; timing = EntryTiming.Normal; offset = 0;
        }
        return list;
    }
}
