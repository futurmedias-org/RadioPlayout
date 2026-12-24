using System.IO;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Analysis;
using Radio.Audio.Recording;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Session bouchonnee : machine a etats minimale (precedent ou suivant null acceptes), positions et niveaux poses par le test, plan configurable.</summary>
public class FakeVoiceTrackSession : IVoiceTrackSession
{
    public readonly List<string> Calls = new();
    public VoiceTrackPlanResult? PlanToReturn;
    public Exception? ThrowOnStartRecording;
    public string? FilePath;
    /// <summary>Comme la VoiceTrackSession reelle : une fois Done, Cancel et Dispose ne touchent plus au fichier.</summary>
    public bool KeepFileWhenDone;

    public FakeVoiceTrackSession(PlaylistEntry? previous, PlaylistEntry? next) { Previous = previous; Next = next; }

    public PlaylistEntry? Previous { get; }
    public PlaylistEntry? Next { get; }
    public VoiceTrackState State { get; private set; }
    public event Action<VoiceTrackState>? StateChanged;

    public int? PreviousPositionMs { get; set; }
    public int? NextPositionMs { get; set; }
    public TimeSpan RecordingElapsed { get; set; }
    public double InputPeakDbfs { get; set; } = double.NegativeInfinity;
    public double GainReductionDb { get; set; }
    public bool GateOpen { get; set; }
    public bool Disposed { get; private set; }

    private void Set(VoiceTrackState s) { State = s; StateChanged?.Invoke(s); }

    public void StartPreview() { Calls.Add("preview"); if (Previous is null) return; Set(VoiceTrackState.Previewing); }
    public void StartRecording()
    {
        Calls.Add("record");
        if (ThrowOnStartRecording is not null) throw ThrowOnStartRecording;
        FilePath = Path.GetTempFileName();
        Set(VoiceTrackState.Recording);
    }
    public void StartNext() { Calls.Add("next"); if (Next is null) return; Set(VoiceTrackState.RecordingWithNext); }
    public VoiceTrackPlanResult Stop()
    {
        Calls.Add("stop");
        if (State is not (VoiceTrackState.Recording or VoiceTrackState.RecordingWithNext)) throw new InvalidOperationException("Aucun enregistrement en cours.");
        Set(VoiceTrackState.Done);
        return PlanToReturn ?? DefaultPlan();
    }
    public void Cancel()
    {
        Calls.Add("cancel");
        if (KeepFileWhenDone && State == VoiceTrackState.Done) return;
        DeleteFile();
        Set(VoiceTrackState.Cancelled);
    }
    /// <summary>Dispose nettoie le fichier temporaire du test (hygiene de %TEMP%), sauf en mode session reelle apres Done.</summary>
    public void Dispose()
    {
        Disposed = true;
        if (!(KeepFileWhenDone && State == VoiceTrackState.Done)) DeleteFile();
    }
    private void DeleteFile()
    {
        if (FilePath is not null && File.Exists(FilePath)) File.Delete(FilePath);
    }

    /// <summary>Plan coherent avec le placement : PreviousCues null sans precedent, segue a la fin de la voix sans suivant lance.</summary>
    public VoiceTrackPlanResult DefaultPlan(int recordingMs = 6000, int? nextOffsetMs = 4000, params string[] warnings) => DefaultPlan(recordingMs, nextOffsetMs, 170_000, warnings);

    public VoiceTrackPlanResult DefaultPlan(int recordingMs, int? nextOffsetMs, int? previousPositionMs, params string[] warnings)
    {
        int? offset = Next is null ? null : nextOffsetMs;
        var vt = new PlaylistEntry { Kind = ItemKind.Voicetrack, Title = "Voice track", Artist = "Studio", FilePath = FilePath ?? "", DurationMs = recordingMs, Cues = new CuePointsDto(0, recordingMs, null, null, offset ?? recordingMs, null, 0, 0), FadeOutMs = 0 };
        int? startPos = Previous is null ? null : previousPositionMs;
        CuePointsDto? prevCues = Previous is null ? null : startPos is { } sp ? Previous.Cues with { SegueMs = sp, FadeOutMs = 2000 } : Previous.Cues;
        return new VoiceTrackPlanResult(vt, prevCues, new VoiceTrackTimeline(startPos, offset, recordingMs), warnings);
    }
}

/// <summary>Session bouchonnee avec les capacites studio : crete reelle par tic et reecoute (positions posees par le test).</summary>
public sealed class FakeStudioVoiceTrackSession : FakeVoiceTrackSession, IVoiceTrackLiveWave, IVoiceTrackReplay
{
    public FakeStudioVoiceTrackSession(PlaylistEntry? previous, PlaylistEntry? next) : base(previous, next) { }

    public float LivePeak { get; set; }
    public int TakePeakCalls { get; private set; }
    public float TakePeak() { TakePeakCalls++; return LivePeak; }

    public VoiceTrackReplayRequest? Replay { get; private set; }
    public bool ReplayEnded { get; set; }
    public bool IsReplaying => Replay is not null && !ReplayEnded;
    public int? ReplayPreviousPositionMs { get; set; }
    public int? VoicePositionMs { get; set; }
    public int? ReplayNextPositionMs { get; set; }
    int? IVoiceTrackReplay.PreviousPositionMs => ReplayPreviousPositionMs;
    int? IVoiceTrackReplay.NextPositionMs => ReplayNextPositionMs;
    public void PlayResult(VoiceTrackReplayRequest request) { Replay = request; ReplayEnded = false; Calls.Add("replay"); }
    public void StopReplay() { if (Replay is not null) Calls.Add("stop-replay"); Replay = null; }
}

public sealed class FakeVoiceTrackStore : IVoiceTrackStore
{
    public readonly List<(int StationId, long PreviousEntryId, VoiceTrackPlanResult Plan)> Commits = new();
    public Exception? ThrowOn;
    public Task<long> CommitAsync(int stationId, long previousEntryId, VoiceTrackPlanResult plan, CancellationToken ct = default)
    {
        if (ThrowOn is not null) throw ThrowOn;
        Commits.Add((stationId, previousEntryId, plan));
        return Task.FromResult<long>(Commits.Count);
    }
}

public class VoiceTrackViewModelTests
{
    private static PlaylistEntry Previous() => new() { Id = 11, Title = "Houdini", Artist = "Dua Lipa", DurationMs = 185_000, Cues = new CuePointsDto(120, 184_500, null, 179_000, 181_000, null, null, -3.5f) };
    private static PlaylistEntry Next() => new() { Id = 12, Title = "Padam Padam", Artist = "Kylie Minogue", DurationMs = 170_000, Cues = new CuePointsDto(0, 169_000, 12_000, null, 166_000, null, null, -2f) };

    private sealed class Harness
    {
        public readonly List<FakeVoiceTrackSession> Sessions = new();
        public readonly FakeVoiceTrackStore Store = new();
        public readonly ManualUiClock Clock = new();
        public readonly StubDialogService Dialogs = new();
        public readonly VoiceTrackViewModel Vm;
        public readonly List<(long AnchorEntryId, VoiceTrackPlanResult Plan)> Committed = new();
        public int CloseRequests;
        public FakeVoiceTrackSession Session => Sessions[^1];
        public FakeStudioVoiceTrackSession Studio => (FakeStudioVoiceTrackSession)Sessions[^1];

        public Harness(bool studio = false, bool previous = true, bool next = true)
        {
            Vm = new VoiceTrackViewModel((p, n) => { FakeVoiceTrackSession s = studio ? new FakeStudioVoiceTrackSession(p, n) : new FakeVoiceTrackSession(p, n); Sessions.Add(s); return s; }, Store, Clock, Dialogs, stationId: 3);
            Vm.Committed += (id, plan) => Committed.Add((id, plan));
            Vm.CloseRequested += () => CloseRequests++;
            Vm.Open(previous ? Previous() : null, next ? Next() : null, anchorEntryId: previous ? 11 : 10, nextEntryId: next ? 12 : null);
        }

        public void Tick(int ms = 40) => Clock.Advance(TimeSpan.FromMilliseconds(ms));
        public IEnumerable<string> StepLabels => Vm.Steps.Select(s => s.Label);
        public IEnumerable<string> StepMarks => Vm.Steps.Select(s => s.Mark);
    }

    [Fact]
    public void Open_exposes_both_items_the_step_bar_and_a_ready_state_with_coherent_commands()
    {
        var h = new Harness();
        var vm = h.Vm;
        vm.PreviousTitle.Should().Be("Houdini");
        vm.PreviousArtist.Should().Be("Dua Lipa");
        vm.PreviousSegueText.Should().Be("enchaînement à 3:01", "vocabulaire d'antenne : enchaînement, pas segue");
        vm.NextTitle.Should().Be("Padam Padam");
        vm.NextIntroText.Should().Be("intro de 12 s");
        vm.PreviousKindLabel.Should().Be("MUS");
        vm.PreviousKindBrushKey.Should().Be("Brush.Type.Music");
        vm.AnchorEntryId.Should().Be(11);
        vm.NextEntryId.Should().Be(12);
        vm.Placement.Should().Be(VoiceTrackPlacement.Between);
        vm.WindowTitle.Should().Be("Voice track — Houdini ▸ Padam Padam");
        vm.StateLabel.Should().Be("PRÊT");
        vm.HasError.Should().BeFalse();
        vm.IsClosed.Should().BeFalse();
        vm.Status.Should().BeEmpty("rien a dire quand tout va bien : la phrase d'aide guide");
        h.Sessions.Should().HaveCount(1);

        h.StepLabels.Should().Equal("DÉPART", "PARLER", "LANCER", "STOP", "VALIDER");
        h.StepMarks.Should().Equal(new[] { "1", "2", "3", "4", "" }, "session sans reecoute : pas d'etape ÉCOUTER, les quatre etapes numerotees puis VALIDER");
        vm.CurrentStep.Should().Be(VoiceTrackStepKind.Start);
        vm.Steps[0].IsCurrent.Should().BeTrue();
        vm.HintText.Should().Be("Espace : écoute la fin de « Houdini » depuis 8 s avant l'enchaînement");
        vm.PrimaryLabel.Should().Be("▶ DÉPART");
        vm.PrimaryTone.Should().Be(VoiceTrackPrimaryTone.Go);
        vm.ShowPrimaryButton.Should().BeTrue();
        vm.ShowResultButtons.Should().BeFalse();
        vm.CounterLabel.Should().Be("fin de A dans");
        vm.CounterText.Should().Be("8.0", "au repos le compteur montre ce que l'ecoute couvrira, pas un tiret");

        vm.AdvanceCommand.CanExecute(null).Should().BeTrue();
        vm.StartPreviewCommand.CanExecute(null).Should().BeTrue();
        vm.StartRecordingCommand.CanExecute(null).Should().BeTrue("on peut enregistrer sans ecouter avant (R)");
        vm.StartNextCommand.CanExecute(null).Should().BeFalse();
        vm.StopCommand.CanExecute(null).Should().BeFalse();
        vm.CommitCommand.CanExecute(null).Should().BeFalse();
        vm.RetakeCommand.CanExecute(null).Should().BeFalse();
        vm.ReplayResultCommand.CanExecute(null).Should().BeFalse();
        vm.CancelCommand.CanExecute(null).Should().BeTrue();
    }

    [Fact]
    public void Space_bar_walks_the_four_steps_and_each_step_says_what_the_next_press_does()
    {
        var h = new Harness(studio: true);
        var vm = h.Vm;
        h.StepLabels.Should().Equal("DÉPART", "PARLER", "LANCER", "STOP", "ÉCOUTER", "VALIDER");

        vm.AdvanceCommand.Execute(null);
        vm.StateLabel.Should().Be("ÉCOUTE");
        vm.CurrentStep.Should().Be(VoiceTrackStepKind.Talk);
        h.StepMarks.Should().Equal("✓", "2", "3", "4", "", "");
        vm.HintText.Should().Be("Espace : le micro s'ouvre, la musique baisse");
        vm.PrimaryLabel.Should().Be("● PARLER");
        vm.PrimaryTone.Should().Be(VoiceTrackPrimaryTone.Record);
        vm.CounterLabel.Should().Be("fin de A dans");
        vm.StartPreviewCommand.CanExecute(null).Should().BeFalse();
        vm.StopCommand.CanExecute(null).Should().BeTrue("S pendant l'ecoute arrete l'ecoute");

        vm.AdvanceCommand.Execute(null);
        vm.StateLabel.Should().Be("ENREGISTREMENT");
        vm.IsRecording.Should().BeTrue();
        vm.CurrentStep.Should().Be(VoiceTrackStepKind.Launch);
        vm.HintText.Should().Be("Espace : lance « Padam Padam » sous votre voix");
        vm.PrimaryLabel.Should().Be("▶▶ LANCER B");
        vm.CounterLabel.Should().Be("voix");
        vm.StartNextCommand.CanExecute(null).Should().BeTrue();

        vm.AdvanceCommand.Execute(null);
        vm.StateLabel.Should().Be("ENREGISTREMENT + SUIVANT");
        vm.CurrentStep.Should().Be(VoiceTrackStepKind.Stop);
        vm.HintText.Should().Be("Espace : fin de la prise");
        vm.PrimaryLabel.Should().Be("■ STOP");
        vm.PrimaryTone.Should().Be(VoiceTrackPrimaryTone.Stop);
        vm.StartNextCommand.CanExecute(null).Should().BeFalse("le suivant ne part qu'une fois");

        vm.AdvanceCommand.Execute(null);
        vm.StateLabel.Should().Be("TERMINÉ");
        vm.CurrentStep.Should().Be(VoiceTrackStepKind.Listen);
        h.StepMarks.Should().Equal("✓", "✓", "✓", "✓", "", "");
        vm.HintText.Should().StartWith("Espace : réécoute depuis 3 s avant la voix");
        vm.CounterLabel.Should().Be("prise");
        vm.ShowPrimaryButton.Should().BeFalse();
        vm.ShowResultButtons.Should().BeTrue();
        vm.CommitCommand.CanExecute(null).Should().BeTrue();
        vm.RetakeCommand.CanExecute(null).Should().BeTrue();
        vm.StopCommand.CanExecute(null).Should().BeFalse();
        h.Session.Calls.Should().Equal("preview", "record", "next", "stop");
    }

    [Fact]
    public void Without_previous_the_flow_starts_at_PARLER_and_space_opens_the_mic_first()
    {
        var h = new Harness(previous: false);
        var vm = h.Vm;
        vm.Placement.Should().Be(VoiceTrackPlacement.BeforeNext);
        vm.HasPrevious.Should().BeFalse();
        vm.WindowTitle.Should().Be("Voice track — avant « Padam Padam »");
        vm.AnchorEntryId.Should().Be(10, "l'ancre est l'element qui precede B");
        h.StepLabels.Should().Equal("PARLER", "LANCER", "STOP", "VALIDER");
        h.StepMarks.Should().Equal("1", "2", "3", "");
        vm.CurrentStep.Should().Be(VoiceTrackStepKind.Talk);
        vm.HintText.Should().Be("Espace : le micro s'ouvre, la prise démarre");
        vm.PrimaryLabel.Should().Be("● PARLER");
        vm.CounterLabel.Should().Be("prise");
        vm.StartPreviewCommand.CanExecute(null).Should().BeFalse("rien a ecouter sans precedent");
        vm.Timeline.HasPrevious.Should().BeFalse();
        vm.Timeline.NextGhostMs.Should().Be(0, "B en fantome au depart de la prise");

        vm.AdvanceCommand.Execute(null);
        vm.IsRecording.Should().BeTrue();
        h.Session.Calls.Should().Equal("record");
        vm.AdvanceCommand.Execute(null);
        vm.State.Should().Be(VoiceTrackState.RecordingWithNext);
        vm.AdvanceCommand.Execute(null);
        vm.IsDone.Should().BeTrue();
        vm.Plan!.HasPrevious.Should().BeFalse();
        vm.VoiceOffsetText.Should().BeEmpty();
        vm.NextOffsetText.Should().Contain("B part à");
        vm.NudgeVoiceCommand.CanExecute(100).Should().BeFalse("sans A, le debut de la voix ne se regle pas");
        vm.NudgeNextCommand.CanExecute(100).Should().BeTrue();
    }

    [Fact]
    public void Without_next_there_is_no_LANCER_step_and_space_stops_the_take()
    {
        var h = new Harness(next: false);
        var vm = h.Vm;
        vm.Placement.Should().Be(VoiceTrackPlacement.AfterPrevious);
        vm.NextEntryId.Should().BeNull();
        vm.WindowTitle.Should().Be("Voice track — après « Houdini »");
        h.StepLabels.Should().Equal("DÉPART", "PARLER", "STOP", "VALIDER");
        vm.Timeline.HasNext.Should().BeFalse();

        vm.AdvanceCommand.Execute(null); // ecoute
        vm.AdvanceCommand.Execute(null); // micro
        vm.CurrentStep.Should().Be(VoiceTrackStepKind.Stop);
        vm.HintText.Should().Be("Espace : fin de la prise");
        vm.PrimaryLabel.Should().Be("■ STOP");
        vm.StartNextCommand.CanExecute(null).Should().BeFalse();
        vm.AdvanceCommand.Execute(null); // stop
        vm.IsDone.Should().BeTrue();
        h.Session.Calls.Should().Equal("preview", "record", "stop");
        vm.Plan!.HasPrevious.Should().BeTrue();
        vm.NextOffsetText.Should().BeEmpty();
        vm.NudgeNextCommand.CanExecute(100).Should().BeFalse();
        vm.NudgeVoiceCommand.CanExecute(100).Should().BeTrue();
    }

    [Fact]
    public void Stop_during_preview_returns_to_ready_with_a_fresh_session()
    {
        var h = new Harness();
        h.Vm.StartPreviewCommand.Execute(null);
        h.Vm.StopCommand.Execute(null);
        h.Vm.StateLabel.Should().Be("PRÊT");
        h.Sessions.Should().HaveCount(2);
        h.Sessions[0].Calls.Should().Contain("cancel");
        h.Sessions[0].Disposed.Should().BeTrue();
        h.Vm.StartPreviewCommand.CanExecute(null).Should().BeTrue();
        h.Vm.Status.Should().Contain("arrêtée");
        h.Vm.CurrentStep.Should().Be(VoiceTrackStepKind.Start);
    }

    [Fact]
    public void Cancel_asks_for_confirmation_only_while_recording()
    {
        var h = new Harness();
        h.Vm.StartPreviewCommand.Execute(null);
        h.Vm.CancelCommand.Execute(null);
        h.Dialogs.Asked.Should().BeEmpty("rien n'est enregistre : pas de confirmation");
        h.Session.Calls.Should().Contain("cancel");
        h.Vm.IsClosed.Should().BeTrue();
        h.CloseRequests.Should().Be(1);
        h.Vm.StateLabel.Should().Be("ANNULÉ");
        h.Vm.StartPreviewCommand.CanExecute(null).Should().BeFalse();

        var h2 = new Harness();
        h2.Vm.StartRecordingCommand.Execute(null);
        h2.Dialogs.Answer = false;
        h2.Vm.CancelCommand.Execute(null);
        h2.Dialogs.Asked.Should().ContainSingle().Which.Should().Be("Abandonner l'enregistrement en cours ?");
        h2.Dialogs.Confirmations.Single().Should().Match<ConfirmRequest>(c => c.Verb == "Abandonner la prise" && c.Severity == ConfirmSeverity.Destructive && c.SafeChoice == "Continuer la prise");
        h2.Vm.IsRecording.Should().BeTrue("refus : la prise continue");
        h2.Vm.IsClosed.Should().BeFalse();
        h2.Session.Calls.Should().NotContain("cancel");

        h2.Dialogs.Answer = true;
        h2.Vm.CancelCommand.Execute(null);
        h2.Dialogs.Asked.Should().HaveCount(2);
        h2.Session.Calls.Should().Contain("cancel");
        h2.Vm.IsClosed.Should().BeTrue();
        h2.Store.Commits.Should().BeEmpty();
    }

    [Fact]
    public void Stop_builds_the_plan_and_shows_its_warnings_in_their_own_band()
    {
        var h = new Harness();
        h.Vm.StartRecordingCommand.Execute(null);
        h.Session.PlanToReturn = h.Session.DefaultPlan(52_000, null, "Voice track long : 52 s.", "Le suivant n'a pas été lancé pendant la prise.");
        h.Vm.StopCommand.Execute(null);
        h.Vm.Plan.Should().NotBeNull();
        h.Vm.Plan!.Timeline.RecordingDurationMs.Should().Be(52_000);
        h.Vm.HasWarnings.Should().BeTrue();
        h.Vm.Warnings.Should().HaveCount(2);
        h.Vm.WarningsText.Should().Contain("52 s").And.Contain("suivant");
        h.Vm.CounterLabel.Should().Be("prise");
        h.Vm.CounterText.Should().Be("0:52");
        h.Vm.CounterSecondaryText.Should().Be("voix de 52 s après rognage · B part à la fin de la voix");
        h.Vm.RecordingElapsedText.Should().Be("0:52");
        h.Vm.HintText.Should().Contain("Ctrl+S : valide");
        h.Vm.Status.Should().BeEmpty("les avertissements ont leur bande ambre, le statut ne les repete pas");
        h.Vm.HasError.Should().BeFalse();
    }

    [Fact]
    public async Task Commit_calls_the_store_with_the_anchor_then_raises_Committed_and_closes()
    {
        var h = new Harness();
        h.Vm.StartRecordingCommand.Execute(null);
        h.Vm.StopCommand.Execute(null);
        var plan = h.Vm.Plan!;
        await h.Vm.CommitCommand.ExecuteAsync(null);
        h.Store.Commits.Should().ContainSingle();
        h.Store.Commits[0].StationId.Should().Be(3);
        h.Store.Commits[0].PreviousEntryId.Should().Be(11);
        // Le plan depose porte les reglages de son (complement ADR-0014 du 2026-10-01) : placement et rognage inchanges, baisse par defaut.
        h.Store.Commits[0].Plan.VoiceTrack.Cues.Should().Be(plan.VoiceTrack.Cues);
        h.Store.Commits[0].Plan.PreviousCues.Should().Be(plan.PreviousCues);
        h.Store.Commits[0].Plan.VoiceTrack.Duck.Should().Be(new VoiceDuckDto(-12, 400, 800));
        h.Committed.Should().ContainSingle();
        h.Committed[0].AnchorEntryId.Should().Be(11);
        h.Committed[0].Plan.Should().BeSameAs(h.Store.Commits[0].Plan);
        h.Vm.IsClosed.Should().BeTrue();
        h.CloseRequests.Should().Be(1);
        h.Vm.Status.Should().Contain("validé").And.Contain("1");
        h.Session.Calls.Should().NotContain("cancel", "la prise validee n'est pas supprimee");
        h.Session.Disposed.Should().BeTrue();
        h.Vm.CommitCommand.CanExecute(null).Should().BeFalse();

        // Voix « avant B » : l'ancre est l'element qui precede B, et B est connu pour l'insertion sans ancre.
        var before = new Harness(previous: false);
        before.Vm.StartRecordingCommand.Execute(null);
        before.Vm.StopCommand.Execute(null);
        await before.Vm.CommitCommand.ExecuteAsync(null);
        before.Store.Commits.Single().PreviousEntryId.Should().Be(10);
        before.Committed.Single().AnchorEntryId.Should().Be(10);
        before.Vm.NextEntryId.Should().Be(12);
        before.Committed.Single().Plan.HasPrevious.Should().BeFalse();
    }

    [Fact]
    public async Task Store_failure_is_shown_as_status_without_exception_and_can_be_retried()
    {
        var h = new Harness();
        h.Vm.StartRecordingCommand.Execute(null);
        h.Vm.StopCommand.Execute(null);
        h.Store.ThrowOn = new InvalidOperationException("serveur injoignable");
        Func<Task> act = () => h.Vm.CommitCommand.ExecuteAsync(null);
        await act.Should().NotThrowAsync();
        h.Vm.HasError.Should().BeTrue();
        h.Vm.Status.Should().Contain("Échec").And.Contain("serveur injoignable");
        h.Committed.Should().BeEmpty();
        h.Vm.IsClosed.Should().BeFalse();
        h.Vm.IsDone.Should().BeTrue();
        h.Vm.IsBusy.Should().BeFalse();
        h.Vm.CommitCommand.CanExecute(null).Should().BeTrue("on peut reessayer");

        h.Store.ThrowOn = null;
        await h.Vm.CommitCommand.ExecuteAsync(null);
        h.Committed.Should().ContainSingle();
        h.Vm.HasError.Should().BeFalse();
    }

    [Fact]
    public void Tick_refreshes_levels_gate_compression_zone_and_positions()
    {
        var h = new Harness();
        var vm = h.Vm;
        var s = h.Session;
        vm.StartPreviewCommand.Execute(null);
        s.PreviousPositionMs = 176_000;
        s.InputPeakDbfs = -12;
        s.GateOpen = false;
        h.Tick();
        vm.PreviousPositionText.Should().Be("2:56");
        vm.PreviousRemainingMs.Should().Be(5000, "enchainement a 181 000");
        vm.PreviousRemainingText.Should().Be("5.0", "un compte a rebours ecrit comme le reste d'un deck");
        vm.CounterLabel.Should().Be("fin de A dans");
        vm.CounterText.Should().Be("5.0");
        vm.CounterTone.Should().Be(VoiceTrackCounterTone.Normal);
        vm.InputLevel.Should().BeApproximately(0.8, 0.001, "-12 dBFS sur une echelle -60..0");
        vm.InputLevelText.Should().MatchRegex(@"^-12[.,]0 dBFS$");
        vm.IsInputHot.Should().BeFalse();
        vm.MicZoneLabel.Should().Be("bon");
        vm.GateLabel.Should().Be("Silence", "le gate ferme, ecrit pour l'animateur");
        vm.GainReductionText.Should().BeEmpty("la puce COMP n'existe que quand la compression agit");
        vm.IsCompressing.Should().BeFalse();

        s.PreviousPositionMs = 179_000;
        h.Tick();
        vm.CounterTone.Should().Be(VoiceTrackCounterTone.Warning, "moins de 3 s avant l'enchainement : ambre");

        vm.StartRecordingCommand.Execute(null);
        s.InputPeakDbfs = -3;
        s.GateOpen = true;
        s.GainReductionDb = 2.4;
        s.RecordingElapsed = TimeSpan.FromMilliseconds(1500);
        s.NextPositionMs = null;
        h.Tick();
        vm.IsInputHot.Should().BeTrue("au-dessus de -6 dBFS : trop fort");
        vm.MicZoneLabel.Should().Be("trop fort");
        vm.InputLevel.Should().BeApproximately(0.95, 0.001);
        vm.GateLabel.Should().Be("Voix détectée");
        vm.IsCompressing.Should().BeTrue();
        vm.GainReductionText.Should().Be("Compression −2,4 dB");
        vm.RecordingElapsedText.Should().Be("0:01");
        vm.CounterLabel.Should().Be("voix");
        vm.CounterText.Should().Be("0:01");
        vm.CounterSecondaryText.Should().Be("fin de A dans 2 s");

        s.InputPeakDbfs = -40;
        h.Tick();
        vm.MicZoneLabel.Should().Be("trop bas");
        s.InputPeakDbfs = double.NegativeInfinity;
        h.Tick();
        vm.InputLevel.Should().Be(0);
        vm.InputLevelText.Should().Be("−∞ dBFS");
        vm.MicZoneLabel.Should().BeEmpty();
    }

    [Fact]
    public void Counter_counts_the_intro_once_B_is_launched_amber_under_3s_red_when_you_talk_over_the_vocals()
    {
        var h = new Harness();
        var vm = h.Vm;
        var s = h.Session;
        vm.StartRecordingCommand.Execute(null);
        for (int i = 0; i < 25; i++) { s.RecordingElapsed = TimeSpan.FromMilliseconds(40 * (i + 1)); h.Tick(); } // 1 s de voix
        vm.StartNextCommand.Execute(null);
        s.NextPositionMs = 4000;
        s.RecordingElapsed = TimeSpan.FromMilliseconds(5000);
        h.Tick();
        vm.CounterLabel.Should().Be("intro restante");
        vm.CounterText.Should().Be("8.0", "intro de 12 s");
        vm.CounterTone.Should().Be(VoiceTrackCounterTone.Normal);
        vm.CounterSecondaryText.Should().Be("voix 0:05 · B lancé à 1 s de voix");
        vm.NextIntroRemainingText.Should().Be("8.0");

        s.NextPositionMs = 10_000;
        h.Tick();
        vm.CounterText.Should().Be("2.0");
        vm.CounterTone.Should().Be(VoiceTrackCounterTone.Warning);

        s.NextPositionMs = 12_500;
        h.Tick();
        vm.CounterText.Should().Be("0.0");
        vm.CounterTone.Should().Be(VoiceTrackCounterTone.Critical);
        vm.CounterSecondaryText.Should().Be("vous parlez sur le chant");
    }

    [Fact]
    public void Timeline_puts_A_the_voice_and_B_on_one_axis_and_shows_the_ducking()
    {
        var h = new Harness();
        var vm = h.Vm;
        var s = h.Session;
        var t = vm.Timeline;
        t.HasPrevious.Should().BeTrue();
        t.HasNext.Should().BeTrue();
        t.PreviousOffsetMs.Should().Be(181_000, "au repos, l'enchainement de A est pose au debut de la prise (axe 0)");
        t.RulerZeroMs.Should().Be(0);
        t.ViewStartMs.Should().Be(-20_000, "20 s de fin de A avant l'enchainement");
        t.ViewLengthMs.Should().Be(45_000);
        t.PlayheadMs.Should().BeNull();
        t.NextGhostMs.Should().Be(0, "B en fantome a l'enchainement de A tant qu'il n'est pas lance");

        vm.StartPreviewCommand.Execute(null);
        s.PreviousPositionMs = 173_000;
        for (int i = 0; i < 50; i++) { h.Tick(40); s.PreviousPositionMs += 40; } // 2 s d'ecoute
        t.PreviousOffsetMs.Should().Be(173_000, "l'ecoute part 8 s avant l'enchainement : ms fichier 173 000 a l'axe 0");
        t.RulerZeroMs.Should().Be(8000, "0 de la regle = l'enchainement de A");
        t.ViewStartMs.Should().Be(-12_000);
        t.PlayheadMs.Should().Be(2000);
        t.PreviousAxisMs(181_000).Should().Be(8000);
        t.VoiceStartMs.Should().BeNull();
        t.IsDucking.Should().BeFalse();

        vm.StartRecordingCommand.Execute(null);
        s.InputPeakDbfs = -12; s.GateOpen = true;
        for (int i = 0; i < 25; i++) { h.Tick(40); s.PreviousPositionMs += 40; s.RecordingElapsed += TimeSpan.FromMilliseconds(40); } // 1 s de voix, A encore audible
        t.VoiceStartMs.Should().Be(2000);
        t.VoiceColumns.Should().Be(50, "1 s de voix a 20 ms par colonne");
        t.VoiceLengthMs.Should().Be(1000);
        t.IsRecordingLive.Should().BeTrue();
        t.IsDucking.Should().BeTrue("A joue encore sous la voix");
        t.PreviousFadeStartMs.Should().Be(175_000, "A baisse la ou la voix a commence");
        t.PreviousFadeMs.Should().Be(2000);
        t.NextGhostMs.Should().Be(3000, "le fantome de B suit la tete de lecture pendant la prise");
        t.NextStartMs.Should().BeNull();

        vm.StartNextCommand.Execute(null);
        s.PreviousPositionMs = null; // A est fondu
        for (int i = 0; i < 25; i++) { h.Tick(40); s.RecordingElapsed += TimeSpan.FromMilliseconds(40); } // 1 s de talk-over
        t.NextStartMs.Should().Be(3000);
        t.NextGhostMs.Should().BeNull();
        t.IsDucking.Should().BeFalse("A ne joue plus");
        t.NextIntroEndAxisMs.Should().Be(15_000, "fin d'intro 12 s apres le depart de B");

        s.PlanToReturn = s.DefaultPlan(2000, 1000, 175_000);
        vm.StopCommand.Execute(null);
        t.IsRecordingLive.Should().BeFalse();
        t.VoiceStartMs.Should().Be(2000, "apres le STOP, la voix se place d'apres le plan : position de A au debut de la prise moins le decalage");
        t.VoiceLengthMs.Should().Be(2000);
        t.VoiceTrimInMs.Should().Be(0);
        t.VoiceTrimOutMs.Should().Be(2000);
        t.NextStartMs.Should().Be(3000);
        t.PreviousFadeStartMs.Should().Be(175_000);
        t.PlayheadMs.Should().BeNull("rien ne joue apres le STOP");
        t.CanMoveVoice.Should().BeTrue();
        t.CanMoveNext.Should().BeTrue();
        vm.VoiceOffsetText.Should().Be("voix 6 s avant l'enchaînement de A");
        vm.NextOffsetText.Should().Be("B part à 1 s de voix");
        t.ViewEndMs.Should().BeGreaterThanOrEqualTo(15_000 + 4000, "la fin d'intro de B reste visible");
    }

    [Fact]
    public void Voice_wave_grows_from_real_peaks_when_the_studio_provides_them_and_dims_gate_closed_parts()
    {
        var h = new Harness(studio: true);
        var vm = h.Vm;
        var s = h.Studio;
        vm.StartRecordingCommand.Execute(null);
        s.TakePeakCalls.Should().Be(1, "les cretes accumulees avant la prise sont jetees au depart");
        s.LivePeak = 0.5f; s.GateOpen = true; s.InputPeakDbfs = -6;
        h.Tick(600);
        vm.Timeline.VoiceColumns.Should().Be(30, "600 ms a 20 ms par colonne");
        vm.Timeline.VoicePeaks![0].Should().Be(WaveformBuilder.Encode(0.5f), "meme echelle que la base (racine carree)");
        vm.Timeline.VoiceGate![0].Should().Be(1);
        s.LivePeak = 0.01f; s.GateOpen = false;
        h.Tick(400);
        vm.Timeline.VoiceColumns.Should().Be(50);
        vm.Timeline.VoiceGate![40].Should().Be(0, "gate ferme : la colonne sera eteinte");
        vm.Timeline.VoicePeaks![40].Should().Be(WaveformBuilder.Encode(0.01f));
        s.TakePeakCalls.Should().Be(3);

        // Sans capacite studio, la crete vient de la valeur instantanee en dBFS.
        var plain = new Harness();
        plain.Vm.StartRecordingCommand.Execute(null);
        plain.Session.InputPeakDbfs = -6;
        plain.Tick(200);
        plain.Vm.Timeline.VoiceColumns.Should().Be(10);
        plain.Vm.Timeline.VoicePeaks![0].Should().Be(WaveformBuilder.Encode(VoiceLevelHistory.LinearFromDbfs(-6)));
    }

    [Fact]
    public void Nudging_B_and_the_voice_revises_the_plan_within_the_planner_rules_and_explains_refusals()
    {
        var h = new Harness();
        var vm = h.Vm;
        vm.StartPreviewCommand.Execute(null);
        vm.StartRecordingCommand.Execute(null);
        vm.StartNextCommand.Execute(null);
        h.Session.PlanToReturn = VoiceTrackPlanner.Build(Previous(), Next(), new RecordingResult(h.Session.FilePath!, 8000, 200, 400, -6, AudioFormat.Studio48), new VoiceTrackTimeline(175_000, 4000, 8000), new VoiceTrackOptions());
        vm.StopCommand.Execute(null);
        vm.AdjustHint.Should().Contain("Glissez");
        vm.Plan!.VoiceTrack.Cues.SegueMs.Should().Be(4000);
        vm.Plan.PreviousCues!.SegueMs.Should().Be(175_050);

        vm.NudgeNextCommand.Execute(100);
        vm.Plan!.VoiceTrack.Cues.SegueMs.Should().Be(4100);
        vm.Plan.Timeline.NextStartOffsetInRecordingMs.Should().Be(4100);
        vm.NextOffsetText.Should().MatchRegex(@"^B part à 4[.,]05 s de voix$", "segue 4 100 ms moins le rognage de tete de 50 ms, avec les decimales utiles");
        vm.AdjustHint.Should().Contain("Glissez", "deplacement accepte : pas de refus a expliquer");

        vm.NudgeNextCommand.Execute(99_000);
        vm.Plan!.VoiceTrack.Cues.SegueMs.Should().Be(7850, "jamais apres la fin de la voix");
        vm.AdjustHint.Should().Be("« Padam Padam » ne peut pas partir après la fin de la voix : au plus tard, il démarre quand la voix se termine.");
        vm.NextOffsetText.Should().Be("B part à la fin de la voix");
        vm.NudgeNextCommand.Execute(-99_000);
        vm.Plan!.VoiceTrack.Cues.SegueMs.Should().Be(50, "jamais avant le debut de la voix");
        vm.AdjustHint.Should().Be("« Padam Padam » ne peut pas partir avant le début de la voix.");

        vm.NudgeVoiceCommand.Execute(-100);
        vm.Plan!.Timeline.PreviousPositionAtRecordStartMs.Should().Be(174_900);
        vm.Plan.PreviousCues!.SegueMs.Should().Be(174_950);
        vm.VoiceOffsetText.Should().MatchRegex(@"^voix 6[.,]05 s avant l'enchaînement de A$");
        vm.Timeline.VoiceStartMs.Should().Be(174_900 - 173_000, "la voix recule sur l'axe, A ne bouge pas");
        vm.NudgeVoiceCommand.Execute(99_000);
        vm.Plan!.PreviousCues!.SegueMs.Should().Be(181_000, "l'enchainement de A ne recule jamais apres l'original");
        vm.AdjustHint.Should().Be("La voix ne peut pas commencer après l'enchaînement prévu de « Houdini » (3:01) : il serait déjà terminé.");
        vm.VoiceOffsetText.Should().Be("voix à l'enchaînement de A");
        vm.NudgeVoiceCommand.Execute(-999_000);
        vm.AdjustHint.Should().Be("La voix ne peut pas commencer avant le début de « Houdini ».");
        vm.Plan!.PreviousCues!.SegueMs.Should().Be(120, "cue-in de A");
        vm.HasWarnings.Should().BeTrue("A coupe de plus de 20 s : le planificateur le dit");
        vm.CommitCommand.CanExecute(null).Should().BeTrue();
    }

    [Fact]
    public void Handle_drags_move_the_voice_relative_to_A_and_B_relative_to_the_voice()
    {
        var h = new Harness();
        var vm = h.Vm;
        vm.StartPreviewCommand.Execute(null);
        vm.StartRecordingCommand.Execute(null);
        vm.StartNextCommand.Execute(null);
        h.Session.PlanToReturn = VoiceTrackPlanner.Build(Previous(), Next(), new RecordingResult(h.Session.FilePath!, 8000, 0, 0, -6, AudioFormat.Studio48), new VoiceTrackTimeline(175_000, 4000, 8000), new VoiceTrackOptions());
        vm.StopCommand.Execute(null);
        int voiceStart = vm.Timeline.VoiceStartMs!.Value;
        voiceStart.Should().Be(2000);

        vm.MoveHandleCommand.Execute(new VoiceTrackHandleMove(VoiceTrackHandle.Next, voiceStart + 2500));
        vm.Plan!.VoiceTrack.Cues.SegueMs.Should().Be(2500);
        vm.Timeline.NextStartMs.Should().Be(voiceStart + 2500);
        vm.Timeline.SelectedHandle.Should().Be(VoiceTrackHandle.Next);

        vm.MoveHandleCommand.Execute(new VoiceTrackHandleMove(VoiceTrackHandle.Voice, 1000));
        vm.Plan!.Timeline.PreviousPositionAtRecordStartMs.Should().Be(174_000, "axe 1000 + decalage 173 000");
        vm.Timeline.VoiceStartMs.Should().Be(1000);
        vm.Timeline.NextStartMs.Should().Be(3500, "B suit la voix");
        vm.Timeline.SelectedHandle.Should().Be(VoiceTrackHandle.Voice);
        vm.SelectHandleCommand.Execute(null);
        vm.Timeline.SelectedHandle.Should().BeNull();
    }

    [Fact]
    public void Replay_toggles_with_space_follows_the_playhead_and_marks_the_listen_step_done()
    {
        var h = new Harness(studio: true);
        var vm = h.Vm;
        var s = h.Studio;
        vm.StartPreviewCommand.Execute(null);
        vm.StartRecordingCommand.Execute(null);
        vm.StartNextCommand.Execute(null);
        s.PlanToReturn = s.DefaultPlan(6000, 4000, 175_000);
        vm.StopCommand.Execute(null);
        vm.CanReplay.Should().BeTrue();
        vm.CurrentStep.Should().Be(VoiceTrackStepKind.Listen);
        vm.ReplayLabel.Should().Be("◁ Réécouter");

        vm.AdvanceCommand.Execute(null);
        vm.IsReplaying.Should().BeTrue();
        vm.ReplayLabel.Should().Be("■ Arrêter");
        vm.HintText.Should().Be("Espace : arrête la réécoute");
        s.Replay.Should().NotBeNull();
        s.Replay!.LeadInMs.Should().Be(3000);
        s.Replay.Previous.Should().NotBeNull();
        s.Replay.Next.Should().NotBeNull();
        s.Replay.PreviousCues!.SegueMs.Should().Be(175_000);
        vm.CurrentStep.Should().Be(VoiceTrackStepKind.Commit, "une fois la reecoute lancee, l'etape suivante est VALIDER");
        vm.Steps.Single(st => st.Kind == VoiceTrackStepKind.Listen).IsDone.Should().BeTrue();

        s.ReplayPreviousPositionMs = 174_000;
        h.Tick();
        vm.Timeline.PlayheadMs.Should().Be(1000, "la tete suit A pendant l'amorce");
        s.ReplayPreviousPositionMs = null; s.VoicePositionMs = 500;
        h.Tick();
        vm.Timeline.PlayheadMs.Should().Be(2500, "puis la voix");
        s.VoicePositionMs = null; s.ReplayNextPositionMs = 1000;
        h.Tick();
        vm.Timeline.PlayheadMs.Should().Be(2000 + 4000 + 1000, "puis B a partir de son depart");

        vm.AdvanceCommand.Execute(null);
        vm.IsReplaying.Should().BeFalse();
        s.Calls.Should().Contain("stop-replay");
        vm.HintText.Should().StartWith("Espace : réécoute");

        vm.AdvanceCommand.Execute(null);
        s.ReplayEnded = true;
        h.Tick();
        vm.IsReplaying.Should().BeFalse("la fin naturelle de la reecoute est vue au tic");
        vm.Timeline.PlayheadMs.Should().BeNull();

        vm.AdvanceCommand.Execute(null);
        vm.NudgeNextCommand.Execute(100);
        vm.IsReplaying.Should().BeFalse("un recalage arrete la reecoute en cours");
    }

    [Fact]
    public void Retake_cancels_the_previous_take_and_opens_a_new_session_on_the_same_items()
    {
        var h = new Harness();
        h.Vm.StartRecordingCommand.Execute(null);
        h.Vm.StopCommand.Execute(null);
        string? file = h.Session.FilePath;
        File.Exists(file!).Should().BeTrue();
        h.Vm.RetakeCommand.Execute(null);
        h.Sessions.Should().HaveCount(2);
        h.Sessions[0].Calls.Should().Contain("cancel");
        h.Sessions[0].Disposed.Should().BeTrue();
        File.Exists(file!).Should().BeFalse("la prise precedente est supprimee");
        h.Sessions[1].Previous!.Title.Should().Be("Houdini");
        h.Vm.StateLabel.Should().Be("PRÊT");
        h.Vm.Plan.Should().BeNull();
        h.Vm.HasWarnings.Should().BeFalse();
        h.Vm.Timeline.VoiceStartMs.Should().BeNull();
        h.Vm.Timeline.VoiceColumns.Should().Be(0);
        h.Vm.CurrentStep.Should().Be(VoiceTrackStepKind.Start);
        h.Vm.StartRecordingCommand.CanExecute(null).Should().BeTrue();
        h.Vm.CommitCommand.CanExecute(null).Should().BeFalse();
        h.Dialogs.Asked.Should().BeEmpty();
    }

    [Fact]
    public void Session_errors_are_shown_as_status_never_thrown()
    {
        var h = new Harness();
        h.Session.ThrowOnStartRecording = new InvalidOperationException("périphérique absent");
        var act = () => h.Vm.StartRecordingCommand.Execute(null);
        act.Should().NotThrow();
        h.Vm.HasError.Should().BeTrue();
        h.Vm.Status.Should().Contain("périphérique absent");
        h.Vm.StateLabel.Should().Be("PRÊT");

        var noMic = new VoiceTrackViewModel((_, _) => throw new InvalidOperationException("aucun micro"), new FakeVoiceTrackStore(), new ManualUiClock(), new StubDialogService(), 1);
        var open = () => noMic.Open(Previous(), Next(), 11);
        open.Should().NotThrow();
        noMic.HasError.Should().BeTrue();
        noMic.Status.Should().StartWith("Micro indisponible : choisissez une entrée dans Paramètres › Audio").And.Contain("aucun micro");
        noMic.HintText.Should().BeEmpty();
        noMic.CurrentStep.Should().BeNull();
        noMic.StartPreviewCommand.CanExecute(null).Should().BeFalse();
        noMic.StartRecordingCommand.CanExecute(null).Should().BeFalse();
        noMic.AdvanceCommand.CanExecute(null).Should().BeFalse();
        noMic.CancelCommand.CanExecute(null).Should().BeTrue("on peut toujours fermer");
        noMic.RetakeCommand.CanExecute(null).Should().BeTrue("reessayer une fois le micro branche");
        var none = () => noMic.Open(null, null, 0);
        none.Should().Throw<ArgumentException>();
    }

    [Fact]
    public void Demo_session_simulates_a_take_through_the_real_planner_and_writes_a_two_second_silent_wav()
    {
        using var s = new DemoVoiceTrackSession(Previous(), Next());
        s.StartPreview();
        s.PreviousPositionMs.Should().BeInRange(173_000, 174_000, "8 s de preroll avant l'enchainement a 181 000");
        s.InputPeakDbfs.Should().BeLessThan(-45);
        s.TakePeak().Should().Be(0f);
        s.StartRecording();
        s.IsRecording.Should().BeTrue();
        s.StartNext();
        s.NextPositionMs.Should().NotBeNull();
        var plan = s.Stop();
        s.State.Should().Be(VoiceTrackState.Done);
        plan.VoiceTrack.Kind.Should().Be(ItemKind.Voicetrack);
        plan.VoiceTrack.DurationMs.Should().Be(plan.Timeline.RecordingDurationMs, "le plan porte la duree reelle de la prise (le vrai planificateur), pas celle du fichier de silence");
        plan.VoiceTrack.Title.Should().Be("VT : Houdini -> Padam Padam");
        plan.Timeline.PreviousPositionAtRecordStartMs.Should().BeInRange(173_000, 175_000);
        plan.Timeline.NextStartOffsetInRecordingMs.Should().NotBeNull();
        plan.PreviousCues!.SegueMs.Should().Be(plan.Timeline.PreviousPositionAtRecordStartMs + plan.VoiceTrack.CueInMs, "l'enchainement de A est avance la ou la voix devient audible");
        plan.PreviousCues.FadeOutMs.Should().Be(2000);
        plan.Warnings.Should().Contain(w => w.Contains("démonstration"));
        var file = new FileInfo(plan.VoiceTrack.FilePath);
        file.Exists.Should().BeTrue();
        file.Length.Should().Be(44 + 2 * AudioFormat.Studio48.SampleRate * 2 * 2, "en-tete 44 octets + 2 s PCM 16 bits stereo");

        // Reecoute simulee : A pendant l'amorce, puis la voix, puis B.
        s.PlayResult(new VoiceTrackReplayRequest(Previous(), plan.PreviousCues, plan.VoiceTrack, Next(), 3000));
        s.IsReplaying.Should().BeTrue();
        ((IVoiceTrackReplay)s).PreviousPositionMs.Should().NotBeNull();
        s.StopReplay();
        s.IsReplaying.Should().BeFalse();

        s.Cancel();
        File.Exists(plan.VoiceTrack.FilePath).Should().BeFalse("Cancel supprime le fichier");

        // Un seul element : sans precedent l'ecoute est ignoree, sans suivant le depart de B est ignore.
        using var before = new DemoVoiceTrackSession(null, Next());
        before.StartPreview();
        before.State.Should().Be(VoiceTrackState.Idle);
        before.StartRecording();
        before.StartNext();
        before.State.Should().Be(VoiceTrackState.RecordingWithNext);
        before.Stop().HasPrevious.Should().BeFalse();
        using var after = new DemoVoiceTrackSession(Previous(), null);
        after.StartRecording();
        after.StartNext();
        after.State.Should().Be(VoiceTrackState.Recording);
        after.Stop().VoiceTrack.Title.Should().StartWith("VT : après");
    }

    [Fact]
    public async Task Local_store_copies_the_wav_journals_the_plan_and_returns_increasing_ids()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-vt-store-" + Guid.NewGuid().ToString("N"));
        try
        {
            var store = new LocalVoiceTrackStore(dir);
            using var s = new FakeVoiceTrackSession(Previous(), Next());
            s.StartRecording();
            var plan = s.DefaultPlan(3000, 1500, "test");
            string original = plan.VoiceTrack.FilePath;
            long id1 = await store.CommitAsync(3, 11, plan);
            long id2 = await store.CommitAsync(3, 11, s.DefaultPlan(3000, null));
            id1.Should().Be(1);
            id2.Should().Be(2);
            plan.VoiceTrack.FilePath.Should().NotBe(original).And.StartWith(store.Directory).And.EndWith(".wav");
            File.Exists(plan.VoiceTrack.FilePath).Should().BeTrue();
            Directory.GetFiles(store.Directory, "*.wav").Should().HaveCount(2, "deux validations la meme seconde ne s'ecrasent pas");
            var journal = store.ReadAll();
            journal.Should().HaveCount(2);
            journal[0].PreviousEntryId.Should().Be(11);
            journal[0].StationId.Should().Be(3);
            journal[0].Timeline.NextStartOffsetInRecordingMs.Should().Be(1500);
            journal[0].Warnings.Should().Equal("test");
            journal[0].PreviousCues!.SegueMs.Should().Be(170_000);

            new LocalVoiceTrackStore(dir).CommitAsync(3, 11, s.DefaultPlan()).Result.Should().Be(3, "les identifiants reprennent apres le journal existant");

            // Voix « avant B » : pas de marqueurs de precedent dans le journal, sans erreur de serialisation.
            using var before = new FakeVoiceTrackSession(null, Next());
            before.StartRecording();
            await store.CommitAsync(3, 10, before.DefaultPlan(2000, 500));
            store.ReadAll()[^1].PreviousCues.Should().BeNull();

            var missing = s.DefaultPlan();
            missing.VoiceTrack.FilePath = Path.Combine(dir, "absent.wav");
            Func<Task> act = () => store.CommitAsync(3, 11, missing);
            await act.Should().ThrowAsync<FileNotFoundException>();
        }
        finally { try { Directory.Delete(dir, recursive: true); } catch (IOException) { } }
    }

    // ------------------------------------------------------------------
    // Regles pures : deroule, historique de niveaux, routage des touches, pics d'un WAV
    // ------------------------------------------------------------------

    [Fact]
    public void Flow_rules_number_the_steps_per_placement_and_map_the_space_bar()
    {
        VoiceTrackFlow.Steps(VoiceTrackPlacement.Between).Select(s => s.Number + s.Label).Should().Equal("1DÉPART", "2PARLER", "3LANCER", "4STOP", "ÉCOUTER", "VALIDER");
        VoiceTrackFlow.Steps(VoiceTrackPlacement.AfterPrevious).Select(s => s.Number + s.Label).Should().Equal("1DÉPART", "2PARLER", "3STOP", "ÉCOUTER", "VALIDER");
        VoiceTrackFlow.Steps(VoiceTrackPlacement.BeforeNext, includeListen: false).Select(s => s.Number + s.Label).Should().Equal("1PARLER", "2LANCER", "3STOP", "VALIDER");

        VoiceTrackFlow.SpaceAction(VoiceTrackState.Idle, VoiceTrackPlacement.Between, true).Should().Be(VoiceTrackSpaceAction.StartPreview);
        VoiceTrackFlow.SpaceAction(VoiceTrackState.Idle, VoiceTrackPlacement.BeforeNext, true).Should().Be(VoiceTrackSpaceAction.StartRecording);
        VoiceTrackFlow.SpaceAction(VoiceTrackState.Previewing, VoiceTrackPlacement.Between, true).Should().Be(VoiceTrackSpaceAction.StartRecording);
        VoiceTrackFlow.SpaceAction(VoiceTrackState.Recording, VoiceTrackPlacement.Between, true).Should().Be(VoiceTrackSpaceAction.StartNext);
        VoiceTrackFlow.SpaceAction(VoiceTrackState.Recording, VoiceTrackPlacement.AfterPrevious, true).Should().Be(VoiceTrackSpaceAction.Stop);
        VoiceTrackFlow.SpaceAction(VoiceTrackState.RecordingWithNext, VoiceTrackPlacement.Between, true).Should().Be(VoiceTrackSpaceAction.Stop);
        VoiceTrackFlow.SpaceAction(VoiceTrackState.Done, VoiceTrackPlacement.Between, true).Should().Be(VoiceTrackSpaceAction.ToggleReplay);
        VoiceTrackFlow.SpaceAction(VoiceTrackState.Done, VoiceTrackPlacement.Between, false).Should().Be(VoiceTrackSpaceAction.None);
        VoiceTrackFlow.SpaceAction(VoiceTrackState.Cancelled, VoiceTrackPlacement.Between, true).Should().Be(VoiceTrackSpaceAction.None);

        VoiceTrackFlow.Hint(VoiceTrackState.Idle, VoiceTrackPlacement.Between, "Titre A", "Titre B", 10_000, true, false).Should().Be("Espace : écoute la fin de « Titre A » depuis 10 s avant l'enchaînement");
        VoiceTrackFlow.Hint(VoiceTrackState.Recording, VoiceTrackPlacement.Between, "Titre A", "Titre B", 8000, true, false).Should().Be("Espace : lance « Titre B » sous votre voix");
        VoiceTrackFlow.Hint(VoiceTrackState.Done, VoiceTrackPlacement.Between, "", "", 8000, false, false).Should().Be("Ctrl+S : valide et insère dans la playlist · Retour arrière : nouvelle prise");
        VoiceTrackFlow.Primary(VoiceTrackState.Done, VoiceTrackPlacement.Between).Should().BeNull();
        VoiceTrackFlow.Primary(VoiceTrackState.Recording, VoiceTrackPlacement.AfterPrevious).Should().Be(("■ STOP", VoiceTrackPrimaryTone.Stop));

        var steps = VoiceTrackFlow.Steps(VoiceTrackPlacement.Between);
        VoiceTrackFlow.Apply(steps, VoiceTrackStepKind.Launch);
        steps.Select(s => s.State).Should().Equal(VoiceTrackStepState.Done, VoiceTrackStepState.Done, VoiceTrackStepState.Current, VoiceTrackStepState.Todo, VoiceTrackStepState.Todo, VoiceTrackStepState.Todo);
        VoiceTrackFlow.Apply(steps, null);
        steps.Should().OnlyContain(s => s.State == VoiceTrackStepState.Todo);
    }

    [Fact]
    public void Level_history_fills_columns_by_elapsed_time_and_merges_short_ticks()
    {
        var h = new VoiceLevelHistory(msPerColumn: 20, initialColumns: 16);
        h.Append(600, 0.5f, true);
        h.Count.Should().Be(30);
        h.Peaks.Take(30).Should().OnlyContain(p => p == WaveformBuilder.Encode(0.5f));
        h.Gate.Take(30).Should().OnlyContain(g => g == 1);
        h.Append(10, 0.9f, true);
        h.Count.Should().Be(30, "10 ms ne font pas une colonne");
        h.Peaks[29].Should().Be(WaveformBuilder.Encode(0.9f), "mais la crete n'est pas perdue : fusionnee dans la derniere colonne");
        h.Append(10, 0.1f, false);
        h.Count.Should().Be(31);
        h.Peaks[30].Should().Be(WaveformBuilder.Encode(0.1f));
        h.Gate[30].Should().Be(0);
        h.DurationMs.Should().Be(620);
        int version = h.Version;
        h.Append(2000, float.NaN, true);
        h.Count.Should().Be(131, "les tampons grandissent sans limite pratique");
        h.Peaks[100].Should().Be(0, "NaN = silence");
        h.Version.Should().BeGreaterThan(version);
        h.Replace(new byte[] { 1, 2, 3 });
        h.Count.Should().Be(3);
        h.Gate.Take(3).Should().OnlyContain(g => g == 1);
        h.Reset();
        h.Count.Should().Be(0);
        VoiceLevelHistory.LinearFromDbfs(-6).Should().BeApproximately(0.501f, 0.001f);
        VoiceLevelHistory.LinearFromDbfs(double.NegativeInfinity).Should().Be(0f);
    }

    [Theory]
    [InlineData(WavSampleFormat.Pcm16)]
    [InlineData(WavSampleFormat.Pcm24)]
    [InlineData(WavSampleFormat.Float32)]
    public void Wav_peak_reader_rebuilds_base_format_peaks_from_a_take(WavSampleFormat sampleFormat)
    {
        string path = Path.Combine(Path.GetTempPath(), $"radio-vt-peaks-{Guid.NewGuid():N}.wav");
        try
        {
            var fmt = new AudioFormat(8000, 1);
            using (var w = new WavWriter(path, fmt, sampleFormat))
            {
                // 0,5 s de silence, 1 s de sinus a 0,5, 0,5 s de silence : 100 colonnes de 20 ms
                var block = new float[8000 * 2];
                for (int i = 4000; i < 12_000; i++) block[i] = 0.5f * MathF.Sin(i * 0.3f);
                w.Write(block, block.Length);
                w.Close();
            }
            var wave = WavPeakReader.TryRead(path, 20);
            wave.Should().NotBeNull();
            wave!.MsPerColumn.Should().Be(20);
            wave.DurationMs.Should().Be(2000);
            wave.Peaks.Should().HaveCount(100);
            wave.Peaks.Take(24).Should().OnlyContain(p => p == 0, "silence de tete");
            wave.Peaks.Skip(26).Take(48).Should().OnlyContain(p => p >= WaveformBuilder.Encode(0.45f) && p <= WaveformBuilder.Encode(0.5f), "crete du sinus dans chaque colonne");
            wave.Peaks.Skip(76).Should().OnlyContain(p => p == 0, "silence de fin");
        }
        finally { try { File.Delete(path); } catch (IOException) { } }

        WavPeakReader.TryRead(Path.Combine(Path.GetTempPath(), "absent-" + Guid.NewGuid().ToString("N") + ".wav")).Should().BeNull();
        using var garbage = new MemoryStream(new byte[] { 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13 });
        WavPeakReader.Read(garbage).Should().BeNull("un flux qui n'est pas un WAV n'est pas une erreur");
    }

    // ------------------------------------------------------------------
    // Defauts corriges en revue
    // ------------------------------------------------------------------

    [Fact]
    public void Reopening_a_closed_view_model_resubscribes_to_the_ui_clock()
    {
        var h = new Harness();
        h.Vm.CancelCommand.Execute(null);
        h.Vm.IsClosed.Should().BeTrue();

        h.Vm.Open(Previous(), Next(), anchorEntryId: 11, nextEntryId: 12);
        h.Vm.IsClosed.Should().BeFalse();
        h.Vm.StateLabel.Should().Be("PRÊT");
        h.Vm.StartPreviewCommand.Execute(null);
        h.Session.PreviousPositionMs = 176_000;
        h.Tick();
        h.Vm.PreviousPositionText.Should().Be("2:56", "la fenetre rouverte doit continuer a recevoir les ticks");
        h.Vm.PreviousRemainingMs.Should().Be(5000);

        // Une seule inscription a l'horloge : un tick = une mise a jour, pas deux.
        h.Vm.CancelCommand.Execute(null);
        h.Vm.Open(Previous(), Next(), anchorEntryId: 11, nextEntryId: 12);
        h.Vm.StartPreviewCommand.Execute(null);
        h.Session.PreviousPositionMs = 100_000;
        h.Tick(600);
        h.Vm.Timeline.PlayheadMs.Should().Be(600, "un tick de 600 ms ne doit pas etre compte deux fois");
    }

    [Fact]
    public void Stop_during_preview_keeps_the_error_when_the_new_session_cannot_be_created()
    {
        int created = 0;
        var clock = new ManualUiClock();
        var vm = new VoiceTrackViewModel((p, n) => ++created == 1 ? new FakeVoiceTrackSession(p, n) : throw new InvalidOperationException("micro débranché"),
            new FakeVoiceTrackStore(), clock, new StubDialogService(), 1);
        vm.Open(Previous(), Next(), 11);
        vm.StartPreviewCommand.Execute(null);
        vm.StopCommand.Execute(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("micro débranché", "le statut d'erreur ne doit pas etre ecrase par « Écoute arrêtée »");
        vm.StateLabel.Should().Be("ANNULÉ");
        vm.StartPreviewCommand.CanExecute(null).Should().BeFalse();
        vm.RetakeCommand.CanExecute(null).Should().BeTrue();
        vm.CancelCommand.CanExecute(null).Should().BeTrue();
    }

    [Fact]
    public async Task Failure_of_the_Committed_handler_is_reported_as_such_without_closing_or_recommitting()
    {
        var h = new Harness();
        h.Vm.Committed += (_, _) => throw new InvalidOperationException("playlist verrouillée");
        h.Vm.StartRecordingCommand.Execute(null);
        h.Vm.StopCommand.Execute(null);
        Func<Task> act = () => h.Vm.CommitCommand.ExecuteAsync(null);
        await act.Should().NotThrowAsync();
        h.Store.Commits.Should().ContainSingle("le depot a bien eu lieu");
        h.Vm.HasError.Should().BeTrue();
        h.Vm.Status.Should().Contain("validé").And.Contain("playlist verrouillée").And.NotContain("Échec de la validation");
        h.Vm.IsClosed.Should().BeFalse("l'operateur doit voir le message");
        h.Vm.IsBusy.Should().BeFalse();
        h.Vm.CommitCommand.CanExecute(null).Should().BeFalse("pas de second depot du meme voice track");
        h.Vm.CancelCommand.Execute(null);
        h.Dialogs.Asked.Should().BeEmpty("la prise est deposee : fermer ne demande pas de confirmation");
        h.Vm.IsClosed.Should().BeTrue();
    }

    [Fact]
    public void Abandoning_a_finished_take_deletes_its_file_even_if_the_session_ignores_Cancel_after_Done()
    {
        var h = new Harness();
        h.Session.KeepFileWhenDone = true;
        h.Vm.StartRecordingCommand.Execute(null);
        h.Vm.StopCommand.Execute(null);
        string file = h.Session.FilePath!;
        File.Exists(file).Should().BeTrue();
        h.Vm.RetakeCommand.Execute(null);
        File.Exists(file).Should().BeFalse("REFAIRE abandonne la prise : son fichier ne doit pas rester dans %TEMP%");

        h.Session.KeepFileWhenDone = true;
        h.Vm.StartRecordingCommand.Execute(null);
        h.Vm.StopCommand.Execute(null);
        string file2 = h.Session.FilePath!;
        h.Dialogs.Answer = true;
        h.Vm.CancelCommand.Execute(null);
        File.Exists(file2).Should().BeFalse("ANNULER une prise terminee non validee supprime son fichier");
        h.Vm.IsClosed.Should().BeTrue();

        // Apres validation, le fichier n'est pas touche par le ViewModel (le depot en est responsable).
        var h3 = new Harness();
        h3.Session.KeepFileWhenDone = true;
        h3.Vm.StartRecordingCommand.Execute(null);
        h3.Vm.StopCommand.Execute(null);
        string file3 = h3.Session.FilePath!;
        h3.Vm.CommitCommand.ExecuteAsync(null).GetAwaiter().GetResult();
        File.Exists(file3).Should().BeTrue("la prise validee est conservee");
        File.Delete(file3);
    }

}

/// <summary>Cablage du voice track dans la fenetre d'antenne : les trois ouvertures, l'ancre d'insertion et l'insertion avant B.</summary>
public class VoiceTrackPlaylistWiringTests
{
    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A" };
        public string Current => "A";
        public void Apply(string skin) { }
    }

    private static MainViewModel Create()
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        DesignData.Populate(vm);
        return vm;
    }

    [Fact]
    public void The_three_openings_raise_the_request_with_the_right_pair_and_Ctrl_T_falls_back_to_after_A()
    {
        var vm = Create();
        var requests = new List<(PlaylistItemViewModel? Previous, PlaylistItemViewModel? Next)>();
        vm.VoiceTrackRequested += (p, n) => requests.Add((p, n));
        var queued = vm.Playlist.Where(p => p.Status == ItemStatus.Queued).ToList();
        queued.Should().HaveCountGreaterThan(2);

        vm.SelectedItem = queued[0];
        vm.OpenVoiceTrackCommand.CanExecute(null).Should().BeTrue();
        vm.OpenVoiceTrackCommand.Execute(null);
        requests.Last().Should().Be((queued[0], queued[1]), "Ctrl+T : entre A et le suivant en attente");
        vm.OpenVoiceTrackBetweenCommand.Execute(null);
        requests.Last().Should().Be((queued[0], queued[1]));
        vm.OpenVoiceTrackBeforeCommand.Execute(null);
        requests.Last().Should().Be((null, queued[0]));
        vm.OpenVoiceTrackAfterCommand.Execute(null);
        requests.Last().Should().Be((queued[0], null));

        vm.SelectedItem = queued[^1];
        vm.OpenVoiceTrackBetweenCommand.CanExecute(null).Should().BeFalse("dernier element : pas de suivant");
        vm.OpenVoiceTrackCommand.Execute(null);
        requests.Last().Should().Be((queued[^1], null), "Ctrl+T sans suivant en attente ouvre « apres A »");

        vm.SelectedItem = vm.Playlist.First(p => p.Status == ItemStatus.Played);
        vm.OpenVoiceTrackCommand.CanExecute(null).Should().BeFalse("un element deja joue ne se voice-tracke pas");
        vm.OpenVoiceTrackBeforeCommand.CanExecute(null).Should().BeFalse();
    }

}
