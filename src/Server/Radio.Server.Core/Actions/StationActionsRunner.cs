using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;

namespace Radio.Server.Core.Actions;

/// <summary>
/// Assemble le moteur d'actions d'une station cote serveur : definitions chargees depuis la base (et rechargees
/// periodiquement pour suivre les modifications faites par la CLI ou l'API), hote serveur, declencheurs branches
/// sur l'automation (debut / fin d'element, changement de mode), incidents remontes au service d'antenne,
/// LastFired ecrit en differe.
/// </summary>
public sealed class StationActionsRunner : IAsyncDisposable
{
    private readonly StationPlayoutService _service;
    private readonly EventService _events;
    private readonly ILogger _log;
    private readonly TimeSpan _reload;
    private readonly CancellationTokenSource _cts = new();
    private Task? _reloader;
    private DateTime _lastReloadUtc;
    private (int Events, int Bindings, int Lists)? _lastCounts;

    /// <param name="freeHourOnAir">
    /// Heure libre a l'antenne : un evenement tire a son heure ne la coupe jamais (<see cref="FreeHourEventHost"/>) ; null = les actions telles
    /// quelles (pas de chargement automatique).
    /// </param>
    public StationActionsRunner(StationPlayoutService service, EventService events, IActionHost host, TimeZoneInfo tz, IClock? clock = null, TimeSpan? reloadEvery = null, ActionEngineOptions? options = null, ILogger? log = null,
        Func<CancellationToken, Task<DateTime?>>? freeHourOnAir = null)
    {
        _service = service;
        _events = events;
        _log = log ?? NullLogger.Instance;
        _reload = reloadEvery ?? TimeSpan.FromSeconds(60);
        if (freeHourOnAir is not null) host = new FreeHourEventHost(host, freeHourOnAir, service.RaiseIncident, tz, clock is null ? null : () => clock.UtcNow, log);
        Engine = new ActionEngine(host, clock, tz, options, log);
        if (freeHourOnAir is not null) Engine.EventFired += FreeHourEventHost.EnterEvent;
        Engine.Incident += i => _service.RaiseIncident(new IncidentDto(i.AtUtc, i.Kind, i.Message, i.EntryId, "server"));
        Engine.EventFired += (e, nominal) => _service.Writer.Enqueue($"event-fired:{e.Id}:{nominal.Ticks}", (db, ct) => _events.MarkFiredAsync(e.Id, nominal, ct));
        Engine.Executed += r => { if (!r.Success) _service.RaiseIncident(new IncidentDto(r.Context.FiredUtc, "action", $"{r.ListName ?? r.Context.SourceName} : {string.Join(" ; ", r.Errors)}", null, "server")); };
    }

    public ActionEngine Engine { get; }
    public DateTime LastReloadUtc => _lastReloadUtc;

    /// <summary>Charge les definitions, branche les declencheurs, demarre la boucle et tire le declencheur Startup.</summary>
    public async Task StartAsync(CancellationToken ct = default)
    {
        await ReloadAsync(ct);
        _service.Engine.EntryEvent += Engine.OnEntryEvent;
        _service.Engine.ModeChanged += Engine.OnModeChanged;
        Engine.Start();
        _reloader = Task.Run(async () =>
        {
            while (!_cts.IsCancellationRequested)
            {
                try { await Task.Delay(_reload, _cts.Token); } catch (OperationCanceledException) { break; }
                try { await ReloadAsync(_cts.Token); }
                catch (Exception ex) { _log.LogWarning("Definitions d'actions non rechargees (base ?) : {Error}", ex.Message); }
            }
        });
        await Engine.OnStartupAsync(ct);
    }

    public async Task ReloadAsync(CancellationToken ct = default)
    {
        var defs = await _events.LoadDefinitionsAsync(_service.StationId, ct);
        Engine.SetLists(defs.Lists);
        Engine.SetBindings(defs.Bindings);
        Engine.SetEvents(defs.Events);
        _lastReloadUtc = DateTime.UtcNow;
        // Relu chaque minute : une ligne quand les nombres changent, pas a chaque relecture.
        var counts = (defs.Events.Count, defs.Bindings.Count, defs.Lists.Count);
        if (counts == _lastCounts) return;
        _lastCounts = counts;
        _log.LogInformation("Actions station {Station} : {Events} evenement(s), {Bindings} liaison(s), {Lists} liste(s)", _service.StationCode, defs.Events.Count, defs.Bindings.Count, defs.Lists.Count);
    }

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        _service.Engine.EntryEvent -= Engine.OnEntryEvent;
        _service.Engine.ModeChanged -= Engine.OnModeChanged;
        if (_reloader is not null) { try { await _reloader; } catch (Exception) { } }
        Engine.Dispose();
        _cts.Dispose();
    }
}
