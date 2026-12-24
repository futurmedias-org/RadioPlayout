using System.IO;
using System.Net.Http;
using Radio.Client.Presentation.Services;
using Velopack.Sources;

namespace Radio.Client.Desktop.Platform.Updates;

/// <summary>
/// Telechargeur Velopack qui passe par le gestionnaire HTTP du poste (politique de certificat TOFU, ADR-0039) : le manifeste
/// releases.win.json et les paquets suivent la meme confiance que l'API, en https auto-signe comme en http. Progression 0..100,
/// delai en minutes comme l'attend Velopack, ecriture atomique du fichier cible.
/// </summary>
public sealed class PinnedFileDownloader : IFileDownloader, IDisposable
{
    private readonly HttpClient _http;

    public PinnedFileDownloader(HttpMessageHandler handler)
    {
        _http = new HttpClient(handler) { Timeout = Timeout.InfiniteTimeSpan };
        _http.DefaultRequestHeaders.UserAgent.ParseAdd("RadioPlayout/" + ClientVersion.Current);
    }

    public async Task DownloadFile(string url, string targetFile, Action<int> progress, IDictionary<string, string>? headers, double timeout, CancellationToken cancelToken)
    {
        using var cts = Deadline(timeout, cancelToken);
        using var request = Request(url, headers);
        using var response = await _http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, cts.Token);
        response.EnsureSuccessStatusCode();
        long total = response.Content.Headers.ContentLength ?? -1;
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(targetFile))!);
        string tmp = targetFile + ".part";
        await using (var body = await response.Content.ReadAsStreamAsync(cts.Token))
        await using (var fs = new FileStream(tmp, FileMode.Create, FileAccess.Write, FileShare.None, 1 << 16))
        {
            var buffer = new byte[1 << 16];
            long done = 0;
            int last = -1, n;
            progress(0);
            while ((n = await body.ReadAsync(buffer, cts.Token)) > 0)
            {
                await fs.WriteAsync(buffer.AsMemory(0, n), cts.Token);
                done += n;
                if (total > 0)
                {
                    int pct = (int)Math.Min(99, done * 100 / total);
                    if (pct != last) { last = pct; progress(pct); }
                }
            }
        }
        File.Move(tmp, targetFile, overwrite: true);
        progress(100);
    }

    public async Task<byte[]> DownloadBytes(string url, IDictionary<string, string>? headers, double timeout)
    {
        using var cts = Deadline(timeout, CancellationToken.None);
        using var request = Request(url, headers);
        using var response = await _http.SendAsync(request, HttpCompletionOption.ResponseContentRead, cts.Token);
        response.EnsureSuccessStatusCode();
        return await response.Content.ReadAsByteArrayAsync(cts.Token);
    }

    public async Task<string> DownloadString(string url, IDictionary<string, string>? headers, double timeout)
    {
        using var cts = Deadline(timeout, CancellationToken.None);
        using var request = Request(url, headers);
        using var response = await _http.SendAsync(request, HttpCompletionOption.ResponseContentRead, cts.Token);
        response.EnsureSuccessStatusCode();
        return await response.Content.ReadAsStringAsync(cts.Token);
    }

    private static HttpRequestMessage Request(string url, IDictionary<string, string>? headers)
    {
        var request = new HttpRequestMessage(HttpMethod.Get, url);
        if (headers is not null)
            foreach (var (name, value) in headers)
                if (!request.Headers.TryAddWithoutValidation(name, value)) request.Content?.Headers.TryAddWithoutValidation(name, value);
        return request;
    }

    /// <summary>Delai Velopack (minutes ; 0 ou moins = aucun) lie au jeton de l'appelant.</summary>
    private static CancellationTokenSource Deadline(double minutes, CancellationToken ct)
    {
        var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        if (minutes > 0) cts.CancelAfter(TimeSpan.FromMinutes(minutes));
        return cts;
    }

    public void Dispose() => _http.Dispose();
}
