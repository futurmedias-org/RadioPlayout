using System.Diagnostics;
using System.Runtime.InteropServices;

namespace Radio.Audio.Recording;

/// <summary>
/// Generateur d'entree logicielle : remplit <paramref name="interleaved"/> (frames * canaux) et retourne le nombre de
/// frames produites ; le reste du bloc est mis a zero par le backend. Appele sur le thread de capture logiciel.
/// </summary>
public delegate int AudioInputGenerator(Span<float> interleaved, int frames);

/// <summary>
/// Entree logicielle : cadence un callback de capture avec une horloge haute resolution, sans micro.
/// Le signal vient d'un generateur injectable (silence par defaut). Usage : tests, machines sans peripherique
/// d'entree, demonstration.
/// </summary>
public sealed class NullAudioInputBackend : IAudioInputBackend
{
    public NullAudioInputBackend(AudioInputGenerator? generator = null) => Generator = generator;

    public string Name => "Null (entree logicielle)";

    /// <summary>Source du signal ; null = silence. Peut etre remplace entre deux ouvertures.</summary>
    public AudioInputGenerator? Generator { get; set; }

    public IReadOnlyList<AudioInputDeviceInfo> EnumerateInputDevices()
        => [new AudioInputDeviceInfo("null", "Entrée logicielle", AudioApi.Null, true, 2, 48000)];

    public IAudioInput OpenInput(AudioInputSettings settings, IAudioCaptureCallback callback)
    {
        ArgumentNullException.ThrowIfNull(settings);
        ArgumentNullException.ThrowIfNull(callback);
        return new NullAudioInput(settings, callback, Generator);
    }

    private sealed class NullAudioInput : IAudioInput
    {
        private readonly IAudioCaptureCallback _callback;
        private readonly AudioInputGenerator? _generator;
        private readonly float[] _buffer;
        private Thread? _thread;
        private volatile bool _running;

        public NullAudioInput(AudioInputSettings settings, IAudioCaptureCallback callback, AudioInputGenerator? generator)
        {
            _callback = callback;
            _generator = generator;
            Format = settings.Format;
            BufferFrames = Math.Max(32, settings.Format.SampleRate * Math.Max(1, settings.LatencyMs) / 1000);
            _buffer = new float[BufferFrames * Format.Channels];
        }

        public AudioFormat Format { get; }
        public int BufferFrames { get; }
        public string DeviceName => "Entrée logicielle";
        public bool IsRunning => _running;

        public void Start()
        {
            if (_running) return;
            _running = true;
            _thread = new Thread(Loop) { IsBackground = true, Name = "NullAudioInput", Priority = ThreadPriority.Highest };
            _thread.Start();
        }

        public void Stop()
        {
            _running = false;
            _thread?.Join(TimeSpan.FromSeconds(2));
            _thread = null;
        }

        private void Loop()
        {
            if (OperatingSystem.IsWindows()) _ = TimeBeginPeriod(1);
            try
            {
                long periodTicks = BufferFrames * Stopwatch.Frequency / Format.SampleRate;
                long next = Stopwatch.GetTimestamp();
                var span = _buffer.AsSpan();
                while (_running)
                {
                    int produced = 0;
                    if (_generator is not null)
                    {
                        try { produced = Math.Clamp(_generator(span, BufferFrames), 0, BufferFrames); }
                        catch (Exception) { produced = 0; }
                    }
                    if (produced < BufferFrames) span[(produced * Format.Channels)..].Clear();
                    try { _callback.Capture(span, BufferFrames); }
                    catch (Exception) { /* le callback a echoue : on ne tue pas le flux */ }

                    next += periodTicks;
                    // Attente hybride : sommeil grossier puis attente active sur la derniere milliseconde.
                    while (_running)
                    {
                        long remaining = next - Stopwatch.GetTimestamp();
                        if (remaining <= 0) break;
                        if (remaining > Stopwatch.Frequency / 1000) Thread.Sleep(1);
                        else Thread.SpinWait(50);
                    }
                    // Tres en retard (debugger, machine saturee) : on ne rattrape pas en rafale.
                    if (Stopwatch.GetTimestamp() - next > periodTicks * 4) next = Stopwatch.GetTimestamp();
                }
            }
            finally
            {
                if (OperatingSystem.IsWindows()) _ = TimeEndPeriod(1);
            }
        }

        public void Dispose() => Stop();

        [DllImport("winmm.dll", EntryPoint = "timeBeginPeriod")]
        private static extern uint TimeBeginPeriod(uint ms);

        [DllImport("winmm.dll", EntryPoint = "timeEndPeriod")]
        private static extern uint TimeEndPeriod(uint ms);
    }
}
