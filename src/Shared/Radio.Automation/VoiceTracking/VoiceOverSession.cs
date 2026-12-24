using System.Runtime.ExceptionServices;
using Radio.Audio.Fades;
using Radio.Contracts;

namespace Radio.Automation.VoiceTracking;

/// <summary>
/// Prise d'une voix posee PENDANT un element (complement ADR-0014 du 2026-10-01) : ecoute de l'hote depuis la position choisie, prise (l'hote
/// baisse au casque comme il baissera a l'antenne), arret => plan (<see cref="VoiceOverlayPlanner"/>). Consommee par la fenetre « voice
/// track pendant » du poste.
/// </summary>
public interface IVoiceOverSession : IDisposable
{
    PlaylistEntry Host { get; }
    VoiceTrackState State { get; }
    event Action<VoiceTrackState>? StateChanged;

    /// <summary>L'hote joue au casque depuis <paramref name="fromFileMs"/> (ms dans son fichier). Au repos seulement.</summary>
    void StartPreview(int fromFileMs);
    /// <summary>Arrete l'ecoute et revient au repos.</summary>
    void StopPreview();
    /// <summary>Ouvre le micro ; si l'hote joue, sa position est retenue (decalage de la voix) et il descend selon le reglage.</summary>
    void StartRecording(VoiceOverlaySound sound);
    /// <summary>Arrete tout, finalise le fichier et construit le plan ; sans ecoute, la voix part a <paramref name="fallbackOffsetMs"/>.</summary>
    VoiceOverlayPlanResult Stop(int fallbackOffsetMs, VoiceOverlaySound sound);
    void Cancel();

    int? HostPositionMs { get; }
    TimeSpan RecordingElapsed { get; }
    double InputPeakDbfs { get; }
    double GainReductionDb { get; }
    bool GateOpen { get; }
}

/// <summary>
/// Session reelle de voix posee : l'audio du studio (<see cref="IVoiceTrackAudio"/>, l'hote joue comme un « precedent » sur le bus d'ecoute)
/// et son enregistreur ; la baisse a l'ecoute passe par <see cref="IVoiceMonitorDuck"/> quand l'audio la sait. Machine a etats Idle →
/// Previewing → Recording → Done (ou Cancelled), thread-safe par verrou ; <see cref="StateChanged"/> est leve hors verrou. L'objet audio
/// appartient a l'appelant.
/// </summary>
public sealed class VoiceOverSession : IVoiceOverSession
{
    private static readonly TimeSpan StopFade = TimeSpan.FromMilliseconds(300);

    private readonly object _gate = new();
    private readonly IVoiceTrackAudio _audio;
    private readonly string _recordingFilePath;
    private readonly VoiceTrackOptions _options;
    private VoiceTrackState _state = VoiceTrackState.Idle;
    private int? _hostPositionAtRecordStartMs;
    private TimeSpan _finalElapsed;

    public VoiceOverSession(PlaylistEntry host, IVoiceTrackAudio audio, string recordingFilePath, VoiceTrackOptions? options = null)
    {
        Host = host ?? throw new ArgumentNullException(nameof(host));
        _audio = audio ?? throw new ArgumentNullException(nameof(audio));
        if (string.IsNullOrWhiteSpace(recordingFilePath)) throw new ArgumentException("Chemin du fichier d'enregistrement requis.", nameof(recordingFilePath));
        _recordingFilePath = recordingFilePath;
        _options = options ?? new VoiceTrackOptions();
    }

    public PlaylistEntry Host { get; }
    /// <summary>Audio du studio (le poste y retrouve la reecoute et l'onde en direct).</summary>
    public IVoiceTrackAudio Audio => _audio;
    public event Action<VoiceTrackState>? StateChanged;

    public VoiceTrackState State
    {
        get { lock (_gate) return _state; }
    }

    /// <summary>Position de l'hote (ms fichier) au debut de la prise ; null s'il n'etait pas ecoute.</summary>
    public int? HostPositionAtRecordStartMs
    {
        get { lock (_gate) return _hostPositionAtRecordStartMs; }
    }

    public void StartPreview(int fromFileMs)
    {
        VoiceTrackState? changed;
        lock (_gate)
        {
            if (_state != VoiceTrackState.Idle) return;
            int from = Math.Clamp(fromFileMs, Host.CueInMs, Math.Max(Host.CueInMs, Host.CueOutMs - 1));
            _audio.PlayPrevious(Host, from);
            changed = Transition(VoiceTrackState.Previewing);
        }
        Raise(changed);
    }

    public void StopPreview()
    {
        VoiceTrackState? changed;
        lock (_gate)
        {
            if (_state != VoiceTrackState.Previewing) return;
            _audio.StopAll(StopFade);
            changed = Transition(VoiceTrackState.Idle);
        }
        Raise(changed);
    }

    public void StartRecording(VoiceOverlaySound sound)
    {
        ArgumentNullException.ThrowIfNull(sound);
        VoiceTrackState? changed;
        lock (_gate)
        {
            if (_state is not (VoiceTrackState.Idle or VoiceTrackState.Previewing)) return;
            bool hostPlaying = _state == VoiceTrackState.Previewing;
            _hostPositionAtRecordStartMs = hostPlaying ? _audio.PreviousPositionMs : null;
            _audio.Recorder.Start(_recordingFilePath);
            // A l'ecoute comme a l'antenne : l'hote descend sous la voix des que le micro s'ouvre.
            if (hostPlaying && _audio is IVoiceMonitorDuck duck && sound.DuckDb < -0.05)
                duck.DuckPrevious(FadeShapes.DbToLinear((float)VoiceOverlayRules.ClampDuck(sound.DuckDb)), VoiceOverlayRules.ClampFade(sound.DuckDownMs));
            changed = Transition(VoiceTrackState.Recording);
        }
        Raise(changed);
    }

    public VoiceOverlayPlanResult Stop(int fallbackOffsetMs, VoiceOverlaySound sound)
    {
        ArgumentNullException.ThrowIfNull(sound);
        VoiceTrackState? changed;
        VoiceOverlayPlanResult? plan = null;
        ExceptionDispatchInfo? failure = null;
        lock (_gate)
        {
            if (_state != VoiceTrackState.Recording)
                throw new InvalidOperationException(_state == VoiceTrackState.Cancelled ? "la session a été annulée" : "rien n'a été enregistré");
            RecordingResult? recording = null;
            try { recording = _audio.Recorder.Stop(); }
            catch (Exception ex) { failure = ExceptionDispatchInfo.Capture(ex); }
            if (recording is null)
            {
                Abandon(discardRecording: true);
                changed = Transition(VoiceTrackState.Cancelled);
            }
            else
            {
                _finalElapsed = TimeSpan.FromMilliseconds(Math.Max(0, recording.DurationMs));
                _audio.StopAll(StopFade);
                plan = VoiceOverlayPlanner.Build(Host, recording, _hostPositionAtRecordStartMs, fallbackOffsetMs, sound, _options);
                changed = Transition(VoiceTrackState.Done);
            }
        }
        Raise(changed);
        failure?.Throw();
        return plan!;
    }

    public void Cancel()
    {
        VoiceTrackState? changed;
        lock (_gate)
        {
            if (_state is VoiceTrackState.Done or VoiceTrackState.Cancelled) return;
            Abandon(discardRecording: _state == VoiceTrackState.Recording || _audio.Recorder.IsRecording);
            changed = Transition(VoiceTrackState.Cancelled);
        }
        Raise(changed);
    }

    public int? HostPositionMs => _audio.PreviousPositionMs;

    public TimeSpan RecordingElapsed
    {
        get
        {
            var rec = _audio.Recorder;
            if (rec.IsRecording) return rec.Elapsed;
            lock (_gate) return _finalElapsed;
        }
    }

    public double InputPeakDbfs => _audio.Recorder.InputPeakDbfs;
    public double GainReductionDb => _audio.Recorder.GainReductionDb;
    public bool GateOpen => _audio.Recorder.GateOpen;

    public void Dispose()
    {
        if (State is VoiceTrackState.Done or VoiceTrackState.Cancelled or VoiceTrackState.Idle) return;
        Cancel();
    }

    // Sous verrou : arrete l'enregistreur et supprime la prise si elle est a jeter ; coupe toujours le bus d'ecoute. Ne leve jamais.
    private void Abandon(bool discardRecording)
    {
        if (discardRecording)
        {
            try
            {
                _finalElapsed = _audio.Recorder.Elapsed;
                if (_audio.Recorder.IsRecording) _audio.Recorder.Stop();
            }
            catch (Exception) { /* l'enregistreur peut avoir deja echoue */ }
            try { if (File.Exists(_recordingFilePath)) File.Delete(_recordingFilePath); }
            catch (Exception) { /* fichier verrouille ou deja supprime */ }
        }
        _audio.StopAll(StopFade);
    }

    private VoiceTrackState Transition(VoiceTrackState next)
    {
        _state = next;
        return next;
    }

    private void Raise(VoiceTrackState? state)
    {
        if (state is { } s) StateChanged?.Invoke(s);
    }
}
