using System.Globalization;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using Radio.Server.Data;

namespace Radio.Server.Core.Alerts;

/// <summary>Station telle qu'un message la nomme.</summary>
public sealed record AlertStationInfo(string Code, string Name, TimeZoneInfo TimeZone);

/// <summary>
/// Tout texte qui quitte le serveur passe ici (ADR-0053) : adresses (avec leurs identifiants eventuels) et adresses IP masquees, chemins de fichiers
/// reduits au nom du fichier, mentions Discord neutralisees, caracteres de controle retires, longueur bornee.
/// </summary>
public static class AlertText
{
    private const string Hidden = "[adresse masquée]";
    private const RegexOptions Options = RegexOptions.CultureInvariant | RegexOptions.Compiled;
    // Fin d'un chemin : fin de ligne, parenthese fermante, guillemets, point-virgule, deux-points (les espaces en font partie : « /srv/audio/Mes titres/a b.mp3 »).
    private const string PathEnd = "\\r\\n)»\"\";:";

    private static readonly Regex Urls = new(@"\b[a-zA-Z][a-zA-Z0-9+.\-]*://[^\s)»""]+", Options);
    private static readonly Regex Ips = new(@"(?<![\w.])(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?(?![\w.])", Options);
    private static readonly Regex WindowsPaths = new(@"(?<!\w)(?:[A-Za-z]:[\\/]|\\\\)(?:[^\\/" + PathEnd + @"]+[\\/])*(?<name>[^\\/" + PathEnd + "]*)", Options);
    private static readonly Regex UnixPaths = new(@"(?<![\w.\-/])/(?:[^/" + PathEnd + @"]+/)+(?<name>[^/" + PathEnd + "]*)", Options);

    public static string Clean(string? text, int max = 900)
    {
        if (string.IsNullOrWhiteSpace(text)) return "";
        string s = Urls.Replace(text, Hidden);
        s = WindowsPaths.Replace(s, m => FileName(m));
        s = UnixPaths.Replace(s, m => FileName(m));
        s = Ips.Replace(s, Hidden);
        var sb = new StringBuilder(s.Length + 4);
        foreach (char c in s)
        {
            if (c is '\n') sb.Append(c);
            else if (c == '@') sb.Append("@​"); // jamais une mention, en plus de allowed_mentions
            else if (!char.IsControl(c)) sb.Append(c);
        }
        string clean = sb.ToString().Trim();
        return clean.Length <= max ? clean : clean[..(max - 1)].TrimEnd() + "…";
    }

    private static string FileName(Match m)
    {
        string name = m.Groups["name"].Value.Trim();
        return name.Length > 0 ? name : "[dossier]";
    }

    /// <summary>« 45 s », « 2 min 10 », « 1 h 05 min », « 2 j 3 h ».</summary>
    public static string Duration(TimeSpan t)
    {
        if (t < TimeSpan.Zero) t = TimeSpan.Zero;
        if (t.TotalDays >= 1) return $"{(int)t.TotalDays} j {t.Hours} h";
        if (t.TotalHours >= 1) return $"{(int)t.TotalHours} h {t.Minutes:00} min";
        if (t.TotalMinutes >= 1) return $"{(int)t.TotalMinutes} min {t.Seconds:00}";
        return $"{(int)Math.Round(t.TotalSeconds)} s";
    }
}

/// <summary>
/// Le message envoye a Discord pour une <see cref="AlertNotice"/> (ADR-0053) : un embed en francais clair, couleur selon la gravite (vert pour une fin),
/// avec la station, son heure, l'evenement et le detail. <c>allowed_mentions</c> vide : aucun message ne peut mentionner qui que ce soit.
/// </summary>
public static class DiscordAlertMessage
{
    public const int ColorCritical = 0xE74C3C;
    public const int ColorWarning = 0xF39C12;
    public const int ColorInfo = 0x3498DB;
    public const int ColorRecovered = 0x2ECC71;
    private const string Sender = "Radio Playout";

    /// <summary>Discord refuse un message de plus de 6 000 caracteres, tous embeds confondus ; un seul embed reste bien en dessous (<see cref="MaxDescription"/>).</summary>
    public const int MaxMessageSize = 5500;
    private const int MaxDescription = 1500;

    public sealed record Field(string Name, string Value, bool Inline);

    public sealed record Embed(string Title, string? Description, int Color, string Timestamp, IReadOnlyList<Field> Fields)
    {
        /// <summary>Caracteres comptes par Discord dans sa limite d'un message.</summary>
        [System.Text.Json.Serialization.JsonIgnore]
        public int Size => Title.Length + (Description?.Length ?? 0) + Fields.Sum(f => f.Name.Length + f.Value.Length);
    }

    private static string Stamp(DateTime utc) => DateTime.SpecifyKind(utc, DateTimeKind.Utc).ToString("yyyy-MM-ddTHH:mm:ssZ", CultureInfo.InvariantCulture);

    private static readonly JsonSerializerOptions Json = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
        DefaultIgnoreCondition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull,
        Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
    };

    public static Embed Build(AlertNotice n, AlertStationInfo? station)
    {
        var ev = n.Event;
        bool recovered = n.Kind == AlertNoticeKind.Recovered;
        string title = n.Kind switch
        {
            AlertNoticeKind.Recovered => ev.RecoveryTitle ?? ev.Label,
            AlertNoticeKind.Update => ev.Label + " : toujours en cours",
            AlertNoticeKind.Occurred when n.Count > 1 => $"{ev.Label} ({n.Count} fois)",
            _ => ev.Label,
        };
        var zone = station?.TimeZone ?? TimeZoneInfo.Utc;
        var fields = new List<Field>
        {
            new("Station", n.StationCode is null ? "Tout le serveur" : station is null ? AlertText.Clean(n.StationCode, 120) : $"{AlertText.Clean(station.Name, 100)} ({AlertText.Clean(station.Code, 40)})", true),
            new(station is null ? "Heure (UTC)" : "Heure de la station", Local(n.AtUtc, zone, "dd/MM/yyyy HH:mm:ss"), true),
            new("Événement", ev.Label, true),
            new("Gravité", recovered ? "Rétabli" : AlertEvents.SeverityLabel(ev.Severity), true),
        };
        if (n.Kind is AlertNoticeKind.Opened or AlertNoticeKind.Update) fields.Add(new Field("Depuis", Local(n.SinceUtc, zone, "dd/MM HH:mm:ss"), true));
        return new Embed(AlertText.Clean(title, 240), Describe(n), recovered ? ColorRecovered : Color(ev.Severity), Stamp(n.AtUtc), fields);
    }

    private static string? Describe(AlertNotice n)
    {
        var lines = n.Details.Select(d => AlertText.Clean(d, 500)).Where(d => d.Length > 0).ToList();
        switch (n.Kind)
        {
            case AlertNoticeKind.Recovered:
                string again = n.Count > 1 ? $" Le problème s'est produit {n.Count} fois." : "";
                string head = n.WasAnnounced
                    ? $"{n.Event.RecoveryTitle} après {AlertText.Duration(n.Duration ?? TimeSpan.Zero)}.{again}"
                    : $"« {n.Event.Label} » est survenu puis s'est résolu pendant le délai de regroupement ({AlertText.Duration(n.Duration ?? TimeSpan.Zero)}).{again}";
                lines.Insert(0, head);
                break;
            case AlertNoticeKind.Opened when n.Count >= AlertGrouper.FlapThreshold:
                lines.Add($"Le problème revient sans cesse : {n.Count} fois en peu de temps.");
                break;
            case AlertNoticeKind.Update:
                lines.Add(n.Count > 1 ? $"{n.Count} nouveaux signalements depuis le dernier message." : "Nouveau signalement depuis le dernier message.");
                break;
            case AlertNoticeKind.Occurred when n.Count > lines.Count && lines.Count > 0:
                lines.Add($"… et {n.Count - lines.Count} autre(s) depuis le dernier message.");
                break;
        }
        if (lines.Count == 0) return null;
        string description = string.Join("\n", lines);
        return description.Length <= MaxDescription ? description : description[..(MaxDescription - 1)].TrimEnd() + "…";
    }

    public static int Color(AlertSeverity severity) => severity switch
    {
        AlertSeverity.Critical => ColorCritical,
        AlertSeverity.Warning => ColorWarning,
        _ => ColorInfo,
    };

    /// <summary>Corps de la requete pour un ou plusieurs embeds (10 au plus selon Discord ; <see cref="AlertHub"/> en met moins).</summary>
    public static string Payload(IEnumerable<Embed> embeds) => JsonSerializer.Serialize(new { Username = Sender, AllowedMentions = new { Parse = Array.Empty<string>() }, Embeds = embeds.ToList() }, Json);

    /// <summary>Message du bouton « Envoyer un test » : il ne se confond pas avec une panne.</summary>
    public static string TestPayload(string webhookName, DateTime atUtc)
    {
        var embed = new Embed("Test d'alerte", "Ce salon recevra les alertes choisies pour ce webhook. Aucune panne en cours : c'est un essai demandé depuis l'administration.", ColorInfo, Stamp(atUtc),
            new Field[] { new("Webhook", AlertText.Clean(webhookName, 120), true), new("Heure (UTC)", Local(atUtc, TimeZoneInfo.Utc, "dd/MM/yyyy HH:mm:ss"), true) });
        return Payload(new[] { embed });
    }

    private static string Local(DateTime utc, TimeZoneInfo zone, string format)
        => TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), zone).ToString(format, CultureInfo.InvariantCulture);
}
