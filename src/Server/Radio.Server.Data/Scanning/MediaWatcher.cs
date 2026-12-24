using System.Collections.Concurrent;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;

namespace Radio.Server.Data.Scanning;

/// <summary>
/// Surveillance d'une racine par FileSystemWatcher, avec temporisation (un fichier en cours de copie change
/// plusieurs fois) et file de travail serialisee. Une rafale de changements ne provoque qu'un scan par fichier.
/// </summary>
public sealed class MediaWatcher : IDisposable
{
    private readonly ScanRoot _root;
    private readonly MediaScanner _scanner;
    private readonly ILogger _log;
    private readonly TimeSpan _debounce;
    private readonly ConcurrentDictionary<string, DateTime> _pending = new(StringComparer.OrdinalIgnoreCase);
    private readonly FileSystemWatcher _fsw;
    private readonly CancellationTokenSource _cts = new();
    private readonly Task _loop;

    private readonly IReadOnlyList<string> _excluded;

    /// <param name="excluded">Racines d'autres stations rangees sous celle-ci (<see cref="MediaScanner.ForeignRootsUnderAsync"/>) : ignorees (ADR-0049).</param>
    public MediaWatcher(ScanRoot root, MediaScanner scanner, TimeSpan? debounce = null, ILogger? log = null, IReadOnlyList<string>? excluded = null)
    {
        _root = root;
        _excluded = excluded ?? Array.Empty<string>();
        _scanner = scanner;
        _log = log ?? NullLogger.Instance;
        _debounce = debounce ?? TimeSpan.FromSeconds(3);
        _fsw = new FileSystemWatcher(root.Path)
        {
            IncludeSubdirectories = root.Recursive,
            NotifyFilter = NotifyFilters.FileName | NotifyFilters.LastWrite | NotifyFilters.Size | NotifyFilters.DirectoryName,
            InternalBufferSize = 64 * 1024,
        };
        _fsw.Created += (_, e) => Touch(e.FullPath);
        _fsw.Changed += (_, e) => Touch(e.FullPath);
        _fsw.Deleted += (_, e) => Touch(e.FullPath);
        _fsw.Renamed += (_, e) => { Touch(e.OldFullPath); Touch(e.FullPath); };
        _fsw.Error += (_, e) => { _log.LogWarning(e.GetException(), "FileSystemWatcher : tampon deborde, rescan complet conseille"); OverflowDetected = true; };
        _fsw.EnableRaisingEvents = true;
        _loop = Task.Run(LoopAsync);
    }

    public bool OverflowDetected { get; private set; }
    public int PendingCount => _pending.Count;

    /// <summary>Evenement apres traitement d'un fichier (chemin, element ou null si supprime).</summary>
    public event Action<string, MediaItem?>? FileProcessed;

    private void Touch(string path)
    {
        if (!ScanOptions.IsScannable(path) || MediaScanner.IsUnderAny(path, _excluded)) return;
        _pending[path] = DateTime.UtcNow;
    }

    private async Task LoopAsync()
    {
        var ct = _cts.Token;
        while (!ct.IsCancellationRequested)
        {
            try
            {
                await Task.Delay(500, ct);
                var now = DateTime.UtcNow;
                foreach (var (path, at) in _pending.ToArray())
                {
                    if (now - at < _debounce) continue;
                    if (!_pending.TryRemove(path, out _)) continue;
                    if (IsLocked(path)) { _pending[path] = DateTime.UtcNow; continue; } // copie encore en cours
                    try
                    {
                        var item = await _scanner.ScanFileAsync(_root, path, analyze: true, ct);
                        FileProcessed?.Invoke(path, item);
                    }
                    catch (OperationCanceledException) { throw; }
                    catch (Exception ex) { _log.LogError(ex, "Surveillance : echec sur {Path}", path); }
                }
            }
            catch (OperationCanceledException) { break; }
            catch (Exception ex) { _log.LogError(ex, "Boucle de surveillance"); }
        }
    }

    private static bool IsLocked(string path)
    {
        if (!File.Exists(path)) return false;
        try { using var _ = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read); return false; }
        catch (IOException) { return true; }
    }

    public void Dispose()
    {
        _fsw.EnableRaisingEvents = false;
        _fsw.Dispose();
        _cts.Cancel();
        try { _loop.Wait(TimeSpan.FromSeconds(5)); } catch (Exception) { }
        _cts.Dispose();
    }
}
