using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Alerts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.Secours;
using Radio.Server.Data;

namespace Radio.Server.Api.Hosting;

/// <summary>
/// Ce qui alimente les alertes (ADR-0053) : un observateur des stations de ce processus, a cote de lui, jamais dedans. Il lit des etats deja publies (silence,
/// sorties, Stereo Tool, sante) une fois par seconde dans sa propre tache : aucun fil d'antenne ne l'attend, et le fil qui joue n'execute jamais son code hors
/// de l'ecriture d'un signal. Seuls les changements d'etat produisent un signal ; le regroupement est l'affaire du <see cref="AlertHub"/>.
/// </summary>
public sealed class StationAlertWatcher : IStationRuntimeObserver, IAsyncDisposable
{
    /// <summary>Controles de sante qui valent un evenement : nom du controle, seuil, evenement, sujet, texte.</summary>
    private static readonly (string Check, HealthStatus AtLeast, AlertEventDefinition Event, string Subject, string Detail)[] HealthEvents =
    {
        ("audio", HealthStatus.Failed, AlertEvents.StationDown, "moteur", "Le moteur audio de la station est figé : plus aucun son ne sort. La station va être relancée."),
        ("base", HealthStatus.Degraded, AlertEvents.Database, "", "La base de données ne répond plus. L'antenne continue, ses écritures attendent."),
        ("logger", HealthStatus.Degraded, AlertEvents.Airchecks, "", "L'enregistrement de l'antenne est arrêté ou bloqué : les piges de ce moment manqueront."),
    };

    /// <summary>Incidents d'antenne qui valent un evenement ponctuel, par genre d'incident.</summary>
    private static readonly Dictionary<string, AlertEventDefinition> IncidentEvents = new(StringComparer.Ordinal)
    {
        ["fichier"] = AlertEvents.UnreadableFile,
    };

    private sealed class Watched
    {
        public required StationRuntime Runtime;
        public required Action<IncidentDto> OnIncident;
        public Action<AutoGenerationSignal, string>? OnGeneration;
        public DateTime? OnAirSinceUtc;
        public DateTime NextHealthUtc;
    }

    private readonly IStationHosting _hosting;
    private readonly Func<RadioDbContext> _db;
    private readonly Action<AlertSignal> _raise;
    private readonly TimeSpan _period;
    private readonly TimeSpan _healthPeriod;
    private readonly TimeSpan _hostingPeriod;
    private readonly SecoursWatch? _secours;
    private readonly TimeSpan _secoursPeriod;
    private readonly Func<string, Radio.Server.Core.Airchecks.AircheckArchiveStatus?>? _archive;
    private readonly ILogger _log;
    private readonly CancellationTokenSource _stop = new();
    private readonly Dictionary<string, Watched> _watched = new(StringComparer.OrdinalIgnoreCase);
    // Sujets en probleme, au-dela du redemarrage d'une station : la reprise d'une station en panne s'annonce alors que c'est une nouvelle instance.
    private readonly HashSet<(string Station, string Event, string Subject)> _active = new();
    private readonly HashSet<string> _seenOnAir = new(StringComparer.OrdinalIgnoreCase);
    private Task? _runtimes;
    private Task? _stations;
    private Task? _secoursLoop;
    private int _disposed;

    /// <param name="secours">Stations couvertes par le flux de secours (RADIO_SECOURS_STATIONS) ; rien a lire sans elles.</param>
    /// <param name="archive">Etat du stockage S3 des piges d'une station (ADR-0057), lu en memoire ; null sans ce service.</param>
    public StationAlertWatcher(IStationHosting hosting, Func<RadioDbContext> db, Action<AlertSignal> raise, TimeSpan? period = null, TimeSpan? healthPeriod = null, TimeSpan? hostingPeriod = null, ILogger? log = null,
        SecoursWatch? secours = null, TimeSpan? secoursPeriod = null, Func<string, Radio.Server.Core.Airchecks.AircheckArchiveStatus?>? archive = null)
    {
        _secours = secours;
        _archive = archive;
        _secoursPeriod = secoursPeriod ?? TimeSpan.FromSeconds(10);
        _hosting = hosting;
        _db = db;
        _raise = raise;
        _period = period ?? TimeSpan.FromSeconds(1);
        _healthPeriod = healthPeriod ?? TimeSpan.FromSeconds(5);
        _hostingPeriod = hostingPeriod ?? TimeSpan.FromSeconds(5);
        _log = log ?? NullLogger.Instance;
    }

    public async Task StartAsync()
    {
        await _hosting.ObserveAsync(this);
        _runtimes = Task.Run(() => LoopAsync(_period, CheckRuntimesAsync));
        // Mode une station : ce processus ne tient que la sienne, l'etat d'hebergement n'apprend rien de plus que sa sante.
        if (_hosting.Mode != "single") _stations = Task.Run(() => LoopAsync(_hostingPeriod, CheckHostingAsync));
        if (_secours is { Coverage.IsEmpty: false }) _secoursLoop = Task.Run(() => LoopAsync(_secoursPeriod, CheckSecoursAsync));
    }

    public Task OnStartedAsync(StationRuntime runtime)
    {
        string code = runtime.StationCode;
        var watched = new Watched
        {
            Runtime = runtime,
            OnIncident = i =>
            {
                // Appele par le fil qui leve l'incident (l'automation) : aucune exception ne doit y remonter.
                try
                {
                    // Seulement ce que le serveur a constate : un poste peut ecrire ce qu'il veut dans ses incidents.
                    if (i.Source == "server" && i.Kind is not null && IncidentEvents.TryGetValue(i.Kind, out var ev)) _raise(AlertSignal.Occurred(ev, code, i.Message, i.AtUtc));
                }
                catch (Exception ex) { _log.LogDebug("Alertes : incident non transmis : {Error}", ex.GetType().Name); }
            },
        };
        runtime.Service.IncidentRaised += watched.OnIncident;
        if (runtime.AutoGeneration is { } generation)
        {
            watched.OnGeneration = (signal, message) =>
            {
                switch (signal)
                {
                    case AutoGenerationSignal.Failed: _raise(AlertSignal.Problem(AlertEvents.GenerationFailed, code, message)); Remember(code, AlertEvents.GenerationFailed, "", true); break;
                    case AutoGenerationSignal.Succeeded: Report(AlertEvents.GenerationFailed, code, "", false, null); break;
                    case AutoGenerationSignal.HorizonLow: _raise(AlertSignal.Problem(AlertEvents.LowHorizon, code, message)); Remember(code, AlertEvents.LowHorizon, "", true); break;
                    case AutoGenerationSignal.HorizonOk: Report(AlertEvents.LowHorizon, code, "", false, null); break;
                }
            };
            generation.Signal += watched.OnGeneration;
        }
        lock (_watched)
        {
            _watched[code] = watched;
            _seenOnAir.Add(code);
        }
        return Task.CompletedTask;
    }

    /// <summary>
    /// La station s'arrete : on ne suit plus ses sources, et ce qui n'a plus de sens sans elle se clot sans message (son silence ne « revient » pas). Restent
    /// les problemes de la station elle-meme, dont la fin s'annonce quand elle repart.
    /// </summary>
    public Task OnStoppingAsync(StationRuntime runtime)
    {
        string code = runtime.StationCode;
        Watched? watched;
        lock (_watched)
        {
            if (!_watched.TryGetValue(code, out watched) || !ReferenceEquals(watched.Runtime, runtime)) watched = null;
            else _watched.Remove(code);
        }
        if (watched is not null) Unsubscribe(watched);
        List<(string Station, string Event, string Subject)> ended;
        lock (_active)
        {
            // Le flux de secours ne suit pas la vie du moteur : une relance de la station ne lui rend pas sa source.
            ended = _active.Where(a => string.Equals(a.Station, code, StringComparison.OrdinalIgnoreCase) && a.Event != AlertEvents.StationDown.Key && a.Event != AlertEvents.StationStopped.Key && a.Event != AlertEvents.SecoursInactive.Key).ToList();
            foreach (var a in ended) _active.Remove(a);
        }
        foreach (var a in ended) if (AlertEvents.Find(a.Event) is { } ev) _raise(AlertSignal.Cancelled(ev, a.Station, a.Subject));
        return Task.CompletedTask;
    }

    private static void Unsubscribe(Watched w)
    {
        w.Runtime.Service.IncidentRaised -= w.OnIncident;
        if (w.OnGeneration is not null && w.Runtime.AutoGeneration is { } generation) generation.Signal -= w.OnGeneration;
    }

    private async Task LoopAsync(TimeSpan period, Func<CancellationToken, Task> check)
    {
        var ct = _stop.Token;
        while (!ct.IsCancellationRequested)
        {
            try { await check(ct); }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception ex) { _log.LogDebug("Alertes : contrôle en échec : {Error}", ex.GetType().Name); }
            try { await Task.Delay(period, ct); } catch (OperationCanceledException) { break; }
        }
    }

    private Task CheckRuntimesAsync(CancellationToken ct)
    {
        List<Watched> stations;
        lock (_watched) stations = _watched.Values.ToList();
        var now = DateTime.UtcNow;
        foreach (var w in stations)
        {
            try
            {
                CheckSilence(w, now);
                CheckOutputs(w);
                CheckProcessing(w);
                CheckArchive(w);
                if (now >= w.NextHealthUtc)
                {
                    w.NextHealthUtc = now + _healthPeriod;
                    CheckHealth(w);
                }
            }
            catch (Exception ex) { _log.LogDebug("Alertes : contrôle de {Code} en échec : {Error}", w.Runtime.StationCode, ex.GetType().Name); }
        }
        return Task.CompletedTask;
    }

    /// <summary>Le silence ne compte que si le serveur tient l'antenne : en veille chaude, le bus du serveur est muet par construction.</summary>
    private void CheckSilence(Watched w, DateTime now)
    {
        if (w.Runtime.Silence is not { } silence) return;
        bool onAir = w.Runtime.Service.State == ServerAirState.OnAir;
        if (onAir) w.OnAirSinceUtc ??= now;
        else w.OnAirSinceUtc = null;
        string code = w.Runtime.StationCode;
        if (onAir && silence.IsSilent)
        {
            // Un silence commence au plus tot quand le serveur prend l'antenne.
            var since = silence.SilentSinceUtc is { } s && s > w.OnAirSinceUtc ? s : w.OnAirSinceUtc;
            Report(AlertEvents.Silence, code, "", true, "Plus aucun son à l'antenne.", since);
        }
        else Report(AlertEvents.Silence, code, "", false, onAir ? null : "Un studio a repris l'antenne.");
    }

    private void CheckOutputs(Watched w)
    {
        if (w.Runtime.Encoders is not { } encoders) return;
        string code = w.Runtime.StationCode;
        var seen = new HashSet<string>(StringComparer.Ordinal);
        foreach (var s in encoders.Statuses)
        {
            seen.Add(s.Name);
            if (OutputProblem(s) is { } problem) Report(AlertEvents.OutputDown, code, s.Name, true, problem);
            else if (s.State == EncoderState.Streaming) Report(AlertEvents.OutputDown, code, s.Name, false, null);
            else if (s.State == EncoderState.Stopped) Report(AlertEvents.OutputDown, code, s.Name, false, $"La sortie « {s.Name} » a été arrêtée.");
            // Connexion en cours : ni l'un ni l'autre, on attend de voir.
        }
        List<string> gone;
        lock (_active) gone = _active.Where(a => a.Event == AlertEvents.OutputDown.Key && string.Equals(a.Station, code, StringComparison.OrdinalIgnoreCase) && !seen.Contains(a.Subject)).Select(a => a.Subject).ToList();
        foreach (var name in gone) Report(AlertEvents.OutputDown, code, name, false, $"La sortie « {name} » a été retirée ou désactivée.");
    }

    /// <summary>Texte d'une sortie en probleme ; jamais son adresse ni l'erreur de ffmpeg, qui peut la contenir.</summary>
    public static string? OutputProblem(EncoderStatusDto s) => s switch
    {
        { StalledSeconds: double sec } => $"La sortie « {s.Name} » n'envoie plus rien depuis {sec:F0} s.",
        { State: EncoderState.Retrying } => $"La sortie « {s.Name} » ne joint plus son serveur de diffusion : reconnexion en cours.",
        { State: EncoderState.Failed } => $"La sortie « {s.Name} » est en panne.",
        _ => null,
    };

    private void CheckProcessing(Watched w)
    {
        if (w.Runtime.StereoTool is not { } tool) return;
        var status = tool.Engine.Status;
        string code = w.Runtime.StationCode;
        switch (status.State)
        {
            case ProcessingState.Failsafe:
                Report(AlertEvents.Processing, code, "", true, "Stereo Tool ne traite plus le son : les sorties traitées passent le son brut." + (string.IsNullOrWhiteSpace(status.LastError) ? "" : " Cause : " + status.LastError));
                break;
            case ProcessingState.Bypass:
                Report(AlertEvents.Processing, code, "", true, "Bypass demandé : les sorties traitées passent le son brut.");
                break;
            case ProcessingState.Processed:
                Report(AlertEvents.Processing, code, "", false, null);
                break;
            case ProcessingState.Off:
                Report(AlertEvents.Processing, code, "", false, "Le traitement intégré a été désactivé.");
                break;
                // Starting : redemarrage voulu ou demarrage, on attend le verdict.
        }
    }

    /// <summary>Stockage S3 des piges : un seul evenement, trois sujets ; la fin s'annonce quand les trois sont revenus. S3 desactive : plus rien a suivre, ce qui etait en cours se clot sans alarme.</summary>
    private void CheckArchive(Watched w)
    {
        if (_archive?.Invoke(w.Runtime.StationCode) is not { } s) return;
        string code = w.Runtime.StationCode;
        Report(AlertEvents.AircheckArchive, code, "retard", s.Late, s.Late ? s.Problem : s.Active ? null : "L'envoi vers S3 a été désactivé.");
        Report(AlertEvents.AircheckArchive, code, "disque", s.LowDisk, s.LowDisk ? $"Plus que {s.FreeBytes / (1024 * 1024 * 1024)} Go libres avec {s.PendingFiles} fichier(s) en attente d'envoi : le logger s'arrêtera sous son minimum d'espace libre." : null);
        bool missing = s.Active && s.MissingHours > 0;
        Report(AlertEvents.AircheckArchive, code, "absentes", missing, missing ? $"{s.MissingHours} heure(s) envoyée(s) ne sont plus dans le bucket (bucket changé, ou objets effacés)." : null);
    }

    private void CheckHealth(Watched w)
    {
        if (w.Runtime.Health is not { } health) return;
        var report = health.Evaluate();
        string code = w.Runtime.StationCode;
        foreach (var (check, atLeast, ev, subject, detail) in HealthEvents)
        {
            var result = report.Checks.FirstOrDefault(c => c.Name == check);
            if (result is null) continue;
            Report(ev, code, subject, result.Status >= atLeast, result.Status >= atLeast ? detail : null);
        }
    }

    /// <summary>Plusieurs stations : celles qui ne tournent pas alors qu'elles devraient, celles qu'on a arretees.</summary>
    private async Task CheckHostingAsync(CancellationToken ct)
    {
        List<(string Code, bool IsEnabled)> stations;
        using (var db = _db())
            stations = (await db.Stations.AsNoTracking().Select(s => new { s.Code, s.IsEnabled }).ToListAsync(ct)).Select(s => (s.Code, s.IsEnabled)).ToList();
        foreach (var (code, enabled) in stations)
        {
            var h = _hosting.Describe(code, enabled);
            switch (h.State)
            {
                case StationHostingStates.OnAir:
                    lock (_watched) _seenOnAir.Add(code);
                    Report(AlertEvents.StationDown, code, "demarrage", false, null);
                    Report(AlertEvents.StationStopped, code, "", false, null);
                    break;
                case StationHostingStates.Error or StationHostingStates.Pending:
                    Report(AlertEvents.StationDown, code, "demarrage", true, h.State == StationHostingStates.Pending
                        ? "La station attend une place libre : la limite de stations de ce serveur est atteinte."
                        : "La station ne démarre pas. " + h.Reason);
                    break;
                case StationHostingStates.Stopped:
                    bool wasHere;
                    lock (_watched) wasHere = _seenOnAir.Contains(code);
                    if (wasHere) Report(AlertEvents.StationStopped, code, "", true, $"La station a quitté l'antenne de ce serveur ({h.Reason}).");
                    break;
                    // Demarrage ou arret en cours : transitoire.
            }
        }
        // Station supprimee : elle a disparu de la table, sa fin d'antenne s'annonce une fois.
        List<string> gone;
        lock (_watched) gone = _seenOnAir.Where(c => !stations.Any(s => string.Equals(s.Code, c, StringComparison.OrdinalIgnoreCase))).ToList();
        foreach (var code in gone)
        {
            lock (_watched) _seenOnAir.Remove(code);
            Report(AlertEvents.StationStopped, code, "", true, "La station a été supprimée.");
        }
    }

    /// <summary>
    /// Une station couverte sans sortie locale active : le secours ne peut plus prendre le relais. Lu en base (les sorties se reglent aussi d'un autre processus), jamais dans un fil d'antenne ; une
    /// base muette ne change rien a ce qu'on sait deja. Une station qui n'est plus couverte (desactivee, supprimee) n'a plus de secours a attendre : son suivi se clot sans message.
    /// </summary>
    private async Task CheckSecoursAsync(CancellationToken ct)
    {
        List<(int Id, string Code)> stations;
        if (_hosting.Mode == "single") stations = _hosting.Runtimes.Select(r => (r.StationId, r.StationCode)).ToList();
        else
        {
            using var db = _db();
            stations = (await db.Stations.AsNoTracking().Where(s => s.IsEnabled).Select(s => new { s.Id, s.Code }).ToListAsync(ct)).Select(s => (s.Id, s.Code)).ToList();
        }
        var states = await _secours!.ReadAsync(stations, ct);
        foreach (var state in states.Values) Report(AlertEvents.SecoursInactive, state.StationCode, "", !state.CanTakeOver, state.Problem);
        List<string> gone;
        lock (_active) gone = _active.Where(a => a.Event == AlertEvents.SecoursInactive.Key && !states.ContainsKey(a.Station)).Select(a => a.Station).ToList();
        foreach (string code in gone)
        {
            lock (_active) _active.Remove((code, AlertEvents.SecoursInactive.Key, ""));
            _raise(AlertSignal.Cancelled(AlertEvents.SecoursInactive, code));
        }
    }

    private void Remember(string code, AlertEventDefinition ev, string subject, bool problem)
    {
        lock (_active)
        {
            if (problem) _active.Add((code, ev.Key, subject));
            else _active.Remove((code, ev.Key, subject));
        }
    }

    /// <summary>Le signal ne part qu'au changement d'etat.</summary>
    private void Report(AlertEventDefinition ev, string code, string subject, bool problem, string? detail, DateTime? sinceUtc = null)
    {
        bool changed;
        lock (_active) changed = problem ? _active.Add((code, ev.Key, subject)) : _active.Remove((code, ev.Key, subject));
        if (!changed) return;
        _raise(problem ? AlertSignal.Problem(ev, code, detail, subject, sinceUtc) : AlertSignal.Resolved(ev, code, detail, subject));
    }

    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) == 1) return;
        _hosting.Unobserve(this);
        _stop.Cancel();
        foreach (var t in new[] { _runtimes, _stations, _secoursLoop })
            if (t is not null) { try { await t; } catch (Exception) { } }
        List<Watched> watched;
        lock (_watched) { watched = _watched.Values.ToList(); _watched.Clear(); }
        foreach (var w in watched) Unsubscribe(w);
        _stop.Dispose();
    }
}
