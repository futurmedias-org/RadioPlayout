using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Players;
using Radio.Automation;
using Radio.Contracts;
using Radio.Tests.Audio;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>Modele de transition : bornes, derivations, application aux marqueurs de ligne.</summary>
public sealed class MixTransitionTests
{
    private static readonly CuePointsDto Prev = new(500, 200_000, 8000, 190_000, 196_000, null, 3000, -1f);
    private static readonly CuePointsDto Next = new(200, 180_000, 6000, null, 176_000, null, null, 0f);

    [Fact]
    public void From_reads_the_line_cues_and_derives_overlap_and_air_length()
    {
        var t = MixTransition.From(Prev, 200_500, 3000, Next, 180_400);
        t.PrevSegueMs.Should().Be(196_000);
        t.PrevCueOutMs.Should().Be(200_000);
        t.PrevFadeOutMs.Should().Be(3000);
        t.NextCueInMs.Should().Be(200);
        t.OverlapMs.Should().Be(4000);
        t.PrevAirLengthMs.Should().Be(195_500);
        t.FadeEndsBeforeCueOut.Should().BeTrue();
        t.PreviewStartMs().Should().Be(186_000);
        t.Validate().Should().BeEmpty();
        t.Describe().Should().Be("chevauchement 4,0 s · fondu sortie 3,0 s · entrée sèche");
    }

    [Fact]
    public void Handles_are_clamped_and_keep_each_other_coherent()
    {
        var t = MixTransition.From(Prev, 200_500, 3000, Next, 180_400);
        t.WithSegue(250_000).PrevSegueMs.Should().Be(200_000, "jamais apres le cue-out");
        t.WithSegue(0).PrevSegueMs.Should().Be(500, "jamais avant le cue-in");
        var cut = t.WithPrevCueOut(190_000);
        cut.PrevCueOutMs.Should().Be(190_000);
        cut.PrevSegueMs.Should().Be(190_000, "le segue suit le cue-out quand il le depasse");
        t.WithPrevCueOut(999_999).PrevCueOutMs.Should().Be(200_500, "borne au fichier");
        t.WithPrevFadeOut(99_000).PrevFadeOutMs.Should().Be(30_000);
        t.WithPrevFadeEnd(197_500).PrevFadeOutMs.Should().Be(1500);
        t.WithNextCueIn(-5).NextCueInMs.Should().Be(0);
        t.WithNextCueIn(999_999).NextCueInMs.Should().Be(179_990, "avant le cue-out du suivant");
        t.WithNextFadeEnd(2700).NextFadeInMs.Should().Be(2500);
        t.Shift(-1000).PrevSegueMs.Should().Be(195_000);
        t.Shift(-1000).OverlapMs.Should().Be(5000);
    }

    [Fact]
    public void Applying_to_lines_touches_only_transition_markers_and_keeps_intro_outro_consistent()
    {
        var t = MixTransition.From(Prev, 200_500, 3000, Next, 180_400).WithSegue(7000).WithPrevCueOut(150_000).WithNextCueIn(7000).WithNextFadeIn(1200);
        var p = t.ApplyToPrevious(Prev);
        p.SegueMs.Should().Be(7000);
        p.CueOutMs.Should().Be(150_000);
        p.FadeOutMs.Should().Be(3000);
        p.IntroEndMs.Should().Be(7000, "l'intro ne peut pas depasser le depart du suivant");
        p.OutroStartMs.Should().Be(150_000, "l'outro ne peut pas depasser le cue-out");
        p.CueInMs.Should().Be(500, "intact");
        p.GainDb.Should().Be(-1f, "intact");
        var n = t.ApplyToNext(Next);
        n.CueInMs.Should().Be(7000);
        n.FadeInMs.Should().Be(1200);
        n.IntroEndMs.Should().Be(7000, "l'intro ne peut pas preceder le cue-in");
        n.SegueMs.Should().Be(176_000, "intact");
        t.ApplyToNext(Next with { IntroEndMs = 9000 }).IntroEndMs.Should().Be(9000);
        MixTransition.From(Prev, 200_500, 3000, Next, 180_400).WithNextFadeIn(0).ApplyToNext(Next).FadeInMs.Should().BeNull();
    }

    [Fact]
    public void Validation_reports_incoherent_values_and_records_compare_by_value()
    {
        var t = MixTransition.From(Prev, 200_500, 3000, Next, 180_400);
        (t with { PrevSegueMs = 250_000 }).Validate().Should().ContainSingle(e => e.Contains("départ du suivant"));
        (t with { PrevCueOutMs = 300_000 }).Validate().Should().Contain(e => e.Contains("dépasse le fichier"));
        (t with { NextFadeInMs = 99_000 }).Validate().Should().Contain(e => e.Contains("fondus"));
        MixTransition.From(Prev, 200_500, 3000, Next, 180_400).Should().Be(t, "egalite par valeur pour detecter les modifications");
        t.WithSegue(195_000).Should().NotBe(t);
    }
}

/// <summary>Le player accepte un nouveau segue et un nouveau fondu pendant la lecture (reglage a chaud de la transition).</summary>
public sealed class PlayerLiveSegueTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly AudioEngine _engine;
    private readonly Radio.Audio.Mixing.MixBus _bus;

    public PlayerLiveSegueTests()
    {
        _engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        _bus = _engine.CreateBus("live");
        _engine.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose() => _engine.Dispose();

    [Fact]
    public void Moving_the_segue_while_playing_starts_the_armed_player_at_the_new_point()
    {
        var a = _engine.CreatePlayer(_bus);
        var b = _engine.CreatePlayer(_bus);
        // A : 3 s, segue prevu a 2,5 s ; B arme.
        a.Load(new PlayerItem("const:0.5:144000", TimeSpan.Zero, TimeSpan.FromSeconds(3), TimeSpan.FromSeconds(2.5), TimeSpan.FromMilliseconds(200)));
        b.Load(new PlayerItem("const:0.5:96000", TimeSpan.Zero, TimeSpan.FromSeconds(2), null, TimeSpan.Zero));
        a.WaitReady(TimeSpan.FromSeconds(3)).Should().BeTrue();
        b.WaitReady(TimeSpan.FromSeconds(3)).Should().BeTrue();
        a.ArmNext(b);
        a.Play();
        var sw = Stopwatch.StartNew();
        while (a.Position < TimeSpan.FromMilliseconds(300) && sw.Elapsed < TimeSpan.FromSeconds(3)) Thread.Sleep(10);
        a.SegueAt.Should().BeCloseTo(TimeSpan.FromSeconds(2.5), TimeSpan.FromMilliseconds(1));

        // Avance du segue a 1,0 s : B doit partir vers 1,0 s de A, pas a 2,5 s.
        a.SetSegue(TimeSpan.FromSeconds(1));
        a.SetFadeOut(TimeSpan.FromMilliseconds(500));
        a.SegueAt.Should().BeCloseTo(TimeSpan.FromSeconds(1), TimeSpan.FromMilliseconds(1));
        while (b.State != PlayerState.Playing && sw.Elapsed < TimeSpan.FromSeconds(4)) Thread.Sleep(5);
        b.State.Should().Be(PlayerState.Playing, "le suivant est parti au nouveau segue");
        var posA = a.Position;
        posA.Should().BeGreaterThan(TimeSpan.FromMilliseconds(950)).And.BeLessThan(TimeSpan.FromMilliseconds(1400), "depart vers 1,0 s, bien avant l'ancien segue a 2,5 s");
        a.Stop(); b.Stop();
    }

    [Fact]
    public void Start_fade_in_applies_to_an_armed_start()
    {
        var a = _engine.CreatePlayer(_bus);
        var b = _engine.CreatePlayer(_bus);
        a.Load(new PlayerItem("silence:48000", TimeSpan.Zero, TimeSpan.FromSeconds(1), TimeSpan.FromMilliseconds(200), TimeSpan.Zero));
        b.Load(new PlayerItem("const:1:96000", TimeSpan.Zero, TimeSpan.FromSeconds(2), null, TimeSpan.Zero));
        b.SetStartFadeIn(TimeSpan.FromMilliseconds(600));
        a.WaitReady(TimeSpan.FromSeconds(3)).Should().BeTrue();
        b.WaitReady(TimeSpan.FromSeconds(3)).Should().BeTrue();
        a.ArmNext(b);
        a.Play();
        var sw = Stopwatch.StartNew();
        while (b.State != PlayerState.Playing && sw.Elapsed < TimeSpan.FromSeconds(3)) Thread.Sleep(5);
        Thread.Sleep(60);
        float early = b.PeakLeft;
        while (b.Position < TimeSpan.FromMilliseconds(900) && sw.Elapsed < TimeSpan.FromSeconds(4)) Thread.Sleep(10);
        float late = b.PeakLeft;
        early.Should().BeLessThan(0.7f, "en cours de fondu d'entree");
        late.Should().BeGreaterThan(0.9f, "fondu termine");
        a.Stop(); b.Stop();
    }
}

/// <summary>Le moteur applique des marqueurs revises : ligne en attente, ligne prechargee (rechargee), ligne a l'antenne (a chaud).</summary>
public sealed class AutomationUpdateCuesTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly AudioEngine _audio;
    private readonly Radio.Audio.Mixing.MixBus _bus;
    private readonly Playlist _playlist = new();

    public AutomationUpdateCuesTests()
    {
        _audio = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        _bus = _audio.CreateBus("test");
        _audio.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose() => _audio.Dispose();

    private PlaylistEntry Add(double seconds, int segueBeforeEndMs = 150)
    {
        int frames = (int)(Fmt.SampleRate * seconds);
        int ms = (int)(seconds * 1000);
        return _playlist.Append(new PlaylistEntry { Title = $"item {seconds}s", Artist = "test", FilePath = $"const:0.5:{frames}", DurationMs = ms, Cues = new CuePointsDto(0, ms, null, null, ms - segueBeforeEndMs, null, null, 0), FadeOutMs = 100 });
    }

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(20); }
    }

    [Fact]
    public async Task Update_cues_moves_the_live_segue_and_reloads_a_preloaded_line()
    {
        var a = Add(6);
        var b = Add(6);
        var c = Add(1);
        using var engine = new AutomationEngine(_audio, _bus, _playlist, null, new AutomationOptions(PlayerCount: 3, CheckFilesExist: false)) { Mode = PlayoutMode.Auto };
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Current?.Id == a.Id && engine.CurrentPosition > TimeSpan.FromMilliseconds(300), 4, "A a l'antenne");
        await WaitUntil(() => _playlist.Snapshot().First(e => e.Id == b.Id).Status == EntryStatus.Loaded, 3, "B precharge");

        // B precharge : nouveau cue-in -> rechargement (sa duree d'antenne change).
        engine.UpdateCues(b.Id, b.Cues with { CueInMs = 3000 }).Should().BeNull();
        _playlist.Snapshot().First(e => e.Id == b.Id).Cues.CueInMs.Should().Be(3000);

        // A a l'antenne : segue ramene a 1,2 s -> B demarre bien avant les 5,85 s prevues.
        var start = DateTime.UtcNow;
        engine.UpdateCues(a.Id, a.Cues with { SegueMs = 1200 }, 200).Should().BeNull();
        await WaitUntil(() => engine.Current?.Id == b.Id, 4, "B a l'antenne apres le segue a chaud");
        (DateTime.UtcNow - start).Should().BeLessThan(TimeSpan.FromSeconds(2.5));
        engine.CurrentPosition.Should().BeLessThan(TimeSpan.FromSeconds(3), "B joue depuis peu");

        engine.UpdateCues(9999, a.Cues).Should().Contain("introuvable");
        await WaitUntil(() => _playlist.Snapshot().First(e => e.Id == a.Id).IsDone, 4, "A termine");
        engine.UpdateCues(a.Id, a.Cues).Should().Contain("joué", "une ligne terminee ne se modifie plus");
        engine.StopAll();
    }
}
