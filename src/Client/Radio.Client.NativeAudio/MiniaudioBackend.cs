using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Radio.Audio;
using Radio.Audio.Backends;

namespace Radio.Client.NativeAudio;

/// <summary>
/// Sorties audio natives par miniaudio (bibliotheque radioaudio) : WASAPI partage et exclusif sous Windows, Core Audio sous macOS, backend
/// null pour les tests. Meme comportement que le backend NAudio : identifiants de peripheriques identiques sous WASAPI, repli de l'exclusif
/// vers le partage (dit par <see cref="IAudioOutput.EffectiveApi"/>), periode = latence demandee bornee, callback qui remplit toujours tout
/// le tampon. miniaudio convertit vers le format du peripherique ; le moteur tourne a la frequence de mixage du peripherique
/// (<see cref="GetSharedMixFormat"/>), ce qui evite tout reechantillonnage. ASIO n'en fait pas partie (voir <see cref="ApiRoutingBackend"/>).
/// </summary>
public sealed class MiniaudioBackend : IAudioBackend, IDisposable
{
    /// <summary>Periode minimale (ms) : en dessous, les pilotes en partage arrondissent de toute facon a leur propre periode.</summary>
    public const int MinPeriodMs = 3;

    /// <summary>Periode maximale (ms) : au-dela, la latence n'a plus de sens a l'antenne.</summary>
    public const int MaxPeriodMs = 200;

    /// <summary>Frequence retenue quand le pilote n'en impose aucune (backend null).</summary>
    public const int DefaultSampleRate = 48000;

    private readonly MiniaudioContext _context;
    private readonly bool _ownsContext;

    /// <summary>Backend sur son propre contexte : pilote du systeme, ou backend null (<paramref name="nullBackend"/>).</summary>
    public MiniaudioBackend(bool nullBackend = false) : this(new MiniaudioContext(nullBackend), ownsContext: true) { }

    /// <summary>Backend sur un contexte partage (avec <see cref="MiniaudioInputBackend"/>) ; le contexte reste a l'appelant.</summary>
    public MiniaudioBackend(MiniaudioContext context) : this(context, ownsContext: false) { }

    private MiniaudioBackend(MiniaudioContext context, bool ownsContext)
    {
        _context = context ?? throw new ArgumentNullException(nameof(context));
        _ownsContext = ownsContext;
    }

    public string Name => $"miniaudio ({_context.BackendName})";

    public MiniaudioContext Context => _context;

    /// <summary>Sorties du pilote ; sous WASAPI, chaque point de terminaison est propose en partage et en exclusif (comme NAudio).</summary>
    public IReadOnlyList<AudioDeviceInfo> EnumerateOutputDevices()
    {
        var list = new List<AudioDeviceInfo>();
        foreach (var d in _context.Devices(capture: false, withFormat: true))
        {
            if (_context.Backend == NativeAudioBackend.Wasapi)
            {
                list.Add(new AudioDeviceInfo(d.Id, d.Name, AudioApi.WasapiShared, d.IsDefault, d.Channels));
                list.Add(new AudioDeviceInfo(d.Id, d.Name, AudioApi.WasapiExclusive, d.IsDefault, d.Channels));
            }
            else list.Add(new AudioDeviceInfo(d.Id, d.Name, _context.SharedApi, d.IsDefault, d.Channels));
        }
        return list;
    }

    /// <summary>
    /// Format de mixage partage d'une sortie (null = celle par defaut ; identifiant ou partie du nom) : la frequence que le systeme impose en
    /// partage (WASAPI) ou la frequence nominale du peripherique (Core Audio). Le moteur s'y aligne. Leve si la sortie est absente.
    /// </summary>
    public AudioFormat GetSharedMixFormat(string? deviceIdOrName)
    {
        string? id = _context.ResolveId(capture: false, deviceIdOrName);
        var (channels, rate) = _context.MixFormat(capture: false, id);
        return new AudioFormat(rate > 0 ? rate : DefaultSampleRate, channels > 0 ? channels : 2);
    }

    public IAudioOutput OpenOutput(AudioOutputSettings settings, IAudioRenderCallback callback)
    {
        ArgumentNullException.ThrowIfNull(settings);
        ArgumentNullException.ThrowIfNull(callback);
        if (settings.Api == AudioApi.Asio)
            throw new NotSupportedException("ASIO ne passe pas par miniaudio : sous Windows, le poste le confie à NAudio.");
        if (settings.Api == AudioApi.Null && _context.IsSystemDriver)
            throw new ArgumentException("Utiliser NullAudioBackend pour la sortie logicielle.", nameof(settings));
        if (settings.Format.SampleRate <= 0 || settings.Format.Channels <= 0)
            throw new ArgumentException($"Format de sortie invalide : {settings.Format.SampleRate} Hz / {settings.Format.Channels} canaux.", nameof(settings));

        string? id = _context.ResolveId(capture: false, settings.DeviceId);
        int periodMs = Math.Clamp(settings.LatencyMs, MinPeriodMs, MaxPeriodMs);
        // L'exclusif n'existe que sous WASAPI (et se simule sur le backend null) ; Core Audio est toujours partage.
        bool exclusive = settings.Api == AudioApi.WasapiExclusive && _context.Backend is NativeAudioBackend.Wasapi or NativeAudioBackend.Null;

        // Canaux choisis sur un peripherique multicanal : flux ouvert avec tous ses canaux, la stereo du moteur deposee a ChannelOffset.
        int offset = Math.Max(0, settings.ChannelOffset);
        int deviceChannels = 0;
        if (offset > 0)
        {
            deviceChannels = _context.MixFormat(capture: false, id).Channels;
            if (deviceChannels <= 0) // format de mixage muet : les canaux annonces par l'enumeration
                deviceChannels = _context.Devices(capture: false, withFormat: true).FirstOrDefault(d => id is null ? d.IsDefault : d.Id == id)?.Channels ?? 0;
            string what = id is null ? "La sortie par défaut" : $"La sortie « {settings.DeviceId} »";
            string pair = $"{offset + 1}-{offset + settings.Format.Channels}";
            if (deviceChannels <= 0)
                throw new InvalidOperationException($"{what} n'annonce pas son nombre de canaux : impossible de jouer sur les canaux {pair} (choisir 1-2, ou le pilote ASIO de la carte).");
            if (deviceChannels < offset + settings.Format.Channels)
                throw new InvalidOperationException($"{what} n'a que {deviceChannels} canaux : impossible de jouer sur les canaux {pair}.");
        }

        var output = new MiniaudioOutput(callback, settings.Format, offset, deviceChannels);
        string? fallback = null;
        int result = output.TryOpen(_context, id, exclusive, periodMs);
        if (result != 0 && exclusive)
        {
            // Exclusif refuse (peripherique occupe, format, mode interdit) : repli en partage sur le meme peripherique.
            fallback = Interop.RadioAudioNative.Describe(result);
            result = output.TryOpen(_context, id, exclusive: false, periodMs);
        }
        if (result != 0)
        {
            string what = id is null ? "la sortie par défaut" : $"la sortie « {settings.DeviceId} »";
            throw new InvalidOperationException($"Impossible d'ouvrir {what} ({settings.Format.SampleRate} Hz, {settings.Format.Channels} canaux) : {Interop.RadioAudioNative.Describe(result)}.");
        }
        output.Complete(Effective(settings.Api, output.IsExclusive), fallback, periodMs);
        return output;
    }

    /// <summary>API reellement ouverte, selon le pilote et le mode obtenu.</summary>
    private AudioApi Effective(AudioApi requested, bool exclusive) => _context.Backend switch
    {
        NativeAudioBackend.Wasapi => exclusive ? AudioApi.WasapiExclusive : AudioApi.WasapiShared,
        NativeAudioBackend.CoreAudio => AudioApi.CoreAudio,
        // Backend null (tests) et pilotes Linux : l'API demandee, l'exclusif refuse devenant partage (meme regle que WASAPI).
        _ => requested == AudioApi.WasapiExclusive && !exclusive ? AudioApi.WasapiShared : requested,
    };

    /// <summary>Ferme le contexte s'il appartient a ce backend (les sorties encore ouvertes avec lui).</summary>
    public void Dispose()
    {
        if (_ownsContext) _context.Dispose();
    }
}

/// <summary>
/// Une sortie miniaudio ouverte. Le callback natif (thread du pilote) appelle <see cref="IAudioRenderCallback.Render"/> par blocs d'au plus
/// 4096 frames, sans allocation ni verrou ; une exception du rendu, ou une sortie arretee, donne du silence : le tampon est toujours rempli.
/// </summary>
public sealed unsafe class MiniaudioOutput : IAudioOutput, IAudioOutputDiagnostics
{
    /// <summary>Taille maximale d'un appel au rendu : sous la taille de bloc maximale du moteur.</summary>
    internal const int MaxChunkFrames = 4096;

    /// <summary>Callback natif de rendu (<c>delegate* unmanaged[Cdecl]&lt;void*, float*, uint, uint, void&gt;</c>), interne pour les tests.</summary>
    internal static readonly nint RenderPointer = (nint)(delegate* unmanaged[Cdecl]<void*, float*, uint, uint, void>)&OnRender;

    private readonly IAudioRenderCallback _callback;
    private readonly AudioFormat _streamFormat;
    private readonly int _channelOffset;
    // Stereo du moteur avant depot sur les canaux choisis (null : flux au format du moteur, rendu en place). Alloue a l'ouverture.
    private readonly float[]? _routed;
    private NativeStream? _stream;
    private volatile bool _running;
    private int _observedFrames;
    private long _callbacks;
    private long _faults;

    /// <param name="channelOffset">Premier canal du peripherique (0 = canaux 1-2) ; au-dela de 0, flux ouvert a <paramref name="deviceChannels"/>.</param>
    internal MiniaudioOutput(IAudioRenderCallback callback, AudioFormat format, int channelOffset = 0, int deviceChannels = 0)
    {
        _callback = callback;
        Format = format;
        _channelOffset = channelOffset;
        if (channelOffset > 0 && deviceChannels >= channelOffset + format.Channels)
        {
            _streamFormat = new AudioFormat(format.SampleRate, deviceChannels);
            _routed = new float[MaxChunkFrames * format.Channels];
        }
        else _streamFormat = format;
    }

    /// <summary>Format livre par le moteur (celui demande ; miniaudio convertit vers le peripherique).</summary>
    public AudioFormat Format { get; }

    /// <summary>Premier canal du peripherique ou part la stereo du moteur (0 = canaux 1-2).</summary>
    public int ChannelOffset => _routed is null ? 0 : _channelOffset;

    /// <summary>Taille fixe des blocs du callback, en frames : la periode demandee (latence bornee) a la frequence du moteur.</summary>
    public int BufferFrames { get; private set; }

    public AudioApi EffectiveApi { get; private set; }

    public string DeviceName { get; private set; } = "";

    /// <summary>Format interne du peripherique (diagnostic).</summary>
    public AudioFormat DeviceFormat { get; private set; }

    /// <summary>Periode du peripherique en frames, a sa frequence (diagnostic).</summary>
    public int DevicePeriodFrames { get; private set; }

    /// <summary>Raison du repli en partage quand l'exclusif a ete refuse ; null sinon.</summary>
    public string? FallbackReason { get; private set; }

    /// <summary>Taille reelle des blocs demandes par le pilote (0 tant qu'aucun callback n'a eu lieu).</summary>
    public int ObservedCallbackFrames => Volatile.Read(ref _observedFrames);

    /// <summary>Callbacks rendus depuis l'ouverture (silence d'une sortie arretee non compte).</summary>
    public long Callbacks => Interlocked.Read(ref _callbacks);

    /// <summary>Exceptions du rendu avalees (bloc rendu en silence).</summary>
    public long CallbackFaults => Interlocked.Read(ref _faults);

    internal bool IsExclusive => _stream?.IsExclusive ?? false;

    /// <summary>Tests du callback natif sans pilote : sortie consideree comme demarree ou arretee.</summary>
    internal void SetRunningForTests(bool running) => _running = running;

    internal int TryOpen(MiniaudioContext context, string? deviceId, bool exclusive, int periodMs)
        => NativeStream.TryOpenOutput(context, this, deviceId, exclusive, _streamFormat, periodMs, RenderPointer, out _stream);

    internal void Complete(AudioApi effective, string? fallbackReason, int periodMs)
    {
        var s = _stream!;
        EffectiveApi = effective;
        FallbackReason = fallbackReason;
        BufferFrames = s.PeriodFrames > 0 ? s.PeriodFrames : Math.Max(1, Format.SampleRate * periodMs / 1000);
        DeviceName = s.DeviceName;
        DeviceFormat = s.DeviceFormat;
        DevicePeriodFrames = s.DevicePeriodFrames;
    }

    public void Start()
    {
        var s = _stream ?? throw new ObjectDisposedException(nameof(MiniaudioOutput));
        _running = true;
        try { s.Start(); }
        catch (Exception ex)
        {
            _running = false;
            throw new InvalidOperationException($"Démarrage de la sortie « {DeviceName} » impossible : {ex.Message}", ex);
        }
    }

    public void Stop()
    {
        _running = false; // le callback rend du silence des maintenant
        _stream?.Stop();
    }

    public void Dispose()
    {
        _running = false;
        _stream?.Dispose();
        _stream = null;
    }

    // ------------------------------------------------------------------ thread du pilote : zero allocation, aucun verrou, aucune exception sortante

    [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
    private static void OnRender(void* user, float* output, uint frames, uint channels)
    {
        try
        {
            if (GCHandle.FromIntPtr((nint)user).Target is MiniaudioOutput self && self._running)
            {
                self.Render(output, (int)frames, (int)channels);
                return;
            }
        }
        catch (Exception)
        {
            // Render isole deja chaque bloc ; rien ne doit remonter vers le pilote.
        }
        new Span<float>(output, (int)(frames * channels)).Clear();
    }

    private void Render(float* output, int frames, int channels)
    {
        Volatile.Write(ref _observedFrames, frames);
        Interlocked.Increment(ref _callbacks);
        var routed = _routed;
        int source = Format.Channels;
        for (int done = 0; done < frames;)
        {
            int n = Math.Min(MaxChunkFrames, frames - done);
            var block = new Span<float>(output + (nint)done * channels, n * channels);
            // Canaux choisis : rendu dans le tampon stereo, puis depot a ChannelOffset ; sinon rendu en place.
            var target = routed is not null ? routed.AsSpan(0, n * source) : block;
            try
            {
                _callback.Render(target, n);
            }
            catch (Exception)
            {
                target.Clear(); // le bus a deja isole la panne ; ceinture et bretelles : silence, jamais d'exception vers le pilote
                Interlocked.Increment(ref _faults);
            }
            if (routed is not null) Route(target, block, n, source, channels, _channelOffset);
            done += n;
        }
    }

    /// <summary>
    /// Depose <paramref name="source"/> canaux interleaves sur les canaux <paramref name="offset"/> et suivants d'un bloc de
    /// <paramref name="channels"/> canaux ; les autres canaux sont mis a zero. Sans allocation (thread du pilote).
    /// </summary>
    internal static void Route(ReadOnlySpan<float> engine, Span<float> device, int frames, int source, int channels, int offset)
    {
        device[..(frames * channels)].Clear();
        for (int f = 0; f < frames; f++)
        {
            int src = f * source, dst = f * channels + offset;
            for (int c = 0; c < source; c++) device[dst + c] = engine[src + c];
        }
    }
}
