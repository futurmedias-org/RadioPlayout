using FluentAssertions;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Xunit;
using static Radio.Tests.Automation.VoiceTracking.VoiceTrackTestData;

namespace Radio.Tests.Automation.VoiceTracking;

public sealed class VoiceTrackSessionTests : IDisposable
{
    private static readonly DateTime T0 = new(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc);

    private readonly ManualClock _clock = new(T0);
    private readonly FakeVoiceTrackAudio _audio;
    private readonly string _path;
    private readonly PlaylistEntry _previous = Entry(1, "Précédent", 180_000, 177_000);
    private readonly PlaylistEntry _next = Entry(2, "Suivant", 200_000, 197_000, introEndMs: 10_000);
    private readonly List<VoiceTrackState> _states = new();

    public VoiceTrackSessionTests()
    {
        _audio = new FakeVoiceTrackAudio(_clock);
        _path = Path.Combine(Path.GetTempPath(), $"radio-vt-test-{Guid.NewGuid():N}.wav");
    }

    public void Dispose()
    {
        try { if (File.Exists(_path)) File.Delete(_path); } catch (IOException) { }
    }

    private VoiceTrackSession NewSession(VoiceTrackOptions? options = null)
    {
        var s = new VoiceTrackSession(_previous, _next, _audio, _path, options, _clock);
        s.StateChanged += _states.Add;
        return s;
    }

    [Fact]
    public void Preview_plays_previous_from_preroll_before_its_segue()
    {
        using var s = NewSession();
        s.State.Should().Be(VoiceTrackState.Idle);

        s.StartPreview();

        s.State.Should().Be(VoiceTrackState.Previewing);
        _audio.PreviousPlayed.Should().BeSameAs(_previous);
        _audio.PreviousStartMs.Should().Be(177_000 - 8000);
        _states.Should().Equal(VoiceTrackState.Previewing);

        // Un second appel est ignore.
        s.StartPreview();
        _audio.Calls.Should().ContainSingle();
    }

    [Fact]
    public void Preview_start_is_never_before_cue_in()
    {
        var shortPrev = Entry(3, "Court", 5000, null);
        using var s = new VoiceTrackSession(shortPrev, _next, _audio, _path, new VoiceTrackOptions(PrerollMs: 8000), _clock);
        s.StartPreview();
        _audio.PreviousStartMs.Should().Be(0);
    }

    [Fact]
    public void Full_flow_preview_record_next_stop_builds_a_coherent_plan()
    {
        using var s = NewSession();
        s.StartPreview();
        _audio.PreviousPositionMs = 172_000; // la voix demarre quand le precedent est a 2:52

        _clock.Advance(TimeSpan.FromSeconds(3));
        s.StartRecording();
        s.State.Should().Be(VoiceTrackState.Recording);
        s.PreviousPositionAtRecordStartMs.Should().Be(172_000);
        _audio.Fake.StartedPath.Should().Be(_path);
        _audio.Fake.IsRecording.Should().BeTrue();

        _clock.Advance(TimeSpan.FromMilliseconds(3500));
        s.RecordingElapsed.Should().Be(TimeSpan.FromMilliseconds(3500));
        s.StartNext();
        s.State.Should().Be(VoiceTrackState.RecordingWithNext);
        s.NextStartOffsetInRecordingMs.Should().Be(3500);
        _audio.NextPlayed.Should().BeSameAs(_next);

        // StartNext une seconde fois : ignore.
        _clock.Advance(TimeSpan.FromMilliseconds(500));
        s.StartNext();
        s.NextStartOffsetInRecordingMs.Should().Be(3500);
        _audio.Calls.Count(c => c == "PlayNext").Should().Be(1);

        _clock.Advance(TimeSpan.FromMilliseconds(2000));
        _audio.Fake.LeadingSilenceMs = 250;
        _audio.Fake.TrailingSilenceMs = 300;
        var plan = s.Stop();

        s.State.Should().Be(VoiceTrackState.Done);
        _states.Should().Equal(VoiceTrackState.Previewing, VoiceTrackState.Recording, VoiceTrackState.RecordingWithNext, VoiceTrackState.Done);
        _audio.Fake.IsRecording.Should().BeFalse();
        _audio.LastStopFade.Should().Be(TimeSpan.FromMilliseconds(300));
        s.RecordingElapsed.Should().Be(TimeSpan.FromMilliseconds(6000));

        plan.Timeline.Should().Be(new VoiceTrackTimeline(172_000, 3500, 6000));
        plan.VoiceTrack.FilePath.Should().Be(_path);
        plan.VoiceTrack.DurationMs.Should().Be(6000);
        plan.VoiceTrack.Cues.CueInMs.Should().Be(100);
        plan.VoiceTrack.Cues.CueOutMs.Should().Be(5950);
        plan.VoiceTrack.Cues.SegueMs.Should().Be(3500);
        plan.PreviousCues!.SegueMs.Should().Be(172_100);
        plan.PreviousCues!.FadeOutMs.Should().Be(2000);
        plan.Warnings.Should().BeEmpty();
        s.Plan.Should().BeSameAs(plan);
        s.Stop().Should().BeSameAs(plan); // idempotent une fois Done
        File.Exists(_path).Should().BeTrue();
    }

    [Fact]
    public void Recording_without_preview_has_no_previous_position()
    {
        using var s = NewSession();
        s.StartRecording();
        s.State.Should().Be(VoiceTrackState.Recording);
        s.PreviousPositionAtRecordStartMs.Should().BeNull();

        _clock.Advance(TimeSpan.FromSeconds(4));
        var plan = s.Stop();
        plan.Timeline.PreviousPositionAtRecordStartMs.Should().BeNull();
        plan.Timeline.NextStartOffsetInRecordingMs.Should().BeNull();
        plan.PreviousCues!.Should().BeSameAs(_previous.Cues);
        plan.VoiceTrack.Cues.SegueMs.Should().Be(4000); // = cue-out : le suivant enchaine a la fin de la voix
    }

    [Fact]
    public void StartRecording_twice_is_ignored()
    {
        using var s = NewSession();
        s.StartRecording();
        s.StartRecording();
        s.State.Should().Be(VoiceTrackState.Recording);
        _states.Should().Equal(VoiceTrackState.Recording);
    }

    [Fact]
    public void StartNext_outside_recording_is_ignored()
    {
        using var s = NewSession();
        s.StartNext();
        s.StartPreview();
        s.StartNext();
        s.State.Should().Be(VoiceTrackState.Previewing);
        _audio.NextPlayed.Should().BeNull();
    }

    [Fact]
    public void Stop_from_idle_or_previewing_throws()
    {
        using var s = NewSession();
        s.Invoking(x => x.Stop()).Should().Throw<InvalidOperationException>().WithMessage("rien n'a été enregistré");
        s.StartPreview();
        s.Invoking(x => x.Stop()).Should().Throw<InvalidOperationException>().WithMessage("rien n'a été enregistré");
        s.State.Should().Be(VoiceTrackState.Previewing);
    }

    [Fact]
    public void Cancel_while_recording_stops_and_deletes_the_file()
    {
        using var s = NewSession();
        s.StartPreview();
        s.StartRecording();
        _clock.Advance(TimeSpan.FromSeconds(2));
        s.StartNext();
        File.Exists(_path).Should().BeTrue();

        s.Cancel();

        s.State.Should().Be(VoiceTrackState.Cancelled);
        _audio.Fake.IsRecording.Should().BeFalse();
        _audio.Fake.StopCount.Should().Be(1);
        _audio.Calls.Last().Should().Be("StopAll");
        File.Exists(_path).Should().BeFalse();
        _states.Last().Should().Be(VoiceTrackState.Cancelled);
        s.Invoking(x => x.Stop()).Should().Throw<InvalidOperationException>();

        // Cancel une seconde fois : sans effet.
        s.Cancel();
        _audio.Calls.Count(c => c == "StopAll").Should().Be(1);
    }

    [Fact]
    public void Cancel_while_previewing_only_stops_the_audio()
    {
        using var s = NewSession();
        s.StartPreview();
        s.Cancel();
        s.State.Should().Be(VoiceTrackState.Cancelled);
        _audio.Fake.StopCount.Should().Be(0);
        _audio.Calls.Should().Equal("PlayPrevious(169000)", "StopAll");
    }

    [Fact]
    public void Dispose_cancels_an_active_recording()
    {
        var s = NewSession();
        s.StartRecording();
        s.Dispose();
        s.State.Should().Be(VoiceTrackState.Cancelled);
        File.Exists(_path).Should().BeFalse();
    }

    [Fact]
    public void Live_properties_are_delegated_to_audio_and_recorder()
    {
        using var s = NewSession();
        _audio.PreviousPositionMs = 1234;
        _audio.NextPositionMs = 56;
        _audio.Fake.InputPeakDbfs = -12.5;
        _audio.Fake.GainReductionDb = 2.5;
        _audio.Fake.GateOpen = false;

        s.PreviousPositionMs.Should().Be(1234);
        s.NextPositionMs.Should().Be(56);
        s.InputPeakDbfs.Should().Be(-12.5);
        s.GainReductionDb.Should().Be(2.5);
        s.GateOpen.Should().BeFalse();
        s.RecordingElapsed.Should().Be(TimeSpan.Zero);
    }

    [Fact]
    public void StartNext_falls_back_to_recorder_elapsed_when_clock_did_not_advance()
    {
        // Horloge figee (ex. horloge systeme a resolution grossiere) : on prend l'ecoule de l'enregistreur (ici 0 aussi).
        using var s = NewSession();
        s.StartRecording();
        s.StartNext();
        s.NextStartOffsetInRecordingMs.Should().Be(0);
    }

    [Fact]
    public void Stop_when_the_recorder_fails_to_finalize_cleans_up_cancels_and_rethrows()
    {
        // Disque plein a la finalisation : la prise est perdue, mais le bus d'ecoute est coupe, le fichier partiel supprime et
        // la session passe en Cancelled (pas bloquee en Recording) ; l'erreur d'origine remonte a l'UI.
        using var s = NewSession();
        s.StartPreview();
        s.StartRecording();
        _clock.Advance(TimeSpan.FromSeconds(2));
        s.StartNext();
        _audio.Fake.ThrowOnStop = new IOException("disque plein");

        s.Invoking(x => x.Stop()).Should().Throw<IOException>().WithMessage("disque plein");

        s.State.Should().Be(VoiceTrackState.Cancelled);
        s.Plan.Should().BeNull();
        _audio.Fake.StopCount.Should().Be(1);
        _audio.Calls.Last().Should().Be("StopAll");
        File.Exists(_path).Should().BeFalse();
        _states.Last().Should().Be(VoiceTrackState.Cancelled);
        s.Invoking(x => x.Stop()).Should().Throw<InvalidOperationException>().WithMessage("la session a été annulée");
        // Cancel apres coup : sans effet (pas de second StopAll).
        s.Cancel();
        _audio.Calls.Count(c => c == "StopAll").Should().Be(1);
    }

    [Fact]
    public void Session_without_previous_ignores_preview_and_records_before_the_next()
    {
        // Voix « avant B » : pas de fin de precedent a ecouter, la prise demarre seule, Espace lance B.
        using var s = new VoiceTrackSession(null, _next, _audio, _path, null, _clock);
        s.Previous.Should().BeNull();
        s.StartPreview();
        s.State.Should().Be(VoiceTrackState.Idle, "rien a ecouter sans precedent");
        _audio.Calls.Should().BeEmpty();
        s.StartRecording();
        _clock.Advance(TimeSpan.FromSeconds(2));
        s.StartNext();
        s.State.Should().Be(VoiceTrackState.RecordingWithNext);
        _clock.Advance(TimeSpan.FromSeconds(3));
        var plan = s.Stop();
        plan.HasPrevious.Should().BeFalse();
        plan.PreviousCues!.Should().BeNull();
        plan.Timeline.Should().Be(new VoiceTrackTimeline(null, 2000, 5000));
        plan.VoiceTrack.Cues.SegueMs.Should().Be(2000);
        plan.VoiceTrack.Title.Should().StartWith("VT : avant");
    }

    [Fact]
    public void Session_without_next_ignores_start_next_and_ends_at_stop()
    {
        // Voix « apres A » : on ecoute la fin de A, on parle dessus, personne n'est lance ; le VT enchaine a sa fin.
        using var s = new VoiceTrackSession(_previous, null, _audio, _path, null, _clock);
        s.Next.Should().BeNull();
        s.StartPreview();
        _audio.PreviousPositionMs = 172_000;
        s.StartRecording();
        _clock.Advance(TimeSpan.FromSeconds(2));
        s.StartNext();
        s.State.Should().Be(VoiceTrackState.Recording, "pas de suivant a lancer");
        _audio.NextPlayed.Should().BeNull();
        _clock.Advance(TimeSpan.FromSeconds(2));
        var plan = s.Stop();
        plan.HasPrevious.Should().BeTrue();
        plan.PreviousCues!.SegueMs.Should().Be(172_000);
        plan.Timeline.NextStartOffsetInRecordingMs.Should().BeNull();
        plan.VoiceTrack.Cues.SegueMs.Should().Be(4000);
        plan.VoiceTrack.Title.Should().StartWith("VT : après");
    }

    [Fact]
    public void Session_needs_at_least_one_element_and_exposes_its_audio()
    {
        var act = () => new VoiceTrackSession(null, null, _audio, _path, null, _clock);
        act.Should().Throw<ArgumentException>();
        using var s = NewSession();
        s.Audio.Should().BeSameAs(_audio, "le client y retrouve les crêtes en direct et la réécoute");
    }

    [Fact]
    public void Cancel_while_previewing_does_not_delete_a_foreign_file_at_the_recording_path()
    {
        // Rien n'a ete enregistre : un fichier qui existerait deja a cet emplacement n'est pas a nous, on n'y touche pas.
        File.WriteAllBytes(_path, new byte[] { 1, 2, 3 });
        using var s = NewSession();
        s.StartPreview();
        s.Cancel();
        File.Exists(_path).Should().BeTrue();
    }
}
