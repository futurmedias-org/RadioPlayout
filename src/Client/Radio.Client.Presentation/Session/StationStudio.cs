using Radio.Audio;
using Radio.Audio.Recording;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;

namespace Radio.Client.Presentation.Session;

/// <summary>
/// Outils d'ecoute et de prise des editeurs du poste (cue, mix, voice track), sur le bus PFL : jamais a l'antenne. Meme assemblage que la
/// racine de composition de l'ancien client Windows (App.ShowMain) : auditionneur de cue partage, auditionneur de mix cree a la demande, micro du voice
/// tracking ouvert a la premiere prise ; sans micro (poste sans entree, horloge logicielle, tests) les sessions de demonstration prennent le
/// relais (<see cref="DemoVoiceTrackSession"/>, <see cref="DemoVoiceOverSession"/>) et <see cref="LastSessionSimulated"/> le dit.
/// </summary>
public sealed class StationStudio : IDisposable
{
    private readonly StationAudio? _audio;
    private readonly IAudioInputBackend? _microphone;
    private readonly ClientConfig? _config;
    private readonly string _takesDir;
    private readonly Action<string>? _log;
    private MixAuditioner? _mix;
    private ListenedMixAudition? _listenedMix;
    private VoiceTrackAudio? _voiceAudio;
    private readonly IMixAudition? _fixedMix;
    private readonly Func<PlaylistEntry?, PlaylistEntry?, IVoiceTrackSession>? _fixedVoiceTrack;
    private readonly Func<PlaylistEntry, IVoiceOverSession>? _fixedVoiceOver;

    private StationStudio(ICueAudition cue, ICueAudition pfl, ListenVolumes listen, StationAudio? audio, IAudioInputBackend? microphone, ClientConfig? config, string takesDir, Action<string>? log)
    {
        CueAudition = cue;
        PflAudition = pfl;
        Listen = listen;
        _audio = audio;
        _microphone = microphone;
        _config = config;
        _takesDir = takesDir;
        _log = log;
    }

    /// <summary>Outils fournis tels quels (tests, poste sans audio).</summary>
    public StationStudio(ICueAudition cue, IMixAudition mix, Func<PlaylistEntry?, PlaylistEntry?, IVoiceTrackSession> voiceTracks, Func<PlaylistEntry, IVoiceOverSession> voiceOvers)
        : this(cue, cue, new ListenVolumes(), null, null, null, Path.GetTempPath(), null)
    {
        _fixedMix = mix;
        _fixedVoiceTrack = voiceTracks;
        _fixedVoiceOver = voiceOvers;
    }

    /// <summary>
    /// Outils du poste sur son moteur audio : <paramref name="microphone"/> = pilote d'entree (WASAPI sous Windows, Core Audio sous macOS),
    /// null = prises simulees ;
    /// <paramref name="config"/> = entree et traitement du micro, dossier des prises (client.json, partage avec l'ancien client Windows).
    /// </summary>
    public static StationStudio For(StationAudio audio, string dataDir, IAudioInputBackend? microphone = null, ClientConfig? config = null, Action<string>? log = null)
    {
        string takes = string.IsNullOrWhiteSpace(config?.VoiceTracking.TakesDirectory) ? Path.Combine(dataDir, "vt") : config!.VoiceTracking.TakesDirectory!;
        return new StationStudio(audio.CueAudition, audio.PflAudition, audio.Listen, audio, microphone, config, takes, log);
    }

    /// <summary>Pre-ecoute de l'editeur de cue (bus casque, volume du cue).</summary>
    public ICueAudition CueAudition { get; }

    /// <summary>Le meme auditionneur pour les autres ecoutes au casque (piges, voix enregistrees), au volume de la PFL.</summary>
    public ICueAudition PflAudition { get; }

    /// <summary>Volumes d'ecoute du bus casque.</summary>
    public ListenVolumes Listen { get; }

    /// <summary>Un micro reel est branche : les prises enregistrent vraiment (sinon elles sont simulees).</summary>
    public bool HasMicrophone => _microphone is not null || _fixedVoiceTrack is not null;

    /// <summary>La derniere session ouverte est une session de demonstration (aucun micro utilisable) : l'ecran l'ecrit.</summary>
    public bool LastSessionSimulated { get; private set; }

    /// <summary>Ecoute des transitions de l'editeur de mix (deux players sur le bus PFL, arret automatique 15 s apres le depart du suivant).</summary>
    public IMixAudition MixAudition()
    {
        if (_fixedMix is not null) return _fixedMix;
        _mix ??= new MixAuditioner(_audio!.Engine, _audio.PflBus);
        return _listenedMix ??= new ListenedMixAudition(_mix, Listen);
    }

    /// <summary>Session de voice tracking entre deux elements (ou sur un seul) : micro reel si possible, sinon demonstration.</summary>
    public IVoiceTrackSession VoiceTrackSession(PlaylistEntry? previous, PlaylistEntry? next)
    {
        if (_fixedVoiceTrack is not null) return _fixedVoiceTrack(previous, next);
        if (VoiceAudio() is { } audio)
        {
            try
            {
                var s = new VoiceTrackSession(previous, next, audio, TakeFile());
                LastSessionSimulated = false;
                return s;
            }
            catch (Exception ex) { _log?.Invoke("Voice track : session de demonstration (" + ex.Message + ")"); }
        }
        LastSessionSimulated = true;
        return new DemoVoiceTrackSession(previous, next);
    }

    /// <summary>Session de voix posee pendant un element : micro reel si possible, sinon demonstration.</summary>
    public IVoiceOverSession VoiceOverSession(PlaylistEntry host)
    {
        if (_fixedVoiceOver is not null) return _fixedVoiceOver(host);
        if (VoiceAudio() is { } audio)
        {
            try
            {
                var s = new VoiceOverSession(host, audio, TakeFile());
                LastSessionSimulated = false;
                return s;
            }
            catch (Exception ex) { _log?.Invoke("Voix posée : session de demonstration (" + ex.Message + ")"); }
        }
        LastSessionSimulated = true;
        return new DemoVoiceOverSession(host);
    }

    private bool _voiceSettingsStale;

    /// <summary>
    /// Micro ou traitement de la voix changes dans Parametres : la prochaine session de voice tracking rouvre l'entree avec les nouveaux
    /// reglages (la prise en cours, s'il y en a une, garde les siens).
    /// </summary>
    public void VoiceSettingsChanged() => _voiceSettingsStale = true;

    private VoiceTrackAudio? VoiceAudio()
    {
        if (_voiceSettingsStale && _voiceAudio is not null)
        {
            try { _voiceAudio.Dispose(); } catch (Exception) { }
            _voiceAudio = null;
        }
        _voiceSettingsStale = false;
        if (_voiceAudio is not null) return _voiceAudio;
        if (_microphone is null || _audio is null) return null;
        try
        {
            var mic = _config?.Microphone ?? new MicrophoneConfig();
            // Micro en partage sur le pilote du systeme : WASAPI sous Windows, Core Audio sous macOS ; canal choisi (le meme qu'a l'antenne).
            var settings = mic.ToInputSettings(AudioApiPolicy.Default, _audio.Engine.Format);
            _voiceAudio = new VoiceTrackAudio(_audio.Engine, _audio.PflBus, _microphone, settings, _config?.VoiceTracking.ToProcessorSettings(), beforeListen: Listen.BeginNeutral);
        }
        catch (Exception ex) { _log?.Invoke("Micro indisponible : " + ex.Message); }
        return _voiceAudio;
    }

    private string TakeFile()
    {
        Directory.CreateDirectory(_takesDir);
        return Path.Combine(_takesDir, $"prise-{DateTime.Now:yyyyMMdd-HHmmss}.wav");
    }

    public void Dispose()
    {
        try { _voiceAudio?.Dispose(); } catch (Exception) { }
        try { _mix?.Dispose(); } catch (Exception) { }
        _voiceAudio = null;
        _mix = null;
        _listenedMix = null;
    }
}
