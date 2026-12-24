using System.Collections.Concurrent;
using System.Diagnostics;
using Microsoft.Extensions.Logging;
using Radio.Audio;
using Radio.Server.Encoders;
using Radio.Server.Encoders.Processing;

namespace Radio.Tests.Encoders;

/// <summary>
/// Faux stereo_tool_cmd (projet tests/Radio.FakeStereoTool) : trouve son executable, prepare un dossier de travail (fichier de pilotage,
/// journal des lignes de commande recues) et fabrique un <see cref="StereoToolLaunch"/> qui le lance comme le vrai binaire. Partage par les
/// tests du moteur (Radio.Tests) et de l'API (Radio.Server.Tests, fichier lie).
/// </summary>
public sealed class FakeStereoToolHarness : IDisposable
{
    public FakeStereoToolHarness(int delayFrames = 2400, float gain = 0.5f, IReadOnlyDictionary<string, string>? environment = null)
    {
        Directory.CreateDirectory(WorkDir);
        DelayFrames = delayFrames;
        Gain = gain;
        ExtraEnvironment = environment;
        SetControl("run");
    }

    public string WorkDir { get; } = Path.Combine(Path.GetTempPath(), "radio-fake-st-" + Guid.NewGuid().ToString("N"));
    public string ControlFile => Path.Combine(WorkDir, "control.txt");
    public string ArgsLog => Path.Combine(WorkDir, "args.log");
    public int DelayFrames { get; }
    public float Gain { get; }
    /// <summary>Variables FAKE_ST_* en plus (traitement brutal, sortie muette au debut, remplissage) ; elles l'emportent sur le retard et le gain.</summary>
    public IReadOnlyDictionary<string, string>? ExtraEnvironment { get; }

    /// <summary>« run », « stall » ou « crash » (relu par le faux toutes les 10 ms).</summary>
    public void SetControl(string state)
    {
        for (int i = 0; i < 20; i++)
        {
            try { File.WriteAllText(ControlFile, state); return; }
            catch (IOException) { Thread.Sleep(5); }
        }
    }

    /// <summary>Lignes de commande recues par les instances successives (une liste d'arguments par demarrage).</summary>
    public IReadOnlyList<string[]> Starts => File.Exists(ArgsLog)
        ? File.ReadAllLines(ArgsLog).Where(l => l.Length > 0).Select(l => l.Split('\u001f')).ToList()
        : Array.Empty<string[]>();

    public string WritePreset(string name, string content)
    {
        string path = Path.Combine(WorkDir, name);
        File.WriteAllText(path, content);
        return path;
    }

    public StereoToolLaunch Launch(string? sts = null, string? key = null, int webPort = 0, string? executable = null)
    {
        var (exe, prefix) = Locate();
        var env = new Dictionary<string, string>
        {
            ["FAKE_ST_DELAY_FRAMES"] = DelayFrames.ToString(System.Globalization.CultureInfo.InvariantCulture),
            ["FAKE_ST_GAIN"] = Gain.ToString(System.Globalization.CultureInfo.InvariantCulture),
            ["FAKE_ST_CONTROL"] = ControlFile,
            ["FAKE_ST_ARGS_LOG"] = ArgsLog,
        };
        if (ExtraEnvironment is not null) foreach (var (k, v) in ExtraEnvironment) env[k] = v;
        return new StereoToolLaunch(executable ?? exe, sts, key, webPort, LowLatencySamples: 1024, SampleRate: 48000, PrefixArguments: executable is null ? prefix : null, Environment: env);
    }

    /// <summary>Executable du faux (hote natif s'il existe, sinon « dotnet faux.dll »), dans la meme configuration que les tests.</summary>
    public static (string Exe, IReadOnlyList<string> Prefix) Locate()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        // Racine du depot : Directory.Build.props.
        while (dir is not null && !File.Exists(Path.Combine(dir.FullName, "Directory.Build.props"))) dir = dir.Parent;
        if (dir is null) throw new InvalidOperationException("Directory.Build.props introuvable au-dessus de " + AppContext.BaseDirectory);
        string config = AppContext.BaseDirectory.Contains($"{Path.DirectorySeparatorChar}Release{Path.DirectorySeparatorChar}") ? "Release" : "Debug";
        string bin = Path.Combine(dir.FullName, "tests", "Radio.FakeStereoTool", "bin", config, "net8.0");
        string dll = Path.Combine(bin, "Radio.FakeStereoTool.dll");
        if (!File.Exists(dll)) throw new InvalidOperationException("faux stereo_tool_cmd non construit : " + dll);
        string host = Path.Combine(bin, OperatingSystem.IsWindows() ? "Radio.FakeStereoTool.exe" : "Radio.FakeStereoTool");
        if (File.Exists(host)) return (host, Array.Empty<string>());
        string dotnet = Environment.GetEnvironmentVariable("DOTNET_HOST_PATH") is { Length: > 0 } p && File.Exists(p) ? p : "dotnet";
        return (dotnet, new[] { dll });
    }

    public void Dispose()
    {
        try { Directory.Delete(WorkDir, true); } catch (Exception) { }
    }
}

/// <summary>
/// Source cadencee comme un bus d'antenne : des trames au rythme de l'horloge, signal deterministe fonction de l'index absolu (bruit module
/// par une enveloppe irreguliere, pour que la mesure de latence trouve un pic net). Droite = 0,8 × gauche.
/// </summary>
public sealed class ClockedTestSource : IPcmSource
{
    private readonly long _start = Stopwatch.GetTimestamp();
    private long _produced;

    public ClockedTestSource(int sampleRate = 48000) => Format = new AudioFormat(sampleRate, 2);

    public AudioFormat Format { get; }
    public bool IsLive => true;
    public volatile bool Mute;

    public int Read(Span<float> destination)
    {
        long due = (Stopwatch.GetTimestamp() - _start) * Format.SampleRate / Stopwatch.Frequency - _produced;
        int frames = (int)Math.Min(due, destination.Length / 2);
        if (frames <= 0) return 0;
        for (int i = 0; i < frames; i++)
        {
            float v = Mute ? 0 : Sample(_produced + i);
            destination[2 * i] = v;
            destination[2 * i + 1] = 0.8f * v;
        }
        _produced += frames;
        return frames * 2;
    }

    public static float Sample(long n)
    {
        long segment = n / 2400; // 50 ms
        double amp = 0.05 + 0.45 * (Hash(segment * 7919 + 13) % 1000) / 1000.0;
        double noise = (Hash(n) % 20001) / 10000.0 - 1.0;
        return (float)(amp * noise);
    }

    private static ulong Hash(long x)
    {
        ulong z = (ulong)x + 0x9E3779B97F4A7C15UL;
        z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9UL;
        z = (z ^ (z >> 27)) * 0x94D049BB133111EBUL;
        return z ^ (z >> 31);
    }
}

/// <summary>Lit une prise du routeur en continu (thread dedie) et garde le canal gauche.</summary>
public sealed class OutputRecorder : IDisposable
{
    private readonly IPcmSource _source;
    private readonly List<float> _left = new();
    private readonly object _gate = new();
    private readonly CancellationTokenSource _cts = new();
    private readonly Thread _thread;

    public OutputRecorder(IPcmSource source)
    {
        _source = source;
        _thread = new Thread(() =>
        {
            var buf = new float[4096];
            while (!_cts.IsCancellationRequested)
            {
                int n = _source.Read(buf);
                if (n == 0) { Thread.Sleep(2); continue; }
                lock (_gate) for (int i = 0; i < n; i += 2) _left.Add(buf[i]);
            }
        })
        { IsBackground = true };
        _thread.Start();
    }

    public int Count { get { lock (_gate) return _left.Count; } }
    public float[] Snapshot() { lock (_gate) return _left.ToArray(); }

    public void Dispose()
    {
        _cts.Cancel();
        _thread.Join(1000);
    }
}

/// <summary>Journal en memoire (pour verifier qu'une licence n'y apparait jamais).</summary>
public sealed class ListLogger : ILogger
{
    public ConcurrentQueue<string> Lines { get; } = new();
    public IDisposable? BeginScope<TState>(TState state) where TState : notnull => null;
    public bool IsEnabled(LogLevel logLevel) => true;
    public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter) => Lines.Enqueue(formatter(state, exception));
}
