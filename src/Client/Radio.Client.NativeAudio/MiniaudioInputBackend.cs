using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Radio.Audio;
using Radio.Audio.Recording;

namespace Radio.Client.NativeAudio;

/// <summary>
/// Entrees audio natives par miniaudio (micro du voice tracking et micro a l'antenne) : WASAPI partage sous Windows, Core Audio sous macOS, backend null pour les
/// tests (blocs de silence a la cadence demandee). L'entree livre du float32 entrelace au format demande : miniaudio convertit les canaux
/// (stereo moyennee vers mono, mono recopie) et la frequence. Un peripherique absent ou un format refuse levent a l'ouverture, jamais dans
/// le callback ; une exception du callback est avalee et comptee.
/// </summary>
public sealed class MiniaudioInputBackend : IAudioInputBackend, IDisposable
{
    private readonly MiniaudioContext _context;
    private readonly bool _ownsContext;

    /// <summary>Backend sur son propre contexte : pilote du systeme, ou backend null (<paramref name="nullBackend"/>).</summary>
    public MiniaudioInputBackend(bool nullBackend = false) : this(new MiniaudioContext(nullBackend), ownsContext: true) { }

    /// <summary>Backend sur un contexte partage (avec <see cref="MiniaudioBackend"/>) ; le contexte reste a l'appelant.</summary>
    public MiniaudioInputBackend(MiniaudioContext context) : this(context, ownsContext: false) { }

    private MiniaudioInputBackend(MiniaudioContext context, bool ownsContext)
    {
        _context = context ?? throw new ArgumentNullException(nameof(context));
        _ownsContext = ownsContext;
    }

    public string Name => $"miniaudio ({_context.BackendName}, capture)";

    public MiniaudioContext Context => _context;

    /// <summary>Entrees du pilote, avec leur format de mixage partage (2 canaux / 48 kHz quand le pilote ne le dit pas).</summary>
    public IReadOnlyList<AudioInputDeviceInfo> EnumerateInputDevices()
        => _context.Devices(capture: true, withFormat: true)
            .Select(d => new AudioInputDeviceInfo(d.Id, d.Name, _context.SharedApi, d.IsDefault, d.Channels > 0 ? d.Channels : 2,
                d.SampleRate > 0 ? d.SampleRate : MiniaudioBackend.DefaultSampleRate))
            .ToList();

    public IAudioInput OpenInput(AudioInputSettings settings, IAudioCaptureCallback callback)
    {
        ArgumentNullException.ThrowIfNull(settings);
        ArgumentNullException.ThrowIfNull(callback);
        if (settings.Api == AudioApi.Asio)
            throw new NotSupportedException("La capture ASIO n'est pas prise en charge : utiliser l'entrée du périphérique (WASAPI ou Core Audio).");
        if (settings.Api == AudioApi.Null && _context.IsSystemDriver)
            throw new ArgumentException("Utiliser NullAudioInputBackend pour l'entrée logicielle.", nameof(settings));
        if (settings.Format.SampleRate <= 0 || settings.Format.Channels <= 0)
            throw new ArgumentException("Format d'entrée demandé invalide.", nameof(settings));

        // L'exclusif n'apporte rien a une prise micro et bloque les autres applications : toujours en partage.
        string? id = _context.ResolveId(capture: true, settings.DeviceId);
        int periodMs = Math.Clamp(settings.LatencyMs, MiniaudioBackend.MinPeriodMs, MiniaudioBackend.MaxPeriodMs);

        // Canal ou paire choisis (Dante, matrice virtuelle, VBAN) : flux ouvert avec tous les canaux du peripherique, la selection extraite au
        // format demande sur le thread de capture. Sans selection : miniaudio convertit tous les canaux, comme avant.
        int deviceChannels = 0;
        if (settings.SelectsChannels)
        {
            deviceChannels = _context.MixFormat(capture: true, id).Channels;
            if (deviceChannels <= 0)
                deviceChannels = _context.Devices(capture: true, withFormat: true).FirstOrDefault(d => id is null ? d.IsDefault : d.Id == id)?.Channels ?? 0;
            string what = id is null ? "L'entrée par défaut" : $"L'entrée « {settings.DeviceId} »";
            string selection = InputChannelMap.Phrase(settings.ChannelOffset, settings.ChannelCount);
            if (deviceChannels <= 0)
            {
                // Canaux inconnus (backend null, pilote muet) : la stereo de mixage est sure, au-dela on refuse plutot que de deviner.
                if (settings.LastChannel > 2)
                    throw new InvalidOperationException($"{what} n'annonce pas son nombre de canaux : impossible de lire {selection} (choisir le canal 1, le canal 2 ou la paire 1-2).");
                deviceChannels = 2;
            }
            if (deviceChannels < settings.LastChannel)
                throw new InvalidOperationException($"{what} n'a que {deviceChannels} canaux : impossible de lire {selection}.");
        }

        var input = new MiniaudioInput(callback, settings.Format, settings.SelectsChannels ? settings.ChannelOffset : 0, settings.SelectsChannels ? settings.ChannelCount : 0, deviceChannels);
        int result = input.TryOpen(_context, id, periodMs);
        if (result != 0)
        {
            if (id is null && result == Interop.RadioAudioNative.NoDevice)
                throw new InvalidOperationException("Aucun périphérique d'entrée par défaut : branchez un micro ou choisissez une entrée.");
            string what = id is null ? "l'entrée par défaut" : $"l'entrée « {settings.DeviceId} »";
            throw new InvalidOperationException($"Impossible d'ouvrir {what} : {Interop.RadioAudioNative.Describe(result)}.");
        }
        input.Complete(periodMs);
        return input;
    }

    /// <summary>Ferme le contexte s'il appartient a ce backend (les entrees encore ouvertes avec lui).</summary>
    public void Dispose()
    {
        if (_ownsContext) _context.Dispose();
    }
}

/// <summary>
/// Une entree miniaudio ouverte. Le callback natif (thread de capture du pilote) livre des blocs de taille fixe au format demande ; rien n'est
/// livre tant que l'entree est arretee.
/// </summary>
public sealed unsafe class MiniaudioInput : IAudioInput
{
    private static readonly nint CapturePointer = (nint)(delegate* unmanaged[Cdecl]<void*, float*, uint, uint, void>)&OnCapture;

    internal const int MaxChunkFrames = 4096;

    private readonly IAudioCaptureCallback _callback;
    private readonly AudioFormat _streamFormat;
    private readonly int _channelOffset;
    private readonly int _channelCount;
    // Selection extraite au format demande (null : flux au format demande, livre tel quel). Alloue a l'ouverture.
    private readonly float[]? _selected;
    private NativeStream? _stream;
    private volatile bool _running;
    private long _blocks;
    private long _faults;

    /// <param name="channelCount">0 = conversion de tous les canaux par miniaudio ; 1 ou 2 = canal ou paire a <paramref name="channelOffset"/>, flux ouvert a <paramref name="deviceChannels"/>.</param>
    internal MiniaudioInput(IAudioCaptureCallback callback, AudioFormat format, int channelOffset = 0, int channelCount = 0, int deviceChannels = 0)
    {
        _callback = callback;
        Format = format;
        if (channelCount is 1 or 2 && deviceChannels >= channelOffset + channelCount)
        {
            _channelOffset = channelOffset;
            _channelCount = channelCount;
            _streamFormat = new AudioFormat(format.SampleRate, deviceChannels);
            _selected = new float[MaxChunkFrames * format.Channels];
        }
        else _streamFormat = format;
    }

    /// <summary>Format livre au callback (celui demande : miniaudio convertit si le peripherique differe).</summary>
    public AudioFormat Format { get; }

    /// <summary>Canal ou paire lus (« Canal 2 », « 3-4 ») ; « tous les canaux » sans selection.</summary>
    public string ChannelLabel => InputChannelMap.Label(_channelOffset, _channelCount);

    /// <summary>Canaux du flux ouvert sur le pilote (ceux du peripherique quand une selection est faite).</summary>
    public int StreamChannels => _streamFormat.Channels;

    /// <summary>Taille fixe des blocs de capture, en frames : borne de la latence d'entree.</summary>
    public int BufferFrames { get; private set; }

    public string DeviceName { get; private set; } = "";

    /// <summary>Format natif du peripherique (diagnostic).</summary>
    public AudioFormat DeviceFormat { get; private set; }

    /// <summary>Vrai entre <see cref="Start"/> et <see cref="Stop"/> tant que le pilote tourne (faux si le peripherique a disparu).</summary>
    public bool IsRunning => _running && (_stream?.IsStarted ?? false);

    /// <summary>Blocs livres au callback depuis l'ouverture.</summary>
    public long Blocks => Interlocked.Read(ref _blocks);

    /// <summary>Exceptions levees par le callback et avalees (le flux continue).</summary>
    public long CallbackFaults => Interlocked.Read(ref _faults);

    internal int TryOpen(MiniaudioContext context, string? deviceId, int periodMs)
        => NativeStream.TryOpenInput(context, this, deviceId, _streamFormat, periodMs, CapturePointer, out _stream);

    internal void Complete(int periodMs)
    {
        var s = _stream!;
        BufferFrames = s.PeriodFrames > 0 ? s.PeriodFrames : Math.Max(1, Format.SampleRate * periodMs / 1000);
        DeviceName = s.DeviceName;
        DeviceFormat = s.DeviceFormat;
    }

    public void Start()
    {
        var s = _stream ?? throw new ObjectDisposedException(nameof(MiniaudioInput));
        if (_running && s.IsStarted) return;
        _running = true;
        try { s.Start(); }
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
        _stream?.Stop();
    }

    public void Dispose()
    {
        _running = false;
        _stream?.Dispose();
        _stream = null;
    }

    // ------------------------------------------------------------------ thread de capture du pilote : zero allocation, aucune exception sortante

    [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
    private static void OnCapture(void* user, float* input, uint frames, uint channels)
    {
        try
        {
            if (GCHandle.FromIntPtr((nint)user).Target is MiniaudioInput self && self._running)
                self.Deliver(input, (int)frames, (int)channels);
        }
        catch (Exception)
        {
            // Deliver compte deja les pannes du callback ; rien ne doit remonter vers le pilote.
        }
    }

    private void Deliver(float* input, int frames, int channels)
    {
        Interlocked.Increment(ref _blocks);
        try
        {
            var selected = _selected;
            if (selected is null || channels <= 0)
            {
                _callback.Capture(new ReadOnlySpan<float>(input, frames * channels), frames);
                return;
            }
            // Canal ou paire choisis : extraits par morceaux dans le tampon pre-alloue, au nombre de canaux demande. Le flux est ouvert avec
            // les canaux du peripherique ; s'il en livrait moins (ceinture et bretelles), la selection est ramenee dans le bloc.
            int count = Math.Min(_channelCount, channels);
            int offset = Math.Min(_channelOffset, channels - count);
            int outCh = Format.Channels;
            for (int done = 0; done < frames;)
            {
                int n = Math.Min(MaxChunkFrames, frames - done);
                var block = new ReadOnlySpan<float>(input + (nint)done * channels, n * channels);
                var target = selected.AsSpan(0, n * outCh);
                InputChannelMap.Extract(block, channels, target, outCh, n, offset, count);
                _callback.Capture(target, n);
                done += n;
            }
        }
        catch (Exception)
        {
            Interlocked.Increment(ref _faults);
        }
    }
}
