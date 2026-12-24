using System.Diagnostics;
using System.IO;
using Radio.Audio;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core;
using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Session de voix posee de demonstration (complement ADR-0014 du 2026-10-01), sans micro ni moteur audio : position de l'hote, duree de la
/// prise et niveaux simules sur un Stopwatch ; Stop produit un plan par le vrai planificateur (rognage, decalage, debordement) sur un WAV de
/// 2 s de silence ecrit dans %TEMP% ; reecoute et onde en direct simulees. Sert a la maquette et quand le micro n'est pas disponible.
/// </summary>
public sealed class DemoVoiceOverSession : IVoiceOverSession, IVoiceTrackLiveWave, IVoiceOverReplay
{
    private const int DemoFileMs = 2000;
    private readonly VoiceTrackOptions _options;
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private long? _previewStartedAt;
    private int _previewFromMs;
    private long? _recordStartedAt;
    private long? _recordStoppedAt;
    private int? _hostAtRecordStart;
    private string? _filePath;
    private (VoiceOverlayDto Overlay, int HostStartMs, long StartedAt)? _replay;

    public DemoVoiceOverSession(PlaylistEntry host, VoiceTrackOptions? options = null)
    {
        Host = host ?? throw new ArgumentNullException(nameof(host));
        _options = options ?? new VoiceTrackOptions();
    }

    public PlaylistEntry Host { get; }
    public VoiceTrackState State { get; private set; } = VoiceTrackState.Idle;
    public event Action<VoiceTrackState>? StateChanged;
    private long NowMs => _clock.ElapsedMilliseconds;

    public void StartPreview(int fromFileMs)
    {
        if (State != VoiceTrackState.Idle) return;
        _previewFromMs = Math.Clamp(fromFileMs, Host.CueInMs, Math.Max(Host.CueInMs, Host.CueOutMs - 1));
        _previewStartedAt = NowMs;
        SetState(VoiceTrackState.Previewing);
    }

    public void StopPreview()
    {
        if (State != VoiceTrackState.Previewing) return;
        _previewStartedAt = null;
        SetState(VoiceTrackState.Idle);
    }

    public void StartRecording(VoiceOverlaySound sound)
    {
        if (State is not (VoiceTrackState.Idle or VoiceTrackState.Previewing)) return;
        _hostAtRecordStart = State == VoiceTrackState.Previewing ? HostPositionMs : null;
        _recordStartedAt = NowMs;
        SetState(VoiceTrackState.Recording);
    }

    public VoiceOverlayPlanResult Stop(int fallbackOffsetMs, VoiceOverlaySound sound)
    {
        if (_recordStartedAt is not { } start || State != VoiceTrackState.Recording) throw new InvalidOperationException("Aucun enregistrement en cours.");
        _recordStoppedAt = NowMs;
        int recordingMs = (int)(_recordStoppedAt.Value - start);
        _filePath = DemoVoiceTrackSession.WriteSilenceWav(DemoFileMs);
        var recording = new RecordingResult(_filePath, recordingMs, Math.Min(150, recordingMs), Math.Min(250, recordingMs), -12, AudioFormat.Studio48);
        var plan = VoiceOverlayPlanner.Build(Host, recording, _hostAtRecordStart, fallbackOffsetMs, sound, _options);
        var warnings = new List<string> { "Session de démonstration : le fichier produit est 2 s de silence." };
        warnings.AddRange(plan.Warnings);
        _previewStartedAt = null;
        SetState(VoiceTrackState.Done);
        return plan with { Warnings = warnings };
    }

    public void Cancel()
    {
        if (State == VoiceTrackState.Cancelled) return;
        _replay = null;
        if (State == VoiceTrackState.Recording && _filePath is { } f) { try { File.Delete(f); } catch (Exception) { } }
        _recordStoppedAt ??= NowMs;
        SetState(VoiceTrackState.Cancelled);
    }

    public void Dispose() { if (State is not (VoiceTrackState.Done or VoiceTrackState.Cancelled)) Cancel(); _replay = null; }

    public int? HostPositionMs
    {
        get
        {
            if (_previewStartedAt is not { } p0 || State is VoiceTrackState.Idle or VoiceTrackState.Done or VoiceTrackState.Cancelled) return null;
            int pos = _previewFromMs + (int)(NowMs - p0);
            return pos >= Host.CueOutMs ? null : pos;
        }
    }

    public TimeSpan RecordingElapsed => _recordStartedAt is { } r ? TimeSpan.FromMilliseconds((_recordStoppedAt ?? NowMs) - r) : TimeSpan.Zero;

    /// <summary>Enveloppe de type parole (phrases de 2,5 s, une pause sur trois), comme la session de voice track de demonstration.</summary>
    public double InputPeakDbfs
    {
        get
        {
            if (State != VoiceTrackState.Recording) return -60;
            double t = RecordingElapsed.TotalSeconds;
            if ((int)(t / 2.5) % 3 == 2) return -52 + 2 * Math.Sin(2 * Math.PI * 7 * t);
            return -18 + 8 * Math.Sin(2 * Math.PI * 0.9 * t) + 4 * Math.Sin(2 * Math.PI * 3.1 * t);
        }
    }

    public double GainReductionDb => Math.Max(0, (InputPeakDbfs + 14) * 0.6);
    public bool GateOpen => State == VoiceTrackState.Recording && InputPeakDbfs > -45;

    public float TakePeak()
    {
        if (State != VoiceTrackState.Recording) return 0f;
        double t = RecordingElapsed.TotalSeconds;
        return (float)(Math.Pow(10, InputPeakDbfs / 20) * (0.55 + 0.45 * Math.Abs(Math.Sin(2 * Math.PI * 3 * t))));
    }

    // ------------------------------------------------------------------ reecoute simulee

    public bool IsReplaying => _replay is { } r && NowMs - r.StartedAt < (r.Overlay.OffsetMs + Host.CueInMs - r.HostStartMs) + r.Overlay.VoiceMs + r.Overlay.DuckUpMs + 1000;

    public int? HostReplayPositionMs => IsReplaying && _replay is { } r ? Math.Min(Host.CueOutMs, r.HostStartMs + (int)(NowMs - r.StartedAt)) : null;

    public int? VoiceReplayPositionMs
    {
        get
        {
            if (!IsReplaying || _replay is not { } r) return null;
            long t = NowMs - r.StartedAt - (r.Overlay.OffsetMs + Host.CueInMs - r.HostStartMs);
            return t < 0 || t >= r.Overlay.VoiceMs ? null : r.Overlay.CueInMs + (int)t;
        }
    }

    public void PlayOverlay(PlaylistEntry host, VoiceOverlayDto overlay, int leadInMs)
    {
        int start = Math.Max(host.CueInMs, host.CueInMs + overlay.OffsetMs - Math.Max(0, leadInMs));
        _replay = (overlay, start, NowMs);
    }

    public void StopReplay() => _replay = null;

    private void SetState(VoiceTrackState s)
    {
        State = s;
        StateChanged?.Invoke(s);
    }
}
