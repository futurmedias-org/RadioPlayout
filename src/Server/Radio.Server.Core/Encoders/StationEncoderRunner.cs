using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio.Mixing;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Encoders;
using Radio.Server.Encoders.Processing;

namespace Radio.Server.Core.Encoders;

/// <summary>
/// Encodeurs d'une station cote serveur : prise de son sur le bus ON AIR, profils et reglages now-playing lus en base
/// (recharges periodiquement), titre pousse au depart de chaque element quand le serveur tient l'antenne, incidents
/// d'antenne quand un flux tombe. En veille chaude le flux continue avec le silence du bus : les auditeurs restent connectes.
/// La prise du bus passe par un <see cref="SignalRouter"/> (ADR-0041) : chaque encodeur a sa propre prise, « traité » ou « brut » selon son
/// profil ; sans Stereo Tool integre les deux sont le bus, sans retard. Une sortie prend son point de montage au premier son du routeur (complement ADR-0051 du
/// 2026-11-05) : <see cref="StartAsync"/> n'attend pas ce moment, et l'hote pose le retard et le niveau du traitement avant lui.
/// </summary>
public sealed class StationEncoderRunner : IAsyncDisposable
{
    private readonly StationPlayoutService _service;
    private readonly EncoderProfileService _profiles;
    private readonly ILogger _log;
    private readonly TimeSpan _reload;
    private readonly CancellationTokenSource _cts = new();
    private readonly Dictionary<string, EncoderState> _lastStates = new();
    private Task? _reloader;

    public StationEncoderRunner(StationPlayoutService service, EncoderProfileService profiles, string ffmpegPath, MixBus onAirBus, ILoggerFactory? loggerFactory = null, TimeSpan? reloadEvery = null, double tapSeconds = 4,
        StreamEncoderOptions? encoderOptions = null, SignalRouterOptions? routerOptions = null)
    {
        _service = service;
        _profiles = profiles;
        _log = (ILogger?)loggerFactory?.CreateLogger<StationEncoderRunner>() ?? NullLogger.Instance;
        _reload = reloadEvery ?? TimeSpan.FromSeconds(60);
        Tap = onAirBus.AddTap("encodeurs", tapSeconds);
        Router = new SignalRouter(new TapPcmSource(Tap), routerOptions, loggerFactory?.CreateLogger<SignalRouter>());
        Manager = new EncoderManager(service.StationId, service.StationCode, ffmpegPath, p => Router.Subscribe(p.SignalSource, p.Name), loggerFactory: loggerFactory) { EncoderOptions = encoderOptions };
        Manager.StatusChanged += OnStatus;
        // Blocage vu hors connexion par le chien de garde d'un encodeur (un flux connecte bloque passe par OnStatus : « coupé », puis « rétabli »).
        Manager.Incident += m => _service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "encodeur", m, null, "server"));
    }

    public BusTap Tap { get; }
    /// <summary>Routeur entre la prise et les encodeurs ; le traitement Stereo Tool integre s'y rattache.</summary>
    public SignalRouter Router { get; }
    public EncoderManager Manager { get; }
    public IReadOnlyList<EncoderStatusDto> Statuses => Manager.Statuses;

    /// <summary>
    /// Ce qui ne va pas sur un flux, ecrit pour la sante et la ligne OnAir (complement ADR-0013 du 2026-10-08) : « icecast BLOQUÉ (aucun octet
    /// depuis 12 s, relance n° 1) », « icecast en reconnexion (…) » ; null quand il avance.
    /// </summary>
    public static string? Problem(EncoderStatusDto s) => s switch
    {
        { StalledSeconds: double sec } => $"{s.Name} BLOQUÉ (aucun octet depuis {sec:F0} s{(s.Restarts > 0 ? $", relance n° {s.Restarts}" : "")})",
        { State: EncoderState.Retrying } => $"{s.Name} en reconnexion{(string.IsNullOrWhiteSpace(s.LastError) ? "" : $" ({s.LastError})")}",
        { State: EncoderState.Failed } => $"{s.Name} en panne{(string.IsNullOrWhiteSpace(s.LastError) ? "" : $" ({s.LastError})")}",
        _ => null,
    };

    /// <summary>Prises du routeur saturees : leur lecteur (la pompe d'un encodeur) ne lit plus.</summary>
    public IEnumerable<string> OutputIssues() => Router.Outputs.Where(o => o.IsOverflowing)
        .Select(o => $"prise « {o.Name} » saturée (aucune lecture depuis {o.ConsumerIdleMs / 1000} s, {o.DroppedFrames} trames perdues)");

    /// <summary>
    /// Sante « encodeurs » : degradee quand un flux est bloque, en reconnexion ou en panne, ou quand une prise du routeur deborde ; la puce
    /// TECHNIQUE OK du poste ne reste pas verte sur une sortie morte.
    /// </summary>
    public (HealthStatus Status, string Message) Health()
    {
        var statuses = Statuses;
        var problems = statuses.Select(Problem).OfType<string>().Concat(OutputIssues()).ToList();
        int ok = statuses.Count(s => s.State == EncoderState.Streaming && s.StalledSeconds is null);
        return (problems.Count == 0 ? HealthStatus.Ok : HealthStatus.Degraded, $"{ok}/{statuses.Count} flux connectés" + (problems.Count == 0 ? "" : " ; " + string.Join(" ; ", problems)));
    }

    /// <summary>Partie « flux » de la ligne OnAir : un flux bloque est ecrit en clair (« icecast BLOQUÉ (aucun octet depuis 12 s) »).</summary>
    public string OutputsLine()
    {
        var statuses = Statuses;
        if (statuses.Count == 0) return "";
        var parts = statuses.Select(s => s.StalledSeconds is not null ? Problem(s)! : $"{s.Name} {s.State} {s.BytesSent / 1024} ko" + (s.Restarts > 0 ? $" ({s.Restarts} relance(s))" : ""));
        var issues = OutputIssues().ToList();
        return " | flux : " + string.Join(", ", parts) + (Tap.DroppedBlocks > 0 ? $" (prise : {Tap.DroppedBlocks} blocs perdus)" : "") + (issues.Count == 0 ? "" : " ; " + string.Join(" ; ", issues));
    }

    public async Task StartAsync(CancellationToken ct = default)
    {
        Router.Start();
        await ReloadAsync(ct);
        _service.Engine.EntryEvent += OnEntryEvent;
        _reloader = Task.Run(async () =>
        {
            while (!_cts.IsCancellationRequested)
            {
                try { await Task.Delay(_reload, _cts.Token); } catch (OperationCanceledException) { break; }
                try { await ReloadAsync(_cts.Token); }
                catch (Exception ex) { _log.LogWarning("Profils d'encodeurs non recharges (base ?) : {Error}", ex.Message); }
            }
        });
    }

    public async Task ReloadAsync(CancellationToken ct = default)
    {
        if (Volatile.Read(ref _outputsClosed) == 1) return;
        Manager.ConfigureNowPlaying(await _profiles.GetNowPlayingAsync(_service.StationId, _service.StationCode, ct));
        // Sorties relayees (ADR-0051) : le processus de secours les tient, le serveur ne les encode plus (une seule source par point de montage).
        await Manager.ApplyAsync(await _profiles.GetServerEncodersAsync(_service.StationId, ct));
    }

    private int _outputsClosed;

    /// <summary>
    /// Arret du service, juste apres le moteur (ADR-0051) : les connexions sources se ferment tout de suite, sans attendre le logger ni Stereo Tool. Le moteur
    /// arrete, le bus se tait : tant qu'une source reste connectee, Icecast garde les auditeurs dessus, en silence, au lieu de les passer au flux de secours.
    /// </summary>
    public async Task CloseOutputsAsync()
    {
        Volatile.Write(ref _outputsClosed, 1);
        await Manager.DisposeAsync();
    }

    private void OnEntryEvent(EntryEvent e)
    {
        if (e.Kind != EntryEventKind.Started || _service.State != ServerAirState.OnAir) return;
        Manager.SetNowPlaying(e.Entry.Kind, e.Entry.Artist, e.Entry.Title, (int)e.Entry.AirLength.TotalMilliseconds, e.AtUtc);
    }

    private void OnStatus(EncoderStatusDto s)
    {
        EncoderState previous;
        lock (_lastStates) { previous = _lastStates.GetValueOrDefault(s.Name, EncoderState.Stopped); _lastStates[s.Name] = s.State; }
        if (s.State == EncoderState.Retrying && previous == EncoderState.Streaming)
            _service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "encodeur", $"Flux « {s.Name} » coupé ({s.Target}) : {s.LastError}", null, "server"));
        else if (s.State == EncoderState.Streaming && previous == EncoderState.Retrying)
            _service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "encodeur", $"Flux « {s.Name} » rétabli ({s.Target})", null, "server"));
    }

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        _service.Engine.EntryEvent -= OnEntryEvent;
        if (_reloader is not null) { try { await _reloader; } catch (Exception) { } }
        await Manager.DisposeAsync();
        Router.Dispose();
        _cts.Dispose();
    }
}
