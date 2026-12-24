using System.Diagnostics;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio;
using Radio.Audio.Buffers;
using Radio.Contracts;

namespace Radio.Server.Encoders.Processing;

/// <summary>Reglages du routeur de signal (valeurs par defaut = production).</summary>
public sealed record SignalRouterOptions(
    /// <summary>Granularite des decisions (trames) : 480 = 10 ms a 48 kHz.</summary>
    int BlockFrames = 480,
    /// <summary>Historique du brut et du traite (trames, arrondi a la puissance de deux) : couvre le retard de sortie et la mesure de latence.</summary>
    int HistoryFrames = 1 << 18,
    double OutputRingSeconds = 4,
    int PollMs = 2,
    /// <summary>Fondu d'un bypass demande ou d'un retour au traite (200 a 500 ms).</summary>
    int BypassFadeMs = 300,
    /// <summary>Fondu court du secours automatique, quand la sortie de Stereo Tool va manquer.</summary>
    int FailsafeFadeMs = 40,
    /// <summary>Avance minimale de la sortie traitee sur le besoin : en dessous, bascule immediate sur le brut (fondu court).</summary>
    int GuardMs = 80,
    /// <summary>Apres un secours automatique, duree de bonne sante exigee avant de revenir au traite.</summary>
    int RecoverHoldMs = 1000,
    /// <summary>Sans aucune trame du bus pendant ce delai, le routeur fabrique du silence au rythme reel (la chaine reste vivante et alignee).</summary>
    int SilenceAfterMs = 200,
    /// <summary>Rampe d'un changement de niveau des sorties « traité » (<see cref="SignalRouter.ProcessedGainDb"/>) : duree d'un ecart de gain lineaire de 1.</summary>
    int TrimRampMs = 100,
    /// <summary>Crete (lineaire, −60 dBFS) a partir de laquelle un bloc du bus est du son : en dessous, il ne suffit pas a ouvrir les sorties.</summary>
    float FirstSoundLevel = 0.001f,
    /// <summary>
    /// Sans son, une sortie part quand meme au bout du retard commun et de ce delai : une attente, jamais un silence sans fin. Couvre un moteur qui attend la fin du bail
    /// d'antenne (10 s) ; une station vraiment muette prend son montage un peu plus tard, sans rien faire entendre de moins.
    /// </summary>
    int FirstSoundGraceMs = 12_000);

/// <summary>Etat publie du routeur (lecture sans verrou, valeurs approximatives mais coherentes pour l'affichage).</summary>
public readonly record struct SignalRouterSnapshot(double Gain, bool ProcessedAvailable, double? LookaheadMs, double? MinLookaheadMs, long InputFrames, long HardSwitches, bool Synthesizing, int Outputs, double OutputDelayMs);

/// <summary>
/// Routeur de signal entre le bus d'antenne et les encodeurs (ADR-0041). Un thread dedie (jamais le thread audio) lit la prise du bus,
/// garde l'historique du brut, donne chaque bloc au processeur rattache (stereo_tool_cmd), relit sa sortie, et sert deux signaux aux
/// encodeurs abonnes, tous deux retardes de <see cref="OutputDelayFrames"/> pour rester alignes : « traité » (sortie du processeur, ou le brut
/// pendant un bypass, un secours, un demarrage) et « brut ». Le passage de l'un a l'autre est un fondu (300 ms pour un bypass, 40 ms pour un
/// secours automatique) entre deux signaux alignes a l'echantillon ; il est decide bloc par bloc : si la sortie du processeur va manquer
/// (avance sous <see cref="SignalRouterOptions.GuardMs"/>), le brut prend la main avant le trou. Chaque encodeur a son propre anneau
/// (un seul lecteur par anneau) : plusieurs encodeurs ne se partagent plus une prise.
/// <para>Calibration (complement du 2026-10-03) : les premieres trames donnees a une instance neuve sont son signal de calibration
/// (<see cref="ProcessorLink.PrepareFeed"/>), et la sortie correspondante n'est jamais servie : seul le traite dont l'entree est a partir de
/// <see cref="ProcessorLink.LiveInputIndex"/> peut atteindre les encodeurs, quoi que veuille le superviseur.</para>
/// <para>Premier son (ADR-0051, complement du 2026-11-05) : les prises ne recoivent rien tant que le retard commun n'est pas ecoule et que le bus se tait.
/// Un encodeur attend ce moment (<see cref="WaitForSoundAsync"/>) pour lancer FFmpeg et prendre le point de montage, sans jamais retenir le moteur : ses
/// auditeurs restent sur le flux de secours au lieu de quitter une musique pour du silence.</para>
/// </summary>
public sealed class SignalRouter : IDisposable
{
    private readonly IPcmSource _input;
    private readonly SignalRouterOptions _o;
    private readonly ILogger _log;
    private readonly int _ch;
    private readonly int _sr;
    private readonly FrameHistory _dry;
    private readonly FrameHistory _processed;
    private readonly object _subscribersGate = new();
    private RouterOutput[] _outputs = Array.Empty<RouterOutput>();
    private readonly CancellationTokenSource _cts = new();
    private Thread? _thread;
    private ProcessorLink? _attached;
    private ProcessorLink? _current;
    private long _delayFrames;
    private int _wantProcessed;
    private int _fastRelease;
    private double _trimTarget = 1, _trimTargetDb;
    private int _outputsOpen;
    private readonly TaskCompletionSource _firstSound = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private LatencyCapture? _capture;
    private readonly float[] _dryBuf, _procBuf, _mixBuf, _feedBuf, _drain;

    // Etat du thread du routeur
    private double _gain;
    private double _trim = 1;
    private bool _healthFault;
    private long _healthyFrames;
    private long _windowFrames;
    private double _windowMinLookahead = double.MaxValue;

    // Publication
    private double _pubGain;
    private int _pubProcessedAvailable;
    private double _pubLookaheadMs = -1;
    private double _pubMinLookaheadMs = -1;
    private long _inputFrames;
    private long _hardSwitches;
    private int _synthesizing;
    private long _pubServedIndex = long.MinValue;

    public SignalRouter(IPcmSource input, SignalRouterOptions? options = null, ILogger? log = null)
    {
        _input = input;
        _o = options ?? new SignalRouterOptions();
        _log = log ?? NullLogger.Instance;
        _ch = input.Format.Channels;
        _sr = input.Format.SampleRate;
        _dry = new FrameHistory(_ch, _o.HistoryFrames);
        _processed = new FrameHistory(_ch, _o.HistoryFrames);
        _dryBuf = new float[_o.BlockFrames * _ch];
        _procBuf = new float[_o.BlockFrames * _ch];
        _mixBuf = new float[_o.BlockFrames * _ch];
        _feedBuf = new float[_o.BlockFrames * _ch];
        _drain = new float[8192 * _ch];
    }

    public AudioFormat Format => _input.Format;
    public SignalRouterOptions Options => _o;

    /// <summary>Retard commun des deux signaux servis (trames) : couvre la latence de Stereo Tool et sa gigue. 0 sans traitement integre.</summary>
    public long OutputDelayFrames
    {
        get => Interlocked.Read(ref _delayFrames);
        set => Interlocked.Exchange(ref _delayFrames, Math.Clamp(value, 0, _dry.CapacityFrames - 4L * _o.BlockFrames));
    }

    /// <summary>Le superviseur veut le traite (processeur sain, aligne, pas de bypass) ; le routeur le donne seulement si la sortie est la a temps.</summary>
    public bool WantProcessed
    {
        get => Volatile.Read(ref _wantProcessed) == 1;
        set => Volatile.Write(ref _wantProcessed, value ? 1 : 0);
    }

    /// <summary>
    /// Prochain retour au brut en fondu court (<see cref="SignalRouterOptions.FailsafeFadeMs"/>) au lieu du fondu de bypass : secours automatique
    /// apres une panne (processus arrete). Remis a faux par le superviseur quand il redemande le traite.
    /// </summary>
    public bool FastRelease
    {
        get => Volatile.Read(ref _fastRelease) == 1;
        set => Volatile.Write(ref _fastRelease, value ? 1 : 0);
    }

    /// <summary>
    /// Niveau des sorties « traité », en dB (0 = pas de reduction, -60 au plus bas) : la reduction reglee dans l'administration (complement ADR-0041 du
    /// 2026-11-05). Appliquee apres le fondu traite / brut, donc aussi au brut qui remplace Stereo Tool (demarrage, calibration, secours, bypass) : ni un
    /// clic sur bypass ni une panne n'envoient plus fort a l'antenne. Acquise d'emblee tant que rien n'est parti, ensuite par une rampe
    /// (<see cref="SignalRouterOptions.TrimRampMs"/>). Les sorties « brut » n'y passent pas : elles recoivent le bus intact.
    /// </summary>
    public double ProcessedGainDb
    {
        get => Volatile.Read(ref _trimTargetDb);
        set
        {
            double db = double.IsFinite(value) ? Math.Clamp(value, -60, 0) : 0;
            Volatile.Write(ref _trimTargetDb, db);
            Volatile.Write(ref _trimTarget, Math.Pow(10, db / 20));
        }
    }

    /// <summary>Processeur a alimenter (null = aucun). Pris en compte au bloc suivant ; son index de depart est pose a ce moment-la.</summary>
    public void Attach(ProcessorLink? link) => Volatile.Write(ref _attached, link);

    /// <summary>Processeur que le thread du routeur alimente en ce moment (apres prise en compte de <see cref="Attach"/>).</summary>
    public ProcessorLink? Current => Volatile.Read(ref _current);

    public SignalRouterSnapshot Snapshot
    {
        get
        {
            double la = Volatile.Read(ref _pubLookaheadMs), min = Volatile.Read(ref _pubMinLookaheadMs);
            int outputs;
            lock (_subscribersGate) outputs = _outputs.Length;
            return new SignalRouterSnapshot(Volatile.Read(ref _pubGain), Volatile.Read(ref _pubProcessedAvailable) == 1, la < 0 ? null : la, min < 0 ? null : min,
                Interlocked.Read(ref _inputFrames), Interlocked.Read(ref _hardSwitches), Volatile.Read(ref _synthesizing) == 1, outputs, OutputDelayFrames * 1000.0 / _sr);
        }
    }

    /// <summary>Gain courant du traite (0 = brut, 1 = traite) ; le superviseur attend 0 avant d'arreter un processeur sans couture.</summary>
    public double Gain => Volatile.Read(ref _pubGain);

    /// <summary>Index absolu du brut du dernier bloc servi aux encodeurs (entree d'il y a <see cref="OutputDelayFrames"/> trames).</summary>
    internal long ServedInputIndex => Interlocked.Read(ref _pubServedIndex);

    // ------------------------------------------------------------------ abonnes

    /// <summary>
    /// Nouvelle prise pour un encodeur : son propre anneau, un seul lecteur. A liberer (Dispose) a l'arret de l'encodeur. <paramref name="name"/> :
    /// le nom de la sortie dans le journal et la sante (anneau plein, lecteur muet).
    /// </summary>
    public RouterOutput Subscribe(EncoderSignalSource source, string? name = null)
    {
        var output = new RouterOutput(this, source, _input.Format, (int)(_o.OutputRingSeconds * _sr) * _ch, name ?? (source == EncoderSignalSource.Dry ? "brut" : "traité"));
        lock (_subscribersGate) _outputs = _outputs.Append(output).ToArray();
        return output;
    }

    /// <summary>Prises abonnees en ce moment (sante des sorties : anneau plein, lecteur muet).</summary>
    public IReadOnlyList<RouterOutput> Outputs => Volatile.Read(ref _outputs);

    internal void Unsubscribe(RouterOutput output)
    {
        lock (_subscribersGate) _outputs = _outputs.Where(o => !ReferenceEquals(o, output)).ToArray();
    }

    // ------------------------------------------------------------------ premier son

    /// <summary>Les prises recoivent le son : le retard est ecoule et le bus a parle, ou l'attente bornee est finie. Ne se referme pas.</summary>
    public bool OutputsOpen => Volatile.Read(ref _outputsOpen) == 1;

    /// <summary>
    /// Se termine quand les prises recoivent du son, au plus tard au bout du retard commun et de <see cref="SignalRouterOptions.FirstSoundGraceMs"/> : les
    /// prises s'ouvrent alors quand meme. Ne depend ni de Stereo Tool (le brut est la tant qu'il manque) ni du thread du routeur.
    /// </summary>
    public async Task WaitForSoundAsync(CancellationToken ct = default)
    {
        var sound = _firstSound.Task;
        if (sound.IsCompleted) return;
        long boundMs = OutputDelayFrames * 1000 / _sr + _o.FirstSoundGraceMs;
        using var timer = CancellationTokenSource.CreateLinkedTokenSource(ct);
        if (await Task.WhenAny(sound, Task.Delay(TimeSpan.FromMilliseconds(boundMs), timer.Token)) == sound)
        {
            timer.Cancel();
            return;
        }
        ct.ThrowIfCancellationRequested();
        if (OpenOutputs()) _log.LogWarning("Routeur : aucun son au bout de {Ms} ms, les sorties partent quand meme", boundMs);
    }

    /// <summary>Tests : prises ouvertes tout de suite, comme apres l'attente bornee.</summary>
    internal void OpenOutputsForTests() => OpenOutputs();

    private bool OpenOutputs()
    {
        if (Interlocked.Exchange(ref _outputsOpen, 1) == 1) return false;
        _firstSound.TrySetResult();
        return true;
    }

    private bool HasSound(ReadOnlySpan<float> block)
    {
        float level = _o.FirstSoundLevel;
        foreach (float sample in block) if (Math.Abs(sample) >= level) return true;
        return false;
    }

    // ------------------------------------------------------------------ cycle de vie

    public void Start()
    {
        if (_thread is not null) return;
        _thread = new Thread(Loop) { IsBackground = true, Name = "st-router", Priority = ThreadPriority.AboveNormal };
        _thread.Start();
    }

    private void Loop()
    {
        var block = new float[_o.BlockFrames * _ch];
        var silence = new float[_o.BlockFrames * _ch];
        long lastInputTicks = Stopwatch.GetTimestamp();
        long synthFrom = 0, synthFrames = 0;
        bool synthesizing = false;
        while (!_cts.IsCancellationRequested)
        {
            try
            {
                ServeCapture();
                int got = _input.Read(block);
                got -= got % _ch;
                if (got > 0)
                {
                    if (synthesizing) { synthesizing = false; Volatile.Write(ref _synthesizing, 0); _log.LogInformation("Routeur : le bus d'antenne rend de nouveau du son"); }
                    Process(block.AsSpan(0, got));
                    lastInputTicks = Stopwatch.GetTimestamp();
                    continue;
                }
                long now = Stopwatch.GetTimestamp();
                // Conversions sans debordement (MonotonicClock.Scale) : un produit ticks * taux deborde au bout de 53 h sous Linux (complement ADR-0013 du 2026-10-08).
                if (MonotonicClock.Scale(now - lastInputTicks, 1000, Stopwatch.Frequency) > _o.SilenceAfterMs)
                {
                    if (!synthesizing)
                    {
                        // Silence au rythme reel depuis la derniere trame recue : la chaine (Stereo Tool, encodeurs) reste alimentee et alignee.
                        synthesizing = true;
                        Volatile.Write(ref _synthesizing, 1);
                        synthFrom = lastInputTicks;
                        synthFrames = 0;
                        _log.LogWarning("Routeur : plus rien du bus d'antenne depuis {Ms} ms, silence fabrique au rythme reel", _o.SilenceAfterMs);
                    }
                    long due = MonotonicClock.Scale(now - synthFrom, _sr, Stopwatch.Frequency) - synthFrames;
                    while (due > 0)
                    {
                        int n = (int)Math.Min(due, _o.BlockFrames);
                        Process(silence.AsSpan(0, n * _ch));
                        synthFrames += n;
                        due -= n;
                    }
                }
            }
            catch (Exception ex) { _log.LogWarning("Routeur : {Error}", ex.Message); }
            Thread.Sleep(_o.PollMs);
        }
    }

    /// <summary>
    /// Tests en temps simule : un pas du thread du routeur (demande de mesure en attente, puis un bloc d'au plus
    /// <see cref="SignalRouterOptions.BlockFrames"/> trames), sans le thread ni l'horloge. A ne pas melanger avec <see cref="Start"/>.
    /// </summary>
    internal void ProcessForTests(ReadOnlySpan<float> block)
    {
        ServeCapture();
        if (block.Length > 0) Process(block);
    }

    /// <summary>Tests en temps simule : sert une demande de mesure en attente (sinon servie a chaque bloc).</summary>
    internal void ServeCaptureForTests() => ServeCapture();

    private void Process(ReadOnlySpan<float> input)
    {
        float[] dryBuf = _dryBuf, procBuf = _procBuf, mixBuf = _mixBuf, drain = _drain;
        int k = input.Length / _ch;
        long n0 = _dry.Written;
        _dry.Append(input);
        Interlocked.Add(ref _inputFrames, k);

        // Processeur : prise en compte d'un rattachement, puis entree et sortie.
        var attached = Volatile.Read(ref _attached);
        if (!ReferenceEquals(attached, _current))
        {
            _processed.Reset();
            if (attached is not null) attached.StartInputIndex = n0;
            Volatile.Write(ref _current, attached);
        }
        var link = _current;
        if (link is not null)
        {
            // Les premieres trames donnees a une instance neuve sont le signal de calibration, pas l'antenne (meme index, autre contenu).
            link.TryFeed(link.PrepareFeed(input, _feedBuf, n0));
            int n;
            while ((n = link.ReadOutput(drain)) > 0)
            {
                _processed.Append(drain.AsSpan(0, n));
                link.RecordOutput(drain.AsSpan(0, n));
            }
        }

        long delay = Interlocked.Read(ref _delayFrames);
        long first = n0 - delay;
        var dry = dryBuf.AsSpan(0, k * _ch);
        var proc = procBuf.AsSpan(0, k * _ch);
        var mix = mixBuf.AsSpan(0, k * _ch);
        _dry.Read(first, dry);

        bool procOk = false;
        double lookaheadFrames = 0;
        // Jamais la sortie de la calibration : seulement des trames traitees dont l'entree etait le son de l'antenne.
        if (link is { LatencyFrames: int latency } && link.StartInputIndex >= 0 && first >= link.LiveInputIndex)
        {
            long m0 = first - link.StartInputIndex + latency;
            if (_processed.Contains(m0, k))
            {
                _processed.Read(m0, proc);
                procOk = true;
                lookaheadFrames = _processed.Written - (m0 + k);
            }
        }

        // Premier son : jamais les zeros d'avant le debut de l'historique (retard pas encore ecoule), ni un bus qui se tait.
        bool wasOpen = Volatile.Read(ref _outputsOpen) == 1;
        bool firstSound = !wasOpen && first >= 0 && HasSound(dry);
        bool open = wasOpen || firstSound;

        bool want = Volatile.Read(ref _wantProcessed) == 1;
        bool guardOk = procOk && lookaheadFrames >= _o.GuardMs * _sr / 1000.0;
        if (want && !guardOk && _gain > 0) _healthFault = true;
        if (want && guardOk) _healthyFrames += k; else _healthyFrames = 0;
        if (_healthFault && _healthyFrames >= _o.RecoverHoldMs * (long)_sr / 1000) _healthFault = false;
        double target = want && guardOk && !_healthFault ? 1 : 0;
        if (!procOk && _gain > 0)
        {
            // Plus rien a fondre : coupure franche (ne devrait pas arriver, la garde bascule avant).
            _gain = 0;
            Interlocked.Increment(ref _hardSwitches);
        }
        double fadeFrames = (target < _gain && (!guardOk || Volatile.Read(ref _fastRelease) == 1) ? _o.FailsafeFadeMs : _o.BypassFadeMs) * _sr / 1000.0;
        double step = 1.0 / Math.Max(1, fadeFrames);
        double g = _gain;
        if (g == 0 && target == 0) dry.CopyTo(mix);
        else if (g == 1 && target == 1) proc.CopyTo(mix);
        else
        {
            for (int f = 0; f < k; f++)
            {
                if (g < target) g = Math.Min(target, g + step);
                else if (g > target) g = Math.Max(target, g - step);
                // Courbe en S (somme des gains = 1) : deux signaux alignes et correles, pas de creux ni de bosse au milieu.
                float w = (float)(g * g * (3 - 2 * g));
                int b = f * _ch;
                for (int c = 0; c < _ch; c++) mix[b + c] = w * proc[b + c] + (1 - w) * dry[b + c];
            }
        }
        _gain = g;

        // Niveau des sorties « traité » (reduction reglee dans l'administration), apres le fondu : traite et brut de remplacement restent alignes et au meme
        // gain. mix est le tampon de ces seules sorties, dry reste intact pour les sorties « brut ». Rien n'est encore parti : acquis d'emblee, pas de rampe depuis 1.
        double trimTarget = Volatile.Read(ref _trimTarget);
        if (!wasOpen) _trim = trimTarget;
        if (open && (_trim != 1 || trimTarget != 1)) ApplyTrim(mix, k, trimTarget);

        // Publication (lecture sans verrou par le superviseur et l'etat).
        Volatile.Write(ref _pubGain, g);
        Interlocked.Exchange(ref _pubServedIndex, first);
        Volatile.Write(ref _pubProcessedAvailable, procOk ? 1 : 0);
        double laMs = procOk ? lookaheadFrames * 1000.0 / _sr : -1;
        Volatile.Write(ref _pubLookaheadMs, laMs);
        if (procOk && laMs < _windowMinLookahead) _windowMinLookahead = laMs;
        _windowFrames += k;
        if (_windowFrames >= 10L * _sr)
        {
            Volatile.Write(ref _pubMinLookaheadMs, _windowMinLookahead == double.MaxValue ? -1 : _windowMinLookahead);
            _windowMinLookahead = double.MaxValue;
            _windowFrames = 0;
        }

        if (!open) return;
        var outputs = Volatile.Read(ref _outputs);
        foreach (var o in outputs)
        {
            // Anneau plein = le lecteur (pompe de l'encodeur) ne suit plus : dit une fois au debut et une fois a la fin de l'episode
            // (complement ADR-0013 du 2026-10-08 : l'anneau d'icecast est reste plein deux jours sans un mot).
            switch (o.Write(o.Source == EncoderSignalSource.Dry ? dry : mix))
            {
                case RouterOutput.WriteResult.OverflowStarted:
                    _log.LogWarning("Routeur : la sortie « {Name} » ne lit plus (anneau de {Seconds} s plein, aucune lecture depuis {Idle} ms) : son perdu pour elle",
                        o.Name, _o.OutputRingSeconds, o.ConsumerIdleMs);
                    break;
                case RouterOutput.WriteResult.OverflowEnded:
                    _log.LogInformation("Routeur : la sortie « {Name} » lit de nouveau ({Dropped} trames perdues au total)", o.Name, o.DroppedFrames);
                    break;
            }
        }
        // Apres les ecritures : l'encodeur qui attendait trouve deja du son dans sa prise.
        if (firstSound && OpenOutputs()) _log.LogInformation("Routeur : premier son a la sortie (retard de {Delay} ms ecoule), les sorties partent", delay * 1000 / _sr);
    }

    /// <summary>Gain lineaire des sorties « traité », en rampe vers <paramref name="target"/> (jamais de saut audible quand le reglage change).</summary>
    private void ApplyTrim(Span<float> samples, int frames, double target)
    {
        double t = _trim;
        if (t == target)
        {
            float tf = (float)t;
            for (int i = 0; i < frames * _ch; i++) samples[i] *= tf;
            return;
        }
        double step = 1.0 / Math.Max(1, _o.TrimRampMs * _sr / 1000.0);
        for (int f = 0; f < frames; f++)
        {
            t = t < target ? Math.Min(target, t + step) : Math.Max(target, t - step);
            float tf = (float)t;
            int b = f * _ch;
            for (int c = 0; c < _ch; c++) samples[b + c] *= tf;
        }
        _trim = t;
    }

    // ------------------------------------------------------------------ mesure de latence

    /// <summary>
    /// Fenetre pour la mesure de latence, copiee par le thread du routeur : les <paramref name="frames"/> dernieres trames de sortie du processeur
    /// courant (mono) et l'entree correspondante elargie de <paramref name="maxLagFrames"/> vers le passe (mono). Null si le processeur n'a pas
    /// encore assez produit ou si le routeur ne repond pas.
    /// </summary>
    public LatencyWindow? Capture(ProcessorLink link, int frames, int maxLagFrames, TimeSpan timeout)
    {
        var request = new LatencyCapture(link, frames, maxLagFrames, _ch);
        Volatile.Write(ref _capture, request);
        bool done = request.Done.Wait(timeout);
        Interlocked.CompareExchange(ref _capture, null, request);
        return done ? request.Result : null;
    }

    private void ServeCapture()
    {
        var request = Volatile.Read(ref _capture);
        if (request is null || request.Done.IsSet) return;
        try
        {
            if (!ReferenceEquals(request.Link, _current) || _current!.StartInputIndex < 0 || _processed.Written < request.Frames) { request.Result = null; return; }
            long a = _processed.Written - request.Frames;
            long inFirst = _current.StartInputIndex + a - request.MaxLag;
            // L'entree de la fenetre doit etre le son reellement donne au processeur (pas la plage remplacee par la calibration).
            if (inFirst < _current.LiveInputIndex || inFirst < _dry.Oldest) { request.Result = null; return; }
            var stereo = new float[(request.Frames + request.MaxLag) * _ch];
            _dry.Read(inFirst, stereo);
            var x = Mono(stereo);
            stereo = new float[request.Frames * _ch];
            _processed.Read(a, stereo);
            var y = Mono(stereo);
            request.Result = new LatencyWindow(x, y, request.MaxLag, _sr);
        }
        finally { request.Done.Set(); }
    }

    private float[] Mono(float[] interleaved)
    {
        var mono = new float[interleaved.Length / _ch];
        for (int i = 0; i < mono.Length; i++)
        {
            float s = 0;
            for (int c = 0; c < _ch; c++) s += interleaved[i * _ch + c];
            mono[i] = s / _ch;
        }
        return mono;
    }

    private sealed class LatencyCapture
    {
        public LatencyCapture(ProcessorLink link, int frames, int maxLag, int channels) { Link = link; Frames = frames; MaxLag = maxLag; }
        public ProcessorLink Link { get; }
        public int Frames { get; }
        public int MaxLag { get; }
        public ManualResetEventSlim Done { get; } = new(false);
        public LatencyWindow? Result { get; set; }
    }

    public void Dispose()
    {
        _cts.Cancel();
        try { _thread?.Join(2000); } catch (Exception) { }
        _cts.Dispose();
    }
}

/// <summary>Fenetre de mesure : entree mono (longueur sortie + retard maximal, index 0 = MaxLag trames avant la sortie a latence nulle) et sortie mono.</summary>
public sealed record LatencyWindow(float[] Input, float[] Output, int MaxLag, int SampleRate);

/// <summary>
/// Prise d'un encodeur sur le routeur : un anneau SPSC rempli par le thread du routeur, lu par la pompe de l'encodeur seule. Vivante tant
/// que le routeur ecrit (le routeur fabrique lui-meme du silence quand le bus se tait).
/// </summary>
public sealed class RouterOutput : IGatedPcmSource, IDisposable
{
    private readonly SignalRouter _router;
    private readonly SpscRingBuffer<float> _ring;
    private long _lastWriteTicks;
    private long _lastReadTicks = Stopwatch.GetTimestamp();
    private long _dropped;
    private int _overflowing;
    private long _overflowEpisodes;

    internal RouterOutput(SignalRouter router, EncoderSignalSource source, AudioFormat format, int capacitySamples, string name = "")
    {
        _router = router;
        Source = source;
        Format = format;
        Name = name;
        int p = 1;
        while (p < capacitySamples) p <<= 1;
        _ring = new SpscRingBuffer<float>(p);
    }

    /// <summary>Issue d'une ecriture du routeur : debut ou fin d'un episode d'anneau plein (le reste du temps, rien a dire).</summary>
    internal enum WriteResult { Ok, Dropped, OverflowStarted, OverflowEnded }

    public EncoderSignalSource Source { get; }
    public AudioFormat Format { get; }
    /// <summary>Nom de la sortie (encodeur) : journal et sante.</summary>
    public string Name { get; }
    public long DroppedFrames => Interlocked.Read(ref _dropped);
    /// <summary>L'anneau est plein en ce moment : le lecteur ne suit plus, le son de cette sortie est perdu.</summary>
    public bool IsOverflowing => Volatile.Read(ref _overflowing) == 1;
    /// <summary>Episodes d'anneau plein depuis l'abonnement.</summary>
    public long OverflowEpisodes => Interlocked.Read(ref _overflowEpisodes);
    /// <summary>Millisecondes depuis le dernier appel du lecteur a <see cref="Read"/> (une pompe vivante lit toutes les 10 ms).</summary>
    public long ConsumerIdleMs => MonotonicClock.Default.MsSince(Volatile.Read(ref _lastReadTicks));
    /// <summary>Secondes de son en attente dans l'anneau.</summary>
    public double BufferedSeconds => _ring.Count / (double)Format.Channels / Format.SampleRate;

    public Task WaitForSoundAsync(CancellationToken ct) => _router.WaitForSoundAsync(ct);

    public int Read(Span<float> destination)
    {
        Volatile.Write(ref _lastReadTicks, Stopwatch.GetTimestamp());
        int ch = Format.Channels;
        int max = destination.Length - destination.Length % ch;
        int avail = _ring.Count - _ring.Count % ch;
        int n = Math.Min(max, avail);
        return n == 0 ? 0 : _ring.Read(destination[..n]);
    }

    public bool IsLive => MonotonicClock.Default.MsSince(Volatile.Read(ref _lastWriteTicks)) < 500;

    internal WriteResult Write(ReadOnlySpan<float> block)
    {
        bool written = _ring.TryWrite(block);
        Volatile.Write(ref _lastWriteTicks, Stopwatch.GetTimestamp());
        if (!written)
        {
            Interlocked.Add(ref _dropped, block.Length / Format.Channels);
            if (Volatile.Read(ref _overflowing) == 1) return WriteResult.Dropped;
            Volatile.Write(ref _overflowing, 1);
            Interlocked.Increment(ref _overflowEpisodes);
            return WriteResult.OverflowStarted;
        }
        if (Volatile.Read(ref _overflowing) == 0) return WriteResult.Ok;
        Volatile.Write(ref _overflowing, 0);
        return WriteResult.OverflowEnded;
    }

    public void Dispose() => _router.Unsubscribe(this);
}
