using System.Runtime.ExceptionServices;

namespace Radio.Automation.VoiceTracking;

/// <summary>
/// Session de voice tracking entre deux elements, ou sur un seul : machine a etats pilotee par l'operateur, qui commande le bus
/// d'ecoute et l'enregistreur via <see cref="IVoiceTrackAudio"/> et memorise la chronologie (position du precedent au debut de la
/// voix, offset du lancement du suivant) pour construire le plan avec <see cref="VoiceTrackPlanner"/>. Sans precedent, StartPreview
/// est ignore (la prise demarre seule) ; sans suivant, StartNext est ignore (la voix s'arrete au STOP).
/// Thread-safe par verrou simple ; <see cref="StateChanged"/> est leve hors verrou. L'objet audio appartient a l'appelant.
/// </summary>
public sealed class VoiceTrackSession : IVoiceTrackSession
{
    private static readonly TimeSpan StopFade = TimeSpan.FromMilliseconds(300);

    private readonly object _gate = new();
    private readonly IVoiceTrackAudio _audio;
    private readonly string _recordingFilePath;
    private readonly VoiceTrackOptions _options;
    private readonly IClock _clock;

    private VoiceTrackState _state = VoiceTrackState.Idle;
    private int? _previousPositionAtRecordStartMs;
    private int? _nextStartOffsetMs;
    private DateTime _recordStartUtc;
    private TimeSpan _finalElapsed;
    private VoiceTrackPlanResult? _plan;

    public VoiceTrackSession(PlaylistEntry? previous, PlaylistEntry? next, IVoiceTrackAudio audio, string recordingFilePath, VoiceTrackOptions? options = null, IClock? clock = null)
    {
        if (previous is null && next is null) throw new ArgumentException("Un voice track se pose sur au moins un élément (précédent ou suivant).", nameof(previous));
        Previous = previous;
        Next = next;
        _audio = audio ?? throw new ArgumentNullException(nameof(audio));
        if (string.IsNullOrWhiteSpace(recordingFilePath)) throw new ArgumentException("Chemin du fichier d'enregistrement requis.", nameof(recordingFilePath));
        _recordingFilePath = recordingFilePath;
        _options = options ?? new VoiceTrackOptions();
        _clock = clock ?? SystemClock.Instance;
    }

    public PlaylistEntry? Previous { get; }
    public PlaylistEntry? Next { get; }

    /// <summary>Bus d'ecoute et enregistreur de la session : le client y retrouve ses capacites studio (crêtes en direct, reecoute du resultat).</summary>
    public IVoiceTrackAudio Audio => _audio;

    public VoiceTrackState State
    {
        get { lock (_gate) return _state; }
    }

    public event Action<VoiceTrackState>? StateChanged;

    /// <summary>Position (ms dans le precedent) au moment ou l'enregistrement a demarre ; null si le precedent n'etait pas joue.</summary>
    public int? PreviousPositionAtRecordStartMs
    {
        get { lock (_gate) return _previousPositionAtRecordStartMs; }
    }

    /// <summary>Offset (ms depuis le debut de l'enregistrement) du lancement du suivant ; null s'il n'a pas ete lance.</summary>
    public int? NextStartOffsetInRecordingMs
    {
        get { lock (_gate) return _nextStartOffsetMs; }
    }

    /// <summary>Plan construit par <see cref="Stop"/>, null tant que la session n'est pas terminee.</summary>
    public VoiceTrackPlanResult? Plan
    {
        get { lock (_gate) return _plan; }
    }

    public void StartPreview()
    {
        VoiceTrackState? changed;
        lock (_gate)
        {
            if (_state != VoiceTrackState.Idle || Previous is null) return;
            int start = Math.Max(Previous.CueInMs, Previous.NextStartMs - Math.Max(0, _options.PrerollMs));
            _audio.PlayPrevious(Previous, start);
            changed = Transition(VoiceTrackState.Previewing);
        }
        Raise(changed);
    }

    public void StartRecording()
    {
        VoiceTrackState? changed;
        lock (_gate)
        {
            switch (_state)
            {
                case VoiceTrackState.Idle:
                    _previousPositionAtRecordStartMs = null;
                    break;
                case VoiceTrackState.Previewing:
                    _previousPositionAtRecordStartMs = _audio.PreviousPositionMs;
                    break;
                default:
                    return;
            }
            _audio.Recorder.Start(_recordingFilePath);
            _recordStartUtc = _clock.UtcNow;
            changed = Transition(VoiceTrackState.Recording);
        }
        Raise(changed);
    }

    public void StartNext()
    {
        VoiceTrackState? changed;
        lock (_gate)
        {
            if (_state != VoiceTrackState.Recording || Next is null) return;
            _nextStartOffsetMs = ElapsedSinceRecordStartMs();
            _audio.PlayNext(Next);
            changed = Transition(VoiceTrackState.RecordingWithNext);
        }
        Raise(changed);
    }

    public VoiceTrackPlanResult Stop()
    {
        VoiceTrackState? changed;
        VoiceTrackPlanResult? plan = null;
        ExceptionDispatchInfo? failure = null;
        lock (_gate)
        {
            switch (_state)
            {
                case VoiceTrackState.Recording:
                case VoiceTrackState.RecordingWithNext:
                    break;
                case VoiceTrackState.Done when _plan is not null:
                    return _plan;
                case VoiceTrackState.Cancelled:
                    throw new InvalidOperationException("la session a été annulée");
                default:
                    throw new InvalidOperationException("rien n'a été enregistré");
            }

            RecordingResult? recording = null;
            try
            {
                recording = _audio.Recorder.Stop();
            }
            catch (Exception ex)
            {
                // Le fichier n'a pas pu etre finalise (disque plein, peripherique perdu...) : la prise est perdue. On ne laisse
                // pas la session en Recording avec le bus d'ecoute qui tourne : nettoyage comme un Cancel, puis l'erreur remonte a l'UI.
                failure = ExceptionDispatchInfo.Capture(ex);
            }

            if (recording is null)
            {
                Abandon(discardRecording: true);
                changed = Transition(VoiceTrackState.Cancelled);
            }
            else
            {
                _finalElapsed = TimeSpan.FromMilliseconds(Math.Max(0, recording.DurationMs));
                _audio.StopAll(StopFade);

                var timeline = new VoiceTrackTimeline(_previousPositionAtRecordStartMs, _nextStartOffsetMs, recording.DurationMs);
                plan = VoiceTrackPlanner.Build(Previous, Next, recording, timeline, _options);
                _plan = plan;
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

            bool wasRecording = _state is VoiceTrackState.Recording or VoiceTrackState.RecordingWithNext;
            Abandon(discardRecording: wasRecording || _audio.Recorder.IsRecording);
            changed = Transition(VoiceTrackState.Cancelled);
        }
        Raise(changed);
    }

    // Lecture a 25 Hz par l'UI : deleguee au bus d'ecoute et a l'enregistreur.
    public int? PreviousPositionMs => _audio.PreviousPositionMs;
    public int? NextPositionMs => _audio.NextPositionMs;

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

    /// <summary>Abandonne une session encore active (l'objet audio n'est pas libere : il appartient a l'appelant).</summary>
    public void Dispose()
    {
        if (State is VoiceTrackState.Done or VoiceTrackState.Cancelled or VoiceTrackState.Idle) return;
        Cancel();
    }

    // Sous verrou : si une prise est a jeter, arrete l'enregistreur (s'il tourne encore) et supprime le fichier ; coupe le bus
    // d'ecoute dans tous les cas. Ne leve jamais pour l'enregistreur ou le fichier (ils peuvent avoir deja echoue).
    // Le fichier n'est touche que si une prise a ete lancee : on ne supprime pas ce qu'on n'a pas cree.
    private void Abandon(bool discardRecording)
    {
        if (discardRecording)
        {
            try
            {
                _finalElapsed = _audio.Recorder.Elapsed;
                if (_audio.Recorder.IsRecording) _audio.Recorder.Stop();
            }
            catch (Exception) { /* l'enregistreur peut avoir deja echoue : on supprime quand meme */ }
            try { if (File.Exists(_recordingFilePath)) File.Delete(_recordingFilePath); }
            catch (Exception) { /* fichier verrouille ou deja supprime : sans consequence pour l'operateur */ }
        }
        _audio.StopAll(StopFade);
    }

    // Sous verrou.
    private int ElapsedSinceRecordStartMs()
    {
        double ms = (_clock.UtcNow - _recordStartUtc).TotalMilliseconds;
        if (ms <= 0) ms = _audio.Recorder.Elapsed.TotalMilliseconds; // horloge non avancee : on se rabat sur l'enregistreur
        return (int)Math.Clamp(ms, 0, int.MaxValue);
    }

    // Sous verrou : change l'etat et retourne le nouvel etat a notifier.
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
