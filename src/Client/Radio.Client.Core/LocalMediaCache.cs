using System.Security.Cryptography;
using System.Text;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;

namespace Radio.Client.Core;

/// <summary>
/// Cache local des prochains elements de la playlist : copie depuis le partage (SMB) vers un dossier local,
/// eviction LRU par taille plafonnee. Une coupure reseau de quelques minutes ne s'entend pas.
/// </summary>
public sealed class LocalMediaCache
{
    private readonly string _dir;
    private readonly long _maxBytes;
    private readonly ILogger _log;
    private readonly SemaphoreSlim _copyGate = new(2);
    private readonly object _gate = new();
    private readonly Dictionary<string, Task<string>> _inFlight = new(StringComparer.OrdinalIgnoreCase);

    public LocalMediaCache(string directory, long maxBytes, ILogger? log = null)
    {
        _dir = directory;
        _maxBytes = maxBytes;
        _log = log ?? NullLogger.Instance;
        Directory.CreateDirectory(_dir);
    }

    public string Directory_ => _dir;
    public long MaxBytes => _maxBytes;
    public long CurrentBytes => Directory.Exists(_dir) ? new DirectoryInfo(_dir).EnumerateFiles().Sum(f => f.Length) : 0;
    public int Count => Directory.Exists(_dir) ? new DirectoryInfo(_dir).EnumerateFiles().Count() : 0;

    public string LocalPathFor(string sourcePath)
    {
        string key = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(sourcePath.ToLowerInvariant())))[..32];
        return Path.Combine(_dir, key + Path.GetExtension(sourcePath));
    }

    public bool IsCached(string sourcePath) => File.Exists(LocalPathFor(sourcePath));

    /// <summary>Retourne le chemin local (copie si besoin). Si la source est injoignable et deja en cache, sert le cache.</summary>
    public Task<string> EnsureAsync(string sourcePath, CancellationToken ct = default)
    {
        lock (_gate)
        {
            if (_inFlight.TryGetValue(sourcePath, out var t)) return t;
            var task = CopyAsync(sourcePath, ct);
            _inFlight[sourcePath] = task;
            _ = task.ContinueWith(_ => { lock (_gate) _inFlight.Remove(sourcePath); }, TaskScheduler.Default);
            return task;
        }
    }

    private async Task<string> CopyAsync(string sourcePath, CancellationToken ct)
    {
        string local = LocalPathFor(sourcePath);
        if (File.Exists(local))
        {
            var fi = new FileInfo(local);
            FileInfo? src = null;
            try { src = new FileInfo(sourcePath); if (!src.Exists) src = null; } catch (Exception) { }
            if (src is null || (src.Length == fi.Length && src.LastWriteTimeUtc <= fi.LastWriteTimeUtc.AddSeconds(2)))
            {
                File.SetLastAccessTimeUtc(local, DateTime.UtcNow);
                return local;
            }
        }
        await _copyGate.WaitAsync(ct);
        try
        {
            string tmp = local + ".part";
            using (var from = new FileStream(sourcePath, FileMode.Open, FileAccess.Read, FileShare.Read, 1 << 20, FileOptions.SequentialScan | FileOptions.Asynchronous))
            using (var to = new FileStream(tmp, FileMode.Create, FileAccess.Write, FileShare.None, 1 << 20, FileOptions.Asynchronous))
                await from.CopyToAsync(to, ct);
            File.Move(tmp, local, overwrite: true);
            File.SetLastWriteTimeUtc(local, DateTime.UtcNow);
            File.SetLastAccessTimeUtc(local, DateTime.UtcNow);
            Evict();
            return local;
        }
        finally { _copyGate.Release(); }
    }

    /// <summary>Precharge les N premiers chemins (erreurs ignorees : le lecteur retombera sur le chemin d'origine).</summary>
    public async Task<int> PrefetchAsync(IEnumerable<string> sourcePaths, int count, CancellationToken ct = default)
    {
        int ok = 0;
        foreach (var p in sourcePaths.Take(count))
        {
            try { await EnsureAsync(p, ct); ok++; }
            catch (OperationCanceledException) { throw; }
            catch (Exception ex) { _log.LogWarning("Precharge impossible : {Path} ({Error})", p, ex.Message); }
        }
        return ok;
    }

    /// <summary>LRU : supprime les fichiers les moins recemment utilises au-dela du plafond.</summary>
    public void Evict()
    {
        var files = new DirectoryInfo(_dir).EnumerateFiles().Where(f => !f.Name.EndsWith(".part")).OrderBy(f => f.LastAccessTimeUtc).ToList();
        long total = files.Sum(f => f.Length);
        foreach (var f in files)
        {
            if (total <= _maxBytes) break;
            try { total -= f.Length; f.Delete(); } catch (IOException) { /* en cours de lecture : on garde */ }
        }
    }
}
