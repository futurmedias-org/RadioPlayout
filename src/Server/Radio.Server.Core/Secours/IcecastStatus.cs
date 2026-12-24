using System.Collections.Concurrent;
using System.Text.Json;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;

namespace Radio.Server.Core.Secours;

/// <summary>
/// Un releve de /status-json.xsl. <see cref="HasSource"/> regarde <c>stream_start</c>, pas la seule presence du montage : avec un fallback-mount en route, Icecast 2.4
/// republie le montage sans source sous la forme <c>{"listeners":0,"listenurl":"…/radio"}</c> une seconde apres la perte (source_recheck_mounts, verifie sur un vrai
/// Icecast 2.4.4). <c>source</c> est absent sans montage, un objet pour un seul, un tableau au-dela ; le montage se lit dans le chemin de <c>listenurl</c>. Un montage cache
/// (hidden) n'y figure jamais : le montage de secours lui-meme n'est pas visible ici.
/// </summary>
public sealed class IcecastStatusSample
{
    private readonly HashSet<string> _sources;

    private IcecastStatusSample(bool reachable, DateTime atUtc, HashSet<string> sources, string? error)
    {
        Reachable = reachable;
        AtUtc = atUtc;
        _sources = sources;
        Error = error;
    }

    /// <summary>Faux : Icecast n'a pas repondu (ou pas compris) ; on ne sait rien de la source, ce n'est pas une perte.</summary>
    public bool Reachable { get; }
    public DateTime AtUtc { get; }
    public string? Error { get; }
    public IReadOnlyCollection<string> Sources => _sources;
    public bool HasSource(string mount) => _sources.Contains("/" + mount.TrimStart('/'));

    public static IcecastStatusSample Unreachable(DateTime atUtc, string? error = null) => new(false, atUtc, new HashSet<string>(StringComparer.Ordinal), error);

    public static IcecastStatusSample With(DateTime atUtc, params string[] mounts) => new(true, atUtc, new HashSet<string>(mounts, StringComparer.Ordinal), null);

    public static IcecastStatusSample Parse(string json, DateTime atUtc)
    {
        try
        {
            using var doc = JsonDocument.Parse(json);
            if (!doc.RootElement.TryGetProperty("icestats", out var stats)) return Unreachable(atUtc, "reponse sans icestats");
            var sources = new HashSet<string>(StringComparer.Ordinal);
            if (stats.TryGetProperty("source", out var source))
            {
                var list = source.ValueKind == JsonValueKind.Array ? source.EnumerateArray().ToList() : new List<JsonElement> { source };
                foreach (var s in list)
                {
                    if (s.ValueKind != JsonValueKind.Object) continue;
                    if (!s.TryGetProperty("stream_start_iso8601", out _) && !s.TryGetProperty("stream_start", out _)) continue; // montage sans source, servi par son repli
                    if (MountOf(s) is { } mount) sources.Add(mount);
                }
            }
            return new IcecastStatusSample(true, atUtc, sources, null);
        }
        catch (JsonException ex) { return Unreachable(atUtc, "reponse illisible : " + ex.Message); }
    }

    private static string? MountOf(JsonElement source)
    {
        if (!source.TryGetProperty("listenurl", out var url) || url.ValueKind != JsonValueKind.String) return null;
        string text = url.GetString() ?? "";
        return Uri.TryCreate(text, UriKind.Absolute, out var uri) ? uri.AbsolutePath : null;
    }
}

/// <summary>Le dernier releve d'un Icecast. Le faux des tests decide de ce qu'il dit.</summary>
public interface ISourceMonitor
{
    IcecastStatusSample Latest(string host, int port);
}

/// <summary>
/// Sondage de /status-json.xsl (toutes les 500 ms par defaut), une boucle par Icecast quel que soit le nombre de stations : pas un appel par station dans le journal d'acces.
/// Un releve trop vieux (sondage bloque) vaut « injoignable ».
/// </summary>
public sealed class IcecastStatusMonitor : ISourceMonitor, IAsyncDisposable
{
    private readonly TimeSpan _interval;
    private readonly ILogger _log;
    private readonly HttpClient _http = new() { Timeout = TimeSpan.FromSeconds(2) };
    private readonly CancellationTokenSource _cts = new();
    private readonly ConcurrentDictionary<(string Host, int Port), Target> _targets = new();

    private sealed class Target
    {
        public IcecastStatusSample Latest = IcecastStatusSample.Unreachable(DateTime.MinValue, "pas encore lu");
        public Task? Loop;
        public bool WasReachable = true;
    }

    public IcecastStatusMonitor(TimeSpan? interval = null, ILogger? log = null)
    {
        _interval = interval ?? TimeSpan.FromMilliseconds(500);
        _log = log ?? NullLogger.Instance;
    }

    public IcecastStatusSample Latest(string host, int port)
    {
        var target = _targets.GetOrAdd((host, port), _ => new Target());
        lock (target) target.Loop ??= Task.Run(() => LoopAsync(host, port, target, _cts.Token));
        var sample = Volatile.Read(ref target.Latest);
        return DateTime.UtcNow - sample.AtUtc > TimeSpan.FromSeconds(5) ? IcecastStatusSample.Unreachable(sample.AtUtc, sample.Error ?? "releve trop ancien") : sample;
    }

    private async Task LoopAsync(string host, int port, Target target, CancellationToken ct)
    {
        string url = $"http://{host}:{port}/status-json.xsl";
        while (!ct.IsCancellationRequested)
        {
            IcecastStatusSample sample;
            try { sample = IcecastStatusSample.Parse(await _http.GetStringAsync(url, ct).ConfigureAwait(false), DateTime.UtcNow); }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception ex) { sample = IcecastStatusSample.Unreachable(DateTime.UtcNow, ex.Message); }
            Volatile.Write(ref target.Latest, sample);
            if (sample.Reachable != target.WasReachable)
            {
                target.WasReachable = sample.Reachable;
                if (sample.Reachable) _log.LogInformation("Icecast {Host}:{Port} de nouveau joignable", host, port);
                else _log.LogWarning("Icecast {Host}:{Port} injoignable : {Error}", host, port, sample.Error);
            }
            try { await Task.Delay(_interval, ct).ConfigureAwait(false); } catch (OperationCanceledException) { break; }
        }
    }

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        foreach (var t in _targets.Values)
        {
            Task? loop;
            lock (t) loop = t.Loop;
            if (loop is not null) { try { await loop.ConfigureAwait(false); } catch (Exception) { } }
        }
        _http.Dispose();
        _cts.Dispose();
    }
}
