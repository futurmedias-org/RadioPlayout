using System.Diagnostics;
using System.IO;
using Radio.Audio;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Session de voice tracking de demonstration, sans micro ni moteur audio : les positions du precedent et du suivant,
/// la duree d'enregistrement et les niveaux (crete, gate, compression) sont simules sur une horloge Stopwatch, entre deux
/// elements ou sur un seul (precedent ou suivant null). Stop produit un plan par le vrai planificateur (rognage, segue,
/// marqueurs revises) dont le fichier est un WAV de 2 s de silence ecrit dans %TEMP% ; la reecoute et l'onde en direct
/// sont simulees elles aussi. Sert a la maquette et quand le micro reel (Radio.Audio.Recording) n'est pas disponible.
/// </summary>
public sealed class DemoVoiceTrackSession : IVoiceTrackSession, IVoiceTrackLiveWave, IVoiceTrackReplay
{
    private const int DemoFileMs = 2000;
    private readonly VoiceTrackOptions _options;
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private readonly int _previousStartMs;
    private long? _previewStartedAt;
    private long? _recordStartedAt;
    private long? _recordStoppedAt;
    private long? _nextStartedAt;
    private int? _previousPositionAtRecordStart;
    private string? _filePath;
    private VoiceTrackReplayRequest? _replay;
    private long _replayStartedAt;

    public DemoVoiceTrackSession(PlaylistEntry? previous, PlaylistEntry? next, VoiceTrackOptions? options = null)
    {
        if (previous is null && next is null) throw new ArgumentException("Un voice track se pose sur au moins un element (precedent ou suivant).", nameof(previous));
        Previous = previous;
        Next = next;
        _options = options ?? new VoiceTrackOptions();
        _previousStartMs = previous is null ? 0 : Math.Max(previous.CueInMs, previous.NextStartMs - _options.PrerollMs);
    }

    public PlaylistEntry? Previous { get; }
    public PlaylistEntry? Next { get; }
    public VoiceTrackState State { get; private set; } = VoiceTrackState.Idle;
    public event Action<VoiceTrackState>? StateChanged;

    private long NowMs => _clock.ElapsedMilliseconds;

    public void StartPreview()
    {
        if (State != VoiceTrackState.Idle) throw new InvalidOperationException("L'écoute ne peut démarrer qu'au repos.");
        if (Previous is null) return; // rien a ecouter : la prise demarre seule
        _previewStartedAt = NowMs;
        SetState(VoiceTrackState.Previewing);
    }

    public void StartRecording()
    {
        if (State is not (VoiceTrackState.Idle or VoiceTrackState.Previewing)) throw new InvalidOperationException("Un enregistrement est déjà en cours ou terminé.");
        _previousPositionAtRecordStart = PreviousPositionMs;
        _recordStartedAt = NowMs;
        SetState(VoiceTrackState.Recording);
    }

    public void StartNext()
    {
        if (State != VoiceTrackState.Recording) throw new InvalidOperationException("Le suivant ne peut être lancé que pendant l'enregistrement.");
        if (Next is null) return; // pas de suivant a lancer
        _nextStartedAt = NowMs;
        SetState(VoiceTrackState.RecordingWithNext);
    }

    public VoiceTrackPlanResult Stop()
    {
        if (_recordStartedAt is not { } start || State is not (VoiceTrackState.Recording or VoiceTrackState.RecordingWithNext))
            throw new InvalidOperationException("Aucun enregistrement en cours.");
        _recordStoppedAt = NowMs;
        int recordingMs = (int)(_recordStoppedAt.Value - start);
        int? nextOffset = _nextStartedAt is { } n ? (int)(n - start) : null;
        _filePath = WriteSilenceWav(DemoFileMs);

        // Le vrai planificateur, sur une prise de la duree reelle (150 ms de silence de tete, 250 de fin) : rognage, segue, marqueurs
        // revises et avertissements identiques a une session reelle ; seul le fichier est un silence de 2 s.
        var recording = new RecordingResult(_filePath, recordingMs, Math.Min(150, recordingMs), Math.Min(250, recordingMs), -12, AudioFormat.Studio48);
        var timeline = new VoiceTrackTimeline(_previousPositionAtRecordStart, nextOffset, recordingMs);
        var plan = VoiceTrackPlanner.Build(Previous, Next, recording, timeline, _options);
        var warnings = new List<string> { "Session de démonstration : le fichier produit est 2 s de silence." };
        warnings.AddRange(plan.Warnings);
        plan = plan with { Warnings = warnings };
        plan.VoiceTrack.Note = "démo";

        SetState(VoiceTrackState.Done);
        return plan;
    }

    public void Cancel()
    {
        if (State == VoiceTrackState.Cancelled) return;
        StopReplay();
        DeleteFile();
        _recordStoppedAt ??= NowMs;
        SetState(VoiceTrackState.Cancelled);
    }

    public void Dispose()
    {
        if (State is not (VoiceTrackState.Done or VoiceTrackState.Cancelled)) Cancel();
        StopReplay();
    }

    // ------------------------------------------------------------------
    // Lecture a 25 Hz par l'UI
    // ------------------------------------------------------------------

    public int? PreviousPositionMs
    {
        get
        {
            if (Previous is null || _previewStartedAt is not { } p0 || State is VoiceTrackState.Idle or VoiceTrackState.Done or VoiceTrackState.Cancelled) return null;
            // Le precedent fond sur PreviousFadeOutMs des que la voix commence.
            if (_recordStartedAt is { } r && NowMs - r >= _options.PreviousFadeOutMs) return null;
            int pos = _previousStartMs + (int)(NowMs - p0);
            return pos >= Previous.CueOutMs ? null : pos;
        }
    }

    public int? NextPositionMs
    {
        get
        {
            if (Next is null || _nextStartedAt is not { } n0 || State is VoiceTrackState.Done or VoiceTrackState.Cancelled) return null;
            int pos = Next.CueInMs + (int)(NowMs - n0);
            return pos >= Next.CueOutMs ? null : pos;
        }
    }

    public TimeSpan RecordingElapsed => _recordStartedAt is { } r ? TimeSpan.FromMilliseconds((_recordStoppedAt ?? NowMs) - r) : TimeSpan.Zero;

    public bool IsRecording => State is VoiceTrackState.Recording or VoiceTrackState.RecordingWithNext;

    /// <summary>Enveloppe de type parole : phrases de 2,5 s, une pause sur trois, ondulation lente et rapide.</summary>
    public double InputPeakDbfs
    {
        get
        {
            if (!IsRecording) return -60;
            double t = RecordingElapsed.TotalSeconds;
            bool pause = (int)(t / 2.5) % 3 == 2;
            if (pause) return -52 + 2 * Math.Sin(2 * Math.PI * 7 * t);
            return -18 + 8 * Math.Sin(2 * Math.PI * 0.9 * t) + 4 * Math.Sin(2 * Math.PI * 3.1 * t);
        }
    }

    public double GainReductionDb => Math.Max(0, (InputPeakDbfs + 14) * 0.6);
    public bool GateOpen => IsRecording && InputPeakDbfs > -45;

    /// <summary>Onde en direct : la crete de l'enveloppe simulee, avec le grain d'une voix (syllabes a 6 Hz).</summary>
    public float TakePeak()
    {
        if (!IsRecording) return 0f;
        double t = RecordingElapsed.TotalSeconds;
        double syllable = 0.55 + 0.45 * Math.Abs(Math.Sin(2 * Math.PI * 3 * t));
        return (float)(Math.Pow(10, InputPeakDbfs / 20) * syllable);
    }

    // ------------------------------------------------------------------
    // Reecoute simulee : positions deroulees sur l'horloge, comme si les trois players etaient chaines
    // ------------------------------------------------------------------

    public bool IsReplaying => _replay is not null && ReplayElapsedMs < ReplayTotalMs;

    private long ReplayElapsedMs => NowMs - _replayStartedAt;

    /// <summary>Duree totale de la reecoute : amorce, puis la voix, puis B jusqu'a StopAfterNextMs (ou la fin de la voix seule).</summary>
    private int ReplayTotalMs
    {
        get
        {
            if (_replay is not { } r) return 0;
            var vt = r.VoiceTrack;
            int voiceLen = Math.Max(0, vt.CueOutMs - vt.CueInMs);
            int segue = Math.Clamp((vt.Cues.SegueMs ?? vt.CueOutMs) - vt.CueInMs, 0, voiceLen);
            int lead = r.Previous is null ? 0 : Math.Max(0, r.LeadInMs);
            int afterVoice = r.Next is null ? 500 : Math.Max(voiceLen - segue, Math.Max(0, r.StopAfterNextMs)) - (voiceLen - segue);
            return lead + voiceLen + afterVoice;
        }
    }

    int? IVoiceTrackReplay.PreviousPositionMs
    {
        get
        {
            if (_replay is not { Previous: { } a } r || !IsReplaying) return null;
            var cues = r.PreviousCues ?? a.Cues;
            int segue = cues.SegueMs ?? a.CueOutMs;
            int fade = cues.FadeOutMs ?? a.FadeOutMs;
            long t = ReplayElapsedMs;
            int lead = Math.Max(0, r.LeadInMs);
            if (t > lead + fade) return null;
            int pos = segue - lead + (int)t;
            return pos >= a.CueOutMs ? null : pos;
        }
    }

    public int? VoicePositionMs
    {
        get
        {
            if (_replay is not { } r || !IsReplaying) return null;
            long t = ReplayElapsedMs - (r.Previous is null ? 0 : Math.Max(0, r.LeadInMs));
            if (t < 0) return null;
            int pos = r.VoiceTrack.CueInMs + (int)t;
            return pos >= r.VoiceTrack.CueOutMs ? null : pos;
        }
    }

    int? IVoiceTrackReplay.NextPositionMs
    {
        get
        {
            if (_replay is not { Next: { } b } r || !IsReplaying) return null;
            var vt = r.VoiceTrack;
            int segue = Math.Clamp((vt.Cues.SegueMs ?? vt.CueOutMs) - vt.CueInMs, 0, Math.Max(0, vt.CueOutMs - vt.CueInMs));
            long t = ReplayElapsedMs - (r.Previous is null ? 0 : Math.Max(0, r.LeadInMs)) - segue;
            if (t < 0) return null;
            int pos = b.CueInMs + (int)t;
            return pos >= b.CueOutMs ? null : pos;
        }
    }

    public void PlayResult(VoiceTrackReplayRequest request)
    {
        ArgumentNullException.ThrowIfNull(request);
        _replay = request;
        _replayStartedAt = NowMs;
    }

    public void StopReplay() => _replay = null;

    // ------------------------------------------------------------------

    private void SetState(VoiceTrackState s)
    {
        State = s;
        StateChanged?.Invoke(s);
    }

    private void DeleteFile()
    {
        if (_filePath is null) return;
        try { if (File.Exists(_filePath)) File.Delete(_filePath); }
        catch (IOException) { /* fichier deja ouvert par un player : le nettoyage de %TEMP% s'en chargera */ }
        catch (UnauthorizedAccessException) { }
        _filePath = null;
    }

    /// <summary>WAV PCM 16 bits, 48 kHz stereo, silence, dans %TEMP%. Ecrit a la main : aucune dependance NAudio ici.</summary>
    public static string WriteSilenceWav(int durationMs)
    {
        var fmt = AudioFormat.Studio48;
        const short bits = 16;
        short blockAlign = (short)(fmt.Channels * bits / 8);
        int frames = (int)fmt.FramesFromDuration(TimeSpan.FromMilliseconds(durationMs));
        int dataBytes = frames * blockAlign;
        string path = Path.Combine(Path.GetTempPath(), $"radio-vt-demo-{Guid.NewGuid():N}.wav");
        using var fs = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
        using var w = new BinaryWriter(fs);
        w.Write("RIFF"u8);
        w.Write(36 + dataBytes);
        w.Write("WAVE"u8);
        w.Write("fmt "u8);
        w.Write(16);
        w.Write((short)1);
        w.Write((short)fmt.Channels);
        w.Write(fmt.SampleRate);
        w.Write(fmt.SampleRate * blockAlign);
        w.Write(blockAlign);
        w.Write(bits);
        w.Write("data"u8);
        w.Write(dataBytes);
        w.Write(new byte[dataBytes]);
        return path;
    }
}
