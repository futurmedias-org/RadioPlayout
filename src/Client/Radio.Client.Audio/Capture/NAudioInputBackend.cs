using System.Runtime.InteropServices;
using NAudio.CoreAudioApi;
using NAudio.Dsp;
using NAudio.Wave;
using Radio.Audio;
using Radio.Audio.Recording;

namespace Radio.Client.Audio.Capture;

/// <summary>
/// Entree Windows : WASAPI capture en mode partage via NAudio. Le peripherique livre son format de mixage (float32,
/// frequence et canaux imposes par Windows) ; la conversion vers le format demande (canaux, puis reechantillonnage
/// WDL si la frequence differe) est faite ici, sur le thread de capture, avant d'appeler le callback.
/// Toute erreur de peripherique ou de format leve a l'ouverture, jamais dans le callback.
/// </summary>
public sealed class NAudioInputBackend : IAudioInputBackend
{
    public string Name => "NAudio (WASAPI capture)";

    public IReadOnlyList<AudioInputDeviceInfo> EnumerateInputDevices()
    {
        var list = new List<AudioInputDeviceInfo>();
        using var enumerator = new MMDeviceEnumerator();
        string? defaultId = null;
        try { defaultId = enumerator.GetDefaultAudioEndpoint(DataFlow.Capture, Role.Multimedia).ID; } catch (Exception) { }
        foreach (var d in enumerator.EnumerateAudioEndPoints(DataFlow.Capture, DeviceState.Active))
        {
            using (d) // libere l'AudioClient cree pour lire le format de mixage
            {
                int channels = 2, rate = 48000;
                try
                {
                    var mix = d.AudioClient.MixFormat;
                    channels = mix.Channels;
                    rate = mix.SampleRate;
                }
                catch (Exception) { /* peripherique sans client audio accessible : valeurs indicatives */ }
                list.Add(new AudioInputDeviceInfo(d.ID, d.FriendlyName, AudioApi.WasapiShared, d.ID == defaultId, channels, rate));
            }
        }
        return list;
    }

    public IAudioInput OpenInput(AudioInputSettings settings, IAudioCaptureCallback callback)
    {
        ArgumentNullException.ThrowIfNull(settings);
        ArgumentNullException.ThrowIfNull(callback);
        return settings.Api switch
        {
            // L'exclusif n'apporte rien a une prise micro et bloque les autres applications : toujours en partage.
            AudioApi.WasapiShared or AudioApi.WasapiExclusive => new WasapiInput(settings, callback),
            AudioApi.Null => throw new ArgumentException("Utiliser NullAudioInputBackend pour l'entrée logicielle."),
            AudioApi.Asio => throw new NotSupportedException("La capture ASIO n'est pas prise en charge : utiliser l'entrée WASAPI du périphérique."),
            _ => throw new ArgumentOutOfRangeException(nameof(settings), settings.Api, "API inconnue"),
        };
    }

    internal static MMDevice ResolveInputDevice(string? idOrName)
    {
        using var enumerator = new MMDeviceEnumerator(); // le MMDevice retourne tient sa propre reference COM
        if (string.IsNullOrWhiteSpace(idOrName))
        {
            try { return enumerator.GetDefaultAudioEndpoint(DataFlow.Capture, Role.Multimedia); }
            catch (COMException ex) { throw new InvalidOperationException("Aucun périphérique d'entrée par défaut : branchez un micro ou choisissez une entrée.", ex); }
        }
        var all = enumerator.EnumerateAudioEndPoints(DataFlow.Capture, DeviceState.Active);
        var exact = all.FirstOrDefault(d => d.ID == idOrName);
        if (exact is not null) return exact;
        var byName = all.FirstOrDefault(d => d.FriendlyName.Contains(idOrName, StringComparison.OrdinalIgnoreCase));
        return byName ?? throw new ArgumentException($"Périphérique d'entrée introuvable : « {idOrName} ».");
    }

    private sealed class WasapiInput : IAudioInput
    {
        private readonly MMDevice _device;
        private readonly WasapiCapture _capture;
        private readonly IAudioCaptureCallback _callback;
        private readonly WaveFormat _deviceFormat;
        private readonly SampleKind _kind;
        private readonly int _srcChannels;
        private readonly int _dstChannels;
        private readonly int _channelOffset;
        private readonly int _channelCount;
        private readonly WdlResampler? _resampler;
        private readonly double _ratio;
        private float[] _decoded = new float[8192];
        private float[] _mapped = new float[8192];
        private float[] _resampled = new float[8192];
        private long _callbackFaults;
        private volatile bool _running;

        private enum SampleKind { Float32, Int32, Int24, Int16 }

        public WasapiInput(AudioInputSettings settings, IAudioCaptureCallback callback)
        {
            _callback = callback;
            _device = ResolveInputDevice(settings.DeviceId);
            DeviceName = _device.FriendlyName;
            Format = settings.Format;
            if (Format.SampleRate <= 0 || Format.Channels <= 0)
                throw new ArgumentException("Format d'entrée demandé invalide.", nameof(settings));

            try
            {
                _capture = new WasapiCapture(_device, useEventSync: true, audioBufferMillisecondsLength: Math.Max(5, settings.LatencyMs));
            }
            catch (Exception ex)
            {
                _device.Dispose();
                throw new InvalidOperationException($"Impossible d'ouvrir l'entrée « {DeviceName} » : {ex.Message}", ex);
            }

            _deviceFormat = _capture.WaveFormat; // format de mixage partage du peripherique
            _srcChannels = _deviceFormat.Channels;
            _dstChannels = Format.Channels;
            try
            {
                // Canal ou paire choisis (Dante, matrice virtuelle, VBAN) : verifies ici, extraits sur le thread de capture.
                if (settings.SelectsChannels)
                {
                    if (_srcChannels < settings.LastChannel)
                        throw new InvalidOperationException($"L'entrée « {DeviceName} » n'a que {_srcChannels} canaux : impossible de lire {InputChannelMap.Phrase(settings.ChannelOffset, settings.ChannelCount)}.");
                    _channelOffset = Math.Max(0, settings.ChannelOffset);
                    _channelCount = settings.ChannelCount;
                }
                _kind = _deviceFormat.Encoding == WaveFormatEncoding.IeeeFloat
                        || (_deviceFormat is WaveFormatExtensible ext && ext.SubFormat == NAudio.MediaFoundation.AudioSubtypes.MFAudioFormat_Float)
                    ? SampleKind.Float32
                    : _deviceFormat.BitsPerSample switch { 32 => SampleKind.Int32, 24 => SampleKind.Int24, 16 => SampleKind.Int16, _ => throw Unsupported() };
            }
            catch
            {
                _capture.Dispose(); // format refuse apres ouverture : rien ne doit rester ouvert derriere l'exception
                _device.Dispose();
                throw;
            }

            BufferFrames = Math.Max(32, Format.SampleRate * Math.Max(1, settings.LatencyMs) / 1000);
            _ratio = (double)Format.SampleRate / _deviceFormat.SampleRate;
            if (_deviceFormat.SampleRate != Format.SampleRate)
            {
                _resampler = new WdlResampler();
                _resampler.SetMode(true, 2, false);
                _resampler.SetFilterParms();
                _resampler.SetFeedMode(true); // pilote par l'entree : on fournit N frames, il rend ce qu'il peut
                _resampler.SetRates(_deviceFormat.SampleRate, Format.SampleRate);
            }

            _capture.DataAvailable += OnDataAvailable;
            _capture.RecordingStopped += OnRecordingStopped;

            InvalidOperationException Unsupported() => new(
                $"Format de capture de « {DeviceName} » non pris en charge : {_deviceFormat.BitsPerSample} bits {_deviceFormat.Encoding}.");
        }

        public AudioFormat Format { get; }
        public int BufferFrames { get; }
        public string DeviceName { get; }
        public bool IsRunning => _running;

        /// <summary>Format natif du peripherique (diagnostic).</summary>
        public AudioFormat DeviceFormat => new(_deviceFormat.SampleRate, _deviceFormat.Channels);

        /// <summary>Exceptions levees par le callback et avalees (le flux continue).</summary>
        public long CallbackFaults => Volatile.Read(ref _callbackFaults);

        /// <summary>Derniere erreur du pilote ayant arrete la capture (null si arret normal).</summary>
        public Exception? LastError { get; private set; }

        public void Start()
        {
            if (_running) return;
            LastError = null;
            _running = true;
            try { _capture.StartRecording(); }
            catch (Exception ex)
            {
                _running = false;
                throw new InvalidOperationException($"Démarrage de la capture sur « {DeviceName} » impossible : {ex.Message}", ex);
            }
        }

        public void Stop()
        {
            if (!_running) return;
            _running = false;
            try { _capture.StopRecording(); } catch (Exception) { }
        }

        private void OnRecordingStopped(object? sender, StoppedEventArgs e)
        {
            if (e.Exception is not null) LastError = e.Exception;
            _running = false;
        }

        // Thread de capture NAudio : decodage -> canaux -> reechantillonnage -> callback. Aucune E/S.
        private void OnDataAvailable(object? sender, WaveInEventArgs e)
        {
            if (!_running) return;
            int blockAlign = _deviceFormat.BlockAlign;
            int frames = e.BytesRecorded / blockAlign;
            if (frames <= 0) return;

            EnsureCapacity(ref _decoded, frames * _srcChannels);
            Decode(e.Buffer.AsSpan(0, frames * blockAlign), _decoded.AsSpan(0, frames * _srcChannels));

            ReadOnlySpan<float> mapped;
            if (_channelCount > 0)
            {
                EnsureCapacity(ref _mapped, frames * _dstChannels);
                InputChannelMap.Extract(_decoded.AsSpan(0, frames * _srcChannels), _srcChannels, _mapped.AsSpan(0, frames * _dstChannels), _dstChannels, frames, _channelOffset, _channelCount);
                mapped = _mapped.AsSpan(0, frames * _dstChannels);
            }
            else if (_srcChannels == _dstChannels) mapped = _decoded.AsSpan(0, frames * _srcChannels);
            else
            {
                EnsureCapacity(ref _mapped, frames * _dstChannels);
                MapChannels(_decoded.AsSpan(0, frames * _srcChannels), _mapped.AsSpan(0, frames * _dstChannels), frames);
                mapped = _mapped.AsSpan(0, frames * _dstChannels);
            }

            int outFrames = frames;
            ReadOnlySpan<float> output = mapped;
            if (_resampler is not null)
            {
                int wanted = _resampler.ResamplePrepare(frames, _dstChannels, out float[] inBuffer, out int inOffset);
                int provided = Math.Min(wanted, frames);
                mapped[..(provided * _dstChannels)].CopyTo(inBuffer.AsSpan(inOffset, provided * _dstChannels));
                int maxOut = (int)Math.Ceiling(frames * _ratio) + 64;
                EnsureCapacity(ref _resampled, maxOut * _dstChannels);
                outFrames = _resampler.ResampleOut(_resampled, 0, provided, maxOut, _dstChannels);
                if (outFrames <= 0) return;
                output = _resampled.AsSpan(0, outFrames * _dstChannels);
            }

            try { _callback.Capture(output, outFrames); }
            catch (Exception) { Interlocked.Increment(ref _callbackFaults); }
        }

        private static void EnsureCapacity(ref float[] buffer, int samples)
        {
            if (buffer.Length >= samples) return;
            int size = buffer.Length;
            while (size < samples) size *= 2;
            buffer = new float[size]; // rare : premiere fois qu'un bloc plus grand arrive
        }

        private void Decode(ReadOnlySpan<byte> src, Span<float> dst)
        {
            switch (_kind)
            {
                case SampleKind.Float32:
                    MemoryMarshal.Cast<byte, float>(src).CopyTo(dst);
                    break;
                case SampleKind.Int32:
                {
                    var s = MemoryMarshal.Cast<byte, int>(src);
                    for (int i = 0; i < dst.Length; i++) dst[i] = s[i] / 2147483648f;
                    break;
                }
                case SampleKind.Int24:
                {
                    for (int i = 0, j = 0; i < dst.Length; i++, j += 3)
                    {
                        int v = (src[j] | (src[j + 1] << 8) | (src[j + 2] << 16)) << 8; // signe etendu par decalage
                        dst[i] = v / 2147483648f;
                    }
                    break;
                }
                default:
                {
                    var s = MemoryMarshal.Cast<byte, short>(src);
                    for (int i = 0; i < dst.Length; i++) dst[i] = s[i] / 32768f;
                    break;
                }
            }
        }

        private void MapChannels(ReadOnlySpan<float> src, Span<float> dst, int frames)
        {
            int sc = _srcChannels, dc = _dstChannels;
            if (dc == 1)
            {
                float norm = 1f / sc;
                for (int f = 0; f < frames; f++)
                {
                    float sum = 0f;
                    for (int c = 0; c < sc; c++) sum += src[f * sc + c];
                    dst[f] = sum * norm;
                }
                return;
            }
            for (int f = 0; f < frames; f++)
                for (int c = 0; c < dc; c++)
                    dst[f * dc + c] = src[f * sc + Math.Min(c, sc - 1)]; // mono duplique, canaux surnumeraires ignores
        }

        public void Dispose()
        {
            Stop();
            _capture.DataAvailable -= OnDataAvailable;
            _capture.RecordingStopped -= OnRecordingStopped;
            _capture.Dispose();
            _device.Dispose();
        }
    }
}
