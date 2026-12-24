using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Recording;
using Xunit;

namespace Radio.Tests.Audio.Recording;

/// <summary>VoiceRecorder de bout en bout sur l'entree logicielle : fichier, duree, silences, crete, erreurs d'usage.</summary>
public sealed class VoiceRecorderTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-rec-" + Guid.NewGuid().ToString("N"));

    public VoiceRecorderTests() => Directory.CreateDirectory(_dir);

    public void Dispose()
    {
        try { Directory.Delete(_dir, recursive: true); } catch (Exception) { }
    }

    /// <summary>Generateur : silence pendant <paramref name="silenceMs"/> apres l'armement, puis sinus 1 kHz a <paramref name="dbfs"/>.</summary>
    private sealed class DelayedTone
    {
        private readonly long _silenceFrames;
        private readonly float _amp;
        private long _pos;
        private int _armed;

        public DelayedTone(int silenceMs, double dbfs)
        {
            _silenceFrames = Fmt.SampleRate * (long)silenceMs / 1000;
            _amp = (float)Math.Pow(10, dbfs / 20);
        }

        /// <summary>Le compte commence ici (au Start de l'enregistrement), pas a l'ouverture de l'entree.</summary>
        public void Arm() => Volatile.Write(ref _armed, 1);

        public int Generate(Span<float> span, int frames)
        {
            if (Volatile.Read(ref _armed) == 0) { span.Clear(); return frames; }
            for (int f = 0; f < frames; f++)
            {
                long i = _pos + f;
                float v = i < _silenceFrames ? 0f : _amp * (float)Math.Sin(2 * Math.PI * 1000 * (i - _silenceFrames) / Fmt.SampleRate);
                span[f * 2] = v;
                span[f * 2 + 1] = v;
            }
            _pos += frames;
            return frames;
        }
    }

    [Fact]
    public void Records_one_second_with_leading_silence_and_reports_a_coherent_result()
    {
        var tone = new DelayedTone(silenceMs: 200, dbfs: -6);
        var backend = new NullAudioInputBackend(tone.Generate);
        // Compresseur et compensation coupes : la crete ecrite doit etre celle du signal (-6 dBFS).
        var processing = new VoiceProcessorSettings(CompressorEnabled: false, MakeupGainDb: 0);
        using var rec = new VoiceRecorder(backend, AudioInputSettings.Null(Fmt, 10), processing, WavSampleFormat.Pcm24);
        rec.Input.IsRunning.Should().BeTrue("l'entree tourne des la construction pour alimenter les vumetres");
        rec.IsRecording.Should().BeFalse();
        rec.Elapsed.Should().Be(TimeSpan.Zero);

        string path = Path.Combine(_dir, "vt.wav");
        rec.Start(path);
        tone.Arm();
        rec.IsRecording.Should().BeTrue();
        rec.CurrentFilePath.Should().Be(Path.GetFullPath(path));
        Thread.Sleep(1000);
        rec.Elapsed.Should().BeGreaterThan(TimeSpan.FromMilliseconds(700));
        rec.InputPeakDbfs.Should().BeApproximately(-6, 0.5);
        rec.GateOpen.Should().BeTrue();

        var result = rec.Stop();
        rec.IsRecording.Should().BeFalse();

        result.FilePath.Should().Be(Path.GetFullPath(path));
        result.Format.Should().Be(Fmt);
        result.DroppedFrames.Should().Be(0);
        result.DurationMs.Should().BeInRange(850, 1400);
        result.LeadingSilenceMs.Should().BeInRange(150, 260, "200 ms de silence a 50 ms pres, le gate s'ouvre en quelques ms");
        result.TrailingSilenceMs.Should().BeInRange(0, 100);
        result.PeakDbfs.Should().BeApproximately(-6, 0.7);

        File.Exists(path).Should().BeTrue();
        File.Exists(path + ".tmp").Should().BeFalse();
        long dataBytes = new FileInfo(path).Length - 44;
        (dataBytes / (2 * 3) * 1000 / Fmt.SampleRate).Should().BeCloseTo(result.DurationMs, 2);

        // Un second enregistrement sur le meme enregistreur repart de zero.
        string path2 = Path.Combine(_dir, "vt2.wav");
        rec.Start(path2);
        Thread.Sleep(150);
        var second = rec.Stop();
        second.DurationMs.Should().BeInRange(80, 400);
        second.LeadingSilenceMs.Should().BeLessThan(60, "le signal est deja present au depart");
    }

    [Fact]
    public void Stop_without_start_throws_and_start_twice_throws()
    {
        using var rec = new VoiceRecorder(new NullAudioInputBackend(), AudioInputSettings.Null(Fmt, 10));
        var act = () => rec.Stop();
        act.Should().Throw<InvalidOperationException>();

        rec.Start(Path.Combine(_dir, "a.wav"));
        var again = () => rec.Start(Path.Combine(_dir, "b.wav"));
        again.Should().Throw<InvalidOperationException>();
        rec.Abort();
        rec.IsRecording.Should().BeFalse();
        File.Exists(Path.Combine(_dir, "a.wav")).Should().BeFalse("Abort ne laisse aucun fichier");
        File.Exists(Path.Combine(_dir, "a.wav.tmp")).Should().BeFalse();
    }

    [Fact]
    public void Silent_recording_reports_all_leading_silence_and_minus_infinity_peak()
    {
        using var rec = new VoiceRecorder(new NullAudioInputBackend(), AudioInputSettings.Null(Fmt, 10), sampleFormat: WavSampleFormat.Float32);
        string path = Path.Combine(_dir, "silence.wav");
        rec.Start(path);
        Thread.Sleep(200);
        var result = rec.Stop();
        result.DurationMs.Should().BeGreaterThan(100);
        result.LeadingSilenceMs.Should().Be(result.DurationMs);
        result.TrailingSilenceMs.Should().Be(0);
        result.PeakDbfs.Should().Be(double.NegativeInfinity);
        rec.InputPeakDbfs.Should().Be(double.NegativeInfinity);
    }

    [Fact]
    public void Dispose_while_recording_aborts_and_stops_the_input()
    {
        var rec = new VoiceRecorder(new NullAudioInputBackend(), AudioInputSettings.Null(Fmt, 10));
        string path = Path.Combine(_dir, "disposed.wav");
        rec.Start(path);
        Thread.Sleep(50);
        rec.Dispose();
        rec.IsRecording.Should().BeFalse();
        rec.Input.IsRunning.Should().BeFalse();
        File.Exists(path).Should().BeFalse();
        var act = () => rec.Start(path);
        act.Should().Throw<ObjectDisposedException>();
    }

    /// <summary>Entree qui ne livre rien et dont Start peut echouer a la demande (peripherique tombe).</summary>
    private sealed class FaultyInputBackend : IAudioInputBackend
    {
        public bool FailStart;
        public FaultyInput? Last;
        public string Name => "Faulty (test)";
        public IReadOnlyList<AudioInputDeviceInfo> EnumerateInputDevices() => [];
        public IAudioInput OpenInput(AudioInputSettings settings, IAudioCaptureCallback callback) => Last = new FaultyInput(this, settings.Format);
    }

    private sealed class FaultyInput(FaultyInputBackend owner, AudioFormat format) : IAudioInput
    {
        public bool Disposed;
        public AudioFormat Format => format;
        public int BufferFrames => 480;
        public string DeviceName => "Faulty";
        public bool IsRunning { get; private set; }

        public void Start()
        {
            if (owner.FailStart) throw new InvalidOperationException("demarrage refuse (test)");
            IsRunning = true;
        }

        public void Stop() => IsRunning = false;
        public void Dispose() { Stop(); Disposed = true; }
    }

    [Fact]
    public void Constructor_disposes_the_input_when_it_cannot_start()
    {
        var backend = new FaultyInputBackend { FailStart = true };
        var act = () => new VoiceRecorder(backend, AudioInputSettings.Null(Fmt, 10));
        act.Should().Throw<InvalidOperationException>();
        backend.Last.Should().NotBeNull();
        backend.Last!.Disposed.Should().BeTrue("l'entree ouverte ne doit pas survivre a l'exception du constructeur");
    }

    [Fact]
    public void Start_that_fails_to_restart_the_input_leaves_no_file_no_thread_and_the_recorder_stays_usable()
    {
        var backend = new FaultyInputBackend();
        using var rec = new VoiceRecorder(backend, AudioInputSettings.Null(Fmt, 10));
        rec.Input.Stop(); // le peripherique est tombe
        backend.FailStart = true;

        string path = Path.Combine(_dir, "restart.wav");
        var act = () => rec.Start(path);
        act.Should().Throw<InvalidOperationException>();
        rec.IsRecording.Should().BeFalse();
        rec.CurrentFilePath.Should().BeNull("aucun fichier ne doit etre ouvert quand le demarrage echoue");
        File.Exists(path + ".tmp").Should().BeFalse("le .tmp n'est cree qu'une fois l'entree relancee");

        // Le peripherique revient : le meme enregistreur repart proprement (un seul consommateur sur l'anneau).
        backend.FailStart = false;
        rec.Start(path);
        rec.IsRecording.Should().BeTrue();
        rec.Input.IsRunning.Should().BeTrue();
        var result = rec.Stop();
        result.DurationMs.Should().Be(0, "cette entree ne livre aucun bloc");
        File.Exists(path).Should().BeTrue();
        File.Exists(path + ".tmp").Should().BeFalse();
    }
}
