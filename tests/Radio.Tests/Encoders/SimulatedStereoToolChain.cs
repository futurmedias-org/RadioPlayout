using System.Diagnostics;
using Microsoft.Extensions.Logging;
using Radio.Audio;
using Radio.FakeStereoTool;
using Radio.Server.Encoders;
using Radio.Server.Encoders.Processing;

namespace Radio.Tests.Encoders;

/// <summary>Horloge simulee en ticks de <see cref="Stopwatch"/> (jamais 0 : le superviseur s'en sert comme « pas encore »).</summary>
internal sealed class SimClock
{
    private long _ticks = Stopwatch.Frequency * 1000;
    public long Now() => Volatile.Read(ref _ticks);
    public void AdvanceMs(double ms) => Interlocked.Add(ref _ticks, (long)(ms * Stopwatch.Frequency / 1000));
}

/// <summary>
/// Faux stereo_tool_cmd dans le meme processus (tests en temps simule) : a chaque <see cref="Pump"/>, il lit tout ce que le routeur lui a
/// donne, le traite (<see cref="FakeProcessing"/>, meme code que le faux binaire) et rend autant de trames, horodatees par l'horloge simulee.
/// </summary>
internal sealed class SimulatedStereoTool : IStereoToolInstance
{
    private static int _nextPid = 41000;
    private readonly SimClock _clock;
    private readonly FakeProcessing _processing;
    private readonly float[] _in = new float[8192 * 2];
    private readonly float[] _out = new float[8192 * 2];
    private long _lastInputTicks;
    private bool _started;
    private bool _disposed;

    public SimulatedStereoTool(StereoToolLaunch launch, SimClock clock, FakeProcessingSettings settings, double feedSeconds)
    {
        Launch = launch;
        _clock = clock;
        Settings = settings;
        _processing = new FakeProcessing(settings);
        Link = new ProcessorLink(2, settings.SampleRate, feedSeconds, 8, clock.Now);
        ProcessId = Interlocked.Increment(ref _nextPid);
    }

    public StereoToolLaunch Launch { get; }
    public ProcessorLink Link { get; }
    public FakeProcessingSettings Settings { get; }
    public int? ProcessId { get; }
    public long StartedTicks { get; private set; }
    public bool HasExited => false;
    public int? ExitCode => null;
    public string? LastStderr => null;
    public bool Disposed => _disposed;
    /// <summary>Ne lit plus son entree (l'anneau d'entree du routeur deborde : trames perdues).</summary>
    public bool PauseReading { get; set; }
    public long PaddedFrames { get; private set; }

    public void Start() => StartedTicks = _clock.Now();

    public void Pump()
    {
        if (_disposed || PauseReading) return;
        long now = _clock.Now();
        bool any = false;
        int n;
        while ((n = Link.ReadFeed(_in, 0)) > 0)
        {
            Link.MarkFed(n);
            _processing.Process(_in.AsSpan(0, n), _out);
            Link.WriteOutput(_out.AsSpan(0, n));
            _lastInputTicks = now;
            _started = true;
            any = true;
        }
        if (!any && _started && Settings.PadLateMs > 0 && (now - _lastInputTicks) * 1000.0 / Stopwatch.Frequency >= Settings.PadLateMs)
        {
            // Entree en retard : du silence est rendu a sa place (trames ajoutees), comme on le soupconne de -l.
            _processing.Pad(_out, Settings.PadFrames);
            Link.WriteOutput(_out.AsSpan(0, Settings.PadFrames * 2));
            PaddedFrames += Settings.PadFrames;
            _lastInputTicks = now;
        }
    }

    public void Dispose()
    {
        _disposed = true;
        Link.Dispose();
    }
}

/// <summary>Source muette : le routeur simule recoit ses blocs par <see cref="SignalRouter.ProcessForTests"/>, pas par sa prise.</summary>
internal sealed class SilentSource : IPcmSource
{
    public AudioFormat Format { get; } = new(48000, 2);
    public bool IsLive => true;
    public int Read(Span<float> destination) => 0;
}

/// <summary>
/// Chaine complete en temps simule : bus (signal fonction de l'index absolu), routeur pas a pas (blocs de 10 ms), faux Stereo Tool dans le
/// meme processus, superviseur appele toutes les 50 ms simulees, calculs (calibration, mesures) attendus sans faire avancer le temps.
/// Dix minutes d'antenne en quelques secondes, de facon deterministe.
/// </summary>
internal sealed class SimulatedStereoToolChain : IAsyncDisposable
{
    public const int Block = 480;
    private readonly Func<long, float> _signal;
    private readonly Func<int, FakeProcessingSettings> _settings;
    private readonly float[] _block = new float[Block * 2];
    private readonly float[] _drain = new float[48000 * 2];
    private readonly float[] _drainDry = new float[48000 * 2];
    private long _frame;
    private long _blocks;

    public SimulatedStereoToolChain(Func<long, float> signal, Func<int, FakeProcessingSettings> settingsForInstance, StereoToolEngineOptions options,
        int outputDelayMs = 2000, double feedSeconds = 10, ILogger? log = null)
    {
        _signal = signal;
        _settings = settingsForInstance;
        Router = new SignalRouter(new SilentSource());
        ProcessedOut = Router.Subscribe(Radio.Contracts.EncoderSignalSource.Processed);
        DryOut = Router.Subscribe(Radio.Contracts.EncoderSignalSource.Dry);
        Engine = new StereoToolEngine(Router, options, log, Clock.Now, launch =>
        {
            var instance = new SimulatedStereoTool(launch, Clock, _settings(Instances.Count), feedSeconds);
            Instances.Add(instance);
            return instance;
        })
        { OutputDelayMs = outputDelayMs };
        Engine.Incident += (m, recovered) => Incidents.Add((m, recovered));
        // Le superviseur verifie que le binaire existe : n'importe quel fichier present fait l'affaire.
        Engine.Configure(new StereoToolLaunch(Environment.ProcessPath ?? typeof(SimulatedStereoToolChain).Assembly.Location, null, null, 0));
    }

    public SimClock Clock { get; } = new();
    public SignalRouter Router { get; }
    public RouterOutput ProcessedOut { get; }
    public RouterOutput DryOut { get; }
    public StereoToolEngine Engine { get; }
    public List<SimulatedStereoTool> Instances { get; } = new();
    public List<(string Message, bool Recovered)> Incidents { get; } = new();
    public SimulatedStereoTool? Current => Instances.Count == 0 ? null : Instances[^1];
    public double SimulatedSeconds => _blocks * Block / 48000.0;
    /// <summary>Le bus se tait pour le routeur (blocs gardes, rendus d'un coup a la reprise : entree en retard pour Stereo Tool).</summary>
    public bool HoldInput { get; set; }

    /// <summary>
    /// Fait tourner la chaine pendant <paramref name="seconds"/> secondes simulees. <paramref name="onTick"/> est appele apres chaque pas du
    /// superviseur ; <paramref name="onOutput"/> recoit les echantillons servis aux encodeurs (traite, brut ; entrelaces stereo).
    /// </summary>
    public void Run(double seconds, Action? onTick = null, Action<float[], int, float[], int>? onOutput = null)
    {
        long steps = (long)Math.Round(seconds * 1000 / 10);
        long held = 0;
        for (long s = 0; s < steps; s++)
        {
            Clock.AdvanceMs(10);
            _blocks++;
            if (HoldInput) held++;
            else
            {
                // Reprise apres une retenue : les blocs en retard arrivent d'un coup, puis le bloc courant.
                for (long h = 0; h <= held; h++) PushBlock();
                held = 0;
            }
            Current?.Pump();
            int p = ProcessedOut.Read(_drain);
            int d = DryOut.Read(_drainDry);
            onOutput?.Invoke(_drain, p, _drainDry, d);
            if (_blocks % 5 == 0)
            {
                Engine.Tick();
                WaitAnalysis();
                onTick?.Invoke();
            }
        }
    }

    private void PushBlock()
    {
        for (int i = 0; i < Block; i++)
        {
            float v = _signal(_frame + i);
            _block[2 * i] = v;
            _block[2 * i + 1] = 0.8f * v;
        }
        _frame += Block;
        Router.ProcessForTests(_block);
    }

    /// <summary>Attend la calibration ou la mesure lancee par le superviseur (le temps simule ne bouge pas), en servant les demandes de fenetre.</summary>
    private void WaitAnalysis()
    {
        var task = Engine.PendingAnalysis;
        var guard = Stopwatch.StartNew();
        while (task is { IsCompleted: false })
        {
            Router.ServeCaptureForTests();
            Thread.Sleep(1);
            if (guard.Elapsed > TimeSpan.FromSeconds(30)) throw new TimeoutException("calcul du superviseur trop long");
        }
    }

    public async ValueTask DisposeAsync()
    {
        await Engine.DisposeAsync();
        Router.Dispose();
    }
}
