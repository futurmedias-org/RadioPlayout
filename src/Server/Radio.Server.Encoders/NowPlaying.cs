using System.Globalization;
using System.Text;
using System.Text.Json;
using System.Xml.Linq;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Server.Encoders;

/// <summary>
/// Reglages de l'export du titre en cours : gabarit d'affichage, types d'elements qui mettent a jour le titre
/// (les jingles et pubs gardent le titre precedent ou affichent le nom de la station), fichiers et webhook.
/// </summary>
public sealed record NowPlayingOptions(
    string TitleFormat = "{artist} - {title}",
    string? DefaultDisplay = null,
    IReadOnlyList<ItemKind>? Kinds = null,
    string? TextFile = null,
    string? JsonFile = null,
    string? XmlFile = null,
    string? WebhookUrl = null,
    /// <summary>Un element hors des types autorises remet le titre par defaut (true) ou laisse le precedent (false).</summary>
    bool ResetOnOtherKinds = false)
{
    public IReadOnlyList<ItemKind> KindsValue => Kinds ?? new[] { ItemKind.Music };
}

public static class NowPlayingFormatter
{
    /// <summary>Gabarit : {artist} {title} {station} {kind} {duration} {started} ; l'artiste vide supprime « - » orphelin.</summary>
    public static string Format(string template, string station, ItemKind kind, string artist, string title, int durationMs, DateTime startedUtc)
    {
        string s = template
            .Replace("{artist}", artist ?? "", StringComparison.OrdinalIgnoreCase)
            .Replace("{title}", title ?? "", StringComparison.OrdinalIgnoreCase)
            .Replace("{station}", station, StringComparison.OrdinalIgnoreCase)
            .Replace("{kind}", kind.ToString(), StringComparison.OrdinalIgnoreCase)
            .Replace("{duration}", TimeSpan.FromMilliseconds(durationMs).ToString(@"m\:ss", CultureInfo.InvariantCulture), StringComparison.OrdinalIgnoreCase)
            .Replace("{started}", startedUtc.ToString("HH:mm:ss", CultureInfo.InvariantCulture), StringComparison.OrdinalIgnoreCase)
            .Trim();
        if (string.IsNullOrWhiteSpace(artist)) s = s.TrimStart('-', ' ', '–').Trim();
        if (string.IsNullOrWhiteSpace(title)) s = s.TrimEnd('-', ' ', '–').Trim();
        return s;
    }

    /// <summary>
    /// Titre a afficher au depart d'un element : selon son type, le gabarit, le titre par defaut, ou null (type non autorise, le titre precedent reste).
    /// La meme regle pour les encodeurs du serveur et pour le flux de secours. Une commande ne change jamais le titre : elle s'execute pendant
    /// l'element a l'antenne, sans le remplacer.
    /// </summary>
    public static string? Display(NowPlayingOptions options, string station, ItemKind kind, string artist, string title, int durationMs, DateTime startedUtc)
    {
        if (kind == ItemKind.Command) return null;
        string display;
        if (options.KindsValue.Contains(kind)) display = Format(options.TitleFormat, station, kind, artist, title, durationMs, startedUtc);
        else if (options.ResetOnOtherKinds) display = options.DefaultDisplay ?? station;
        else return null;
        return string.IsNullOrWhiteSpace(display) ? options.DefaultDisplay ?? station : display;
    }
}

/// <summary>Ecrit le titre en cours dans des fichiers (ecriture atomique : fichier temporaire puis renommage) et/ou vers un webhook JSON.</summary>
public sealed class NowPlayingExporter
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web) { WriteIndented = true };
    private static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(5) };
    private readonly NowPlayingOptions _opt;
    private readonly ILogger _log;

    public NowPlayingExporter(NowPlayingOptions options, ILogger? log = null)
    {
        _opt = options;
        _log = log ?? NullLogger.Instance;
    }

    public async Task ExportAsync(NowPlayingDto np, CancellationToken ct = default)
    {
        try
        {
            if (_opt.TextFile is { } t) await WriteAtomicAsync(t, np.Display, ct);
            if (_opt.JsonFile is { } j) await WriteAtomicAsync(j, JsonSerializer.Serialize(np, Json), ct);
            if (_opt.XmlFile is { } x)
            {
                var doc = new XElement("nowplaying",
                    new XAttribute("station", np.StationCode), new XAttribute("startedUtc", np.StartedAtUtc.ToString("u", CultureInfo.InvariantCulture)),
                    new XElement("kind", np.Kind.ToString()), new XElement("artist", np.Artist), new XElement("title", np.Title),
                    new XElement("durationMs", np.DurationMs), new XElement("display", np.Display));
                await WriteAtomicAsync(x, doc.ToString(), ct);
            }
        }
        catch (Exception ex) { _log.LogWarning("Export now-playing : {Error}", ex.Message); }
        if (_opt.WebhookUrl is { } url)
        {
            try
            {
                using var content = new StringContent(JsonSerializer.Serialize(np, Json), Encoding.UTF8, "application/json");
                using var response = await Http.PostAsync(url, content, ct);
                if (!response.IsSuccessStatusCode) _log.LogWarning("Webhook now-playing {Url} : HTTP {Status}", url, (int)response.StatusCode);
            }
            catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Webhook now-playing {Url} : {Error}", url, ex.Message); }
        }
    }

    private static async Task WriteAtomicAsync(string path, string content, CancellationToken ct)
    {
        string? dir = Path.GetDirectoryName(Path.GetFullPath(path));
        if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
        string tmp = path + ".tmp";
        await File.WriteAllTextAsync(tmp, content, new UTF8Encoding(false), ct);
        File.Move(tmp, path, overwrite: true);
    }
}
