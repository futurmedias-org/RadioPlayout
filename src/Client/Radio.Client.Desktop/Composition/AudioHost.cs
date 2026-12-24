using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Mixing;
using Radio.Audio.Players;
using Radio.Client.Core;
using Radio.Client.Core.Settings;
using Radio.Client.Desktop.Platform;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Settings;

namespace Radio.Client.Desktop.Composition;

/// <summary>
/// Audio du poste (seule couture propre au systeme dans le nouveau client) :
/// <list type="bullet">
/// <item>Windows et macOS : moteur natif par miniaudio (<see cref="PlatformAudio"/>, projet Radio.Client.NativeAudio) — WASAPI partage et
/// exclusif sous Windows (ASIO par NAudio), Core Audio sous macOS — sur les peripheriques de la configuration du poste (client.json, partagee
/// avec l'ancien client Windows), repli sur le peripherique par defaut puis sur l'horloge logicielle (bibliotheque native absente, aucun peripherique) ;</item>
/// <item>autres systemes : horloge logicielle (aucun son, tout avance au bon rythme) ;</item>
/// <item>decodage : FFmpeg en sous-processus partout ou il est trouve, sinon le decodeur NAudio sous Windows.</item>
/// </list>
/// Lot 4 : les Parametres du poste lisent ici les peripheriques (<see cref="IAudioDeviceCatalog"/>) et y rouvrent les sorties PFL et cartwall
/// ou y jouent un bip de test (<see cref="IPosteAudioOutputs"/>), par l'API du moteur commun.
/// </summary>
public sealed class AudioHost : IDisposable, IAudioDeviceCatalog, IPosteAudioOutputs
{
    private readonly ClientConfig _config;
    private readonly Action<string> _log;
    private readonly string _dataDir;
    private readonly Lazy<PlatformAudio?> _native;
    private readonly Dictionary<string, MixBus> _airBuses = new();
    private readonly Dictionary<string, IAudioOutput> _outputs = new();
    private readonly Dictionary<BusKind, Player> _testPlayers = new();

    public AudioHost(ClientConfig config, Action<string> log, bool softwareOnly = false, string? dataDir = null)
    {
        _config = config;
        _log = log;
        _dataDir = dataDir ?? ClientFolders.SettingsDir;
        // Moteur natif charge a la demande : en audio logiciel (tests), seulement si les Parametres enumerent les peripheriques.
        _native = new Lazy<PlatformAudio?>(() => PlatformAudio.TryCreate(log));
        string? ffmpeg = FfmpegDecoderFactory.Locate();
        Decoders = ffmpeg is not null ? new FfmpegDecoderFactory(ffmpeg) : PlatformAudio.FallbackDecoders() ?? new FfmpegDecoderFactory("ffmpeg");

        if (!softwareOnly && PlatformAudio.IsPlatformSupported && _native.Value is { } native)
        {
            Station = native.Open(config, Decoders, log, _outputs) ?? StationAudio.CreateSoftware(Decoders);
            IsHardwareAudio = !Station.IsSoftwareClock;
        }
        else Station = StationAudio.CreateSoftware(Decoders);
    }

    public IAudioDecoderFactory Decoders { get; }
    public StationAudio Station { get; }

    /// <summary>Le moteur tourne sur une carte son (miniaudio ou ASIO), pas sur l'horloge logicielle.</summary>
    private bool IsHardwareAudio { get; }

    /// <summary>
    /// Entree micro du voice tracking (miniaudio : WASAPI sous Windows, Core Audio sous macOS) quand le moteur audio est reel ; null ailleurs
    /// (horloge logicielle) : les prises sont alors simulees et l'ecran le dit.
    /// </summary>
    public Radio.Audio.Recording.IAudioInputBackend? Microphone() => IsHardwareAudio ? _native.Value?.Microphone : null;

    /// <summary>
    /// Micro a l'antenne du studio local, sur le bus antenne du player A (<paramref name="airBus"/>, jamais le PFL) : l'entree du micro du poste
    /// (Parametres › Micro et voice tracking : peripherique, canal, traitement de la voix, niveau) quand le moteur audio est reel ; simule
    /// ailleurs (horloge logicielle, aucun pilote d'entree), et l'ecran l'ecrit.
    /// </summary>
    public Radio.Client.Core.ILiveMicrophone LiveMicrophone(MixBus airBus)
    {
        if (Microphone() is { } backend)
        {
            try { return new LiveMicrophone(airBus, backend, AudioApiPolicy.Default, _config.Microphone, _config.VoiceTracking, _log); }
            catch (Exception ex) { _log("Micro à l'antenne : simulé (" + ex.Message + ")"); }
        }
        return new SimulatedLiveMicrophone();
    }

    /// <summary>Outils d'ecoute et de prise des editeurs sur le moteur du poste.</summary>
    public StationStudio Studio(string dataDir) => StationStudio.For(Station, dataDir, Microphone(), _config, _log);

    /// <summary>Bus d'antenne du studio local (« AIR », ou « AIR B » pour la carte son propre au player B, ADR-0023), ouvert a la demande.</summary>
    public MixBus AirBus(string name, AudioBusConfig cfg)
    {
        if (_airBuses.TryGetValue(name, out var existing)) return existing;
        var engine = Station.Engine;
        var bus = engine.CreateBus(name);
        _airBuses[name] = bus;
        if (IsHardwareAudio) _outputs[name] = PlatformAudio.OpenConfigured(engine, bus, name, cfg, _log);
        else engine.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, engine.Format, 20));
        return bus;
    }

    // ------------------------------------------------------------------ peripheriques (Parametres)

    /// <summary>
    /// Sorties du poste : celles du pilote natif (WASAPI et ASIO sous Windows, Core Audio sous macOS), meme si le moteur est retombe en
    /// logiciel ; celles du moteur ailleurs.
    /// </summary>
    public IReadOnlyList<AudioDeviceInfo> Outputs()
    {
        if (PlatformAudio.IsPlatformSupported && _native.Value is { } native) return native.OutputDevices();
        try { return Station.Engine.Backend.EnumerateOutputDevices().Where(d => d.Api != AudioApi.Null).ToList(); }
        catch (Exception) { return Array.Empty<AudioDeviceInfo>(); }
    }

    /// <summary>Entrees micro du poste (pilote natif sous Windows et macOS ; aucune ailleurs).</summary>
    public IReadOnlyList<Radio.Audio.Recording.AudioInputDeviceInfo> Inputs()
        => PlatformAudio.IsPlatformSupported && _native.Value is { } native ? native.InputDevices() : Array.Empty<Radio.Audio.Recording.AudioInputDeviceInfo>();

    // ------------------------------------------------------------------ sorties (Parametres : reouverture, bip)

    public bool IsSoftware => !IsHardwareAudio;

    private static string BusName(BusKind kind) => kind == BusKind.Pfl ? "PFL" : "CARTWALL";
    private MixBus BusOf(BusKind kind) => kind == BusKind.Pfl ? Station.PflBus : Station.CartwallBus;

    private AudioOutputSettings Settings(AudioBusConfig cfg)
        => new(AudioApiPolicy.Resolve(cfg.Api), cfg.DeviceId, Station.Engine.Format, Math.Clamp(cfg.LatencyMs, 5, 200), Math.Clamp(cfg.ChannelOffset, 0, 254));

    public string Reopen(BusKind kind, AudioBusConfig cfg)
    {
        if (kind is not (BusKind.Pfl or BusKind.Cartwall)) throw new InvalidOperationException("seuls la pré-écoute et le cartwall se rouvrent à chaud");
        var engine = Station.Engine;
        string name = BusName(kind);
        _outputs.TryGetValue(name, out var old);
        if (old is not null) engine.CloseOutput(old);
        try
        {
            var opened = engine.OpenOutput(BusOf(kind), Settings(cfg));
            _outputs[name] = opened;
            return opened.DeviceName;
        }
        catch (Exception)
        {
            // L'ancienne sortie revient (le bus ne reste jamais muet) ; l'appelant ecrit l'echec.
            if (old is not null) { try { _outputs[name] = engine.OpenOutput(BusOf(kind), new AudioOutputSettings(old.EffectiveApi, null, engine.Format, 20)); } catch (Exception) { _outputs.Remove(name); } }
            throw;
        }
    }

    public async Task<string?> TestAsync(BusKind kind, AudioBusConfig cfg, CancellationToken ct = default)
    {
        if (kind is not (BusKind.Pfl or BusKind.Cartwall)) return "bus indisponible";
        var engine = Station.Engine;
        string name = BusName(kind);
        var bus = BusOf(kind);
        _outputs.TryGetValue(name, out var current);
        IAudioOutput? temp = null;
        try
        {
            // Un volume d'ecoute baisse ne doit pas faire croire que la sortie est muette : le bip s'entend a 100 %.
            if (kind == BusKind.Pfl) Station.Listen.BeginNeutral();
            // Bip sur la sortie telle que choisie a l'ecran : si elle differe de la sortie ouverte, elle est ouverte le temps du test.
            int openedOffset = (kind == BusKind.Pfl ? _config.Pfl : _config.Cartwall).ChannelOffset;
            if (current is null || !string.Equals(current.DeviceName, DeviceLabel(cfg), StringComparison.OrdinalIgnoreCase) || cfg.ChannelOffset != openedOffset)
            {
                if (current is not null) engine.CloseOutput(current);
                temp = engine.OpenOutput(bus, Settings(cfg));
            }
            var player = _testPlayers.TryGetValue(kind, out var p) ? p : _testPlayers[kind] = engine.CreatePlayer(bus);
            player.Load(new PlayerItem(BeepFile(), TimeSpan.Zero, null, null, TimeSpan.Zero, -6f));
            player.Play();
            await Task.Delay(900, ct);
            player.Stop();
            return null;
        }
        catch (Exception ex) { return ex.Message; }
        finally
        {
            if (temp is not null)
            {
                engine.CloseOutput(temp);
                if (current is not null)
                {
                    try { _outputs[name] = engine.OpenOutput(bus, Settings(kind == BusKind.Pfl ? _config.Pfl : _config.Cartwall)); }
                    catch (Exception) { _outputs.Remove(name); }
                }
            }
        }
    }

    private string? DeviceLabel(AudioBusConfig cfg) => cfg.DeviceId is null ? null : Outputs().FirstOrDefault(d => d.Id == cfg.DeviceId)?.Name;

    /// <summary>Bip de 0,4 s a 880 Hz (WAV 48 kHz), ecrit une fois dans le dossier du poste.</summary>
    private string BeepFile()
    {
        string path = Path.Combine(_dataDir, "bip-test.wav");
        if (File.Exists(path)) return path;
        Directory.CreateDirectory(_dataDir);
        const int rate = 48_000;
        int frames = rate * 4 / 10;
        using var fs = new FileStream(path, FileMode.Create, FileAccess.Write);
        using var w = new BinaryWriter(fs);
        w.Write("RIFF"u8); w.Write(36 + frames * 4); w.Write("WAVE"u8);
        w.Write("fmt "u8); w.Write(16); w.Write((short)1); w.Write((short)2); w.Write(rate); w.Write(rate * 4); w.Write((short)4); w.Write((short)16);
        w.Write("data"u8); w.Write(frames * 4);
        for (int i = 0; i < frames; i++)
        {
            double t = i / (double)rate, env = Math.Min(1, Math.Min(t / 0.01, (0.4 - t) / 0.02));
            short v = (short)(Math.Sin(2 * Math.PI * 880 * t) * env * 0.4 * short.MaxValue);
            w.Write(v); w.Write(v);
        }
        return path;
    }

    public void Dispose()
    {
        Station.Dispose();
        // Contexte natif ferme apres le moteur (qui a deja ferme ses sorties) ; jamais cree s'il n'a pas servi.
        if (_native.IsValueCreated) _native.Value?.Dispose();
    }
}
