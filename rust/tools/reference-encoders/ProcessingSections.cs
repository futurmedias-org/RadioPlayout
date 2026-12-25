using System.Globalization;
using System.Text;
using Radio.Contracts;
using Radio.FakeStereoTool;
using Radio.Server.Encoders.Processing;
using Radio.Tests.Encoders;

/// <summary>Stereo Tool : FFT, balayage de calibration, recherche de la latence, lancement, presets, et la chaîne entière en temps simulé.</summary>
internal static class ProcessingSections
{
    private const int Sr = 48000;

    public static async Task RunAsync()
    {
        Fourier();
        Latency();
        Launch();
        Presets();
        await ChainAsync();
    }

    private static string R(double v) => v.ToString("R", CultureInfo.InvariantCulture);
    private static string R(float v) => v.ToString("R", CultureInfo.InvariantCulture);

    private static void Fourier()
    {
        using var w = new Lines("fft.txt");
        foreach (int n in new[] { 0, 1, 2, 3, 5, 1000, 1024, 1025, 150_000 }) w.Add($"puissance {n}", Fft.NextPow2(n).ToString(CultureInfo.InvariantCulture));
        foreach (int n in new[] { 1, 2, 8, 64, 256 })
            foreach (bool inverse in new[] { false, true })
            {
                var re = Enumerable.Range(0, n).Select(i => (double)KickPattern.Sample(i * 7)).ToArray();
                var im = Enumerable.Range(0, n).Select(i => (double)ClockedTestSource.Sample(i + 100)).ToArray();
                Fft.Transform(re, im, inverse);
                w.Add($"{n} {(inverse ? "inverse" : "direct")}", string.Join(' ', re.Zip(im, (a, b) => R(a) + "," + R(b))));
            }
    }

    private static float[] Mono(FakeProcessingSettings s, float[] mono)
    {
        var fp = new FakeProcessing(s);
        var input = mono.SelectMany(v => new[] { v, v }).ToArray();
        var output = new float[input.Length];
        fp.Process(input, output);
        return Enumerable.Range(0, mono.Length).Select(i => (output[2 * i] + output[2 * i + 1]) / 2).ToArray();
    }

    private static void Latency()
    {
        using var w = new Lines("latency.txt");
        foreach (int rate in new[] { 48000, 44100 })
        {
            var s = LatencyCalibrator.Signal(rate);
            w.Add($"signal {rate}", $"{s.Frames} {s.ChirpStart} {s.ChirpFrames} {s.ChirpEnd} {s.MaxLagFrames} {s.MinLagFrames} {s.CaptureFrames} {s.FirstAttemptFrames}");
            w.Add($"échantillons {rate}", string.Join(' ', s.Mono.Where((_, i) => i % 101 == 0).Select(R)));
        }
        var signal = LatencyCalibrator.Signal(Sr);
        var music = new float[signal.CaptureFrames];
        for (int i = 0; i < music.Length; i++) music[i] = i < signal.Frames ? signal.Mono[i] : KickPattern.Sample(i);
        foreach (var (name, settings) in new (string, FakeProcessingSettings)[]
        {
            ("net", new(1234, 0.5f)), ("nul", new(0)), ("fort", FakeProcessingSettings.Heavy(2400) with { Wobble = 0.5f }), ("tard", FakeProcessingSettings.Heavy(150_000)), ("muet", FakeProcessingSettings.Heavy(2400) with { MuteFrames = 4 * Sr }),
        })
        {
            var output = Mono(settings, music);
            foreach (var (part, count, final) in new[] { ("fin", output.Length, true), ("premier", signal.FirstAttemptFrames, false), ("court", 1000, false), ("court fin", 1000, true) })
            {
                var r = LatencyCalibrator.Locate(signal, output.AsSpan(0, count), final);
                w.Add($"balayage {name} {part}", $"{r.Outcome} {r.LatencyFrames} [{r.Note}]");
                w.Add($"rapport {name} {part}", R(r.PeakRatio));
            }
        }
        foreach (var (name, sample, gain, delay) in new (string, Func<long, float>, float, int)[]
        {
            ("bruit", ClockedTestSource.Sample, 1, 1234), ("bruit nul", ClockedTestSource.Sample, 1, 0), ("rythme", KickPattern.Sample, 1, 9600), ("rythme court", KickPattern.Sample, 1, 37), ("faible", ClockedTestSource.Sample, 0.003f, 500), ("silence", _ => 0f, 1, 100),
        })
        {
            const int maxLag = 24000, window = 72000;
            var x = new float[window + maxLag];
            for (int i = 0; i < x.Length; i++) x[i] = gain * sample(i + 5000);
            var y = new float[window];
            for (int j = 0; j < window; j++) y[j] = (float)Math.Tanh(3 * x[j + maxLag - delay]) * 0.7f;
            var e = LatencyEstimator.Estimate(new LatencyWindow(x, y, maxLag, Sr));
            w.Add($"musique {name}", e is null ? null : $"{e.LatencyFrames} {e.SampleAccurate} [{e.Note}]");
            if (e is not null) w.Add($"confiance {name}", $"{R(e.Confidence)} {R(e.WaveformCorrelation)}");
        }
    }

    private static void Launch()
    {
        using var w = new Lines("stereo-tool-launch.txt");
        var env = new Dictionary<string, string> { ["b"] = "2", ["A"] = "1", ["é"] = "3" };
        var launches = new (string, StereoToolLaunch)[]
        {
            ("minimal", new("/opt/st/stereo_tool_cmd", null, null, 0)),
            ("complet", new("/opt/st/stereo tool", "/var/lib/a b.sts", " <ABCD EFGH 1234> ", 8091, 2048, 44100, 5, "/var/lib/st", new[] { "x", "y z" }, "ABCDEF", env)),
            ("blancs", new("st", " ", "  ", -1, 1)),
            ("grand", new("st", "p.sts", "<12>", 1, 100_000, NiceTarget: -20)),
            ("nice", new("st", null, "abcdefgh", 0, NiceTarget: 19)),
            ("cle espace", new("st", "abcd", "abcd", 0)),
        };
        foreach (var (name, l) in launches)
        {
            w.Add($"{name} arguments", string.Join("|", l.Arguments()));
            w.Add($"{name} texte", l.Describe());
            w.Add($"{name} signature", l.Signature());
            var (exe, args) = StereoToolProcess.CommandLine(l);
            w.Add($"{name} commande", exe + "|" + string.Join("|", args));
        }
        foreach (var key in new[] { "<ABCD-1234>", "1234", "<123>", "<<1", "", "  ", ">>>", "abc de>", "éàùç€" }) w.Add($"cle [{key}]", StereoToolLaunch.MaskedKey(key));
        string cwd = Directory.GetCurrentDirectory();
        string home = Path.Combine(Path.GetTempPath(), "ref-st-" + Guid.NewGuid().ToString("N"));
        foreach (var (name, l) in new (string, StereoToolLaunch)[] { ("absent", new("/nexiste/st", null, null, 0)), ("dossier", new("/nexiste/st", null, null, 0, HomeDirectory: home)), ("non exécutable", new("/etc/passwd", null, null, 0)) })
        {
            using var p = new StereoToolProcess(l);
            try { p.Start(); w.Add($"lancement {name}", null); }
            catch (Exception ex) { w.Add($"lancement {name}", ex.Message.Replace(home, "MAISON").Replace(cwd, "DOSSIER")); }
        }
        if (Directory.Exists(home)) Directory.Delete(home, true);
    }

    private static void Presets()
    {
        using var w = new Lines("sts.txt");
        byte[] text = Encoding.UTF8.GetBytes("[Stereo Tool Configuration]\nVersion=11.05\n[Input]\nGain=0\n");
        byte[] B(string s) => Encoding.Latin1.GetBytes(s);
        (string, byte[], long, string?)[] cases =
        {
            ("preset", text, text.Length, "preset 2024.sts"), ("majuscules", text, text.Length, "A.STS"), ("sans nom", text, text.Length, null), ("nom vide", text, text.Length, ""), ("txt", text, text.Length, "preset.txt"), ("sans extension", text, text.Length, "preset"),
            ("binaire", new byte[256], 256, "x.sts"), ("texte quelconque", B("bonjour tout le monde, ceci est un texte"), 40, "x.sts"), ("texte court", B("a=b\nc=d\ne=f\ng=h\n"), 16, "x.sts"),
            ("elf", B("\u007fELF000000000000000"), 19, "x.sts"), ("exe", B("MZ00000000000000000"), 19, "x.sts"), ("html", B("<!DOCTYPE html><html></html>"), 28, "x.sts"), ("html blancs", B("  \r\n<HTML><body></body></html>"), 30, "x.sts"), ("xml", B("<?xml version=\"1.0\"?><a></a>"), 28, "x.sts"),
            ("zip", B("PK\u0003\u000400000000000000"), 18, "x.zip"), ("gzip", B("\u001f\u008b0000000000000000"), 18, "x.sts"), ("7z", B("7z\u00bc\u00af\u0027\u001c000000000000"), 18, "x.sts"), ("rar", B("Rar!000000000000000"), 19, "x.sts"), ("pdf", B("%PDF-1.4 00000000000"), 20, "x.sts"),
            ("mp3", B("ID3xxxxxxxxxxxxxxxx"), 19, "x.sts"), ("trames mp3", B("\u00ff\u00fb0000000000000000"), 18, "x.sts"), ("wav", B("RIFF0000WAVE00000000"), 20, "x.sts"), ("ogg", B("OggS0000000000000000"), 20, "x.sts"), ("flac", B("fLaC0000000000000000"), 20, "x.sts"), ("png", B("\u0089PNG\r\n\u001a\n0000000000"), 18, "x.sts"), ("jpeg", B("\u00ff\u00d8\u00ff000000000000000"), 18, "x.sts"),
            ("json", B("{\"a\": 1, \"b\": 22222}"), 20, "x.sts"), ("vide", Array.Empty<byte>(), 0, "x.sts"), ("petit", new byte[15], 15, "x.sts"), ("limite", text, StsValidator.MaxBytes, "x.sts"), ("gros", text, StsValidator.MaxBytes + 1, "x.sts"),
        };
        foreach (var (name, head, length, file) in cases)
        {
            var c = StsValidator.Check(head, length, file);
            w.Add(name, $"{c.Accepted} {c.LooksLikeStereoTool} {c.Refusal ?? "<null>"} [{string.Join(" | ", c.Warnings)}]");
        }
    }

    // ------------------------------------------------------------------ chaîne entière

    private static async Task ChainAsync()
    {
        using var w = new Lines("chain.txt");
        var quiet = new StereoToolEngineOptions(RecheckEveryMs: 0);
        await Scenario(w, "rythme", KickPattern.Sample, _ => FakeProcessingSettings.Heavy(9600) with { Wobble = 0.5f }, new StereoToolEngineOptions(RecheckEveryMs: 10_000), 2000, 10, c => Go(c, 90));
        await Scenario(w, "retard long", ClockedTestSource.Sample, _ => new(2400, 0.5f), quiet, 5000, 10, c => Go(c, 12));
        await Scenario(w, "balayage perdu", ClockedTestSource.Sample, _ => new(2400, 0.5f, MuteFrames: 9 * Sr / 2), new(MeasureWindowMs: 1500, MaxLatencyMs: 500, MeasureEveryMs: 400, RecheckEveryMs: 0, HintAfterMs: 5000), 2000, 10, c => Go(c, 25));
        await Scenario(w, "antenne muette", _ => 0f, _ => new(2400, 0.5f, MuteFrames: 60 * Sr), new(MeasureWindowMs: 1500, MaxLatencyMs: 500, MeasureEveryMs: 400, RecheckEveryMs: 0, HintAfterMs: 3000), 2000, 10, c =>
        {
            Go(c, 22);
            c.Engine.LatencyHintFrames = 2400;
            Go(c, 5);
        });
        await Scenario(w, "saturation", KickPattern.Sample, _ => FakeProcessingSettings.Heavy(3000), quiet, 2000, 0.02, c =>
        {
            for (int i = 0; i < 2; i++)
            {
                Go(c, 8);
                c.Current!.PauseReading = true;
                Go(c, 0.05);
                c.Current!.PauseReading = false;
            }
            Go(c, 10);
        });
        await Scenario(w, "silence ajouté", ClockedTestSource.Sample, i => new(2400, 0.5f, PadLateMs: i < 2 ? 30 : 0, PadFrames: 1024), new(RecheckEveryMs: 0, DriftWindowMs: 2000, DriftLimitMs: 100), 2000, 10, c =>
        {
            Go(c, 8);
            for (int i = 0; i < 30; i++)
            {
                c.HoldInput = true;
                Go(c, 0.06);
                c.HoldInput = false;
                Go(c, 0.94);
            }
        });
        await Scenario(w, "bypass et réglages", ClockedTestSource.Sample, _ => new(1000, 0.5f), quiet, 500, 10, c =>
        {
            var launch = c.Engine.Desired!;
            Go(c, 5);
            c.Engine.Bypass = true;
            Go(c, 1);
            c.Engine.Bypass = false;
            Go(c, 1);
            c.Engine.Configure(launch with { StsPath = "autre.sts" });
            Go(c, 5);
            c.Router.ProcessedGainDb = -3.25;
            c.Engine.Configure(launch with { Executable = "/nexiste/stereo_tool_cmd" });
            Go(c, 12);
            c.Engine.Configure(null);
            Go(c, 1);
            c.Router.ProcessedGainDb = -6;
            c.Engine.OutputDelayMs = 1;
            c.Engine.Configure(launch);
            Go(c, 5);
        });
        await Scenario(w, "bloqué", ClockedTestSource.Sample, _ => new(1000, 0.5f), quiet, 1000, 10, c =>
        {
            for (int i = 0; i < 3; i++)
            {
                Go(c, 6);
                c.Current!.PauseReading = true; // ne rend plus rien : relances avec recul
                Go(c, 1.5);
            }
            Go(c, 12);
        });
        await Scenario(w, "trop tard", ClockedTestSource.Sample, _ => new(9600, 0.5f), quiet, 150, 10, c => Go(c, 9));
    }

    /// <summary>Échantillons servis aux encodeurs (gauche du traité, du brut), un sur 1 201.</summary>
    private static readonly StringBuilder Served = new();
    private static long _served;

    private static void Go(SimulatedStereoToolChain c, double seconds) => c.Run(seconds, onOutput: (p, pn, d, dn) =>
    {
        if (pn != dn) throw new InvalidOperationException("prises désaccordées");
        for (int i = 0; i < pn; i += 2)
            if (_served++ % 1201 == 0) Served.Append(R(p[i])).Append(',').Append(R(d[i])).Append(' ');
    });

    private static async Task Scenario(Lines w, string name, Func<long, float> signal, Func<int, FakeProcessingSettings> settings, StereoToolEngineOptions options, int delayMs, double feedSeconds, Action<SimulatedStereoToolChain> play)
    {
        SimulatedStereoToolChain? chain = null;
        void Note(string kind, string text) => w.Add($"{name} {(chain?.SimulatedSeconds ?? 0).ToString("F2", CultureInfo.InvariantCulture)} {kind}", text);
        chain = new SimulatedStereoToolChain(signal, settings, options, delayMs, feedSeconds, new Journal(l => Note("journal", l)));
        chain.Engine.Incident += (m, recovered) => Note("incident", $"{recovered} {m}");
        chain.Engine.LatencyMeasured += (frames, signature) => Note("latence", $"{frames} {signature[(signature.IndexOf('|') + 1)..]}");
        string? last = null;
        chain.Engine.StateChanged += s =>
        {
            string line = $"{s.State} {s.Detail}";
            if (line != last) Note("état", line);
            last = line;
        };
        Served.Clear();
        _served = 0;
        play(chain);
        w.Add($"{name} son", Served.ToString().TrimEnd());
        var s = chain.Engine.Status;
        var i = CultureInfo.InvariantCulture;
        w.Add($"{name} bilan", string.Create(i, $"{s.State} {s.Configured} {s.BypassRequested} {s.Running} {s.BinaryFound} {s.LatencyFrames} {s.LatencyMs:R} [{s.LatencyNote}] {s.OutputDelayMs:R} {s.MarginMs:R} {s.Gain:R} {s.Restarts} [{s.LastError}] {s.LatencyCalibrated} {s.LatencyRechecks} {s.LatencyMismatches} {s.Recalibrations} {s.SampleDriftFrames} instances={chain.Instances.Count} coupures={chain.Router.Snapshot.HardSwitches}"));
        await chain.DisposeAsync();
    }
}
