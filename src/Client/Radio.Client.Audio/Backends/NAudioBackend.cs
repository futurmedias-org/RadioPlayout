using System.Runtime.InteropServices;
using NAudio.CoreAudioApi;
using NAudio.Wave;
using Radio.Audio;
using Radio.Audio.Backends;

namespace Radio.Client.Audio.Backends;

/// <summary>
/// Backend Windows : WASAPI partage / exclusif (event-driven) et ASIO, via NAudio.
/// Le format est negocie ici, une fois, hors chemin temps reel. Aucun reechantillonnage n'est insere
/// sur le chemin de rendu : si le peripherique n'accepte pas la frequence du moteur, on refuse explicitement.
/// </summary>
public sealed class NAudioBackend : IAudioBackend
{
    public string Name => "NAudio (WASAPI / ASIO)";

    public IReadOnlyList<AudioDeviceInfo> EnumerateOutputDevices()
    {
        var list = new List<AudioDeviceInfo>();
        using var enumerator = new MMDeviceEnumerator();
        string? defaultId = null;
        try { defaultId = enumerator.GetDefaultAudioEndpoint(DataFlow.Render, Role.Multimedia).ID; } catch (Exception) { }
        foreach (var d in enumerator.EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active))
        {
            list.Add(new AudioDeviceInfo(d.ID, d.FriendlyName, AudioApi.WasapiShared, d.ID == defaultId));
            list.Add(new AudioDeviceInfo(d.ID, d.FriendlyName, AudioApi.WasapiExclusive, d.ID == defaultId));
        }
        list.AddRange(EnumerateAsioOutputDevices());
        return list;
    }

    /// <summary>
    /// Pilotes ASIO installes (« asio:Nom »), lus dans le registre sans passer par WASAPI : le poste Avalonia ouvre WASAPI par miniaudio et
    /// ne confie que l'ASIO a ce backend.
    /// </summary>
    public static IReadOnlyList<AudioDeviceInfo> EnumerateAsioOutputDevices()
        => AsioOut.GetDriverNames().Select(name => new AudioDeviceInfo("asio:" + name, name, AudioApi.Asio, false)).ToList();

    /// <summary>Format de mixage partage du peripherique (frequence imposee par Windows en mode partage).</summary>
    public static AudioFormat GetSharedMixFormat(string? deviceIdOrName)
    {
        using var device = ResolveDevice(deviceIdOrName);
        var mix = device.AudioClient.MixFormat;
        return new AudioFormat(mix.SampleRate, mix.Channels);
    }

    public IAudioOutput OpenOutput(AudioOutputSettings settings, IAudioRenderCallback callback) => settings.Api switch
    {
        AudioApi.WasapiShared or AudioApi.WasapiExclusive => new WasapiOutput(settings, callback),
        AudioApi.Asio => new AsioOutput(settings, callback),
        AudioApi.Null => throw new ArgumentException("Utiliser NullAudioBackend pour la sortie logicielle."),
        _ => throw new ArgumentOutOfRangeException(nameof(settings), settings.Api, "API inconnue"),
    };

    internal static MMDevice ResolveDevice(string? idOrName)
    {
        var enumerator = new MMDeviceEnumerator();
        if (string.IsNullOrWhiteSpace(idOrName))
            return enumerator.GetDefaultAudioEndpoint(DataFlow.Render, Role.Multimedia);
        var all = enumerator.EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active);
        var exact = all.FirstOrDefault(d => d.ID == idOrName);
        if (exact is not null) return exact;
        var byName = all.FirstOrDefault(d => d.FriendlyName.Contains(idOrName, StringComparison.OrdinalIgnoreCase));
        return byName ?? throw new ArgumentException($"Peripherique de sortie introuvable : '{idOrName}'.");
    }

    // ------------------------------------------------------------------
    // WASAPI
    // ------------------------------------------------------------------

    private sealed class WasapiOutput : IAudioOutput, IAudioOutputDiagnostics
    {
        private readonly MMDevice _device;
        private readonly WasapiOut _out;
        private readonly RenderWaveProvider _provider;

        public WasapiOutput(AudioOutputSettings settings, IAudioRenderCallback callback)
        {
            _device = ResolveDevice(settings.DeviceId);
            DeviceName = _device.FriendlyName;
            var shareMode = settings.Api == AudioApi.WasapiExclusive ? AudioClientShareMode.Exclusive : AudioClientShareMode.Shared;
            var client = _device.AudioClient;

            WaveFormat? chosen = null;
            foreach (var candidate in CandidateFormats(settings.Format, shareMode))
            {
                if (client.IsFormatSupported(shareMode, candidate)) { chosen = candidate; break; }
            }
            if (chosen is null)
            {
                var mix = client.MixFormat;
                throw new NotSupportedException(
                    $"'{DeviceName}' n'accepte pas {settings.Format.SampleRate} Hz / {settings.Format.Channels} ch en {settings.Api}. " +
                    $"Format de mixage du peripherique : {mix.SampleRate} Hz / {mix.Channels} ch. Aligner la frequence du moteur.");
            }

            Format = settings.Format;
            EffectiveApi = settings.Api;
            BufferFrames = Math.Max(32, settings.Format.SampleRate * settings.LatencyMs / 1000);
            _provider = new RenderWaveProvider(chosen, callback, 16384);
            _out = new WasapiOut(_device, shareMode, useEventSync: true, settings.LatencyMs);
            _out.Init(_provider);
            NegotiatedFormat = chosen;
        }

        private static IEnumerable<WaveFormat> CandidateFormats(AudioFormat f, AudioClientShareMode mode)
        {
            yield return WaveFormat.CreateIeeeFloatWaveFormat(f.SampleRate, f.Channels);
            if (mode == AudioClientShareMode.Exclusive)
            {
                yield return new WaveFormatExtensible(f.SampleRate, 32, f.Channels);
                yield return new WaveFormatExtensible(f.SampleRate, 24, f.Channels);
                yield return new WaveFormatExtensible(f.SampleRate, 16, f.Channels);
                yield return new WaveFormat(f.SampleRate, 16, f.Channels);
            }
        }

        public AudioFormat Format { get; }
        public int BufferFrames { get; }
        public AudioApi EffectiveApi { get; }
        public string DeviceName { get; }
        public WaveFormat NegotiatedFormat { get; }

        /// <summary>Taille reelle des blocs demandes par le pilote (0 tant qu'aucun callback n'a eu lieu).</summary>
        public int ObservedCallbackFrames => _provider.ObservedFrames;

        public void Start() => _out.Play();
        public void Stop() => _out.Stop();

        public void Dispose()
        {
            try { _out.Stop(); } catch (Exception) { }
            _out.Dispose();
            _device.Dispose();
        }
    }

    // ------------------------------------------------------------------
    // ASIO
    // ------------------------------------------------------------------

    private sealed class AsioOutput : IAudioOutput
    {
        private readonly AsioOut _out;
        private readonly RenderWaveProvider _provider;

        public AsioOutput(AudioOutputSettings settings, IAudioRenderCallback callback)
        {
            string driver = (settings.DeviceId ?? "").Replace("asio:", "", StringComparison.OrdinalIgnoreCase);
            if (string.IsNullOrWhiteSpace(driver))
                driver = AsioOut.GetDriverNames().FirstOrDefault() ?? throw new InvalidOperationException("Aucun pilote ASIO installe.");
            _out = new AsioOut(driver);
            DeviceName = driver;
            Format = settings.Format;
            // Canaux choisis (matrice virtuelle, Dante, VBAN) : la stereo part sur les canaux ChannelOffset+1 et suivants du pilote.
            int offset = Math.Max(0, settings.ChannelOffset);
            if (offset > 0)
            {
                int available = _out.DriverOutputChannelCount;
                if (available < offset + settings.Format.Channels)
                {
                    _out.Dispose();
                    throw new InvalidOperationException($"Le pilote ASIO « {driver} » n'a que {available} sorties : impossible de jouer sur les canaux {offset + 1}-{offset + settings.Format.Channels}.");
                }
                _out.ChannelOffset = offset;
            }
            _provider = new RenderWaveProvider(WaveFormat.CreateIeeeFloatWaveFormat(settings.Format.SampleRate, settings.Format.Channels), callback, 16384);
            _out.Init(_provider);
            BufferFrames = Math.Max(32, _out.PlaybackLatency);
        }

        public AudioFormat Format { get; }
        public int BufferFrames { get; }
        public AudioApi EffectiveApi => AudioApi.Asio;
        public string DeviceName { get; }

        public void Start() => _out.Play();
        public void Stop() => _out.Stop();
        public void Dispose() { try { _out.Stop(); } catch (Exception) { } _out.Dispose(); }
    }

    // ------------------------------------------------------------------
    // Pont NAudio -> IAudioRenderCallback. Chemin temps reel : zero allocation.
    // ------------------------------------------------------------------

    private sealed class RenderWaveProvider : IWaveProvider
    {
        private readonly IAudioRenderCallback _callback;
        private readonly float[] _scratch;
        private readonly int _channels;
        private readonly int _maxFrames;
        private readonly SampleKind _kind;
        private bool _threadBoosted;
        private int _observedFrames;

        private enum SampleKind { Float32, Int32, Int24, Int16 }

        public RenderWaveProvider(WaveFormat format, IAudioRenderCallback callback, int maxFrames)
        {
            WaveFormat = format;
            _callback = callback;
            _channels = format.Channels;
            _maxFrames = maxFrames;
            _scratch = new float[maxFrames * _channels];
            _kind = format.Encoding == WaveFormatEncoding.IeeeFloat || (format is WaveFormatExtensible ext && ext.SubFormat == NAudio.MediaFoundation.AudioSubtypes.MFAudioFormat_Float)
                ? SampleKind.Float32
                : format.BitsPerSample switch { 32 => SampleKind.Int32, 24 => SampleKind.Int24, _ => SampleKind.Int16 };
        }

        public WaveFormat WaveFormat { get; }
        public int ObservedFrames => Volatile.Read(ref _observedFrames);

        public int Read(byte[] buffer, int offset, int count)
        {
            if (!_threadBoosted) BoostThread();
            int blockAlign = WaveFormat.BlockAlign;
            int framesTotal = count / blockAlign;
            Volatile.Write(ref _observedFrames, framesTotal);
            int done = 0;
            while (done < framesTotal)
            {
                int frames = Math.Min(_maxFrames, framesTotal - done);
                var floats = _scratch.AsSpan(0, frames * _channels);
                try
                {
                    _callback.Render(floats, frames);
                }
                catch (Exception)
                {
                    floats.Clear(); // le bus a deja isole la panne ; ceinture et bretelles : silence, jamais d'exception vers le pilote
                }
                Convert(floats, buffer.AsSpan(offset + done * blockAlign, frames * blockAlign));
                done += frames;
            }
            return framesTotal * blockAlign;
        }

        private void Convert(ReadOnlySpan<float> src, Span<byte> dst)
        {
            switch (_kind)
            {
                case SampleKind.Float32:
                    MemoryMarshal.AsBytes(src).CopyTo(dst);
                    break;
                case SampleKind.Int32:
                {
                    var d = MemoryMarshal.Cast<byte, int>(dst);
                    for (int i = 0; i < src.Length; i++) d[i] = (int)(Math.Clamp(src[i], -1f, 1f) * 2147483520f);
                    break;
                }
                case SampleKind.Int24:
                {
                    for (int i = 0, j = 0; i < src.Length; i++, j += 3)
                    {
                        int v = (int)(Math.Clamp(src[i], -1f, 1f) * 8388607f);
                        dst[j] = (byte)v; dst[j + 1] = (byte)(v >> 8); dst[j + 2] = (byte)(v >> 16);
                    }
                    break;
                }
                default:
                {
                    var d = MemoryMarshal.Cast<byte, short>(dst);
                    for (int i = 0; i < src.Length; i++) d[i] = (short)(Math.Clamp(src[i], -1f, 1f) * 32767f);
                    break;
                }
            }
        }

        private void BoostThread()
        {
            _threadBoosted = true;
            try
            {
                Thread.CurrentThread.Priority = ThreadPriority.Highest;
                int taskIndex = 0;
                _ = AvSetMmThreadCharacteristics("Pro Audio", ref taskIndex);
            }
            catch (Exception) { /* MMCSS indisponible : on garde la priorite thread */ }
        }

        [DllImport("avrt.dll", CharSet = CharSet.Unicode, EntryPoint = "AvSetMmThreadCharacteristicsW")]
        private static extern IntPtr AvSetMmThreadCharacteristics(string taskName, ref int taskIndex);
    }
}
