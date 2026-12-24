using System.Diagnostics;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Server.Encoders.Processing;

/// <summary>Reglages du superviseur de Stereo Tool (valeurs par defaut = production).</summary>
public sealed record StereoToolEngineOptions(
    int TickMs = 50,
    /// <summary>Plus aucune sortie depuis ce delai alors que l'entree arrive : Stereo Tool est bloque (secours brut, relance).</summary>
    int StallMs = 500,
    /// <summary>Delai laisse au premier son apres un demarrage.</summary>
    int StartupGraceMs = 10_000,
    int InitialBackoffMs = 1000,
    int MaxBackoffMs = 30_000,
    /// <summary>Binaire absent : nouvelle verification a ce rythme.</summary>
    int MissingRetryMs = 10_000,
    /// <summary>Mesure sur la musique (secours sans calibration, verification diagnostique) : fenetre et retard maximal cherche.</summary>
    int MeasureWindowMs = 3000,
    int MaxLatencyMs = 1000,
    int MeasureEveryMs = 2000,
    /// <summary>Verification diagnostique de la latence sur la musique ; 0 = jamais. Elle ne change jamais la latence en cours.</summary>
    int RecheckEveryMs = 60_000,
    /// <summary>Sans calibration ni mesure nette apres ce delai, la derniere latence calibree du meme preset est reprise.</summary>
    int HintAfterMs = 15_000,
    /// <summary>Apres ce delai sans panne, le recul des relances repart de <see cref="InitialBackoffMs"/>.</summary>
    int StableResetMs = 30_000,
    /// <summary>Un echec qui se repete ne releve un nouvel incident qu'apres ce delai.</summary>
    int RepeatIncidentMs = 300_000,
    /// <summary>Signal de calibration donne a chaque demarrage (null = reglages par defaut).</summary>
    LatencyCalibrationOptions? Calibration = null,
    /// <summary>Calibration echouee deux fois : confiance minimale (correlation d'enveloppe) d'une mesure sur la musique, confirmee deux fois.</summary>
    double FallbackMinConfidence = 0.9,
    /// <summary>
    /// Verifications successives qui contredisent la latence calibree de la meme facon (a ± 2 trames), a l'echantillon, avec une confiance d'au
    /// moins <see cref="RecalibrateMinConfidence"/> (enveloppe et forme d'onde) et un ecart plus court qu'un temps musical : recalibration.
    /// </summary>
    int RecalibrateAfterMismatches = 5,
    double RecalibrateMinConfidence = 0.9,
    /// <summary>
    /// Plus court temps musical plausible (240 BPM) : un ecart au moins aussi long est un multiple d'une periode de temps plausible, donc une
    /// ambiguite de la musique, jamais une raison de recalibrer.
    /// </summary>
    int MinBeatMs = 250,
    /// <summary>
    /// Controle de conservation des echantillons : minimum des trames en vol (donnees − recues) par fenetre ; une derive au-dela de
    /// <see cref="DriftLimitMs"/> sur deux fenetres de suite veut dire que Stereo Tool ajoute (silence) ou perd des trames : recalibration.
    /// </summary>
    int DriftWindowMs = 10_000,
    int DriftLimitMs = 250,
    /// <summary>Intervalle minimal entre deux recalibrations decidees par la verification ou la derive (une entree saturee recalibre toujours).</summary>
    int RecalibrateMinIntervalMs = 600_000);

/// <summary>Etat du superviseur, pour l'API, la ligne d'etat du journal et le fichier d'etat lu par la ligne de commande.</summary>
public sealed record StereoToolEngineStatus(
    ProcessingState State,
    string Detail,
    DateTime StateSinceUtc,
    bool Configured,
    bool BypassRequested,
    bool Running,
    int? ProcessId,
    bool BinaryFound,
    int? LatencyFrames,
    double? LatencyMs,
    string? LatencyNote,
    double OutputDelayMs,
    double? MarginMs,
    double Gain,
    int Restarts,
    string? LastError,
    string? LastStderr,
    string? Command,
    /// <summary>Latence calibree par le balayage de demarrage (faux : mesuree sur la musique ou reprise, ou pas encore connue).</summary>
    bool LatencyCalibrated = false,
    /// <summary>Verifications sur la musique depuis le demarrage de l'instance, et celles qui contredisaient la latence (diagnostic).</summary>
    int LatencyRechecks = 0,
    int LatencyMismatches = 0,
    /// <summary>Recalibrations (redemarrages sans couture) depuis le lancement du serveur.</summary>
    int Recalibrations = 0,
    /// <summary>Derniere derive mesuree du nombre de trames en vol (positive : Stereo Tool a rendu plus de trames qu'il n'en a recu).</summary>
    long? SampleDriftFrames = null);

/// <summary>
/// Superviseur de stereo_tool_cmd integre au serveur (ADR-0041) : demarre le processus avec le preset et la licence du moment, le rattache au
/// routeur, calibre sa latence (complement du 2026-10-03 : un balayage donne au processus avant le son de l'antenne, retrouve dans sa sortie,
/// qui n'atteint jamais les encodeurs), demande le traite une fois aligne, le relache sur un bypass, et surveille : processus arrete, bloque
/// (plus de sortie depuis 500 ms alors que l'entree arrive), muet au demarrage, sortie illisible, binaire absent. Toute panne : le routeur est
/// deja passe sur le brut (garde d'avance, fondu court), un incident est leve, le processus est tue puis relance avec un recul (1, 2, 4… 30 s).
/// Un nouveau preset, une nouvelle licence, un autre port, une correspondance des index rompue : fondu vers le brut, arret, relance,
/// calibration, retour au traite. La latence d'une instance ne change JAMAIS en cours de route (la mesure sur la musique n'est plus qu'un
/// diagnostic). Jamais sur le thread audio, jamais bloquant pour le routeur.
/// </summary>
public sealed class StereoToolEngine : IAsyncDisposable
{
    private enum LatencyKind { None, Calibrated, Music, Hint }

    private readonly SignalRouter _router;
    private readonly StereoToolEngineOptions _o;
    private readonly ILogger _log;
    private readonly Func<long> _clock;
    private readonly Func<StereoToolLaunch, IStereoToolInstance> _factory;
    private readonly CancellationTokenSource _cts = new();
    private readonly object _statusGate = new();
    private Task? _loop;
    private StereoToolLaunch? _desired;
    private int _bypass;
    private int _outputDelayMs = 2000;
    private int _latencyHint = -1;

    // Etat du thread superviseur
    private IStereoToolInstance? _running;
    private string? _runningSignature;
    private long _nextStartTicks;
    private int _backoffMs;
    private bool _missingReported;
    private bool _failureActive;
    private long _lastFailureIncidentTicks;
    private bool _planned = true;
    private bool _aligned;
    private LatencyKind _latencyKind;
    private string? _latencyNote;
    private long _healthySinceTicks;
    private long _garbageSeen;
    private long _feedDroppedSeen;
    private long _outputDroppedSeen;
    private long _stopRequestedTicks;
    private long _marginBadSinceTicks;
    private bool _marginIncident;
    // Redemarrage voulu autre qu'un changement de reglage : recalibration ou nouvel essai de calibration.
    private string? _restartReason;
    private bool _restartFast;
    // Calibration de l'instance courante
    private LatencyCalibrationSignal? _signal;
    private Task<LatencyCalibrationResult>? _calibration;
    private int _calibrationStage;
    private int _calibrationAttempt = 1;
    private bool _retryCalibration;
    private bool _fallback;
    // Mesures sur la musique (secours, verification)
    private Task<LatencyEstimate?>? _measure;
    private long _firstMeasureTicks;
    private long _nextMeasureTicks;
    private int? _fallbackCandidate;
    private bool _latencyIncident;
    private int _rechecks;
    private int _recheckMismatches;
    private int _recheckStreak;
    private int? _recheckStreakValue;
    private int _recalibrations;
    private long _lastAutoRecalibrationTicks;
    private long _lastForcedRecalibrationTicks;
    // Conservation des echantillons
    private long _driftWindowStartTicks;
    private long _driftWindowMin = long.MaxValue;
    private long? _driftBaseline;
    private int _driftStrikes;
    private long? _driftFrames;
    private bool _driftIncident;

    // Etat publie
    private ProcessingState _state = ProcessingState.Off;
    private string _detail = "Traitement intégré désactivé : les sorties prennent le son du bus tel quel.";
    private DateTime _stateSince = DateTime.UtcNow;
    private bool _binaryFound = true;
    private int _restarts;
    private string? _lastError;

    public StereoToolEngine(SignalRouter router, StereoToolEngineOptions? options = null, ILogger? log = null)
        : this(router, options, log, null, null) { }

    /// <param name="clock">Horloge en ticks de <see cref="Stopwatch"/> (tests : temps simule).</param>
    /// <param name="factory">Fabrique des instances (tests : faux processeur dans le meme processus).</param>
    internal StereoToolEngine(SignalRouter router, StereoToolEngineOptions? options, ILogger? log, Func<long>? clock, Func<StereoToolLaunch, IStereoToolInstance>? factory)
    {
        _router = router;
        _o = options ?? new StereoToolEngineOptions();
        _log = log ?? NullLogger.Instance;
        _clock = clock ?? Stopwatch.GetTimestamp;
        _factory = factory ?? (launch => new StereoToolProcess(launch, router.Format.Channels, _log));
        _backoffMs = _o.InitialBackoffMs;
    }

    /// <summary>Incident a lever (message francais, vrai = retour a la normale).</summary>
    public event Action<string, bool>? Incident;
    /// <summary>Latence calibree (trames) pour la signature de lancement donnee : a garder pour la reprendre si une calibration echoue.</summary>
    public event Action<int, string>? LatencyMeasured;
    public event Action<StereoToolEngineStatus>? StateChanged;

    public SignalRouter Router => _router;

    /// <summary>
    /// Lancement voulu (null = traitement integre desactive). Un lancement de signature differente redemarre Stereo Tool sans couture. Le retard commun est
    /// pose tout de suite, pas au prochain pas du superviseur : l'hote configure avant le premier bloc du routeur (ADR-0051, complement du 2026-11-05).
    /// </summary>
    public void Configure(StereoToolLaunch? launch)
    {
        Volatile.Write(ref _desired, launch);
        PostOutputDelay(launch);
    }

    private void PostOutputDelay(StereoToolLaunch? desired) => _router.OutputDelayFrames = desired is null ? 0 : (long)OutputDelayMs * _router.Format.SampleRate / 1000;

    public StereoToolLaunch? Desired => Volatile.Read(ref _desired);

    /// <summary>Bypass operateur : brut aligne a l'antenne, Stereo Tool continue de tourner (retour immediat au traite).</summary>
    public bool Bypass
    {
        get => Volatile.Read(ref _bypass) == 1;
        set => Volatile.Write(ref _bypass, value ? 1 : 0);
    }

    /// <summary>Retard commun du traite et du brut quand le traitement est actif (ms) : latence de Stereo Tool + gigue + garde. 2000 par defaut.</summary>
    public int OutputDelayMs
    {
        get => Volatile.Read(ref _outputDelayMs);
        set => Volatile.Write(ref _outputDelayMs, Math.Clamp(value, 100, 5000));
    }

    /// <summary>Derniere latence calibree connue (trames) pour ce preset : reprise si la calibration echoue et que la musique ne se mesure pas.</summary>
    public int? LatencyHintFrames
    {
        get { int v = Volatile.Read(ref _latencyHint); return v < 0 ? null : v; }
        set => Volatile.Write(ref _latencyHint, value ?? -1);
    }

    public StereoToolEngineStatus Status
    {
        get
        {
            var p = _running;
            var snap = _router.Snapshot;
            int sr = _router.Format.SampleRate;
            int? latency = p?.Link.LatencyFrames;
            lock (_statusGate)
                return new StereoToolEngineStatus(_state, _detail, _stateSince, Desired is not null, Bypass, p is { HasExited: false }, p?.ProcessId, _binaryFound,
                    latency, latency is int l ? l * 1000.0 / sr : null, latency is null ? null : _latencyNote, snap.OutputDelayMs, snap.MinLookaheadMs ?? snap.LookaheadMs,
                    snap.Gain, _restarts, _lastError, p?.LastStderr, p?.Launch.Describe(),
                    latency is not null && _latencyKind == LatencyKind.Calibrated, _rechecks, _recheckMismatches, _recalibrations, _driftFrames);
        }
    }

    public void Start()
    {
        if (_loop is not null) return;
        _loop = Task.Run(LoopAsync);
    }

    private async Task LoopAsync()
    {
        while (!_cts.IsCancellationRequested)
        {
            try { Tick(); }
            catch (Exception ex) { _log.LogWarning("Superviseur Stereo Tool : {Error}", ex.Message); }
            try { await Task.Delay(_o.TickMs, _cts.Token); } catch (OperationCanceledException) { break; }
        }
    }

    private long Now => _clock();
    private static double Ms(long ticks) => ticks * 1000.0 / Stopwatch.Frequency;
    private static long Ticks(double ms) => (long)(ms * Stopwatch.Frequency / 1000.0);

    /// <summary>Calcul en cours hors du superviseur (calibration ou mesure sur la musique) : les tests en temps simule l'attendent.</summary>
    internal Task? PendingAnalysis => (Task?)_calibration ?? _measure;

    /// <summary>Un pas du superviseur (interne pour les tests deterministes ; la boucle l'appelle toutes les <see cref="StereoToolEngineOptions.TickMs"/> ms).</summary>
    internal void Tick()
    {
        var desired = Volatile.Read(ref _desired);
        int sr = _router.Format.SampleRate;
        PostOutputDelay(desired);
        long now = Now;

        if (desired is null)
        {
            _router.WantProcessed = false;
            if (_running is not null) StopInstance();
            _failureActive = false;
            _missingReported = false;
            _planned = true;
            _restartReason = null;
            _retryCalibration = false;
            SetState(ProcessingState.Off, OffDetail());
            return;
        }

        // Redemarrage voulu (preset, licence, port, recalibration, nouvel essai de calibration) : fondu vers le brut, puis arret et relance.
        bool signatureChanged = _running is not null && desired.Signature() != _runningSignature;
        if (_running is not null && (signatureChanged || _restartReason is not null))
        {
            if (_restartFast && !signatureChanged) _router.FastRelease = true;
            _router.WantProcessed = false;
            if (_stopRequestedTicks == 0) _stopRequestedTicks = now;
            SetState(ProcessingState.Starting, signatureChanged
                ? "Nouveau réglage de Stereo Tool (preset, licence ou port) : son brut aligné pendant le redémarrage."
                : $"{_restartReason} : son brut aligné pendant le redémarrage de Stereo Tool.");
            if (_router.Gain > 0.0001 && Ms(now - _stopRequestedTicks) < 2000) return;
            _log.LogInformation("Stereo Tool : {Reason}, redemarrage sans couture", signatureChanged ? "nouveau reglage" : _restartReason);
            if (signatureChanged) _retryCalibration = false;
            StopInstance();
            _planned = true;
            _restartReason = null;
            _restartFast = false;
            _nextStartTicks = now;
        }

        if (_running is null)
        {
            if (now < _nextStartTicks)
            {
                if (!_planned) SetState(ProcessingState.Failsafe, $"{_lastError ?? "Stereo Tool arrêté"}. Son brut sur les sorties traitées, redémarrage dans {Math.Ceiling(Ms(_nextStartTicks - now) / 1000):F0} s.");
                return;
            }
            if (!File.Exists(desired.Executable))
            {
                _binaryFound = false;
                _lastError = $"Stereo Tool introuvable : {desired.Executable}";
                if (!_missingReported)
                {
                    _missingReported = true;
                    _failureActive = true;
                    _lastFailureIncidentTicks = now;
                    RaiseIncident($"Stereo Tool introuvable ({desired.Executable}) : les sorties traitées passent le son brut.", false);
                }
                _nextStartTicks = now + Ticks(_o.MissingRetryMs);
                _planned = false;
                SetState(ProcessingState.Failsafe, $"Stereo Tool introuvable ({desired.Executable}) : son brut sur les sorties traitées.");
                return;
            }
            _binaryFound = true;
            _missingReported = false;
            var p = _factory(desired);
            try { p.Start(); }
            catch (Exception ex)
            {
                p.Dispose();
                Fail($"Stereo Tool ne démarre pas ({ex.Message})");
                return;
            }
            _running = p;
            _runningSignature = desired.Signature();
            _stopRequestedTicks = 0;
            ResetInstanceState(now);
            _calibrationAttempt = _retryCalibration ? 2 : 1;
            _retryCalibration = false;
            // Le signal de calibration remplace les premieres trames donnees au processus ; pose avant le rattachement.
            _signal = LatencyCalibrator.Signal(sr, _o.Calibration);
            p.Link.SetCalibration(_signal);
            _router.Attach(p.Link);
            string what = _calibrationAttempt == 2 ? "nouvel essai de calibration de sa latence" : "calibration de sa latence (signal de mesure, jamais diffusé)";
            SetState(_planned ? ProcessingState.Starting : ProcessingState.Failsafe,
                _planned ? $"Démarrage de Stereo Tool : {what}, son brut en attendant." : $"Stereo Tool relancé : {what}, son brut en attendant.");
            return;
        }

        var proc = _running;
        var link = proc.Link;
        // --- sante du processus ---
        if (proc.HasExited)
        {
            string tail = proc.LastStderr is { Length: > 0 } s ? $" : {Trim(s)}" : "";
            Fail($"Stereo Tool s'est arrêté (code {proc.ExitCode?.ToString() ?? "?"}){tail}");
            return;
        }
        if (link.FramesReceived == 0)
        {
            if (Ms(now - proc.StartedTicks) > _o.StartupGraceMs) { Fail($"Stereo Tool ne rend aucun son {_o.StartupGraceMs / 1000} s après son démarrage"); return; }
        }
        else
        {
            double sinceOutput = Ms(now - link.LastOutputTicks);
            double fedAfter = Ms(link.LastOfferTicks - link.LastOutputTicks);
            if (sinceOutput > _o.StallMs && fedAfter > _o.StallMs) { Fail($"Stereo Tool ne répond plus (aucune sortie depuis {sinceOutput:F0} ms)"); return; }
        }
        if (link.GarbageSamples - _garbageSeen > 4800) { Fail("Sortie de Stereo Tool illisible (échantillons invalides)"); return; }
        _garbageSeen = link.GarbageSamples;
        if (link.FeedDropped > _feedDroppedSeen || link.OutputDropped > _outputDroppedSeen)
        {
            // Des trames n'ont pas pu lui etre donnees, ou sa sortie a deborde : la correspondance des index est perdue. Jamais de realignement
            // en direct : fondu court vers le brut, puis redemarrage et calibration d'une instance neuve.
            long feed = link.FeedDropped - _feedDroppedSeen, output = link.OutputDropped - _outputDroppedSeen;
            _feedDroppedSeen = link.FeedDropped;
            _outputDroppedSeen = link.OutputDropped;
            _log.LogWarning("Stereo Tool : {Feed} trame(s) d'entree et {Output} trame(s) de sortie perdues, correspondance des index rompue", feed, output);
            // Rien rendu encore, ou deja recalibre pour la meme raison il y a moins d'une minute : il ne suit pas, c'est une panne (relance
            // avec recul, incident), pas une boucle de recalibrations.
            if (link.FramesReceived == 0 || (_lastForcedRecalibrationTicks != 0 && Ms(now - _lastForcedRecalibrationTicks) < 60_000))
            {
                Fail("Stereo Tool ne lit pas son entrée assez vite (trames perdues)");
                return;
            }
            _lastForcedRecalibrationTicks = now;
            RequestRecalibration("Correspondance des échantillons rompue (entrée ou sortie de Stereo Tool saturée), recalibration", fast: true, force: true, now);
            return;
        }
        if (Ms(now - _healthySinceTicks) > _o.StableResetMs) _backoffMs = _o.InitialBackoffMs;

        // --- alignement : calibration (jamais changee ensuite), diagnostic ---
        Align(now, link, sr);
        if (_restartReason is not null) return;

        bool want = _aligned && !Bypass;
        if (want) _router.FastRelease = false;
        _router.WantProcessed = want;
        var snap = _router.Snapshot;
        if (Bypass)
        {
            SetState(ProcessingState.Bypass, _aligned
                ? "Bypass demandé : son brut aligné à l'antenne, Stereo Tool continue de tourner (retour immédiat)."
                : "Bypass demandé : son brut à l'antenne ; Stereo Tool démarre en arrière-plan.");
            _planned = false;
            return;
        }
        if (want && snap.Gain >= 0.999)
        {
            if (_failureActive)
            {
                _failureActive = false;
                RaiseIncident("Traitement Stereo Tool rétabli : les sorties traitées repassent par Stereo Tool.", true);
            }
            _planned = false;
            _marginBadSinceTicks = 0;
            _marginIncident = false;
            double latencyMs = (link.LatencyFrames ?? 0) * 1000.0 / sr;
            double? marginMs = snap.MinLookaheadMs ?? snap.LookaheadMs;
            string margin = marginMs is double m ? $", marge {m:F0} ms" : "";
            string kind = _latencyKind switch
            {
                LatencyKind.Calibrated => "latence calibrée",
                LatencyKind.Hint => "latence reprise de la dernière calibration",
                _ => "latence non calibrée, mesurée sur la musique,",
            };
            SetState(ProcessingState.Processed, $"Traité par Stereo Tool ({kind} {latencyMs:F0} ms{margin}).");
            return;
        }
        if (want && snap.Gain > 0) return; // fondu en cours
        if (want && _router.ServedInputIndex < link.LiveInputIndex)
        {
            // Calibree, mais la sortie retardee sert encore des index dont l'entree de Stereo Tool etait la calibration : le traite de
            // l'antenne arrive dans (calibration − retard de sortie). Attente normale, pas une marge insuffisante.
            _marginBadSinceTicks = 0;
            SetState(_planned ? ProcessingState.Starting : ProcessingState.Failsafe,
                "Latence de Stereo Tool calibrée : le traité prend la main dès que le son de l'antenne traité atteint la sortie retardée.");
            return;
        }
        if (want)
        {
            // Aligne et voulu, mais le routeur refuse : la sortie arrive trop tard (marge sous la garde) ou vient de manquer.
            if (_marginBadSinceTicks == 0) _marginBadSinceTicks = now;
            if (Ms(now - _marginBadSinceTicks) > 3000)
            {
                if (!_marginIncident)
                {
                    _marginIncident = true;
                    _failureActive = true;
                    RaiseIncident($"La sortie de Stereo Tool arrive trop tard pour le retard de {OutputDelayMs} ms : son brut. Augmentez le retard (radio-server stereotool enable --delay).", false);
                }
                SetState(ProcessingState.Failsafe, $"La sortie de Stereo Tool arrive trop tard (retard de sortie {OutputDelayMs} ms insuffisant) : son brut.");
            }
            return;
        }
        string waiting = !_fallback
            ? "Stereo Tool tourne : calibration de sa latence (signal de mesure, jamais diffusé), son brut en attendant."
            : _latencyIncident
                ? "Latence de Stereo Tool non calibrée et pas encore mesurable sur la musique (antenne silencieuse ?) : son brut en attendant."
                : "Latence de Stereo Tool non calibrée : mesure sur la musique en cours, son brut en attendant.";
        SetState(_planned ? ProcessingState.Starting : ProcessingState.Failsafe, waiting);
    }

    /// <summary>Le niveau regle vaut aussi traitement desactive : les sorties « traité » ne remontent pas d'un coup quand on coupe Stereo Tool (complement ADR-0041 du 2026-11-05).</summary>
    private string OffDetail()
    {
        double db = _router.ProcessedGainDb;
        return db < 0
            ? $"Traitement intégré désactivé : les sorties « traité » prennent le son du bus, réduit de {(-db).ToString("0.#", System.Globalization.CultureInfo.InvariantCulture).Replace('.', ',')} dB."
            : "Traitement intégré désactivé : les sorties prennent le son du bus tel quel.";
    }

    private void ResetInstanceState(long now)
    {
        _aligned = false;
        _latencyKind = LatencyKind.None;
        _latencyNote = null;
        _calibration = null;
        _calibrationStage = 0;
        _fallback = false;
        _measure = null;
        _firstMeasureTicks = 0;
        _nextMeasureTicks = 0;
        _fallbackCandidate = null;
        _latencyIncident = false;
        _rechecks = 0;
        _recheckMismatches = 0;
        _recheckStreak = 0;
        _recheckStreakValue = null;
        _healthySinceTicks = now;
        _garbageSeen = 0;
        _feedDroppedSeen = 0;
        _outputDroppedSeen = 0;
        _marginBadSinceTicks = 0;
        _driftWindowStartTicks = 0;
        _driftWindowMin = long.MaxValue;
        _driftBaseline = null;
        _driftStrikes = 0;
        _driftFrames = null;
        _driftIncident = false;
    }

    // ------------------------------------------------------------------ alignement

    private void Align(long now, ProcessorLink link, int sr)
    {
        if (!_aligned)
        {
            if (!_fallback) Calibrate(now, link, sr);
            else MeasureWithoutCalibration(now, link, sr);
            return;
        }
        Recheck(now, link, sr);
        if (_restartReason is null) CheckSampleConservation(now, link, sr);
    }

    /// <summary>Cherche le balayage dans les premieres trames de sortie : un essai a la fin du signal + 1 s, le dernier quand la plage de recherche est couverte.</summary>
    private void Calibrate(long now, ProcessorLink link, int sr)
    {
        var signal = _signal;
        if (signal is null) return;
        if (_calibration is { IsCompleted: true } done)
        {
            _calibration = null;
            var r = done.IsCompletedSuccessfully ? done.Result
                : new LatencyCalibrationResult(CalibrationOutcome.NotFound, 0, 0, done.Exception?.GetBaseException().Message ?? "calcul interrompu");
            if (r.Outcome == CalibrationOutcome.NeedMore && _calibrationStage >= 2) r = r with { Outcome = CalibrationOutcome.NotFound };
            switch (r.Outcome)
            {
                case CalibrationOutcome.Found:
                    link.LatencyFrames = r.LatencyFrames;
                    _aligned = true;
                    _latencyKind = LatencyKind.Calibrated;
                    _latencyNote = $"calibrée au démarrage : {r.Note}";
                    _nextMeasureTicks = now + Ticks(_o.RecheckEveryMs);
                    _log.LogInformation("Stereo Tool : latence calibree {Ms:F1} ms ({Frames} trames ; {Note})", r.LatencyMs(sr), r.LatencyFrames, r.Note);
                    if (r.LatencyFrames >= 0 && _runningSignature is not null) LatencyMeasured?.Invoke(r.LatencyFrames, _runningSignature);
                    return;
                case CalibrationOutcome.NotFound:
                    CalibrationFailed(now, r.Note);
                    return;
            }
        }
        if (_calibration is not null) return;
        int recorded = link.CalibrationRecorded;
        bool final = recorded >= signal.CaptureFrames;
        int stage = final ? 2 : recorded >= signal.FirstAttemptFrames ? 1 : 0;
        if (stage <= _calibrationStage) return;
        _calibrationStage = stage;
        var output = link.CalibrationOutput(final ? signal.CaptureFrames : recorded);
        _calibration = Task.Run(() => LatencyCalibrator.Locate(signal, output, final));
    }

    private void CalibrationFailed(long now, string note)
    {
        if (_calibrationAttempt < 2)
        {
            _log.LogWarning("Stereo Tool : signal de calibration introuvable dans sa sortie ({Note}) ; nouvel essai avec un processus neuf", note);
            _retryCalibration = true;
            _restartReason = "Signal de calibration introuvable dans la sortie de Stereo Tool, nouvel essai";
            _restartFast = false;
            return;
        }
        _fallback = true;
        _firstMeasureTicks = 0;
        _nextMeasureTicks = now;
        _log.LogWarning("Stereo Tool : signal de calibration introuvable apres deux essais ({Note}) ; latence non calibree, mesure sur la musique (confiance {Min:F2} exigee)", note, _o.FallbackMinConfidence);
        RaiseIncident("Latence de Stereo Tool non calibrée : le signal de calibration reste introuvable dans sa sortie (deux essais). Mesure sur la musique, moins sûre ; son brut tant qu'elle n'est pas nette.", false);
    }

    /// <summary>Calibration echouee deux fois : mesure sur la musique, acceptee seulement nette (confiance haute) et confirmee par une seconde mesure.</summary>
    private void MeasureWithoutCalibration(long now, ProcessorLink link, int sr)
    {
        if (_measure is { IsCompleted: true } done)
        {
            var est = done.IsCompletedSuccessfully ? done.Result : null;
            _measure = null;
            if (est is not null && est.Confidence >= _o.FallbackMinConfidence)
            {
                if (_fallbackCandidate is int previous && Math.Abs(previous - est.LatencyFrames) <= 2)
                {
                    link.LatencyFrames = est.LatencyFrames;
                    _aligned = true;
                    _latencyKind = LatencyKind.Music;
                    _latencyNote = $"non calibrée, mesurée sur la musique : {est.Note}";
                    _nextMeasureTicks = now + Ticks(_o.RecheckEveryMs);
                    _log.LogWarning("Stereo Tool : latence NON calibree, mesuree sur la musique {Ms:F1} ms ({Frames} trames, {Note})", est.LatencyMs(sr), est.LatencyFrames, est.Note);
                    return;
                }
                _fallbackCandidate = est.LatencyFrames;
            }
            else if (_firstMeasureTicks != 0 && Ms(now - _firstMeasureTicks) > _o.HintAfterMs && LatencyHintFrames is int hint)
            {
                link.LatencyFrames = hint;
                _aligned = true;
                _latencyKind = LatencyKind.Hint;
                _latencyNote = "reprise de la dernière calibration de ce preset (calibration de ce démarrage impossible, musique non mesurable)";
                _nextMeasureTicks = now + Ticks(_o.RecheckEveryMs);
                _log.LogWarning("Stereo Tool : latence non calibree ni mesurable, reprise de la derniere calibration connue ({Frames} trames)", hint);
                return;
            }
            else if (_firstMeasureTicks != 0 && Ms(now - _firstMeasureTicks) > 2 * _o.HintAfterMs && !_latencyIncident)
            {
                _latencyIncident = true;
                _failureActive = true;
                RaiseIncident("Latence de Stereo Tool ni calibrée ni mesurable (antenne silencieuse ?) : son brut sur les sorties traitées en attendant.", false);
            }
        }
        StartMusicMeasure(now, link, sr, _o.MeasureEveryMs);
    }

    /// <summary>
    /// Verification periodique sur la musique, DIAGNOSTIC seulement : la latence en cours ne change jamais. Une contradiction nette, repetee,
    /// identique et plus courte qu'un temps musical demande une recalibration propre (redemarrage sans couture), jamais un realignement en direct.
    /// </summary>
    private void Recheck(long now, ProcessorLink link, int sr)
    {
        if (_o.RecheckEveryMs <= 0) return;
        if (_measure is { IsCompleted: true } done)
        {
            var est = done.IsCompletedSuccessfully ? done.Result : null;
            _measure = null;
            _rechecks++;
            if (est is not null && link.LatencyFrames is int current)
            {
                int d = est.LatencyFrames - current;
                if (Math.Abs(d) <= 2)
                {
                    _recheckStreak = 0;
                    _recheckStreakValue = null;
                    _log.LogDebug("Stereo Tool : verification sur la musique concordante ({Frames} trames, {Note})", est.LatencyFrames, est.Note);
                }
                else
                {
                    _recheckMismatches++;
                    int beatFrames = _o.MinBeatMs * sr / 1000;
                    bool beatLike = Math.Abs(d) >= beatFrames;
                    bool strong = est.SampleAccurate && est.Confidence >= _o.RecalibrateMinConfidence && est.WaveformCorrelation >= _o.RecalibrateMinConfidence;
                    if (strong && !beatLike)
                    {
                        if (_recheckStreakValue is int v && Math.Abs(v - est.LatencyFrames) <= 2) _recheckStreak++;
                        else { _recheckStreak = 1; _recheckStreakValue = est.LatencyFrames; }
                    }
                    else
                    {
                        _recheckStreak = 0;
                        _recheckStreakValue = null;
                    }
                    string why = beatLike ? "multiple d'un temps musical plausible : ambiguite de la musique" : strong ? $"nette, {_recheckStreak} de suite" : "peu sure";
                    _log.LogInformation("Stereo Tool : verification sur la musique (diagnostic) : {Est} trames contre {Current} {Kind} (ecart {Delta} trames, {DeltaMs:F1} ms, {Why}) ; latence inchangee [{Note}]",
                        est.LatencyFrames, current, _latencyKind == LatencyKind.Calibrated ? "calibrees" : "en cours", d, d * 1000.0 / sr, why, est.Note);
                    if (_recheckStreak >= _o.RecalibrateAfterMismatches)
                    {
                        _recheckStreak = 0;
                        _recheckStreakValue = null;
                        RequestRecalibration($"Latence de Stereo Tool contredite {_o.RecalibrateAfterMismatches} fois de suite par la musique ({est.LatencyFrames} trames au lieu de {current}), recalibration", fast: false, force: false, now);
                        return;
                    }
                }
            }
        }
        StartMusicMeasure(now, link, sr, _o.RecheckEveryMs);
    }

    private void StartMusicMeasure(long now, ProcessorLink link, int sr, int everyMs)
    {
        if (_measure is not null || now < _nextMeasureTicks) return;
        int window = _o.MeasureWindowMs * sr / 1000;
        int maxLag = _o.MaxLatencyMs * sr / 1000;
        // L'entree de la fenetre doit etre le son de l'antenne reellement donne (apres la calibration).
        if (link.FramesReceived < link.CalibrationFrames + window + maxLag + sr / 2) return;
        if (_firstMeasureTicks == 0) _firstMeasureTicks = now;
        _nextMeasureTicks = now + Ticks(everyMs);
        var router = _router;
        _measure = Task.Run(() =>
        {
            var w = router.Capture(link, window, maxLag, TimeSpan.FromSeconds(1));
            return w is null ? null : LatencyEstimator.Estimate(w);
        });
    }

    /// <summary>
    /// Conservation des echantillons : Stereo Tool en tube sans -l doit rendre exactement autant de trames qu'il en recoit. Le minimum des
    /// trames en vol (donnees − recues) par fenetre est stable dans ce cas ; s'il derive, des trames ont ete ajoutees (silence de remplissage)
    /// ou perdues, la latence calibree ne vaut plus : recalibration propre.
    /// </summary>
    private void CheckSampleConservation(long now, ProcessorLink link, int sr)
    {
        if (_o.DriftWindowMs <= 0) return;
        long inFlight = link.FramesFed - link.FramesReceived;
        if (_driftWindowStartTicks == 0) _driftWindowStartTicks = now;
        if (inFlight < _driftWindowMin) _driftWindowMin = inFlight;
        if (Ms(now - _driftWindowStartTicks) < _o.DriftWindowMs) return;
        long min = _driftWindowMin;
        _driftWindowMin = long.MaxValue;
        _driftWindowStartTicks = now;
        if (_driftBaseline is not long baseline) { _driftBaseline = min; _driftFrames = 0; return; }
        long drift = baseline - min;
        _driftFrames = drift;
        if (Math.Abs(drift) <= (long)_o.DriftLimitMs * sr / 1000) { _driftStrikes = 0; return; }
        if (++_driftStrikes < 2) return;
        _driftStrikes = 0;
        string sense = drift > 0 ? "rend plus de trames qu'il n'en reçoit (silence ajouté ?)" : "rend moins de trames qu'il n'en reçoit (trames perdues)";
        _log.LogWarning("Stereo Tool : {Sense} : derive de {Frames} trames ({Ms:F0} ms) depuis la calibration", sense, drift, drift * 1000.0 / sr);
        if (!_driftIncident)
        {
            _driftIncident = true;
            RaiseIncident($"Stereo Tool {sense} : écart de {Math.Abs(drift) * 1000.0 / sr:F0} ms depuis la calibration. Recalibration ; vérifier que -l (faible latence) n'est pas passé.", false);
        }
        RequestRecalibration($"Stereo Tool ne conserve pas le nombre d'échantillons (écart de {Math.Abs(drift) * 1000.0 / sr:F0} ms), recalibration", fast: false, force: false, now);
    }

    /// <summary>Recalibration propre : fondu vers le brut, arret, instance neuve, calibration, retour au traite. Jamais de realignement en direct.</summary>
    private void RequestRecalibration(string reason, bool fast, bool force, long now)
    {
        if (_restartReason is not null) return;
        if (!force && _lastAutoRecalibrationTicks != 0 && Ms(now - _lastAutoRecalibrationTicks) < _o.RecalibrateMinIntervalMs)
        {
            _log.LogWarning("Stereo Tool : {Reason} differee (derniere recalibration automatique il y a {Min:F0} min)", reason, Ms(now - _lastAutoRecalibrationTicks) / 60000);
            return;
        }
        if (!force) _lastAutoRecalibrationTicks = now;
        _recalibrations++;
        _restartReason = reason;
        _restartFast = fast;
        if (fast) _router.FastRelease = true;
        _router.WantProcessed = false;
        _log.LogWarning("Stereo Tool : {Reason} (redemarrage sans couture, son brut aligne en attendant)", reason);
    }

    // ------------------------------------------------------------------ pannes

    private void Fail(string reason)
    {
        long now = Now;
        _lastError = reason;
        _restarts++;
        _restartReason = null;
        _retryCalibration = false;
        // Secours : fondu court vers le brut sur ce qui reste de sortie traitee en avance, puis seulement le processus est lache.
        _router.FastRelease = true;
        _router.WantProcessed = false;
        var fade = Stopwatch.StartNew();
        while (_router.Gain > 0.0001 && fade.ElapsedMilliseconds < 500) Thread.Sleep(5);
        if (_running is not null) StopInstance();
        int delay = _backoffMs;
        _backoffMs = Math.Min(_o.MaxBackoffMs, _backoffMs * 2);
        _nextStartTicks = now + Ticks(delay);
        _log.LogWarning("Stereo Tool : {Reason} ; secours brut, relance dans {Delay} s", reason, delay / 1000.0);
        if (!_failureActive || Ms(now - _lastFailureIncidentTicks) > _o.RepeatIncidentMs)
        {
            _failureActive = true;
            _lastFailureIncidentTicks = now;
            RaiseIncident($"{reason} : son brut sur les sorties traitées, redémarrage dans {Math.Max(1, delay / 1000)} s.", false);
        }
        _planned = false;
        SetState(ProcessingState.Failsafe, $"{reason}. Son brut sur les sorties traitées, redémarrage dans {Math.Max(1, delay / 1000)} s.");
    }

    private void StopInstance()
    {
        var p = _running;
        _running = null;
        _runningSignature = null;
        _router.Attach(null);
        _measure = null;
        _calibration = null;
        if (p is null) return;
        // Le routeur lache le lien au bloc suivant ; on attend un peu pour qu'il ne nourrisse plus un processus arrete.
        var sw = Stopwatch.StartNew();
        while (ReferenceEquals(_router.Current, p.Link) && sw.ElapsedMilliseconds < 200) Thread.Sleep(5);
        try { p.Dispose(); } catch (Exception ex) { _log.LogWarning("Stereo Tool : arret incomplet : {Error}", ex.Message); }
    }

    private static string Trim(string s) => s.Length > 160 ? s[..160] + "…" : s;

    private void RaiseIncident(string message, bool recovered)
    {
        try { Incident?.Invoke(message, recovered); }
        catch (Exception ex) { _log.LogWarning("Incident Stereo Tool non transmis : {Error}", ex.Message); }
    }

    private void SetState(ProcessingState state, string detail)
    {
        bool changed, worthLogging;
        lock (_statusGate)
        {
            changed = state != _state || detail != _detail;
            // La marge et la latence bougent a chaque mesure (plusieurs fois par seconde) : le journal ne garde que les changements d'etat
            // ou de texte (chiffres ignores), sinon il ecrivait la meme ligne cinq fois par seconde (staging, 03/10).
            worthLogging = state != _state || WithoutDigits(detail) != WithoutDigits(_detail);
            if (state != _state) _stateSince = DateTime.UtcNow;
            _state = state;
            _detail = detail;
        }
        if (!changed) return;
        if (worthLogging) _log.LogInformation("Traitement : {State} — {Detail}", Label(state), detail);
        try { StateChanged?.Invoke(Status); } catch (Exception) { }
    }

    private static string WithoutDigits(string? s)
    {
        if (string.IsNullOrEmpty(s)) return "";
        var sb = new System.Text.StringBuilder(s.Length);
        foreach (char c in s) if (!char.IsDigit(c)) sb.Append(c);
        return sb.ToString();
    }

    /// <summary>Libelle d'etat ecrit (bande d'etat, journal, ligne de commande).</summary>
    public static string Label(ProcessingState state) => state switch
    {
        ProcessingState.Processed => "TRAITÉ",
        ProcessingState.Bypass => "BYPASS",
        ProcessingState.Failsafe => "SECOURS BRUT",
        ProcessingState.Starting => "DÉMARRAGE",
        _ => "DÉSACTIVÉ",
    };

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        if (_loop is not null) { try { await _loop; } catch (Exception) { } }
        _router.WantProcessed = false;
        if (_running is not null) StopInstance();
        _cts.Dispose();
    }
}
