using Radio.Audio;
using Radio.Contracts;

namespace Radio.Automation.VoiceTracking;

/// <summary>Resultat d'un enregistrement termine (fichier WAV finalise, pret a etre lu par le moteur).</summary>
public sealed record RecordingResult(string FilePath, int DurationMs, int LeadingSilenceMs, int TrailingSilenceMs, double PeakDbfs, AudioFormat Format);

/// <summary>
/// Enregistreur de voix : entree audio -> gate + compression legere -> fichier WAV. Implementation dans
/// Radio.Audio.Recording (VoiceRecorder) ; bouchon dans les tests. Les proprietes de niveau sont lues a 25 Hz par l'UI.
/// </summary>
public interface IVoiceRecorder : IDisposable
{
    bool IsRecording { get; }
    TimeSpan Elapsed { get; }
    /// <summary>Crete instantanee de l'entree en dBFS (-inf = silence).</summary>
    double InputPeakDbfs { get; }
    double GainReductionDb { get; }
    bool GateOpen { get; }
    void Start(string filePath);
    /// <summary>Arrete et finalise le fichier. Leve si rien n'est en cours.</summary>
    RecordingResult Stop();
}

/// <summary>
/// Ce que la session de voice tracking commande au moteur audio : lecture de la fin du precedent et du debut du suivant
/// sur le bus d'ecoute du studio (jamais l'antenne), enregistreur. Implementation reelle cote client (players + micro),
/// bouchon dans les tests de la session.
/// </summary>
public interface IVoiceTrackAudio : IDisposable
{
    /// <summary>Joue l'element precedent a partir de startMs (ms dans le fichier) sur le bus d'ecoute.</summary>
    void PlayPrevious(PlaylistEntry previous, int startMs);
    /// <summary>Joue l'element suivant depuis son cue-in sur le bus d'ecoute.</summary>
    void PlayNext(PlaylistEntry next);
    void StopAll(TimeSpan fade);
    /// <summary>Position courante dans le fichier precedent (ms), null si arrete ou termine.</summary>
    int? PreviousPositionMs { get; }
    int? NextPositionMs { get; }
    IVoiceRecorder Recorder { get; }
}

/// <summary>
/// Baisse de l'ecoute pendant une prise (complement ADR-0014 du 2026-10-01) : l'animateur entend au casque ce qui passera a l'antenne. Capacite
/// facultative de l'audio du studio (VoiceTrackAudio) ; une session sur un audio qui ne l'a pas reste sans baisse a l'ecoute.
/// </summary>
public interface IVoiceMonitorDuck
{
    /// <summary>Ce qui joue au casque (fin du precedent, ou element sous une voix posee) descend a <paramref name="gainLinear"/> en <paramref name="rampMs"/>.</summary>
    void DuckPrevious(float gainLinear, int rampMs);
    /// <summary>Gain de depart du prochain suivant lance sous la voix (1 = son niveau).</summary>
    void SetNextStartGain(float gainLinear);
}

public enum VoiceTrackState
{
    Idle = 0,
    /// <summary>La fin du precedent joue sur le bus d'ecoute, rien n'est enregistre.</summary>
    Previewing = 1,
    Recording = 2,
    /// <summary>Le suivant a ete lance pendant l'enregistrement (talk-over sur l'intro).</summary>
    RecordingWithNext = 3,
    Done = 4,
    Cancelled = 5,
}

/// <summary>Chronologie mesuree pendant la session, en ms. PreviousPositionAtRecordStartMs null = le precedent etait deja termine (ou pas joue).</summary>
public sealed record VoiceTrackTimeline(int? PreviousPositionAtRecordStartMs, int? NextStartOffsetInRecordingMs, int RecordingDurationMs);

/// <summary>
/// Resultat pret a inserer dans la playlist ou le log : l'element VT (Kind Voicetrack, marqueurs poses : cue-in / cue-out
/// = rognage des silences, segue = instant ou le suivant demarre) et les marqueurs revises du precedent (son segue
/// avance a l'instant ou la voix a commence). PreviousCues est null quand la prise n'a pas de precedent (voix « avant B ») :
/// aucun element n'est alors retouche a l'insertion. Warnings : ce que l'operateur doit savoir (VT tres long, suivant lance
/// tres tard, etc.), jamais bloquant.
/// </summary>
public sealed record VoiceTrackPlanResult(PlaylistEntry VoiceTrack, CuePointsDto? PreviousCues, VoiceTrackTimeline Timeline, IReadOnlyList<string> Warnings)
{
    /// <summary>La prise couvre la fin d'un precedent : ses marqueurs (PreviousCues) sont appliques a l'insertion.</summary>
    public bool HasPrevious => PreviousCues is not null;
}

public sealed record VoiceTrackOptions(
    /// <summary>Combien de la fin du precedent on ecoute avant son segue.</summary>
    int PrerollMs = 8000,
    /// <summary>Marge gardee avant la voix au rognage du debut.</summary>
    int HeadroomMs = 150,
    /// <summary>Marge gardee apres la voix au rognage de la fin.</summary>
    int TailMs = 250,
    /// <summary>Au-dela, avertissement « voice track long ».</summary>
    int LongTrackWarningMs = 45_000,
    /// <summary>Fondu du precedent quand la voix couvre sa fin.</summary>
    int PreviousFadeOutMs = 2000);

/// <summary>
/// Session de voice tracking entre deux elements, ou sur un seul (Previous null = voix « avant B », Next null = voix « apres A »).
/// Machine a etats pilotee par l'operateur (boutons / raccourcis) : StartPreview (ecoute de la fin du precedent, ignore sans
/// precedent) -> StartRecording -> [StartNext, ignore sans suivant] -> Stop => plan. Implementee dans
/// Radio.Automation.VoiceTracking.VoiceTrackSession ; consommee par le ViewModel du client.
/// </summary>
public interface IVoiceTrackSession : IDisposable
{
    /// <summary>Element dont la voix couvre la fin ; null quand la prise se pose seulement avant le suivant.</summary>
    PlaylistEntry? Previous { get; }
    /// <summary>Element lance sous la voix ; null quand la prise se pose seulement apres le precedent.</summary>
    PlaylistEntry? Next { get; }
    VoiceTrackState State { get; }
    event Action<VoiceTrackState>? StateChanged;

    void StartPreview();
    void StartRecording();
    void StartNext();
    /// <summary>Arrete tout, finalise l'enregistrement et construit le plan. Etat Done.</summary>
    VoiceTrackPlanResult Stop();
    /// <summary>Abandonne : arrete tout, supprime le fichier en cours s'il existe. Etat Cancelled.</summary>
    void Cancel();

    // Lecture a 25 Hz par l'UI
    int? PreviousPositionMs { get; }
    int? NextPositionMs { get; }
    TimeSpan RecordingElapsed { get; }
    double InputPeakDbfs { get; }
    double GainReductionDb { get; }
    bool GateOpen { get; }
}
