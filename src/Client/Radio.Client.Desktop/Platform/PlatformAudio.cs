using System.Runtime.Versioning;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Mixing;
using Radio.Audio.Recording;
using Radio.Client.Audio.Backends;
using Radio.Client.Core;
using Radio.Client.NativeAudio;
using Radio.Client.Presentation.Session;

namespace Radio.Client.Desktop.Platform;

/// <summary>
/// Audio natif du poste, par miniaudio (projet Radio.Client.NativeAudio, bibliotheque radioaudio a cote de l'executable, compatible
/// Native AOT) :
/// <list type="bullet">
/// <item>Windows : WASAPI partage et exclusif par miniaudio ; ASIO, seul, reste a NAudio (<see cref="ApiRoutingBackend"/>) ; decodeur NAudio
/// de secours quand FFmpeg manque ;</item>
/// <item>macOS : Core Audio pour les sorties et le micro ;</item>
/// <item>micro : <see cref="MiniaudioInputBackend"/> partout.</item>
/// </list>
/// Si la bibliotheque native ne se charge pas (absente, autre architecture, autre version), <see cref="TryCreate"/> rend null, le journal le
/// dit et le poste tourne sur l'horloge logicielle (aucun son, tout avance au bon rythme).
/// </summary>
internal sealed class PlatformAudio : IDisposable
{
    private readonly MiniaudioContext _context;
    private readonly MiniaudioBackend _miniaudio;

    private PlatformAudio(MiniaudioContext context, MiniaudioBackend miniaudio, IAudioBackend outputs)
    {
        _context = context;
        _miniaudio = miniaudio;
        Outputs = outputs;
        Microphone = new MiniaudioInputBackend(context);
    }

    /// <summary>Systemes ou le poste a un moteur natif : Windows et macOS.</summary>
    public static bool IsPlatformSupported => OperatingSystem.IsWindows() || OperatingSystem.IsMacOS();

    /// <summary>Sorties du poste : miniaudio, plus ASIO par NAudio sous Windows.</summary>
    public IAudioBackend Outputs { get; }

    /// <summary>Entree micro du voice tracking (partage), ouverte a la premiere prise.</summary>
    public MiniaudioInputBackend Microphone { get; }

    /// <summary>« miniaudio 0.11.26 (WASAPI), ASIO par NAudio » : pour le journal.</summary>
    public string Description => $"miniaudio {MiniaudioLibrary.MiniaudioVersion} ({_context.BackendName}){(Outputs is ApiRoutingBackend ? ", ASIO par NAudio" : "")}";

    /// <summary>Moteur natif de ce systeme ; null (et une ligne au journal) s'il n'y en a pas ou si la bibliotheque ne se charge pas.</summary>
    public static PlatformAudio? TryCreate(Action<string> log)
    {
        if (!IsPlatformSupported) return null;
        MiniaudioContext? context = null;
        try
        {
            context = new MiniaudioContext();
            var miniaudio = new MiniaudioBackend(context);
            IAudioBackend outputs = OperatingSystem.IsWindows() ? WithAsio(miniaudio) : miniaudio;
            return new PlatformAudio(context, miniaudio, outputs);
        }
        catch (DllNotFoundException ex)
        {
            log("Audio natif indisponible (bibliothèque radioaudio non chargée), horloge logicielle : " + ex.Message);
        }
        catch (Exception ex)
        {
            log("Audio natif indisponible, horloge logicielle : " + ex.Message);
        }
        context?.Dispose();
        return null;
    }

    [SupportedOSPlatform("windows")]
    private static ApiRoutingBackend WithAsio(MiniaudioBackend miniaudio)
        => new ApiRoutingBackend(miniaudio).Route(AudioApi.Asio, new NAudioBackend(), NAudioBackend.EnumerateAsioOutputDevices);

    /// <summary>Decodeur de secours quand FFmpeg n'est pas trouve : NAudio sous Windows, aucun ailleurs.</summary>
    public static IAudioDecoderFactory? FallbackDecoders()
        => OperatingSystem.IsWindows() ? new Radio.Client.Audio.Decoding.NAudioDecoderFactory() : null;

    /// <summary>Sorties du poste (Parametres › Sorties audio) ; vide si l'enumeration echoue.</summary>
    public IReadOnlyList<AudioDeviceInfo> OutputDevices()
    {
        try { return Outputs.EnumerateOutputDevices(); }
        catch (Exception) { return Array.Empty<AudioDeviceInfo>(); }
    }

    /// <summary>Entrees micro du poste (Parametres › Micro) ; vide si l'enumeration echoue.</summary>
    public IReadOnlyList<AudioInputDeviceInfo> InputDevices()
    {
        try { return Microphone.EnumerateInputDevices(); }
        catch (Exception) { return Array.Empty<AudioInputDeviceInfo>(); }
    }

    /// <summary>
    /// Moteur sur les peripheriques PFL et cartwall de la configuration, a la frequence de mixage du peripherique (aucun reechantillonnage) ;
    /// null si aucun peripherique n'est utilisable. Les sorties ouvertes sont rendues (Parametres : reouverture a chaud, bip de test).
    /// </summary>
    public StationAudio? Open(ClientConfig config, IAudioDecoderFactory decoders, Action<string> log, Dictionary<string, IAudioOutput> outputs)
    {
        AudioEngine? engine = null;
        try
        {
            int rate = EngineSampleRate(config, log);
            engine = new AudioEngine(new AudioFormat(rate, 2), Outputs, decoders, new AudioEngineOptions(MaxPlayersPerBus: 48));
            var pfl = engine.CreateBus("PFL");
            var carts = engine.CreateBus("CARTWALL");
            outputs["PFL"] = OpenConfigured(engine, pfl, "PFL", config.Pfl, log);
            outputs["CARTWALL"] = OpenConfigured(engine, carts, "CARTWALL", config.Cartwall, log);
            log($"Audio : {Description}, moteur {rate} Hz ; PFL {Describe(outputs["PFL"])} ; cartwall {Describe(outputs["CARTWALL"])}");
            return new StationAudio(engine, pfl, carts, isSoftwareClock: false);
        }
        catch (Exception ex)
        {
            log("Audio natif indisponible, horloge logicielle : " + ex.Message);
            engine?.Dispose();
            return null;
        }
    }

    /// <summary>
    /// Frequence du moteur : celle du mixage partage de la sortie antenne (sinon PFL), comme GetSharedMixFormat de NAudio. Un pilote ASIO, ou
    /// un peripherique absent ou illisible, laisse la place a la sortie par defaut du systeme.
    /// </summary>
    private int EngineSampleRate(ClientConfig config, Action<string> log)
    {
        string? id = config.Air.DeviceId ?? config.Pfl.DeviceId;
        if (id is not null && !id.StartsWith("asio:", StringComparison.OrdinalIgnoreCase))
        {
            try { return _miniaudio.GetSharedMixFormat(id).SampleRate; }
            catch (Exception ex) { log($"Fréquence de « {id} » illisible ({ex.Message}) ; fréquence de la sortie par défaut"); }
        }
        return _miniaudio.GetSharedMixFormat(null).SampleRate;
    }

    private static string Describe(IAudioOutput output) => $"« {output.DeviceName} » ({output.EffectiveApi}, blocs de {output.BufferFrames} frames)";

    /// <summary>Ouvre un bus sur le peripherique configure ; s'il manque ou refuse, peripherique par defaut en partage (alerte au journal).</summary>
    public static IAudioOutput OpenConfigured(AudioEngine engine, MixBus bus, string name, AudioBusConfig cfg, Action<string> log)
    {
        try
        {
            var output = engine.OpenOutput(bus, new AudioOutputSettings(AudioApiPolicy.Resolve(cfg.Api), cfg.DeviceId, engine.Format, Math.Clamp(cfg.LatencyMs, 5, 200),
                Math.Clamp(cfg.ChannelOffset, 0, 254)));
            if (output is MiniaudioOutput { FallbackReason: { } reason }) log($"Bus {name} : mode exclusif refusé ({reason}) ; sortie en partagé");
            return output;
        }
        catch (Exception ex)
        {
            log($"Bus {name} : périphérique configuré indisponible ({ex.Message}) ; repli sur le périphérique par défaut");
            return engine.OpenOutput(bus, new AudioOutputSettings(AudioApiPolicy.Default, null, engine.Format, 20));
        }
    }

    /// <summary>Ferme le contexte (et ce qui resterait ouvert avec lui) ; le moteur est ferme avant par son proprietaire.</summary>
    public void Dispose() => _context.Dispose();
}
