using Radio.Audio;
using Radio.Audio.Mixing;
using Radio.Audio.Recording;

namespace Radio.Client.Core;

/// <summary>
/// Micro a l'antenne du poste, vu par l'ecran Antenne : ouvrir, fermer, lire son niveau, appliquer les reglages. Studio local :
/// <see cref="LiveMicrophone"/> (entree reelle melangee au bus antenne du player A) ; demonstration ou poste sans entree :
/// <see cref="SimulatedLiveMicrophone"/> (l'ecran ecrit « micro simulé »).
/// </summary>
public interface ILiveMicrophone : IDisposable
{
    /// <summary>Aucune entree reelle : l'ouverture et le niveau sont simules (demonstration, horloge logicielle).</summary>
    bool IsSimulated { get; }

    bool IsOpen { get; }

    /// <summary>Ouvre le micro a l'antenne (rampe de 10 ms) ; null si c'est fait, sinon la raison (entree absente, canal hors du peripherique…).</summary>
    string? Open();

    /// <summary>Ferme le micro (rampe de 10 ms).</summary>
    void Close();

    /// <summary>Crete de ce qui part a l'antenne depuis la derniere lecture, en dBFS (NegativeInfinity = rien) ; un seul lecteur (l'ecran).</summary>
    double TakePeakDbfs();

    /// <summary>Entree lue, ecrite pour l'ecran (« Canal 2 · Dante AVIO », « micro simulé »).</summary>
    string Description { get; }

    /// <summary>Reglages changes dans Parametres : applique a chaud ce qui peut l'etre et rend la phrase pour le pied des Parametres.</summary>
    string Apply(MicrophoneConfig microphone, VoiceTrackingConfig voice);
}

/// <summary>
/// Micro reel du studio local : une <see cref="LiveInputSource"/> (traitement de la voix des voice tracks sur le thread de capture, niveau a
/// l'antenne, rattrapage de derive) ajoutee au bus antenne du player A, jamais au PFL ; l'entree (WASAPI partage sous Windows, Core Audio sous
/// macOS, canal choisi) est ouverte des la construction pour que l'ouverture a l'antenne soit immediate, rouverte a la demande si elle a
/// echoue. Niveau et traitement s'appliquent a chaud ; un autre peripherique, canal ou latence rouvre l'entree (un court silence du micro).
/// </summary>
public sealed class LiveMicrophone : ILiveMicrophone
{
    private readonly MixBus _bus;
    private readonly IAudioInputBackend _backend;
    private readonly AudioApi _api;
    private readonly Action<string>? _log;
    private readonly LiveInputSource _source;
    private MicrophoneConfig _mic;
    private VoiceTrackingConfig _voice;
    private IAudioInput? _input;
    private string? _lastError;
    private bool _disposed;

    /// <param name="airBus">Bus antenne du player A (« AIR ») : le seul ou part le micro, jamais le PFL (larsen).</param>
    /// <param name="backend">Pilote d'entree du poste.</param>
    /// <param name="api">Pilote d'entree (WASAPI partage, Core Audio) ; l'ASIO n'est pas pris en charge en entree.</param>
    public LiveMicrophone(MixBus airBus, IAudioInputBackend backend, AudioApi api, MicrophoneConfig microphone, VoiceTrackingConfig voice, Action<string>? log = null)
    {
        _bus = airBus ?? throw new ArgumentNullException(nameof(airBus));
        _backend = backend ?? throw new ArgumentNullException(nameof(backend));
        _api = api;
        _log = log;
        _mic = microphone.Clone();
        _voice = voice.Clone();
        _source = new LiveInputSource("MICRO", airBus.Format, airBus.MaxBufferFrames, processing: new VoiceProcessor(_voice.ToProcessorSettings()))
        {
            LevelDb = _mic.OnAirLevelDb,
        };
        airBus.AddLiveInput(_source);
        _lastError = TryOpenInput();
        if (_lastError is not null) _log?.Invoke("Micro à l'antenne : " + _lastError);
    }

    /// <summary>Source melangee par le bus (mesures : remplissage, derive, sous-remplissages).</summary>
    public LiveInputSource Source => _source;

    /// <summary>Entree ouverte (null : elle a echoue, <see cref="LastError"/> dit pourquoi).</summary>
    public IAudioInput? Input => _input;
    public string? LastError => _lastError;

    public bool IsSimulated => false;
    public bool IsOpen => _source.IsOpen;

    public string Description
    {
        get
        {
            string device = _input?.DeviceName is { Length: > 0 } name ? name : "entrée indisponible";
            return _mic.EffectiveChannelCount == 0 ? device : $"{_mic.ChannelLabel} · {device}";
        }
    }

    public string? Open()
    {
        if (_disposed) return "micro fermé avec la session";
        if (_input is null)
        {
            _lastError = TryOpenInput();
            if (_lastError is not null) return _lastError;
        }
        _source.Open();
        return null;
    }

    public void Close() => _source.Close();

    public double TakePeakDbfs()
    {
        float peak = _source.TakeOutputPeak();
        return peak > 0 ? 20 * Math.Log10(peak) : double.NegativeInfinity;
    }

    public string Apply(MicrophoneConfig microphone, VoiceTrackingConfig voice)
    {
        var parts = new List<string>();
        if (microphone.OnAirLevelDb != _mic.OnAirLevelDb) { _source.LevelDb = microphone.OnAirLevelDb; parts.Add("niveau"); }
        if (!voice.SameAs(_voice)) { _source.Processing = new VoiceProcessor(voice.ToProcessorSettings()); parts.Add("traitement"); }
        bool reopen = !microphone.SameInputAs(_mic);
        _mic = microphone.Clone();
        _voice = voice.Clone();
        if (!reopen) return parts.Count == 0 ? "Micro à l'antenne : inchangé" : $"Micro à l'antenne : {string.Join(" et ", parts)} appliqué{(parts.Count > 1 ? "s" : "")} tout de suite";
        CloseInput();
        _lastError = TryOpenInput();
        if (_lastError is not null)
        {
            _log?.Invoke("Micro à l'antenne : " + _lastError);
            return $"Micro à l'antenne : impossible à chaud ({_lastError}) ; nouvel essai à la prochaine ouverture du micro";
        }
        return $"Micro à l'antenne : entrée rouverte ({Description})";
    }

    private string? TryOpenInput()
    {
        try
        {
            var input = _backend.OpenInput(_mic.ToInputSettings(_api, _bus.Format), _source);
            try { input.Start(); }
            catch
            {
                input.Dispose();
                throw;
            }
            _input = input;
            return null;
        }
        catch (Exception ex) { return ex.Message; }
    }

    private void CloseInput()
    {
        var input = _input;
        _input = null;
        try { input?.Dispose(); } catch (Exception) { }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _source.Close();
        _bus.RemoveLiveInput(_source);
        CloseInput();
    }
}

/// <summary>
/// Micro simule (demonstration, poste sans entree, horloge logicielle) : s'ouvre et se ferme comme le vrai, avec un niveau de voix factice
/// pour le vumetre ; rien ne part a l'antenne.
/// </summary>
public sealed class SimulatedLiveMicrophone : ILiveMicrophone
{
    private int _reads;

    public bool IsSimulated => true;
    public bool IsOpen { get; private set; }
    public string Description => "micro simulé";
    public MicrophoneConfig? LastApplied { get; private set; }

    public string? Open() { IsOpen = true; return null; }
    public void Close() => IsOpen = false;

    /// <summary>Niveau de parole factice, deterministe (captures) : autour de −16 dBFS, quelques syllabes plus fortes.</summary>
    public double TakePeakDbfs()
    {
        if (!IsOpen) return double.NegativeInfinity;
        int n = _reads++;
        return -16 + 5 * Math.Sin(n * 0.47) + 3 * Math.Sin(n * 1.31 + 0.6);
    }

    public string Apply(MicrophoneConfig microphone, VoiceTrackingConfig voice)
    {
        LastApplied = microphone.Clone();
        return "Micro à l'antenne : simulé sur ce poste (réglages notés)";
    }

    public void Dispose() => IsOpen = false;
}
