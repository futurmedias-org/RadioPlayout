using FluentAssertions;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Contracts;
using Xunit;
using static Radio.Tests.Automation.VoiceTracking.VoiceTrackTestData;

namespace Radio.Tests.Automation.VoiceTracking;

/// <summary>Bus d'ecoute qui sait baisser l'hote (comme VoiceTrackAudio) : les baisses demandees sont enregistrees.</summary>
public sealed class FakeDuckingVoiceTrackAudio : IVoiceTrackAudio, IVoiceMonitorDuck
{
    private readonly FakeVoiceTrackAudio _inner;
    public FakeDuckingVoiceTrackAudio(ManualClock clock) => _inner = new FakeVoiceTrackAudio(clock);

    public FakeVoiceTrackAudio Inner => _inner;
    public readonly List<(float Gain, int RampMs)> Ducks = new();
    public readonly List<float> NextStartGains = new();

    public void DuckPrevious(float gainLinear, int rampMs) => Ducks.Add((gainLinear, rampMs));
    public void SetNextStartGain(float gainLinear) => NextStartGains.Add(gainLinear);
    public void PlayPrevious(PlaylistEntry previous, int startMs) => _inner.PlayPrevious(previous, startMs);
    public void PlayNext(PlaylistEntry next) => _inner.PlayNext(next);
    public void StopAll(TimeSpan fade) => _inner.StopAll(fade);
    public int? PreviousPositionMs { get => _inner.PreviousPositionMs; set => _inner.PreviousPositionMs = value; }
    public int? NextPositionMs => _inner.NextPositionMs;
    public IVoiceRecorder Recorder => _inner.Recorder;
    public void Dispose() { }
}

public sealed class VoiceOverSessionTests : IDisposable
{
    private static readonly DateTime T0 = new(2026, 10, 1, 10, 0, 0, DateTimeKind.Utc);

    private readonly ManualClock _clock = new(T0);
    private readonly FakeDuckingVoiceTrackAudio _audio;
    private readonly string _path = Path.Combine(Path.GetTempPath(), $"radio-vo-test-{Guid.NewGuid():N}.wav");
    private readonly PlaylistEntry _host = Entry(1, "Hôte", 200_000, 195_000, introEndMs: 15_000);
    private readonly List<VoiceTrackState> _states = new();

    public VoiceOverSessionTests() => _audio = new FakeDuckingVoiceTrackAudio(_clock);

    public void Dispose()
    {
        try { if (File.Exists(_path)) File.Delete(_path); } catch (IOException) { }
    }

    private VoiceOverSession NewSession()
    {
        var s = new VoiceOverSession(_host, _audio, _path);
        s.StateChanged += _states.Add;
        return s;
    }

    [Fact]
    public void Preview_plays_the_host_from_the_chosen_position_bounded_to_its_cues()
    {
        using var s = NewSession();
        s.StartPreview(-500);
        _audio.Inner.PreviousPlayed.Should().BeSameAs(_host);
        _audio.Inner.PreviousStartMs.Should().Be(0, "jamais avant le cue-in");
        s.State.Should().Be(VoiceTrackState.Previewing);

        s.StopPreview();
        s.State.Should().Be(VoiceTrackState.Idle);
        _audio.Inner.Calls.Should().Equal("PlayPrevious(0)", "StopAll");

        s.StartPreview(10_000);
        _audio.Inner.PreviousStartMs.Should().Be(10_000);
        _states.Should().Equal(VoiceTrackState.Previewing, VoiceTrackState.Idle, VoiceTrackState.Previewing);
    }

    [Fact]
    public void Recording_over_the_host_ducks_it_at_the_monitor_and_places_the_voice_where_the_host_was()
    {
        using var s = NewSession();
        s.StartPreview(10_000);
        _audio.PreviousPositionMs = 12_000;

        s.StartRecording(new VoiceOverlaySound(-12, 400, 800));

        s.State.Should().Be(VoiceTrackState.Recording);
        s.HostPositionAtRecordStartMs.Should().Be(12_000);
        _audio.Ducks.Should().ContainSingle();
        _audio.Ducks[0].Gain.Should().BeApproximately((float)Math.Pow(10, -12 / 20.0), 1e-4f);
        _audio.Ducks[0].RampMs.Should().Be(400);

        _audio.Inner.Fake.ForcedDurationMs = 6000;
        _audio.Inner.Fake.LeadingSilenceMs = 650;
        var plan = s.Stop(fallbackOffsetMs: 0, new VoiceOverlaySound(-12, 400, 800, GainDb: 2));

        s.State.Should().Be(VoiceTrackState.Done);
        // Rognage de tete : 650 - 150 de marge = 500 ms ; la voix devient audible a 12 000 + 500 dans le fichier de l'hote.
        plan.Overlay.CueInMs.Should().Be(500);
        plan.Overlay.OffsetMs.Should().Be(12_500);
        plan.Overlay.FilePath.Should().Be(_path);
        plan.Overlay.MediaItemId.Should().BeNull();
        plan.Overlay.DuckDb.Should().Be(-12);
        plan.Overlay.GainDb.Should().Be(2);
        _audio.Inner.Calls.Should().EndWith("StopAll");
    }

    [Fact]
    public void No_duck_at_the_monitor_when_the_setting_is_zero_or_the_host_is_not_playing()
    {
        using (var s = NewSession())
        {
            s.StartPreview(0);
            s.StartRecording(new VoiceOverlaySound(0));
            s.Cancel();
        }
        using (var s = new VoiceOverSession(_host, _audio, _path))
        {
            s.StartRecording(new VoiceOverlaySound(-12));
            s.HostPositionAtRecordStartMs.Should().BeNull();
            s.Cancel();
        }
        _audio.Ducks.Should().BeEmpty();
    }

    [Fact]
    public void Without_listening_the_voice_goes_to_the_fallback_offset()
    {
        using var s = NewSession();
        s.StartRecording(new VoiceOverlaySound());
        _audio.Inner.Fake.ForcedDurationMs = 4000;
        var plan = s.Stop(fallbackOffsetMs: 15_000, new VoiceOverlaySound());
        plan.Overlay.OffsetMs.Should().Be(15_000);
    }

    [Fact]
    public void Cancel_during_the_take_deletes_the_file_and_a_finished_take_survives_dispose()
    {
        using (var s = NewSession())
        {
            s.StartRecording(new VoiceOverlaySound());
            File.Exists(_path).Should().BeTrue();
            s.Cancel();
            s.State.Should().Be(VoiceTrackState.Cancelled);
            File.Exists(_path).Should().BeFalse();
            var act = () => s.Stop(0, new VoiceOverlaySound());
            act.Should().Throw<InvalidOperationException>().WithMessage("*annulée*");
        }

        var done = NewSession();
        done.StartRecording(new VoiceOverlaySound());
        _audio.Inner.Fake.ForcedDurationMs = 3000;
        done.Stop(0, new VoiceOverlaySound());
        done.Dispose();
        done.Cancel();
        File.Exists(_path).Should().BeTrue("une prise terminee appartient a la fenetre (validation ou suppression explicite)");
    }

    [Fact]
    public void A_failing_recorder_stop_cancels_the_session_and_rethrows()
    {
        using var s = NewSession();
        s.StartRecording(new VoiceOverlaySound());
        _audio.Inner.Fake.ThrowOnStop = new IOException("disque plein");
        var act = () => s.Stop(0, new VoiceOverlaySound());
        act.Should().Throw<IOException>().WithMessage("disque plein");
        s.State.Should().Be(VoiceTrackState.Cancelled);
        File.Exists(_path).Should().BeFalse();
    }
}
