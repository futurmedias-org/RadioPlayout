using System.Collections.Concurrent;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio.Analysis;
using Radio.Server.Core.Administration;
using Radio.Server.Data;
using Radio.Server.Data.Scanning;

namespace Radio.Server.Api.Admin;

/// <summary>Etat d'un scan lance depuis l'administration web.</summary>
public sealed record ScanJobStatus(string StationCode, string StartedBy, DateTime StartedUtc, DateTime? FinishedUtc, bool Analyze, int RootsDone, int RootsTotal,
    string? CurrentRoot, int Seen, int Added, int Updated, int Duplicates, int Errors, string? CurrentFile, string? Error, bool Cancelled)
{
    public bool Running => FinishedUtc is null;
}

/// <summary>
/// Scans de mediatheque lances depuis l'administration web (ADR-0044) : en tache de fond dans le processus du serveur, un a la fois par station,
/// avec le meme scanner que <c>radio-server scan</c> (<see cref="MediaScanner"/> : ajouts, mises a jour, doublons, manquants, analyse
/// FFmpeg quand elle est disponible) sur les racines actives. Chaque passage laisse sa ligne dans ScanRuns (historique affiche) ; l'etat en
/// cours vit en memoire (perdu au redemarrage, comme le scan lui-meme). Jamais sur le chemin de l'antenne : l'analyse tourne a basse
/// priorite dans ses sous-processus FFmpeg.
/// </summary>
public sealed class ScanJobs : IAsyncDisposable
{
    private readonly Func<RadioDbContext> _db;
    private readonly AudioAnalyzer? _analyzer;
    private readonly ILogger _log;
    private readonly ConcurrentDictionary<int, Job> _jobs = new();
    private readonly Func<CancellationToken, Task>? _beforeScan;

    private sealed class Job
    {
        public required string StationCode { get; init; }
        public required string User { get; init; }
        public required bool Analyze { get; init; }
        public DateTime StartedUtc { get; } = DateTime.UtcNow;
        public readonly CancellationTokenSource Cts = new();
        public volatile ScanProgress? Progress;
        public volatile string? CurrentRoot;
        public int RootsDone, RootsTotal, Seen, Added, Updated, Duplicates, Errors;
        public DateTime? FinishedUtc;
        public string? Error;
        public bool Cancelled;
        public Task Task = Task.CompletedTask;
    }

    public ScanJobs(Func<RadioDbContext> db, AudioAnalyzer? analyzer, ILogger? log = null, Func<CancellationToken, Task>? beforeScan = null)
    {
        _db = db;
        _analyzer = analyzer;
        _beforeScan = beforeScan;
        _log = log ?? NullLogger.Instance;
    }

    /// <summary>L'analyse (sonie, marqueurs, forme d'onde) est possible : FFmpeg a ete trouve.</summary>
    public bool CanAnalyze => _analyzer is not null;

    public ScanJobStatus? Status(int stationId)
    {
        if (!_jobs.TryGetValue(stationId, out var j)) return null;
        var p = j.Progress;
        return new ScanJobStatus(j.StationCode, j.User, j.StartedUtc, j.FinishedUtc, j.Analyze, j.RootsDone, j.RootsTotal, j.CurrentRoot,
            j.Seen + (p?.Seen ?? 0), j.Added + (p?.Added ?? 0), j.Updated + (p?.Updated ?? 0), j.Duplicates + (p?.Duplicates ?? 0), j.Errors + (p?.Errors ?? 0),
            j.FinishedUtc is null ? p?.CurrentFile : null, j.Error, j.Cancelled);
    }

    /// <summary>Lance un scan des racines actives ; faux (et rien ne change) si un scan tourne deja pour cette station ou s'il n'y a aucune racine active.</summary>
    public async Task<(bool Started, string Message)> StartAsync(int stationId, string stationCode, string user, CancellationToken ct = default)
    {
        if (_jobs.TryGetValue(stationId, out var current) && current.FinishedUtc is null) return (false, "Un scan est déjà en cours pour cette station.");
        var roots = await new MediaAdminService(_db).EnabledRootsAsync(stationId, ct);
        if (roots.Count == 0) return (false, "Aucune racine active : ajoutez ou réactivez une racine de scan d'abord.");
        var job = new Job { StationCode = stationCode, User = user, Analyze = _analyzer is not null, RootsTotal = roots.Count };
        if (current is not null ? !_jobs.TryUpdate(stationId, job, current) : !_jobs.TryAdd(stationId, job)) return (false, "Un scan est déjà en cours pour cette station.");
        job.Task = Task.Run(() => RunAsync(job, roots));
        return (true, $"Scan lancé sur {roots.Count} racine(s){(job.Analyze ? "" : " (sans analyse : FFmpeg introuvable)")}.");
    }

    /// <summary>Demande l'arret du scan en cours (la racine en cours s'arrete proprement) ; faux s'il n'y en a pas.</summary>
    public bool Cancel(int stationId)
    {
        if (!_jobs.TryGetValue(stationId, out var j) || j.FinishedUtc is not null) return false;
        j.Cancelled = true;
        j.Cts.Cancel();
        return true;
    }

    private async Task RunAsync(Job job, List<ScanRoot> roots)
    {
        var scanner = new MediaScanner(_db, _analyzer, _log);
        var options = new ScanOptions(Analyze: job.Analyze);
        try
        {
            if (_beforeScan is not null) await _beforeScan(job.Cts.Token);
            foreach (var root in roots)
            {
                job.Cts.Token.ThrowIfCancellationRequested();
                job.CurrentRoot = root.Path;
                var progress = new Progress<ScanProgress>(p => job.Progress = p);
                var run = await scanner.ScanAsync(root, options, progress, job.Cts.Token);
                job.Progress = null;
                Interlocked.Add(ref job.Seen, run.FilesSeen);
                Interlocked.Add(ref job.Added, run.Added);
                Interlocked.Add(ref job.Updated, run.Updated);
                Interlocked.Add(ref job.Duplicates, run.Duplicates);
                Interlocked.Add(ref job.Errors, run.Errors);
                Interlocked.Increment(ref job.RootsDone);
                _log.LogInformation("Scan {Station} {Path} (administration web, {User}) : {Seen} fichiers, +{Added} ~{Updated}, {Err} erreur(s)", job.StationCode, root.Path, job.User, run.FilesSeen, run.Added, run.Updated, run.Errors);
            }
        }
        catch (OperationCanceledException) { job.Cancelled = true; }
        catch (Exception ex)
        {
            job.Error = ex.Message;
            _log.LogWarning("Scan {Station} interrompu : {Error}", job.StationCode, ex.Message);
        }
        finally
        {
            job.CurrentRoot = null;
            job.FinishedUtc = DateTime.UtcNow;
        }
    }

    public async ValueTask DisposeAsync()
    {
        foreach (var j in _jobs.Values) j.Cts.Cancel();
        try { await Task.WhenAny(Task.WhenAll(_jobs.Values.Select(j => j.Task)), Task.Delay(TimeSpan.FromSeconds(5))); } catch (Exception) { }
        foreach (var j in _jobs.Values) j.Cts.Dispose();
    }
}
