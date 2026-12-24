using System.Globalization;
using System.Text.Json;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Server.Core.Encoders;

/// <summary>
/// Sonde les serveurs de flux de la station (Icecast 2 : status-json.xsl ; SHOUTcast : stats?json=1 puis 7.html) toutes les
/// 15 s et tient le nombre d'auditeurs connectes, releve au debut et a la fin de chaque element dans l'as-run (ADR-0031).
/// Null = inconnu (aucun encodeur actif, serveur injoignable) : jamais un zero invente. Un profil qui n'alimente qu'un mount d'entree
/// (FLAC vers Stereo Tool, ADR-0040) est compte sur son mount public (MetadataMount), pas sur l'entree dont le seul auditeur est Stereo Tool.
/// </summary>
public sealed class ListenerPoller : IAsyncDisposable
{
    private static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(4) };
    private readonly Func<CancellationToken, Task<List<EncoderProfileDto>>> _profiles;
    private readonly TimeSpan _interval;
    private readonly ILogger _log;
    private readonly Func<CancellationToken, Task<int>>? _internalListeners;
    private readonly CancellationTokenSource _cts = new();
    private readonly object _gate = new();
    private Task? _loop;
    private int? _current;
    private DateTime _sampledAtUtc;

    /// <param name="internalListeners">Connexions comptees par le serveur de flux mais qui ne sont pas des auditeurs (relais du flux de secours, ADR-0051), retirees du total.</param>
    public ListenerPoller(Func<CancellationToken, Task<List<EncoderProfileDto>>> profiles, TimeSpan? interval = null, ILogger? log = null, Func<CancellationToken, Task<int>>? internalListeners = null)
    {
        _profiles = profiles;
        _interval = interval ?? TimeSpan.FromSeconds(15);
        _log = log ?? NullLogger.Instance;
        _internalListeners = internalListeners;
    }

    /// <summary>Auditeurs connectes, tous encodeurs actifs confondus ; null si aucun releve n'a abouti.</summary>
    public int? Current { get { lock (_gate) return _current; } }
    public DateTime SampledAtUtc { get { lock (_gate) return _sampledAtUtc; } }

    public void Start() => _loop ??= Task.Run(LoopAsync);

    private async Task LoopAsync()
    {
        var ct = _cts.Token;
        while (!ct.IsCancellationRequested)
        {
            try
            {
                var profiles = await _profiles(ct).ConfigureAwait(false);
                int? total = null;
                foreach (var p in profiles.Where(p => p.IsEnabled))
                {
                    var n = await CountAsync(p, ct).ConfigureAwait(false);
                    if (n is { } v) total = (total ?? 0) + v;
                }
                if (total is { } counted && _internalListeners is { } inner) total = Math.Max(0, counted - await inner(ct).ConfigureAwait(false));
                lock (_gate) { _current = total; _sampledAtUtc = DateTime.UtcNow; }
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception ex) { _log.LogDebug("Auditeurs : releve impossible ({Error})", ex.Message); }
            try { await Task.Delay(_interval, ct).ConfigureAwait(false); } catch (OperationCanceledException) { break; }
        }
    }

    /// <summary>Auditeurs d'un profil ; null si le serveur ne repond pas ou ne connait pas le point de montage.</summary>
    public static async Task<int?> CountAsync(EncoderProfileDto p, CancellationToken ct)
    {
        try
        {
            if (p.ServerKind == StreamServerKind.Icecast2)
            {
                string json = await Http.GetStringAsync($"http://{p.Host}:{p.Port}/status-json.xsl", ct).ConfigureAwait(false);
                return ParseIcecast(json, PublicMount(p));
            }
            try
            {
                string json = await Http.GetStringAsync($"http://{p.Host}:{p.Port}/stats?json=1", ct).ConfigureAwait(false);
                if (ParseShoutcast(json) is { } v2) return v2;
            }
            catch (Exception) { /* SHOUTcast v1 : pas de JSON */ }
            string seven = await Http.GetStringAsync($"http://{p.Host}:{p.Port}/7.html", ct).ConfigureAwait(false);
            return ParseShoutcastV1(seven);
        }
        catch (Exception) { return null; }
    }

    /// <summary>Mount dont on compte les auditeurs : le mount public des titres s'il est renseigne, sinon le mount alimente.</summary>
    public static string PublicMount(EncoderProfileDto p) => string.IsNullOrWhiteSpace(p.MetadataMount) ? p.Mount : p.MetadataMount;

    /// <summary>status-json.xsl : icestats.source est un objet ou un tableau ; on prend la source dont listenurl se termine par le point de montage.</summary>
    public static int? ParseIcecast(string json, string mount)
    {
        using var doc = JsonDocument.Parse(json);
        if (!doc.RootElement.TryGetProperty("icestats", out var stats) || !stats.TryGetProperty("source", out var source)) return null;
        string wanted = "/" + mount.TrimStart('/');
        IEnumerable<JsonElement> sources = source.ValueKind == JsonValueKind.Array ? source.EnumerateArray() : new[] { source };
        int? single = null; int count = 0;
        foreach (var s in sources)
        {
            count++;
            int? listeners = s.TryGetProperty("listeners", out var l) && l.ValueKind == JsonValueKind.Number ? l.GetInt32() : null;
            single = listeners;
            string? url = s.TryGetProperty("listenurl", out var u) && u.ValueKind == JsonValueKind.String ? u.GetString() : null;
            if (url is not null && (url.EndsWith(wanted, StringComparison.OrdinalIgnoreCase) || url.EndsWith(wanted + "/", StringComparison.OrdinalIgnoreCase))) return listeners;
        }
        return count == 1 ? single : null;
    }

    /// <summary>SHOUTcast v2 stats?json=1 : currentlisteners a la racine, ou somme des streams.</summary>
    public static int? ParseShoutcast(string json)
    {
        using var doc = JsonDocument.Parse(json);
        var root = doc.RootElement;
        if (root.TryGetProperty("currentlisteners", out var c) && c.ValueKind == JsonValueKind.Number) return c.GetInt32();
        if (root.TryGetProperty("streams", out var streams) && streams.ValueKind == JsonValueKind.Array)
        {
            int total = 0; bool any = false;
            foreach (var s in streams.EnumerateArray())
                if (s.TryGetProperty("currentlisteners", out var v) && v.ValueKind == JsonValueKind.Number) { total += v.GetInt32(); any = true; }
            return any ? total : null;
        }
        return null;
    }

    /// <summary>SHOUTcast v1 7.html : « currentlisteners,streamstatus,peaklisteners,maxlisteners,uniquelisteners,bitrate,songtitle » dans le body.</summary>
    public static int? ParseShoutcastV1(string html)
    {
        int start = html.IndexOf("<body>", StringComparison.OrdinalIgnoreCase);
        string body = start >= 0 ? html[(start + 6)..] : html;
        int end = body.IndexOf("</body>", StringComparison.OrdinalIgnoreCase);
        if (end >= 0) body = body[..end];
        var first = body.Trim().Split(',')[0];
        return int.TryParse(first, NumberStyles.Integer, CultureInfo.InvariantCulture, out int n) ? n : null;
    }

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        if (_loop is not null) { try { await _loop.ConfigureAwait(false); } catch (Exception) { } }
        _cts.Dispose();
    }
}
