using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Automation.Actions;

/// <summary>
/// Ce que les actions peuvent faire. Implemente par le serveur (antenne headless) et par le client (studio local).
/// Aucune methode ne doit lever pour un motif metier (element introuvable, cartwall absent) : elle journalise et retourne.
/// Une exception inattendue est isolee par le moteur : les actions suivantes s'executent, l'antenne n'est jamais touchee.
/// </summary>
public interface IActionHost
{
    Task InsertMediaAsync(long? mediaItemId, string? filePath, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct);
    /// <summary>Insere un element de la mediatheque a une position precise de la playlist (glisser-deposer) ; bornee a la zone en attente.</summary>
    Task InsertMediaAtAsync(long mediaItemId, int index, CancellationToken ct) => InsertMediaAsync(mediaItemId, null, InsertPosition.Next, EntryTiming.Normal, null, ct);
    /// <summary>Insere un element « extraits à venir » (hooks des Count prochains titres, montes par l'automation, ADR-0029). Par defaut : InsertMedia avec le chemin « hook:N ».</summary>
    Task InsertHookAsync(int count, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct)
        => InsertMediaAsync(null, PlaylistEntry.HookScheme + Math.Clamp(count, 1, 10), position, timing, fixedTimeUtc, ct);
    /// <summary>Retourne le nombre d'elements inseres.</summary>
    Task<int> InsertFromSourceAsync(int? categoryId, int? virtualFolderId, int count, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct);
    /// <summary>
    /// Insere les lignes planifiees d'une liste de log separee pour l'heure nominale. Retourne le nombre de lignes inserees, ou deja presentes
    /// dans l'heure principale quand l'ecran y est integre par un creneau Ecran (pas de seconde insertion) ; 0 = liste inconnue ou heure non planifiee.
    /// </summary>
    Task<int> InsertListAsync(string list, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, DateTime nominalUtc, CancellationToken ct);
    void PlayNext();
    void Fade(TimeSpan? fade);
    void Stop(bool fade);
    void SkipNext();
    void Resume();
    void SetMode(PlayoutMode mode);
    void TriggerCart(string? page, int index);
    void StopCarts(bool fade);
    void Log(string level, string message);
}

public sealed record ActionContext(TriggerKind Trigger, string Key, DateTime FiredUtc, DateTime NominalUtc, string? SourceName);

public sealed record ActionRunResult(string? ListName, ActionContext Context, int Executed, IReadOnlyList<string> Errors)
{
    public bool Success => Errors.Count == 0;
}

public sealed record ActionEngineOptions(
    /// <summary>Un evenement rate de plus que cette duree (arret, blocage) n'est pas rejoue : incident et occurrence suivante.</summary>
    TimeSpan? MissedWindow = null,
    TimeSpan? Poll = null,
    int MaxListDepth = 8)
{
    public TimeSpan Missed => MissedWindow ?? TimeSpan.FromSeconds(60);
    public TimeSpan PollInterval => Poll ?? TimeSpan.FromMilliseconds(250);
}

/// <summary>
/// Moteur d'Actions : evenements horodates (event scheduler) et liaisons declencheur -> actions (bouton, raccourci,
/// GPIO, REST, debut / fin d'element, silence, demarrage, mode). Pilote par une horloge injectable : <see cref="TickAsync"/>
/// est appelable directement dans les tests. Les listes s'executent une a la fois, dans l'ordre ; chaque action est isolee.
/// </summary>
public sealed class ActionEngine : IDisposable
{
    private sealed class Scheduled
    {
        public required ScheduledEvent Event;
        public DateTime? NextNominalUtc;
        public DateTime? LastNominalUtc;
    }

    private readonly IActionHost _host;
    private readonly IClock _clock;
    private readonly TimeZoneInfo _tz;
    private readonly ActionEngineOptions _opt;
    private readonly ILogger _log;
    private readonly object _gate = new();
    private readonly SemaphoreSlim _runLock = new(1, 1);
    private readonly List<Scheduled> _events = new();
    private readonly List<TriggerBinding> _bindings = new();
    private readonly Dictionary<string, ActionList> _lists = new(StringComparer.OrdinalIgnoreCase);
    private readonly CancellationTokenSource _cts = new();
    private Task? _loop;

    public ActionEngine(IActionHost host, IClock? clock = null, TimeZoneInfo? tz = null, ActionEngineOptions? options = null, ILogger? log = null)
    {
        _host = host;
        _clock = clock ?? SystemClock.Instance;
        _tz = tz ?? TimeZoneInfo.Utc;
        _opt = options ?? new ActionEngineOptions();
        _log = log ?? NullLogger.Instance;
    }

    public TimeZoneInfo TimeZone => _tz;

    /// <summary>Apres chaque execution de liste (journal, tests, API).</summary>
    public event Action<ActionRunResult>? Executed;
    public event Action<AutomationIncident>? Incident;
    /// <summary>Un evenement a ete declenche (avant execution) : heure nominale, pour marquer LastFired en base.</summary>
    public event Action<ScheduledEvent, DateTime>? EventFired;

    // ------------------------------------------------------------------
    // Definitions
    // ------------------------------------------------------------------

    /// <summary>Remplace les evenements. Les prochaines occurrences sont recalculees ; un evenement deja connu garde sa derniere occurrence tiree (pas de double tir).</summary>
    public void SetEvents(IEnumerable<ScheduledEvent> events)
    {
        var now = _clock.UtcNow;
        lock (_gate)
        {
            var previous = _events.ToDictionary(s => s.Event.Id);
            _events.Clear();
            foreach (var e in events)
            {
                var s = new Scheduled { Event = e };
                if (previous.TryGetValue(e.Id, out var old) && e.Id != 0) s.LastNominalUtc = old.LastNominalUtc;
                var after = s.LastNominalUtc is { } last && last > now - _opt.Missed ? last : now - _opt.Missed;
                s.NextNominalUtc = e.IsEnabled ? e.Schedule.NextNominalUtc(after, _tz) : null;
                _events.Add(s);
            }
        }
    }

    public void SetBindings(IEnumerable<TriggerBinding> bindings)
    {
        lock (_gate)
        {
            _bindings.Clear();
            _bindings.AddRange(bindings);
        }
    }

    public void SetLists(IEnumerable<ActionList> lists)
    {
        lock (_gate)
        {
            _lists.Clear();
            foreach (var l in lists) if (!string.IsNullOrEmpty(l.Name)) _lists[l.Name] = l;
        }
    }

    public IReadOnlyList<(ScheduledEvent Event, DateTime? NextNominalUtc, DateTime? FireUtc)> Upcoming()
    {
        lock (_gate)
            return _events.Select(s => (s.Event, s.NextNominalUtc, s.NextNominalUtc is { } n ? s.Event.Schedule.FireTimeUtc(n) : (DateTime?)null))
                .OrderBy(x => x.Item3 ?? DateTime.MaxValue).ToList();
    }

    // ------------------------------------------------------------------
    // Boucle
    // ------------------------------------------------------------------

    public void Start()
    {
        if (_loop is not null) return;
        _loop = Task.Run(async () =>
        {
            while (!_cts.IsCancellationRequested)
            {
                try { await TickAsync(_cts.Token); }
                catch (OperationCanceledException) { }
                catch (Exception ex) { _log.LogError(ex, "Boucle du moteur d'actions"); }
                try { await Task.Delay(_opt.PollInterval, _cts.Token); } catch (OperationCanceledException) { }
            }
        });
    }

    /// <summary>Execute les evenements dus. Retourne le nombre d'evenements tires (rates compris).</summary>
    public async Task<int> TickAsync(CancellationToken ct = default)
    {
        var now = _clock.UtcNow;
        var due = new List<(Scheduled S, DateTime Nominal, bool Missed)>();
        lock (_gate)
        {
            foreach (var s in _events)
            {
                while (s.NextNominalUtc is { } nominal && s.Event.Schedule.FireTimeUtc(nominal) <= now)
                {
                    bool missed = now - s.Event.Schedule.FireTimeUtc(nominal) > _opt.Missed;
                    due.Add((s, nominal, missed));
                    s.LastNominalUtc = nominal;
                    s.NextNominalUtc = s.Event.Schedule.NextNominalUtc(nominal, _tz);
                }
            }
        }
        foreach (var (s, nominal, missed) in due)
        {
            if (missed)
            {
                Incident?.Invoke(new AutomationIncident(now, "evenement-rate", $"Événement « {s.Event.Name} » prévu à {nominal:HH:mm:ss} UTC non exécuté (retard {(now - nominal):hh\\:mm\\:ss})", null));
                continue;
            }
            EventFired?.Invoke(s.Event, nominal);
            await RunAsync(s.Event.Actions, new ActionContext(TriggerKind.Time, s.Event.Name, now, nominal, s.Event.Name), ct);
        }
        return due.Count;
    }

    /// <summary>Tire un evenement a la main, tout de suite (heure nominale = maintenant).</summary>
    public Task<ActionRunResult?> FireEventAsync(string name, CancellationToken ct = default)
    {
        ScheduledEvent? e;
        lock (_gate) e = _events.Select(s => s.Event).FirstOrDefault(x => string.Equals(x.Name, name, StringComparison.OrdinalIgnoreCase));
        if (e is null) return Task.FromResult<ActionRunResult?>(null);
        var now = _clock.UtcNow;
        return RunAsync(e.Actions, new ActionContext(TriggerKind.Time, e.Name, now, now, e.Name), ct)!;
    }

    // ------------------------------------------------------------------
    // Declencheurs externes
    // ------------------------------------------------------------------

    /// <summary>Execute les liaisons dont la cle correspond. Retourne les resultats (vide si aucune liaison).</summary>
    public async Task<IReadOnlyList<ActionRunResult>> TriggerAsync(TriggerKind kind, string key, CancellationToken ct = default)
    {
        List<TriggerBinding> matches;
        lock (_gate) matches = _bindings.Where(b => b.IsEnabled && b.Kind == kind && b.Matches(key)).ToList();
        var results = new List<ActionRunResult>();
        var now = _clock.UtcNow;
        foreach (var b in matches)
            results.Add(await RunAsync(b.Actions, new ActionContext(kind, key, now, now, b.Name ?? $"{kind}:{b.Key}"), ct));
        return results;
    }

    /// <summary>A brancher sur AutomationEngine.EntryEvent : ItemStart / ItemEnd avec les cles "*", nom du type, "id:N".</summary>
    public void OnEntryEvent(EntryEvent e)
    {
        var kind = e.Kind switch { EntryEventKind.Started => TriggerKind.ItemStart, EntryEventKind.Ended or EntryEventKind.Cut => TriggerKind.ItemEnd, _ => (TriggerKind?)null };
        if (kind is not { } k) return;
        bool any;
        lock (_gate) any = _bindings.Any(b => b.IsEnabled && b.Kind == k);
        if (!any) return;
        _ = Task.Run(async () =>
        {
            try
            {
                await TriggerAsync(k, e.Entry.Kind.ToString());
                if (e.Entry.MediaItemId is { } id) await TriggerAsync(k, "id:" + id);
            }
            catch (Exception ex) { _log.LogError(ex, "Declencheur {Kind}", k); }
        });
    }

    public void OnModeChanged(PlayoutMode mode) => _ = TriggerSafeAsync(TriggerKind.ModeChanged, mode.ToString());
    public void OnSilence() => _ = TriggerSafeAsync(TriggerKind.Silence, "*");
    public Task OnStartupAsync(CancellationToken ct = default) => TriggerAsync(TriggerKind.Startup, "*", ct);

    private async Task TriggerSafeAsync(TriggerKind kind, string key)
    {
        try { await TriggerAsync(kind, key); }
        catch (Exception ex) { _log.LogError(ex, "Declencheur {Kind}", kind); }
    }

    // ------------------------------------------------------------------
    // Execution
    // ------------------------------------------------------------------

    public async Task<ActionRunResult> RunAsync(ActionList list, ActionContext ctx, CancellationToken ct = default)
    {
        await _runLock.WaitAsync(ct);
        try
        {
            var errors = new List<string>();
            int executed = await RunInnerAsync(list, ctx, errors, 0, new HashSet<string>(StringComparer.OrdinalIgnoreCase), ct);
            var result = new ActionRunResult(list.Name, ctx, executed, errors);
            if (errors.Count > 0) _log.LogWarning("Actions {List} ({Trigger} {Key}) : {N} erreur(s) : {Errors}", list.Name, ctx.Trigger, ctx.Key, errors.Count, string.Join(" | ", errors));
            else _log.LogInformation("Actions {List} ({Trigger} {Key}) : {N} action(s) executee(s)", list.Name ?? ctx.SourceName, ctx.Trigger, ctx.Key, executed);
            Executed?.Invoke(result);
            return result;
        }
        finally { _runLock.Release(); }
    }

    private async Task<int> RunInnerAsync(ActionList list, ActionContext ctx, List<string> errors, int depth, HashSet<string> stack, CancellationToken ct)
    {
        int executed = 0;
        foreach (var action in list.Actions)
        {
            ct.ThrowIfCancellationRequested();
            try
            {
                switch (action)
                {
                    case InsertMediaAction m:
                        await _host.InsertMediaAsync(m.MediaItemId, m.FilePath, m.Position, m.Timing, m.Timing == EntryTiming.Normal ? null : ctx.NominalUtc.AddSeconds(m.OffsetSeconds), ct);
                        break;
                    case InsertFromSourceAction s:
                    {
                        int n = await _host.InsertFromSourceAsync(s.CategoryId, s.VirtualFolderId, s.Count, s.Position, s.Timing, s.Timing == EntryTiming.Normal ? null : ctx.NominalUtc.AddSeconds(s.OffsetSeconds), ct);
                        if (n < s.Count) errors.Add($"InsertFromSource : {n}/{s.Count} élément(s) inséré(s)");
                        break;
                    }
                    case InsertHookAction ih:
                        await _host.InsertHookAsync(ih.Count, ih.Position, ih.Timing, ih.Timing == EntryTiming.Normal ? null : ctx.NominalUtc.AddSeconds(ih.OffsetSeconds), ct);
                        break;
                    case InsertListAction il:
                    {
                        int n = await _host.InsertListAsync(il.List, il.Position, il.Timing, il.Timing == EntryTiming.Normal ? null : ctx.NominalUtc.AddSeconds(il.OffsetSeconds), ctx.NominalUtc, ct);
                        if (n == 0) errors.Add($"InsertList : liste « {il.List} » inconnue ou sans heure planifiée à {ctx.NominalUtc:HH:mm} UTC");
                        break;
                    }
                    case PlayNextAction: _host.PlayNext(); break;
                    case FadeAction f: _host.Fade(f.Seconds is { } sec ? TimeSpan.FromSeconds(sec) : null); break;
                    case StopAction st: _host.Stop(st.Fade); break;
                    case SkipNextAction: _host.SkipNext(); break;
                    case ResumeAction: _host.Resume(); break;
                    case SetModeAction sm: _host.SetMode(sm.Mode); break;
                    case TriggerCartAction tc: _host.TriggerCart(tc.Page, tc.Index); break;
                    case StopCartsAction sc: _host.StopCarts(sc.Fade); break;
                    case LogAction l: _host.Log(l.Level, l.Message); break;
                    case RunListAction r:
                    {
                        ActionList? sub;
                        lock (_gate) sub = _lists.GetValueOrDefault(r.Name);
                        if (sub is null) { errors.Add($"RunList : liste « {r.Name} » inconnue"); break; }
                        if (depth + 1 >= _opt.MaxListDepth || !stack.Add(r.Name)) { errors.Add($"RunList : boucle ou profondeur excessive sur « {r.Name} »"); break; }
                        executed += await RunInnerAsync(sub, ctx, errors, depth + 1, stack, ct);
                        stack.Remove(r.Name);
                        break;
                    }
                    default:
                        errors.Add($"Action non prise en charge : {action.Kind}");
                        break;
                }
                executed++;
            }
            catch (OperationCanceledException) { throw; }
            catch (Exception ex)
            {
                errors.Add($"{action.Kind} : {ex.Message}");
                _log.LogWarning(ex, "Action {Kind} en echec ({Trigger} {Key})", action.Kind, ctx.Trigger, ctx.Key);
            }
        }
        return executed;
    }

    public void Dispose()
    {
        _cts.Cancel();
        try { _loop?.Wait(TimeSpan.FromSeconds(2)); } catch (Exception) { }
        _cts.Dispose();
        _runLock.Dispose();
    }
}
