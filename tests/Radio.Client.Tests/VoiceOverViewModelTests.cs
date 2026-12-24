using System.IO;
using FluentAssertions;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Session de voix posee bouchonnee : machine a etats minimale, position de l'hote posee par le test, plan calcule par le vrai planificateur.</summary>
public sealed class FakeVoiceOverSession : IVoiceOverSession, IVoiceOverReplay
{
    public readonly List<string> Calls = new();
    public VoiceOverlaySound? RecordedWith;
    public int RecordingMs = 6000;
    public string? FilePath;

    public FakeVoiceOverSession(PlaylistEntry host) => Host = host;

    public PlaylistEntry Host { get; }
    public VoiceTrackState State { get; private set; }
    public event Action<VoiceTrackState>? StateChanged;
    public int? HostPositionMs { get; set; }
    public TimeSpan RecordingElapsed { get; set; }
    public double InputPeakDbfs { get; set; } = double.NegativeInfinity;
    public double GainReductionDb { get; set; }
    public bool GateOpen { get; set; }
    private int? _hostAtRecord;

    private void Set(VoiceTrackState s) { State = s; StateChanged?.Invoke(s); }

    public void StartPreview(int fromFileMs) { Calls.Add($"preview({fromFileMs})"); HostPositionMs = fromFileMs; Set(VoiceTrackState.Previewing); }
    public void StopPreview() { Calls.Add("stop-preview"); HostPositionMs = null; Set(VoiceTrackState.Idle); }
    public void StartRecording(VoiceOverlaySound sound)
    {
        Calls.Add("record");
        RecordedWith = sound;
        _hostAtRecord = State == VoiceTrackState.Previewing ? HostPositionMs : null;
        FilePath = Path.Combine(Path.GetTempPath(), $"radio-vo-vm-{Guid.NewGuid():N}.wav");
        File.WriteAllBytes(FilePath, Array.Empty<byte>());
        Set(VoiceTrackState.Recording);
    }
    public VoiceOverlayPlanResult Stop(int fallbackOffsetMs, VoiceOverlaySound sound)
    {
        Calls.Add("stop");
        Set(VoiceTrackState.Done);
        var rec = new RecordingResult(FilePath!, RecordingMs, 0, 0, -6, Radio.Audio.AudioFormat.Studio48);
        return VoiceOverlayPlanner.Build(Host, rec, _hostAtRecord, fallbackOffsetMs, sound, new VoiceTrackOptions());
    }
    public void Cancel() { Calls.Add("cancel"); Set(VoiceTrackState.Cancelled); }
    public void Dispose() { }

    // Reecoute
    public bool IsReplaying { get; private set; }
    public int? HostReplayPositionMs { get; set; }
    public int? VoiceReplayPositionMs { get; set; }
    public (VoiceOverlayDto Overlay, int LeadIn)? Replayed;
    public void PlayOverlay(PlaylistEntry host, VoiceOverlayDto overlay, int leadInMs) { Calls.Add("replay"); Replayed = (overlay, leadInMs); IsReplaying = true; }
    public void StopReplay() { if (IsReplaying) Calls.Add("stop-replay"); IsReplaying = false; }
}

public sealed class VoiceOverViewModelTests : IDisposable
{
    private static PlaylistEntry Host() => new()
    {
        Id = 42,
        MediaItemId = 4200,
        Title = "Houdini",
        Artist = "Dua Lipa",
        DurationMs = 200_000,
        FilePath = @"C:\media\houdini.flac",
        Cues = new CuePointsDto(0, 200_000, 15_000, null, 195_000, null, 3000, 0),
    };

    private readonly List<string> _tempFiles = new();
    public void Dispose() { foreach (var f in _tempFiles) try { File.Delete(f); } catch (IOException) { } }

    private sealed class Harness
    {
        public readonly List<FakeVoiceOverSession> Sessions = new();
        public readonly ManualUiClock Clock = new();
        public readonly StubDialogService Dialogs = new();
        public readonly VoiceOverViewModel Vm;
        public readonly List<VoiceOverlayPlanResult> Commits = new();
        public int Removes;
        public int Closes;
        public Exception? CommitFails;
        public FakeVoiceOverSession Session => Sessions[^1];

        public Harness(VoiceOverlayDto? existing = null, bool removable = true)
        {
            Vm = new VoiceOverViewModel(h => { var s = new FakeVoiceOverSession(h); Sessions.Add(s); return s; }, Clock, Dialogs)
            {
                CommitHandler = plan =>
                {
                    if (CommitFails is { } ex) throw ex;
                    Commits.Add(plan);
                    return Task.FromResult("Voix posée.");
                },
                RemoveHandler = removable ? () => { Removes++; return Task.FromResult("Voix retirée."); } : null,
            };
            Vm.CloseRequested += () => Closes++;
            Vm.Open(Host(), null, existing);
        }
    }

    [Fact]
    public void Opens_ready_with_the_cursor_on_the_intro_end_and_says_what_space_does()
    {
        var h = new Harness();
        h.Vm.StateLabel.Should().Be("PRÊT");
        h.Vm.WindowTitle.Should().Be("Voice track pendant « Houdini »");
        h.Vm.HostLabel.Should().Be("Dua Lipa — Houdini");
        h.Vm.OffsetMs.Should().Be(15_000, "on parle sur l'instrumental");
        h.Vm.CounterLabel.Should().Be("début de la voix");
        h.Vm.HintText.Should().Contain("Espace").And.Contain("M ouvre le micro");
        h.Vm.CanRemove.Should().BeFalse("rien n'est encore pose");
        h.Vm.DuckText.Should().Be("−12 dB");
        h.Vm.Timeline.HostIntroEndMs.Should().Be(15_000);
    }

    [Fact]
    public void Space_listens_5_s_before_the_cursor_talks_stops_then_replays_and_commit_hands_the_plan_over()
    {
        var h = new Harness();
        h.Vm.AdvanceCommand.Execute(null);
        h.Session.Calls.Should().Equal("preview(10000)");
        h.Vm.StateLabel.Should().Be("ÉCOUTE");

        h.Session.HostPositionMs = 14_000;
        h.Vm.DuckDb = -18;
        h.Vm.AdvanceCommand.Execute(null);
        h.Vm.StateLabel.Should().Be("ENREGISTREMENT");
        h.Session.RecordedWith!.DuckDb.Should().Be(-18, "la baisse reglee avant de parler est celle de l'ecoute");

        h.Vm.AdvanceCommand.Execute(null);
        h.Vm.IsDone.Should().BeTrue();
        h.Vm.StateLabel.Should().Be("TERMINÉ");
        h.Vm.Plan!.Overlay.OffsetMs.Should().Be(14_000, "la voix commence la ou l'element etait quand le micro s'est ouvert");
        h.Vm.Plan.Overlay.DuckDb.Should().Be(-18);
        h.Vm.Timeline.CanMoveVoice.Should().BeTrue();
        h.Vm.VoiceLengthText.Should().Contain("à 0:14.0");

        h.Vm.AdvanceCommand.Execute(null);
        h.Session.Replayed!.Value.LeadIn.Should().Be(VoiceOverViewModel.ReplayLeadInMs);
        h.Vm.IsReplaying.Should().BeTrue();

        h.Vm.CommitCommand.Execute(null);
        h.Commits.Should().ContainSingle().Which.Overlay.OffsetMs.Should().Be(14_000);
        h.Session.Calls.Should().Contain("stop-replay");
        h.Vm.IsClosed.Should().BeTrue();
        h.Closes.Should().Be(1);
        h.Vm.Status.Should().Be("Voix posée.");
        File.Exists(h.Session.FilePath).Should().BeTrue("la prise validee appartient au depot");
        _tempFiles.Add(h.Session.FilePath!);
    }

    [Fact]
    public void Talk_without_listening_places_the_voice_at_the_cursor()
    {
        var h = new Harness();
        h.Vm.TalkCommand.Execute(null);
        h.Vm.StopCommand.Execute(null);
        h.Vm.Plan!.Overlay.OffsetMs.Should().Be(15_000);
        _tempFiles.Add(h.Session.FilePath!);
    }

    [Fact]
    public void Nudge_moves_the_voice_by_100_ms_and_is_bounded_with_a_sentence()
    {
        var h = new Harness();
        h.Vm.NudgeCommand.Execute(100);
        h.Vm.OffsetMs.Should().Be(15_100);
        h.Vm.NudgeCommand.Execute(-20_000);
        h.Vm.OffsetMs.Should().Be(0);
        h.Vm.Status.Should().Be("La voix ne peut pas commencer avant l'élément.");

        h.Vm.TalkCommand.Execute(null);
        h.Vm.StopCommand.Execute(null);
        h.Vm.NudgeCommand.Execute(-100);
        h.Vm.Plan!.Overlay.OffsetMs.Should().Be(0);
        h.Vm.MoveVoiceCommand.Execute(90_000);
        h.Vm.Plan.Overlay.OffsetMs.Should().Be(90_000);
        h.Vm.OffsetText.Should().Be("1:30.0 dans l'élément");
        _tempFiles.Add(h.Session.FilePath!);
    }

    [Fact]
    public void Sound_settings_change_the_plan_without_moving_it_and_stop_a_replay()
    {
        var h = new Harness();
        h.Vm.TalkCommand.Execute(null);
        h.Vm.StopCommand.Execute(null);
        h.Vm.ReplayResultCommand.Execute(null);
        int offset = h.Vm.Plan!.Overlay.OffsetMs;

        h.Vm.DuckDb = -24;
        h.Vm.DuckDownMs = 600;
        h.Vm.DuckUpMs = 1200;
        h.Vm.GainDb = 3;

        h.Vm.Plan!.Overlay.Should().Match<VoiceOverlayDto>(o => o.DuckDb == -24 && o.DuckDownMs == 600 && o.DuckUpMs == 1200 && o.GainDb == 3 && o.OffsetMs == offset);
        h.Vm.IsReplaying.Should().BeFalse("une reecoute ne joue jamais d'anciens reglages");
        h.Vm.Timeline.DuckGain.Should().BeApproximately(Math.Pow(10, -24 / 20.0), 1e-9);
        h.Vm.GainText.Should().Be("+3 dB");
        h.Vm.DuckDb = 0;
        h.Vm.DuckText.Should().Be("pas de baisse");
        h.Vm.Timeline.DuckGain.Should().Be(1);
        _tempFiles.Add(h.Session.FilePath!);
    }

    [Fact]
    public void An_existing_voice_opens_as_placed_and_removal_is_confirmed_by_naming_the_element()
    {
        var existing = new VoiceOverlayDto(77, @"C:\vt\voix.wav", "VT : Houdini", 12_400, 150, 12_150, 90_000, -15, 500, 900, 1.5);
        var h = new Harness(existing);
        h.Vm.IsDone.Should().BeTrue();
        h.Vm.StateLabel.Should().Be("VOIX POSÉE");
        h.Vm.OffsetMs.Should().Be(90_000);
        h.Vm.DuckDb.Should().Be(-15);
        h.Vm.GainDb.Should().Be(1.5);
        h.Vm.CanRemove.Should().BeTrue();

        h.Dialogs.Answer = false;
        h.Vm.RemoveVoiceCommand.Execute(null);
        h.Removes.Should().Be(0);
        h.Dialogs.Confirmations.Should().ContainSingle();
        var c = h.Dialogs.Confirmations[0];
        c.Question.Should().Be("Retirer la voix posée pendant « Houdini » ?");
        c.Severity.Should().Be(ConfirmSeverity.Destructive);
        c.Verb.Should().Be("Retirer la voix");

        h.Dialogs.Answer = true;
        h.Vm.RemoveVoiceCommand.Execute(null);
        h.Removes.Should().Be(1);
        h.Vm.IsClosed.Should().BeTrue();

        // Deplacer une voix existante sans nouvelle prise : le plan garde le voice track depose.
        var moved = new Harness(existing);
        moved.Vm.NudgeCommand.Execute(1000);
        moved.Vm.CommitCommand.Execute(null);
        moved.Commits.Should().ContainSingle().Which.Overlay.Should().Match<VoiceOverlayDto>(o => o.MediaItemId == 77 && o.OffsetMs == 91_000);
    }

    [Fact]
    public void Cancel_confirms_only_when_a_take_would_be_lost_and_deletes_it_but_never_an_imported_file()
    {
        var h = new Harness();
        h.Vm.CancelCommand.Execute(null);
        h.Dialogs.Confirmations.Should().BeEmpty("rien a perdre");
        h.Vm.IsClosed.Should().BeTrue();

        var take = new Harness();
        take.Vm.TalkCommand.Execute(null);
        take.Vm.StopCommand.Execute(null);
        string file = take.Session.FilePath!;
        take.Dialogs.Answer = false;
        take.Vm.CancelCommand.Execute(null);
        take.Vm.IsClosed.Should().BeFalse();
        take.Dialogs.Confirmations[0].Question.Should().Be("Abandonner la voix sans la poser ?");
        take.Dialogs.Answer = true;
        take.Vm.CancelCommand.Execute(null);
        take.Vm.IsClosed.Should().BeTrue();
        File.Exists(file).Should().BeFalse("une prise jamais posee part avec la fenetre");

        string imported = Path.Combine(Path.GetTempPath(), $"radio-vo-import-{Guid.NewGuid():N}.wav");
        File.WriteAllBytes(imported, new byte[16]);
        _tempFiles.Add(imported);
        var imp = new Harness();
        imp.Vm.ProbeDurationMs = _ => 8000;
        imp.Dialogs.FileToPick = imported;
        imp.Vm.ImportCommand.Execute(null);
        imp.Vm.IsDone.Should().BeTrue();
        imp.Vm.Plan!.Overlay.Should().Match<VoiceOverlayDto>(o => o.FilePath == imported && o.OffsetMs == 15_000 && o.CueInMs == 0 && o.CueOutMs == 8000);
        imp.Vm.CancelCommand.Execute(null);
        imp.Vm.IsClosed.Should().BeTrue();
        File.Exists(imported).Should().BeTrue("un fichier choisi par l'operateur n'est jamais supprime");
    }

    [Fact]
    public void An_unreadable_import_is_refused_in_a_sentence()
    {
        var h = new Harness();
        h.Vm.ProbeDurationMs = _ => null;
        h.Dialogs.FileToPick = Path.Combine(Path.GetTempPath(), "nulle-part", "voix.mp3");
        h.Vm.ImportCommand.Execute(null);
        h.Vm.HasError.Should().BeTrue();
        h.Vm.Status.Should().Be("Fichier illisible : « voix.mp3 » n'est pas un WAV lisible.");
        h.Vm.IsIdle.Should().BeTrue();
    }

    [Fact]
    public void A_failed_commit_keeps_the_window_open_with_the_reason()
    {
        var h = new Harness { };
        h.CommitFails = new InvalidOperationException("L'heure est déjà chargée dans la playlist.");
        h.Vm.TalkCommand.Execute(null);
        h.Vm.StopCommand.Execute(null);
        h.Vm.CommitCommand.Execute(null);
        h.Vm.IsClosed.Should().BeFalse();
        h.Vm.HasError.Should().BeTrue();
        h.Vm.Status.Should().Be("Échec de la validation : L'heure est déjà chargée dans la playlist.");
        h.Vm.CommitCommand.CanExecute(null).Should().BeTrue("on peut revalider");
        _tempFiles.Add(h.Session.FilePath!);
    }

    [Fact]
    public void Timeline_duck_envelope_has_the_engine_shape_around_the_audible_voice()
    {
        var t = new VoiceOverTimelineModel { VoiceStartMs = 10_000, VoiceTrimInMs = 500, VoiceTrimOutMs = 6_500, VoiceColumns = 300, DuckGain = 0.25, DuckDownMs = 400, DuckUpMs = 800 };
        t.VoiceAudibleStartMs.Should().Be(10_500);
        t.VoiceAudibleEndMs.Should().Be(16_500);
        t.DuckAt(10_000).Should().Be(1, "avant la descente");
        t.DuckAt(10_300).Should().BeApproximately(1 + (0.25 - 1) * 0.5, 1e-9, "mi-descente : smoothstep(0,5) = 0,5");
        t.DuckAt(12_000).Should().Be(0.25);
        t.DuckAt(16_900).Should().BeApproximately(0.25 + 0.75 * 0.5, 1e-9);
        t.DuckAt(17_300).Should().Be(1);
        t.IsRecordingLive = true;
        t.DuckAt(12_000).Should().Be(1, "pendant la prise la baisse n'a pas encore de fin");
        t.IsRecordingLive = false;
        t.DuckGain = 1;
        t.DuckAt(12_000).Should().Be(1, "sans baisse");
    }

    [Fact]
    public void Timeline_fits_around_the_voice_and_follows_the_playhead()
    {
        var t = new VoiceOverTimelineModel { DuckDownMs = 400, DuckUpMs = 800, HostCueInMs = 120, HostNextStartMs = 181_000 };
        t.HostAirMs.Should().Be(180_880);
        t.FitAround(90_000, 20_000);
        t.ViewStartMs.Should().Be(90_000 - 400 - VoiceOverTimelineModel.ViewMarginMs);
        t.ViewEndMs.Should().Be(90_000 + 20_000 + 800 + VoiceOverTimelineModel.ViewMarginMs);
        t.FitAround(2_000, 1_000);
        t.ViewStartMs.Should().Be(0, "jamais avant le debut de l'element");
        t.ViewLengthMs.Should().Be(VoiceOverTimelineModel.MinViewMs);
        t.Follow(29_000);
        t.ViewStartMs.Should().Be(29_000 - VoiceOverTimelineModel.MinViewMs / 3);
    }

    [Fact]
    public void Demo_session_produces_a_real_plan_on_a_silent_wav()
    {
        var host = Host();
        using var s = new DemoVoiceOverSession(host);
        s.StartPreview(10_000);
        s.StartRecording(new VoiceOverlaySound(-12));
        var plan = s.Stop(0, new VoiceOverlaySound(-12));
        plan.Overlay.FilePath.Should().NotBeNullOrEmpty();
        File.Exists(plan.Overlay.FilePath).Should().BeTrue();
        plan.Overlay.OffsetMs.Should().BeGreaterThanOrEqualTo(10_000);
        _tempFiles.Add(plan.Overlay.FilePath);
    }
}
