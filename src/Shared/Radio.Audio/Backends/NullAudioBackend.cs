using System.Diagnostics;
using System.Runtime.InteropServices;

namespace Radio.Audio.Backends;

/// <summary>
/// Sortie logicielle : cadence le moteur avec une horloge haute resolution, sans carte son.
/// Usage : machine d'encodage sans peripherique, tests d'integration, tests d'endurance headless.
/// </summary>
public sealed class NullAudioBackend : IAudioBackend
{
    public string Name => "Null (horloge logicielle)";

    /// <summary>Optionnel : recoit chaque bloc rendu (tests, encodeur).</summary>
    public Action<float[], int>? Tap { get; set; }

    public IReadOnlyList<AudioDeviceInfo> EnumerateOutputDevices()
        => [new AudioDeviceInfo("null", "Sortie logicielle", AudioApi.Null, true)];

    public IAudioOutput OpenOutput(AudioOutputSettings settings, IAudioRenderCallback callback)
        => new NullAudioOutput(settings, callback, Tap);

    private sealed class NullAudioOutput : IAudioOutput
    {
        private readonly IAudioRenderCallback _callback;
        private readonly Action<float[], int>? _tap;
        private readonly float[] _buffer;
        private Thread? _thread;
        private volatile bool _running;

        public NullAudioOutput(AudioOutputSettings settings, IAudioRenderCallback callback, Action<float[], int>? tap)
        {
            _callback = callback;
            _tap = tap;
            Format = settings.Format;
            BufferFrames = Math.Max(32, settings.Format.SampleRate * settings.LatencyMs / 1000);
            _buffer = new float[BufferFrames * Format.Channels];
        }

        public AudioFormat Format { get; }
        public int BufferFrames { get; }
        public AudioApi EffectiveApi => AudioApi.Null;
        public string DeviceName => "Sortie logicielle";

        public void Start()
        {
            if (_running) return;
            _running = true;
            _thread = new Thread(Loop) { IsBackground = true, Name = "NullAudioOutput", Priority = ThreadPriority.Highest };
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
                while (_running)
                {
                    _callback.Render(_buffer, BufferFrames);
                    _tap?.Invoke(_buffer, BufferFrames);
                    next += periodTicks;
                    // Un seul sommeil par bloc, sans attente active : l'echeance est absolue, partir jusqu'a 1 ms en avance ne derive donc pas, et chaque
                    // abonne a plusieurs blocs de marge. Mille reveils et une attente active par seconde coutaient 4 % d'un coeur par station, meme muette.
                    int sleepMs = (int)((next - Stopwatch.GetTimestamp()) * 1000 / Stopwatch.Frequency);
                    if (sleepMs > 0 && _running) Thread.Sleep(sleepMs);
                    // Si nous sommes tres en retard (debugger, machine saturee), on ne rattrape pas en rafale.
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
