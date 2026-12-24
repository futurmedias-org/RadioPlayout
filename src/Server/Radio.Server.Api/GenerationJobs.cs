using System.Collections.Concurrent;
using System.Diagnostics;
using System.Globalization;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Api.Security;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

namespace Radio.Server.Api;

/// <summary>
/// Issue d'une demande de generation suivie : la generation lancee (ou retrouvee par son jeton : <paramref name="Existing"/>), ou le refus, avec la
/// generation suivie en cours quand c'est elle qui occupe la station (null : verrou tenu par la nuit, la ligne de commande, « Régénérer l'heure »…).
/// </summary>
public sealed record GenerationStart(GenerationJobDto? Job, bool Existing, string? Refusal, GenerationJobDto? Running);

/// <summary>
/// Generations suivies en tache de fond (contrat 1.27, complement ADR-0011 du 2026-11-09), comme les scans : la
/// requete qui lance rend la main tout de suite (jamais au-dela des delais d'un poste ou d'un mandataire), le poste relit l'etat. La generation ne
/// depend que de l'arret du serveur : jamais de la requete qui l'a lancee (un poste qui coupe, se ferme ou perd le reseau la retrouve). Une seule
/// generation a la fois par station : le verrou de generation (<see cref="GenerationLock"/>) est pris AVANT de rendre la main, si bien qu'une seconde
/// demande, d'ou qu'elle vienne, est refusee tout de suite et en clair (qui, depuis quand, ou elle en est). L'audit log.generate est ecrit par la
/// generation, a sa fin, reussie ou non. L'etat vit en memoire (perdu au redemarrage, comme la generation elle-meme) ; une generation terminee reste
/// lisible <see cref="KeepFinished"/>.
/// </summary>
public sealed class GenerationJobs : IAsyncDisposable
{
    /// <summary>Attente du verrou de generation au lancement : moins que le delai ordinaire d'un poste (15 s), pour que le refus arrive avant lui.</summary>
    public static readonly TimeSpan StartLockWait = TimeSpan.FromSeconds(5);
    /// <summary>Une generation terminee reste lisible ce temps-la (poste qui revient, poste rouvert).</summary>
    public static readonly TimeSpan KeepFinished = TimeSpan.FromHours(1);
    /// <summary>
    /// A l'arret du serveur : la generation en cours est annulee (elle le voit a l'heure suivante : la liste en cours n'est pas ecrite) et attendue au plus
    /// ce temps ; au-dela, son verrou est rendu quand meme et elle est dite interrompue. Mesure : moins d'une seconde en pleine liste.
    /// </summary>
    public static readonly TimeSpan DefaultStopWait = TimeSpan.FromSeconds(5);

    /// <summary>Attente de l'arret (tests : plus courte).</summary>
    internal TimeSpan StopWait { get; init; } = DefaultStopWait;

    private readonly Func<RadioDbContext> _db;
    private readonly SchedulingService _scheduling;
    private readonly AuditService _audit;
    private readonly ILogger _log;
    private readonly ConcurrentDictionary<string, Job> _jobs = new(StringComparer.Ordinal);
    private readonly ConcurrentDictionary<int, SemaphoreSlim> _starts = new();
    private readonly CancellationTokenSource _stop = new();
    private int _disposed;

    public GenerationJobs(Func<RadioDbContext> db, AuditService audit, ILoggerFactory? loggers = null)
    {
        _db = db;
        _audit = audit;
        _log = loggers?.CreateLogger<GenerationJobs>() ?? (ILogger)NullLogger.Instance;
        // Le journal de la generation (heures, elements, erreurs par liste) va au journal du serveur.
        _scheduling = new SchedulingService(db, loggers?.CreateLogger<SchedulingService>());
    }

    /// <summary>Tests : appele a chaque avancement, sur le fil de la generation (un test peut la retenir a une etape pour la regarder tourner).</summary>
    internal Action<GenerationJobDto>? ProgressHookForTests { get; set; }

    private sealed class Job : IProgress<GenerationStepReport>
    {
        private readonly object _gate = new();
        private readonly Action<GenerationJobDto>? _hook;
        private readonly List<string?> _lists = new();
        private GenerationJobDto _snapshot;
        private int _written;

        public Job(GenerationJobDto first, string? token, TimeZoneInfo tz, Action<GenerationJobDto>? hook)
        {
            _snapshot = first;
            Token = token;
            Tz = tz;
            _hook = hook;
        }

        public string Id => _snapshot.Id;
        public int StationId => _snapshot.StationId;
        public string? Token { get; }
        public TimeZoneInfo Tz { get; }
        public Task Task { get; set; } = Task.CompletedTask;
        /// <summary>Verrou de generation tenu par cette generation (rendu par elle a sa fin, ou par l'arret du serveur si elle tarde).</summary>
        public GenerationLease? Lease { get; set; }
        public readonly TaskCompletionSource<GenerationJobDto> Done = new(TaskCreationOptions.RunContinuationsAsynchronously);

        public GenerationJobDto Snapshot { get { lock (_gate) return _snapshot; } }
        public bool IsRunning => Snapshot.State == GenerationJobState.Running;

        public void Report(GenerationStepReport r)
        {
            GenerationJobDto now;
            lock (_gate)
            {
                if (_snapshot.State != GenerationJobState.Running) return; // deja dite finie (arret du serveur) : plus rien ne bouge
                while (_lists.Count < r.ListIndex) _lists.Add(null);
                if (r.ListIndex > 0 && r.ListName is not null) _lists[r.ListIndex - 1] = r.ListName;
                _written = Math.Max(_written, r.ListsWritten);
                now = _snapshot = _snapshot with
                {
                    Step = r.Step,
                    HoursDone = r.HoursDone,
                    HoursTotal = r.HoursTotal,
                    ListName = r.ListName ?? _snapshot.ListName,
                    ListIndex = r.ListIndex,
                    ListCount = r.ListCount,
                    HourUtc = r.HourUtc ?? _snapshot.HourUtc,
                };
            }
            try { _hook?.Invoke(now); } catch (Exception) { }
        }

        /// <summary>Ce qui est ecrit pour de bon quand la generation s'arrete en route : les listes dont la transaction est validee.</summary>
        public string Written()
        {
            lock (_gate)
            {
                var names = _lists.Take(_written).Select(n => n ?? "une liste").ToList();
                string? current = _snapshot.ListName is { } l && !names.Contains(l) && _snapshot.Step != GenerationStep.Finishing ? l : null;
                if (names.Count == 0) return current is null ? "rien n'a été écrit" : $"rien n'a été écrit (« {current} » n'a pas été modifiée)";
                string done = names.Count == 1 ? $"« {names[0]} » a été écrite" : $"{string.Join(", ", names.Select(n => $"« {n} »"))} ont été écrites";
                return current is null ? done : $"{done}, « {current} » n'a pas été modifiée";
            }
        }

        /// <summary>Etat final, une seule fois : une generation deja dite finie (arret du serveur) le reste.</summary>
        public GenerationJobDto Finish(GenerationJobState state, GenerationReportDto? report, string? error)
        {
            lock (_gate)
            {
                if (_snapshot.State != GenerationJobState.Running) return _snapshot;
                _snapshot = _snapshot with
                {
                    State = state,
                    FinishedUtc = DateTime.UtcNow,
                    Report = report,
                    Error = error,
                    Step = state == GenerationJobState.Succeeded ? GenerationStep.Done : _snapshot.Step,
                    HoursDone = state == GenerationJobState.Succeeded ? _snapshot.HoursTotal : _snapshot.HoursDone,
                };
                return _snapshot;
            }
        }
    }

    /// <summary>La generation <paramref name="id"/> de la station ; null si elle est inconnue (autre station, serveur redemarre, oubliee apres <see cref="KeepFinished"/>).</summary>
    public GenerationJobDto? Get(int stationId, string id)
    {
        Purge();
        return _jobs.TryGetValue(id, out var j) && j.StationId == stationId ? j.Snapshot : null;
    }

    /// <summary>La generation suivie en cours pour la station, sinon la derniere terminee (depuis moins de <see cref="KeepFinished"/>) ; null s'il n'y en a pas.</summary>
    public GenerationJobDto? Current(int stationId)
    {
        Purge();
        var mine = _jobs.Values.Where(j => j.StationId == stationId).Select(j => j.Snapshot).ToList();
        return mine.FirstOrDefault(j => j.State == GenerationJobState.Running) ?? mine.OrderByDescending(j => j.FinishedUtc).FirstOrDefault();
    }

    /// <summary>La generation suivie en cours pour la station, null sinon.</summary>
    public GenerationJobDto? Running(int stationId) => _jobs.Values.FirstOrDefault(j => j.StationId == stationId && j.IsRunning)?.Snapshot;

    /// <summary>Refus d'une seconde generation pendant une generation suivie (phrase commune, heure de la station) ; null si rien ne tourne.</summary>
    public string? BusyText(Station station)
        => Running(station.Id) is { } running ? TrackedGeneration.Busy(running, GridResolver.FindTimeZone(station.TimeZone), DateTime.UtcNow) : null;

    /// <summary>
    /// Lance une generation suivie : refusee (rien ne change) si une generation tourne deja pour la station, suivie ou non ; retrouvee si le poste renvoie
    /// la meme demande avec le meme jeton. <paramref name="ct"/> ne sert qu'a l'attente du verrou : une fois lancee, la generation ne depend plus de la requete.
    /// ArgumentException (400) : periode de plus de <see cref="TrackedGeneration.MaxDays"/> jours, plage d'heures invalide.
    /// </summary>
    public async Task<GenerationStart> StartAsync(Station station, GenerationRequestDto request, string user, string? remote, CancellationToken ct = default)
    {
        var from = GridResolver.FloorHour(DateTime.SpecifyKind(request.FromUtc, DateTimeKind.Utc));
        var to = DateTime.SpecifyKind(request.ToUtc, DateTimeKind.Utc);
        if (to - from > TimeSpan.FromDays(TrackedGeneration.MaxDays) + TimeSpan.FromHours(1)) throw new ArgumentException(TrackedGeneration.TooLong); // une heure de plus : changement d'heure
        var window = TrackedGeneration.Window(request);
        bool all = request.GeneratesAllLists;
        var normalized = request with { FromUtc = from, ToUtc = to, AllLists = all, HourFrom = window?.From, HourTo = window?.To };
        Purge();
        var gate = _starts.GetOrAdd(station.Id, _ => new SemaphoreSlim(1, 1));
        await gate.WaitAsync(ct);
        try
        {
            // Meme jeton ET meme demande : la meme generation (reponse perdue, rejeu). Le meme jeton avec une autre demande n'est jamais pris pour elle.
            if (request.JobToken is { Length: > 0 } token
                && _jobs.Values.FirstOrDefault(j => j.StationId == station.Id && j.Token == token && j.Snapshot.Request with { JobToken = null } == normalized with { JobToken = null }) is { } same)
                return new GenerationStart(same.Snapshot, true, null, null);
            var tz = GridResolver.FindTimeZone(station.TimeZone);
            if (Running(station.Id) is { } running) return new GenerationStart(null, false, TrackedGeneration.Busy(running, tz, DateTime.UtcNow), running);

            var options = new GenerationOptions(request.Overwrite, request.Seed, request.LogListId, request.KeepManual, user, remote, AllLists: all, LocalHours: window);
            GenerationLease lease;
            try { lease = await GenerationLock.AcquireAsync(_db, station.Id, SchedulingService.Holder(options), StartLockWait, ct); }
            catch (GenerationBusyException ex) { return new GenerationStart(null, false, ex.Message, null); }

            Job job;
            try
            {
                var lists = await _scheduling.GetListsAsync(station.Id, CancellationToken.None);
                int listCount = all ? lists.Count : 1;
                string? firstList = all ? lists.FirstOrDefault(l => !l.IsMain)?.Name ?? lists.First(l => l.IsMain).Name : lists.FirstOrDefault(l => l.Id == request.LogListId)?.Name;
                int total = GridResolver.HourStarts(from, to).Count(h => TrackedGeneration.InWindow(h, tz, window)) * listCount;
                var first = new GenerationJobDto(Guid.NewGuid().ToString("N"), station.Id, GenerationJobState.Running, user, remote, DateTime.UtcNow, null, normalized,
                    GenerationStep.Preparing, total, 0, firstList, 1, listCount);
                job = new Job(first, request.JobToken is { Length: > 0 } t ? t : null, tz, ProgressHookForTests) { Lease = lease };
                _jobs[job.Id] = job;
            }
            catch
            {
                await lease.DisposeAsync();
                throw;
            }
            _log.LogInformation("Génération suivie {Id} station {Station} lancée par {User} ({From}) : {Scope} {Start:u} -> {End:u}, {Hours} heure(s) à parcourir",
                job.Id, station.Code, user, remote ?? "?", all ? "toutes les listes" : $"liste {request.LogListId}", from, to, job.Snapshot.HoursTotal);
            job.Task = Task.Run(() => RunAsync(job, station, lease, options));
            return new GenerationStart(job.Snapshot, false, null, null);
        }
        finally { gate.Release(); }
    }

    /// <summary>Attend la fin d'une generation (ancienne route POST S/log/generate) ; l'annulation n'arrete que l'attente, jamais la generation.</summary>
    public Task<GenerationJobDto> WaitAsync(string id, CancellationToken ct = default)
        => _jobs.TryGetValue(id, out var j) ? j.Done.Task.WaitAsync(ct) : throw new KeyNotFoundException(id);

    private async Task RunAsync(Job job, Station station, GenerationLease lease, GenerationOptions options)
    {
        var sw = Stopwatch.StartNew();
        var request = job.Snapshot.Request;
        string scope = $"{(request.GeneratesAllLists ? "toutes les listes" : $"liste {request.LogListId}")} {request.FromUtc:u} -> {request.ToUtc:u}"
            + (request.HourFrom is { } hf && request.HourTo is { } ht ? $", de {hf:00}:00 à {ht + 1:00}:00 chaque jour" : "");
        GenerationReportDto? report = null;
        string? error = null;
        try
        {
            // Seul l'arret du serveur l'interrompt : jamais la requete qui l'a lancee.
            report = await _scheduling.GenerateHeldAsync(station.Id, request.FromUtc, request.ToUtc, options with { Progress = job }, _stop.Token);
        }
        catch (Exception ex)
        {
            string why = ex is OperationCanceledException && _stop.IsCancellationRequested ? "génération interrompue par l'arrêt du serveur" : ex.Message;
            error = $"{why} ; {job.Written()}.";
            _log.LogWarning(ex is OperationCanceledException ? null : ex, "Génération suivie {Id} station {Station} interrompue après {Sec:F1} s : {Error}", job.Id, station.Code, sw.Elapsed.TotalSeconds, error);
        }
        sw.Stop();
        try
        {
            string secs = sw.Elapsed.TotalSeconds.ToString("0.0", CultureInfo.GetCultureInfo("fr-FR"));
            if (report is not null)
            {
                _log.LogInformation("Génération suivie {Id} station {Station} terminée en {Sec:F1} s : {Report}", job.Id, station.Code, sw.Elapsed.TotalSeconds, ScheduleConflictText.Describe(report));
                await _audit.LogAsync(job.Snapshot.RequestedBy, "log.generate", station.Id, $"{scope} : {report.HoursGenerated} h, {report.Errors} erreur(s) en {secs} s", job.Snapshot.RequestedFrom);
            }
            else await _audit.LogAsync(job.Snapshot.RequestedBy, "log.generate", station.Id, $"{scope} : interrompue après {secs} s : {error}", job.Snapshot.RequestedFrom, success: false);
        }
        catch (Exception ex) { _log.LogWarning(ex, "Génération suivie {Id} : audit non écrit", job.Id); }
        // L'etat final d'abord, le verrou ensuite : une nouvelle demande qui suit de pres attend le verrou quelques millisecondes, jamais un faux « en cours ».
        var final = job.Finish(report is not null ? GenerationJobState.Succeeded : GenerationJobState.Failed, report, error);
        await lease.DisposeAsync();
        job.Done.TrySetResult(final);
    }

    private void Purge()
    {
        var limit = DateTime.UtcNow - KeepFinished;
        foreach (var j in _jobs.Values)
            if (j.Snapshot is { State: not GenerationJobState.Running, FinishedUtc: { } done } && done < limit) _jobs.TryRemove(j.Id, out _);
    }

    /// <summary>
    /// Arret du serveur : la generation en cours est annulee ; elle le voit a l'heure suivante (moins d'une seconde) et rend son verrou. Si elle n'a pas
    /// fini apres <see cref="StopWait"/>, elle est dite interrompue et son verrou est rendu quand meme : un verrou laisse pour une heure (son bail)
    /// refuserait les generations suivantes, celle de la nuit et le remplissage des heures vides avant leur chargement.
    /// </summary>
    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) == 1) return;
        _stop.Cancel();
        var running = _jobs.Values.Select(j => j.Task).ToArray();
        try { await Task.WhenAny(Task.WhenAll(running), Task.Delay(StopWait)); } catch (Exception) { }
        foreach (var j in _jobs.Values.Where(j => !j.Task.IsCompleted))
        {
            var final = j.Finish(GenerationJobState.Failed, null, $"génération interrompue par l'arrêt du serveur ; {j.Written()}.");
            _log.LogWarning("Génération suivie {Id} : pas finie {Wait:F0} s après l'ordre d'arrêt, verrou rendu", j.Id, StopWait.TotalSeconds);
            if (j.Lease is { } lease) await lease.DisposeAsync();
            j.Done.TrySetResult(final);
        }
        if (running.All(t => t.IsCompleted)) _stop.Dispose();
        foreach (var s in _starts.Values) s.Dispose();
    }
}
