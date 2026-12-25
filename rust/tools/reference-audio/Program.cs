using System.Diagnostics;
using System.Globalization;
using System.Text;
using Radio.Audio;
using Radio.Audio.Analysis;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Events;
using Radio.Audio.Fades;
using Radio.Audio.Mixing;
using Radio.Audio.Players;
using Radio.Audio.Recording;

string outDir = args[0];
Directory.CreateDirectory(outDir);
var fmt = AudioFormat.Studio48;
int[] Blocks = [480, 512, 37, 1024, 960, 1];

void F32(string name, IEnumerable<float> v) => File.WriteAllBytes(Path.Combine(outDir, name + ".f32"), v.SelectMany(BitConverter.GetBytes).ToArray());
void F64(string name, IEnumerable<double> v) => File.WriteAllBytes(Path.Combine(outDir, name + ".f64"), v.SelectMany(BitConverter.GetBytes).ToArray());
double Opt(int? v) => v ?? -1;
TimeSpan Fr(long f) => fmt.DurationFromFrames(f);

// ---------------------------------------------------------------- fondus
{
    var v = new List<float>();
    foreach (var c in new[] { FadeCurve.Linear, FadeCurve.Logarithmic, FadeCurve.SCurve })
        for (int i = -2; i <= 502; i++) { v.Add(FadeShapes.FadeOut(c, i / 500f)); v.Add(FadeShapes.FadeIn(c, i / 500f)); }
    for (int i = 0; i <= 400; i++) v.Add(FadeShapes.DbToLinear(-90f + i * 0.3f));
    for (int i = 0; i <= 400; i++) v.Add(FadeShapes.LinearToDb(i * 0.004f));
    F32("fades", v);
}

// ---------------------------------------------------------------- conversions
{
    var sb = new StringBuilder();
    var rates = new[] { 44100, 48000, 96000, 22050 };
    for (int i = 0; i < 400; i++)
    {
        var f = new AudioFormat(rates[i % 4], 2);
        long frames = Noise.Hash(i, 0, 77) % 100_000_000;
        var t = f.DurationFromFrames(frames);
        var u = TimeSpan.FromTicks(Noise.Hash(i, 1, 77) * 13L - (i % 5 == 0 ? 20_000_000_000 : 0));
        sb.Append(CultureInfo.InvariantCulture, $"{f.SampleRate} {frames} {t.Ticks} {u.Ticks} {f.FramesFromDuration(u)} {u.TotalSeconds.ToString("F3", CultureInfo.InvariantCulture)}\n");
    }
    foreach (long ticks in new long[] { 625_000, 5_000, 15_000, 25_000, 10_005_000, 1_235_000, 0, -5_000, -4_000, 99_999_995_000, 12_345 })
    {
        var u = TimeSpan.FromTicks(ticks);
        sb.Append(CultureInfo.InvariantCulture, $"48000 0 0 {ticks} {fmt.FramesFromDuration(u)} {u.TotalSeconds.ToString("F3", CultureInfo.InvariantCulture)}\n");
    }
    File.WriteAllText(Path.Combine(outDir, "conversions.txt"), sb.ToString());
    Console.WriteLine($"{fmt} | {0.0625.ToString("F3", CultureInfo.InvariantCulture)}");
}

AudioEngine NewEngine(IAudioDecoderFactory d, int ringSeconds) => new(fmt, new NullAudioBackend(), d, new AudioEngineOptions(MaxBufferFrames: 4096, PlayerRingSeconds: ringSeconds, ManualEventPump: true));

void Load(Player p, PlayerItem item, long buffered)
{
    p.Load(item);
    if (!p.WaitReady(TimeSpan.FromSeconds(10))) throw new Exception("pas pret");
    var sw = Stopwatch.StartNew();
    while (p.BufferedFrames < buffered) { if (sw.Elapsed.TotalSeconds > 10) throw new Exception($"tampon {p.BufferedFrames} < {buffered}"); Thread.Sleep(1); }
}

void Events(AudioEngine e, StringBuilder log)
{
    e.PumpEvents();
    while (e.Events.TryRead(out var ev)) log.Append(CultureInfo.InvariantCulture, $"{ev.Kind} {ev.PlayerId} {ev.FramePosition} {(ev.Kind == AudioEventKind.PlayerStarted ? 0 : ev.Data)}\n");
}

// ---------------------------------------------------------------- melange : segue, fondus, voix posee, baisse, pause
{
    using var engine = NewEngine(new NoiseFactory(), 6);
    var bus = engine.CreateBus("golden");
    var b = engine.CreatePlayer(bus); // cree avant A : le segue passe par le second passage du bus
    var a = engine.CreatePlayer(bus);
    var voice = engine.CreatePlayer(bus);
    Load(a, new PlayerItem("noise:1:0.6:60000", Fr(1234), Fr(1234 + 19000), Fr(1234 + 9000), TimeSpan.FromSeconds(0.15), GainDb: -3.7f), 19000);
    Load(b, new PlayerItem("noise:2:0.5:60000", TimeSpan.Zero, null, null, TimeSpan.Zero, GainDb: 1.3f), 60000);
    Load(voice, new PlayerItem("noise:3:0.4:5000", TimeSpan.Zero, null, null, TimeSpan.Zero), 5000);
    b.SetStartFadeIn(TimeSpan.FromMilliseconds(50), FadeCurve.SCurve);
    a.ArmNext(b);
    b.ArmOverlay(OverlayCue.FromTimes(fmt, voice, Fr(3777), Fr(5000), -12, TimeSpan.FromMilliseconds(40), TimeSpan.FromMilliseconds(60)));
    b.ArmDuck(new OverlayCue(null, 13_000, 1500, 0.5f, 700, 900));
    a.Play(TimeSpan.FromMilliseconds(30));
    var mix = new List<float>(); var states = new List<double>(); var log = new StringBuilder();
    var buf = new float[4096 * 2];
    for (int i = 0; i < 72; i++)
    {
        switch (i)
        {
            case 6: a.SetGain(0.9f); break;
            case 12: a.Pause(); break;
            case 14: a.Resume(); break;
            case 25: bus.MasterGain = 0.8f; break;
            case 52: b.RampGain(0.7f, TimeSpan.FromMilliseconds(25)); break;
            case 58: b.FadeOut(TimeSpan.FromMilliseconds(80)); break;
        }
        int n = Blocks[i % Blocks.Length];
        var block = buf.AsSpan(0, n * 2);
        bus.Render(block, n);
        mix.AddRange(block.ToArray());
        states.AddRange([bus.PeakLeft, bus.PeakRight, a.PositionFrames, (int)a.State, a.PeakLeft, b.PositionFrames, (int)b.State, b.PeakRight, b.DuckGain, voice.PositionFrames, (int)voice.State, a.IsPaused ? 1 : 0]);
        Events(engine, log);
    }
    F32("mix_segue", mix); F64("mix_segue_states", states); File.WriteAllText(Path.Combine(outDir, "mix_segue_events.txt"), log.ToString());
    Console.WriteLine($"segue {mix.Count / 2} frames, b {b.State}, voix {voice.State}\n{log}");
}

// ---------------------------------------------------------------- tapis en boucle, micro avec derive, chaine DSP, prise, extinction sous la voix
{
    using var engine = NewEngine(new NoiseFactory(), 6);
    var bus = engine.CreateBus("golden");
    var bed = engine.CreatePlayer(bus);
    Load(bed, new PlayerItem("noise:4:0.7:50000", Fr(500), null, null, TimeSpan.Zero, GainDb: 0.5f, LoopIn: Fr(5000), LoopOut: Fr(9001)), 200_000);
    var mic = new LiveInputSource("MICRO", fmt, bus.MaxBufferFrames, null, new VoiceProcessor());
    bus.AddLiveInput(mic);
    bus.Dsp = new DspChain(new GainStage(-1.5), new SoftLimiterStage(-3, 60));
    var tap = bus.AddTap("t", 4);
    var meter = new LevelMeter(tap);
    bed.ArmDuck(new OverlayCue(null, 24_000, 3000, 0.4f, 800, 2000, releaseToSilence: true));
    bed.Play();
    var mix = new List<float>(); var states = new List<double>(); var log = new StringBuilder();
    var buf = new float[4096 * 2]; var cap = new float[480 * 2];
    long captured = 0; double credit = 0;
    for (int i = 0; i < 80; i++)
    {
        int n = Blocks[i % Blocks.Length];
        credit += n * 1.0015;
        while (credit >= 480)
        {
            for (int f = 0; f < 480; f++) for (int c = 0; c < 2; c++) cap[f * 2 + c] = Noise.At(captured + f, c, 9) * 0.3f;
            captured += 480;
            if (i < 44 || i >= 50) mic.Capture(cap, 480); // la carte se tait : sous-remplissage
            credit -= 480;
        }
        if (i == 62) for (int k = 0; k < 30; k++) mic.Capture(cap, 480); // rafale : saut de rattrapage
        switch (i)
        {
            case 9: mic.Open(); break;
            case 20: mic.LevelDb = -4.5; break;
            case 30: mic.Close(); break;
            case 34: mic.Open(); break;
        }
        var block = buf.AsSpan(0, n * 2);
        bus.Render(block, n);
        mix.AddRange(block.ToArray());
        meter.Tick();
        var s = meter.Snapshot;
        states.AddRange([bed.PositionFrames, (int)bed.State, mic.FillFrames, mic.TargetFrames, mic.Ratio, mic.CurrentGain, mic.IsStreaming ? 1 : 0, mic.Underruns, mic.Resyncs, mic.DroppedFrames, mic.TakeInputPeak(), mic.TakeOutputPeak(), s.PeakLeftDbfs, s.PeakRightDbfs, s.RmsLeftDbfs, s.RmsRightDbfs]);
        Events(engine, log);
    }
    F32("mix_live", mix); F64("mix_live_states", states); File.WriteAllText(Path.Combine(outDir, "mix_live_events.txt"), log.ToString());
    Console.WriteLine($"live {mix.Count / 2} frames, lit {bed.State}, sous-rempl. {mic.Underruns}, sauts {mic.Resyncs}, perdues {mic.DroppedFrames}\n{log}");
}

// ---------------------------------------------------------------- player affame : compteur et evenements
{
    using var engine = NewEngine(new NoiseFactory(), 2);
    var bus = engine.CreateBus("golden");
    var p = engine.CreatePlayer(bus);
    Load(p, new PlayerItem("stall:5:0.5:60000", TimeSpan.Zero, null, null, TimeSpan.Zero), 60000);
    p.Play();
    var log = new StringBuilder(); var buf = new float[960];
    for (int i = 0; i < 140; i++) { bus.Render(buf, 480); Events(engine, log); }
    Console.WriteLine($"affame : sous-remplissages {p.Underruns}, position {p.PositionFrames}, etat {p.State}\n{log}");
    File.WriteAllText(Path.Combine(outDir, "starved.txt"), $"{p.Underruns} {p.PositionFrames} {(int)p.State}\n{log}");
    NoiseFactory.Release.Set();
}

// ---------------------------------------------------------------- analyse
{
    var v = new List<double>(); var peaks = new List<byte>();
    foreach (var (rate, ch, seed) in new[] { (48000, 2, 11u), (44100, 2, 12u), (48000, 1, 13u), (32000, 2, 14u), (48000, 5, 15u) })
    {
        var s = Song(rate, ch, seed, 26);
        var m = new LoudnessMeter(rate, ch);
        int frames = s.Length / ch;
        for (int p = 0, i = 0; p < frames; i++) { int n = Math.Min(frames - p, 700 + i * 131 % 4000); m.Process(s.AsSpan(p * ch, n * ch), n); p += n; }
        v.AddRange([m.Frames, m.IntegratedLufs, m.LoudnessRangeLu, m.SamplePeakDbfs, m.TruePeakDbtp, m.ReplayGainDb]);
        foreach (var o in new[] { new CueDetectorOptions(), new CueDetectorOptions(-30, 6, 5, 1, 4, 3, 5) })
        {
            var r = new AudioAnalyzer(new NoiseFactory(), new AudioFormat(rate, ch), o).Analyze(s);
            v.AddRange([r.DurationMs, r.IntegratedLufs, r.LoudnessRangeLu, r.TruePeakDbtp, r.SamplePeakDbfs, r.ReplayGainDb]);
            v.AddRange([r.Cues.CueInMs, r.Cues.CueOutMs, Opt(r.Cues.SegueMs), Opt(r.Cues.OutroStartMs), Opt(r.Cues.FadeInEndMs), r.Cues.SilenceThresholdDbfs, Opt(r.Cues.HookInMs), Opt(r.Cues.HookOutMs)]);
            Console.WriteLine(string.Join(' ', v.TakeLast(14)));
            if (o.HookSeconds == 10) { peaks.AddRange(r.Waveform.Peaks); peaks.AddRange(r.Waveform.Reduce(133).Peaks); }
        }
        var w = new WaveformBuilder(rate, ch, 7);
        w.Process(s, frames);
        var wave = w.Build();
        v.AddRange([wave.DurationMs, wave.MsPerColumn, wave.Columns, wave.PeakAt(12_345), WaveformBuilder.Decode(wave.Peaks[1500])]);
        peaks.AddRange(wave.Peaks);
    }
    F64("analysis", v); File.WriteAllBytes(Path.Combine(outDir, "waveforms.u8"), peaks.ToArray());
}

// ---------------------------------------------------------------- voix
{
    var output = new List<float>(); var measures = new List<double>();
    var settings = new[]
    {
        VoiceProcessorSettings.Default,
        new VoiceProcessorSettings(HighPassHz: 120, GateThresholdDbfs: -30, GateHoldMs: 20, GateFloorDb: double.NegativeInfinity, CompressorThresholdDbfs: -24, CompressorRatio: 6, CompressorKneeDb: 0, MakeupGainDb: 9, LimiterCeilingDbfs: -4),
    };
    foreach (var s in settings)
    {
        var p = new VoiceProcessor(s);
        p.Prepare(fmt);
        long pos = 0;
        for (int i = 0; i < 48; i++)
        {
            if (i == 36) p.Configure(s with { CompressorRatio = 2, GateThresholdDbfs = -50, LimiterEnabled = false });
            int n = Blocks[i % 3];
            var block = new float[n * 2];
            for (int f = 0; f < n; f++) for (int c = 0; c < 2; c++) block[f * 2 + c] = Voice(pos + f, c);
            pos += n;
            p.Process(block, n);
            output.AddRange(block);
            measures.AddRange([p.PeakDbfs, p.GainReductionDb, p.GateOpen ? 1 : 0]);
        }
    }
    F32("voice", output); F64("voice_measures", measures);
}

// ---------------------------------------------------------------- fichiers WAV
foreach (var sf in new[] { WavSampleFormat.Pcm16, WavSampleFormat.Pcm24, WavSampleFormat.Float32 })
{
    using var w = new WavWriter(Path.Combine(outDir, $"{sf}.wav"), fmt, sf);
    var block = new float[1200];
    for (int f = 0; f < 600; f++) for (int c = 0; c < 2; c++) block[f * 2 + c] = Noise.At(f, c, 21) * 1.2f;
    w.Write(block, 600);
}

static float Voice(long n, int c)
{
    // Parole grossiere : bouffees de 6000 frames a niveaux differents, separees de silences presque muets.
    float level = (n / 3000 % 4) switch { 0 => 0.02f, 1 => 0.5f, 2 => 0.001f, _ => 0.15f };
    return Noise.At(n / 5, c, 31) * level;
}

static float[] Song(int rate, int ch, uint seed, int seconds)
{
    var s = new float[rate * seconds * ch];
    var low = new float[ch];
    for (int n = 0; n < rate * seconds; n++)
    {
        float t = n / (float)rate;
        float env = t < 0.7f ? 0f : t < 3f ? (t - 0.7f) / 2.3f : t < 12f ? 1f : t < 15f ? 0.4f : t < 20f ? 0.9f : t < 25f ? (25f - t) / 5f : 0f;
        for (int c = 0; c < ch; c++)
        {
            low[c] += (Noise.At(n, c, seed) - low[c]) * 0.35f;
            s[n * ch + c] = low[c] * env * 0.9f;
        }
    }
    return s;
}

static class Noise
{
    public static uint Hash(long n, int c, uint seed)
    {
        unchecked
        {
            uint x = (uint)(n * 8 + c) * 2654435761u + seed * 40503u;
            x ^= x >> 15; x *= 2246822519u; x ^= x >> 13; x *= 3266489917u; x ^= x >> 16;
            return x;
        }
    }
    public static float At(long n, int c, uint seed) => (int)Hash(n, c, seed) / 2147483648f;
}

/// noise:graine:amplitude:frames ; stall:... = pareil, mais la fin du fichier se fait attendre jusqu'a Release.
sealed class NoiseFactory : IAudioDecoderFactory
{
    public static readonly ManualResetEventSlim Release = new();
    public bool Supports(string path) => true;
    public IAudioDecoder Open(string path, AudioFormat target)
    {
        var p = path.Split(':');
        return new Decoder(target, uint.Parse(p[1]), float.Parse(p[2], CultureInfo.InvariantCulture), long.Parse(p[3]), p[0] == "stall");
    }

    private sealed class Decoder(AudioFormat format, uint seed, float amplitude, long total, bool stall) : IAudioDecoder
    {
        private long _pos;
        public AudioFormat Format => format;
        public TimeSpan? TotalDuration => stall ? null : format.DurationFromFrames(total);
        public void Seek(TimeSpan position) => _pos = format.FramesFromDuration(position);
        public int Read(Span<float> interleaved, int frames)
        {
            int n = (int)Math.Min(frames, total - _pos);
            if (n <= 0) { if (stall) Release.Wait(10_000); return 0; }
            for (int i = 0; i < n; i++) for (int c = 0; c < format.Channels; c++) interleaved[i * format.Channels + c] = Noise.At(_pos + i, c, seed) * amplitude;
            _pos += n;
            return n;
        }
        public void Dispose() { }
    }
}
