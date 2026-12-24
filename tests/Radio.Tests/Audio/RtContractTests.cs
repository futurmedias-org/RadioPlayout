using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Events;
using Radio.Audio.Fades;
using Radio.Audio.Mixing;
using Radio.Audio.Players;
using Xunit;

namespace Radio.Tests.Audio;

/// <summary>
/// Tests du contrat temps reel decrit dans Radio.Audio/ARCHITECTURE.md.
/// Le bus est rendu "a la main" (pas de sortie ouverte) : le test est le thread audio.
/// </summary>
public class RtContractTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private const int Block = 512;
    private readonly AudioEngine _engine;
    private readonly MixBus _bus;
    private readonly float[] _mix = new float[Block * 2];

    public RtContractTests()
    {
        _engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(MaxBufferFrames: 4096, PlayerRingSeconds: 2));
        _bus = _engine.CreateBus("test");
    }

    public void Dispose() => _engine.Dispose();

    private void Render() => _bus.Render(_mix, Block);

    private static PlayerItem Item(string path, long? segueFrame = null, double fadeSeconds = 0, long? cueOutFrame = null)
        => new(path, TimeSpan.Zero,
            cueOutFrame is { } co ? Fmt.DurationFromFrames(co) : null,
            segueFrame is { } s ? Fmt.DurationFromFrames(s) : null,
            TimeSpan.FromSeconds(fadeSeconds));

    private AudioEvent? WaitEvent(AudioEventKind kind, int playerId, TimeSpan? timeout = null)
    {
        var sw = Stopwatch.StartNew();
        var limit = timeout ?? TimeSpan.FromSeconds(3);
        while (sw.Elapsed < limit)
        {
            if (_engine.Events.TryRead(out var e))
            {
                if (e.Kind == kind && e.PlayerId == playerId) return e;
                continue;
            }
            Thread.Sleep(1);
        }
        return null;
    }

    // ------------------------------------------------------------------

    [Fact]
    public void Render_path_allocates_zero_bytes_including_a_crossfade()
    {
        var a = _engine.CreatePlayer(_bus);
        var b = _engine.CreatePlayer(_bus);
        a.Load(Item("const:0.5:48000", segueFrame: 24000, fadeSeconds: 0.25));
        b.Load(Item("const:0.25:48000"));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        b.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.ArmNext(b);
        a.Play();

        // Echauffement : JIT, premieres commandes.
        for (int i = 0; i < 10; i++) Render();

        long before = GC.GetAllocatedBytesForCurrentThread();
        // 48000 frames = 94 blocs : traverse le segue (frame 24000), le fade et la fin de A.
        for (int i = 0; i < 100; i++) Render();
        long after = GC.GetAllocatedBytesForCurrentThread();

        (after - before).Should().Be(0, "le thread audio ne doit jamais allouer");
        _bus.Stats.Callbacks.Should().Be(110);
    }

    [Fact]
    public void Segue_starts_next_player_on_the_exact_frame()
    {
        var a = _engine.CreatePlayer(_bus);
        var b = _engine.CreatePlayer(_bus);
        // A silencieux, segue a la frame 1000 (au milieu du 2e bloc), B constant a 1.0
        a.Load(Item("silence:4000", segueFrame: 1000, fadeSeconds: 0));
        b.Load(Item("const:1:4000"));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        b.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.ArmNext(b);
        a.Play();

        var output = new List<float>();
        for (int i = 0; i < 4; i++) { Render(); for (int f = 0; f < Block; f++) output.Add(_mix[f * 2]); }

        output.Take(1000).Should().OnlyContain(v => v == 0f, "rien ne doit sortir avant le point de segue");
        output[1000].Should().Be(1f, "B demarre exactement a la frame de segue");
        output.Skip(1000).Take(1000).Should().OnlyContain(v => v == 1f);
        b.State.Should().Be(PlayerState.Playing);
    }

    [Fact]
    public void Segue_when_next_is_before_in_bus_order_is_still_sample_accurate()
    {
        // B est cree AVANT A : il est rendu avant A dans le bloc. Le second passage du bus doit rattraper le demarrage.
        var b = _engine.CreatePlayer(_bus);
        var a = _engine.CreatePlayer(_bus);
        a.Load(Item("silence:4000", segueFrame: 700, fadeSeconds: 0));
        b.Load(Item("const:1:4000"));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        b.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.ArmNext(b);
        a.Play();

        var output = new List<float>();
        for (int i = 0; i < 3; i++) { Render(); for (int f = 0; f < Block; f++) output.Add(_mix[f * 2]); }
        output.Take(700).Should().OnlyContain(v => v == 0f);
        output[700].Should().Be(1f);
        output[699].Should().Be(0f);
    }

    [Fact]
    public void Gapless_segue_at_end_of_item_leaves_no_silent_frame()
    {
        var a = _engine.CreatePlayer(_bus);
        var b = _engine.CreatePlayer(_bus);
        a.Load(Item("const:0.5:2000", segueFrame: 2000, fadeSeconds: 0, cueOutFrame: 2000));
        b.Load(Item("const:0.5:2000"));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        b.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.ArmNext(b);
        a.Play();

        var output = new List<float>();
        for (int i = 0; i < 9; i++) { Render(); for (int f = 0; f < Block; f++) output.Add(_mix[f * 2]); }

        output.Take(4000).Should().OnlyContain(v => Math.Abs(v - 0.5f) < 1e-6f, "A puis B sans trou ni chevauchement");
        output.Skip(4000).Should().OnlyContain(v => v == 0f);
        WaitEvent(AudioEventKind.PlayerEnded, a.Id).Should().NotBeNull();
        WaitEvent(AudioEventKind.PlayerEnded, b.Id).Should().NotBeNull();
    }

    [Fact]
    public void FadeOut_follows_curve_and_ends_player()
    {
        var a = _engine.CreatePlayer(_bus);
        a.Load(Item("const:1:48000"));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.Play();
        Render();
        a.FadeOut(Fmt.DurationFromFrames(1024), FadeCurve.Linear);

        var output = new List<float>();
        for (int i = 0; i < 3; i++) { Render(); for (int f = 0; f < Block; f++) output.Add(_mix[f * 2]); }

        output[0].Should().BeApproximately(1f, 1e-5f);
        output[512].Should().BeApproximately(0.5f, 2e-3f, "mi-parcours d'un fade lineaire de 1024 frames");
        output[1023].Should().BeLessThan(0.01f);
        output.Skip(1024).Should().OnlyContain(v => v == 0f, "apres le fade le player est termine");
        WaitEvent(AudioEventKind.FadeCompleted, a.Id).Should().NotBeNull();
        a.State.Should().Be(PlayerState.Ended);
    }

    [Fact]
    public void Corrupted_file_at_open_sets_Error_and_emits_event_without_touching_the_bus()
    {
        var a = _engine.CreatePlayer(_bus);
        var b = _engine.CreatePlayer(_bus);
        b.Load(Item("const:0.5:48000"));
        b.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        b.Play();
        Render();

        a.Load(Item("bad"));
        a.Play();
        WaitEvent(AudioEventKind.DecodeError, a.Id).Should().NotBeNull();
        a.State.Should().Be(PlayerState.Error);

        for (int i = 0; i < 5; i++) Render();
        _mix[0].Should().BeApproximately(0.5f, 1e-6f, "B continue de jouer normalement");
        b.State.Should().Be(PlayerState.Playing);
    }

    [Fact]
    public void Corruption_during_playback_ends_item_and_bus_keeps_running()
    {
        var a = _engine.CreatePlayer(_bus);
        var b = _engine.CreatePlayer(_bus);
        // badread : le decodeur leve a mi-fichier (frame 200000), au-dela de la capacite du ring (2 s) :
        // l'erreur survient donc pendant la lecture, une fois que le RT a consomme assez de frames.
        a.Load(Item("badread:400000"));
        b.Load(Item("const:0.5:400000"));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        b.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.Play(); b.Play();

        AudioEvent? error = null;
        for (int i = 0; i < 600 && error is null; i++)
        {
            Render();
            _mix[0].Should().BeGreaterThan(0.49f, "le bus continue de produire de l'audio pendant toute la sequence");
            if (i % 10 == 0) error = WaitEvent(AudioEventKind.DecodeError, a.Id, TimeSpan.FromMilliseconds(5));
        }
        error ??= WaitEvent(AudioEventKind.DecodeError, a.Id, TimeSpan.FromSeconds(2));
        error.Should().NotBeNull();
        a.State.Should().Be(PlayerState.Error);
        for (int i = 0; i < 5; i++) Render();
        _mix[0].Should().BeApproximately(0.5f, 1e-6f);
        b.State.Should().Be(PlayerState.Playing);
    }

    [Fact]
    public void Exception_thrown_by_a_player_on_the_audio_thread_does_not_stop_the_bus()
    {
        var a = _engine.CreatePlayer(_bus);
        var b = _engine.CreatePlayer(_bus);
        a.Load(Item("const:1:48000"));
        b.Load(Item("const:0.5:48000"));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        b.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.Play(); b.Play();
        Render();
        _mix[0].Should().BeApproximately(1.5f, 1e-6f);

        a.TestHookBeforeRender = () => throw new InvalidOperationException("bug simule dans le player");
        var act = () => Render();
        act.Should().NotThrow("le bus isole la panne");
        _mix[0].Should().BeApproximately(0.5f, 1e-6f, "B continue seul");
        a.State.Should().Be(PlayerState.Error);
        _bus.Stats.PlayerFaults.Should().Be(1);

        a.TestHookBeforeRender = null;
        for (int i = 0; i < 3; i++) Render();
        _mix[0].Should().BeApproximately(0.5f, 1e-6f);
    }

    [Fact]
    public void Play_emits_started_event_carrying_command_latency()
    {
        var a = _engine.CreatePlayer(_bus);
        a.Load(Item("const:1:48000"));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.Play();
        Thread.Sleep(5);
        Render();
        var e = WaitEvent(AudioEventKind.PlayerStarted, a.Id);
        e.Should().NotBeNull();
        double ms = e!.Value.Data * 1000.0 / Stopwatch.Frequency;
        ms.Should().BeInRange(4, 500, "la latence mesuree est le temps entre Play() et le rendu");
    }

    [Fact]
    public void Stop_is_immediate_and_reload_replaces_item()
    {
        var a = _engine.CreatePlayer(_bus);
        a.Load(Item("const:1:48000"));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.Play();
        Render();
        a.Stop();
        Render();
        _mix[0].Should().Be(0f);
        a.State.Should().Be(PlayerState.Ended);

        a.Load(Item("const:0.25:48000"));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.Play();
        Render();
        _mix[0].Should().BeApproximately(0.25f, 1e-6f);
        a.Position.Should().Be(Fmt.DurationFromFrames(Block));
    }

    [Fact]
    public void CueIn_and_CueOut_are_honoured()
    {
        var a = _engine.CreatePlayer(_bus);
        // ramp : valeur = frame / 1e6. Cue-in a 1000 frames, cue-out a 1000 + 300 frames.
        a.Load(new PlayerItem("ramp:10000", Fmt.DurationFromFrames(1000), Fmt.DurationFromFrames(1300), null, TimeSpan.Zero));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.TotalFrames.Should().Be(300);
        a.Play();
        Render();
        _mix[0].Should().BeApproximately(1000 / 1e6f, 1e-7f);
        _mix[299 * 2].Should().BeApproximately(1299 / 1e6f, 1e-7f);
        _mix[300 * 2].Should().Be(0f, "arret au cue-out");
        a.State.Should().Be(PlayerState.Ended);
    }

    [Fact]
    public void Item_gain_is_applied()
    {
        var a = _engine.CreatePlayer(_bus);
        a.Load(new PlayerItem("const:1:48000", TimeSpan.Zero, null, null, TimeSpan.Zero, GainDb: -6.0206f));
        a.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        a.Play();
        Render();
        _mix[0].Should().BeApproximately(0.5f, 1e-4f);
    }
}
