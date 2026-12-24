using Radio.Audio;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Contracts;

namespace Radio.Tests.Automation.VoiceTracking;

/// <summary>Enregistreur bouchonne : cree un fichier vide au Start, mesure l'ecoule sur l'horloge manuelle, retourne un resultat configurable.</summary>
public sealed class FakeVoiceRecorder : IVoiceRecorder
{
    private readonly ManualClock _clock;
    private DateTime _startedUtc;

    public FakeVoiceRecorder(ManualClock clock) => _clock = clock;

    public string? StartedPath { get; private set; }
    public int StopCount { get; private set; }
    public int LeadingSilenceMs { get; set; }
    public int TrailingSilenceMs { get; set; }
    /// <summary>Si renseigne, remplace la duree mesuree sur l'horloge.</summary>
    public int? ForcedDurationMs { get; set; }
    /// <summary>Si renseigne, Stop() leve cette exception (finalisation du fichier impossible) et l'enregistreur s'arrete.</summary>
    public Exception? ThrowOnStop { get; set; }

    public bool IsRecording { get; private set; }
    public TimeSpan Elapsed => IsRecording ? _clock.UtcNow - _startedUtc : TimeSpan.Zero;
    public double InputPeakDbfs { get; set; } = -20;
    public double GainReductionDb { get; set; } = 1.5;
    public bool GateOpen { get; set; } = true;

    public void Start(string filePath)
    {
        if (IsRecording) throw new InvalidOperationException("deja en cours");
        StartedPath = filePath;
        File.WriteAllBytes(filePath, Array.Empty<byte>());
        _startedUtc = _clock.UtcNow;
        IsRecording = true;
    }

    public RecordingResult Stop()
    {
        if (!IsRecording) throw new InvalidOperationException("rien en cours");
        int duration = ForcedDurationMs ?? (int)Elapsed.TotalMilliseconds;
        IsRecording = false;
        StopCount++;
        if (ThrowOnStop is { } ex) throw ex;
        return new RecordingResult(StartedPath!, duration, LeadingSilenceMs, TrailingSilenceMs, -6, AudioFormat.Studio48);
    }

    public void Dispose() { }
}

/// <summary>Bus d'ecoute bouchonne : enregistre les appels, positions pilotees par le test.</summary>
public sealed class FakeVoiceTrackAudio : IVoiceTrackAudio
{
    public FakeVoiceTrackAudio(ManualClock clock) => Fake = new FakeVoiceRecorder(clock);

    public FakeVoiceRecorder Fake { get; }
    public readonly List<string> Calls = new();
    public PlaylistEntry? PreviousPlayed { get; private set; }
    public int? PreviousStartMs { get; private set; }
    public PlaylistEntry? NextPlayed { get; private set; }
    public TimeSpan? LastStopFade { get; private set; }

    public int? PreviousPositionMs { get; set; }
    public int? NextPositionMs { get; set; }
    public IVoiceRecorder Recorder => Fake;

    public void PlayPrevious(PlaylistEntry previous, int startMs)
    {
        Calls.Add($"PlayPrevious({startMs})");
        PreviousPlayed = previous;
        PreviousStartMs = startMs;
        PreviousPositionMs = startMs;
    }

    public void PlayNext(PlaylistEntry next)
    {
        Calls.Add("PlayNext");
        NextPlayed = next;
        NextPositionMs = next.CueInMs;
    }

    public void StopAll(TimeSpan fade)
    {
        Calls.Add("StopAll");
        LastStopFade = fade;
        PreviousPositionMs = null;
        NextPositionMs = null;
    }

    public void Dispose() { }
}

internal static class VoiceTrackTestData
{
    /// <summary>Titre de durationMs avec segue a segueMs (null = enchaine au cue-out) et intro a introEndMs.</summary>
    public static PlaylistEntry Entry(long id, string title, int durationMs, int? segueMs, int? introEndMs = null, EntryStatus status = EntryStatus.Queued, int fadeOutMs = 3000) => new()
    {
        Id = id,
        MediaItemId = 100 + id,
        Title = title,
        Artist = "Artiste " + id,
        DurationMs = durationMs,
        FilePath = $"C:\\media\\{id}.flac",
        Cues = new CuePointsDto(0, durationMs, introEndMs, null, segueMs, null, fadeOutMs, -1.5f),
        FadeOutMs = fadeOutMs,
        Status = status,
    };

    public static RecordingResult Recording(int durationMs, int leadingMs = 0, int trailingMs = 0, string path = "C:\\vt\\vt.wav")
        => new(path, durationMs, leadingMs, trailingMs, -6, AudioFormat.Studio48);
}
