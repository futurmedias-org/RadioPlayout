using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Events;
using Radio.Audio.Mixing;
using Radio.Audio.Players;
using Xunit;

namespace Radio.Tests.Audio;

/// <summary>
/// Voix posee et baisse de son au niveau du player (complement ADR-0014 du 2026-10-01) : declenchement a l'echantillon pres par la position
/// de l'hote, rampes, extinction, RampGain, contrat temps reel. Le bus est rendu a la main : le test est le thread audio.
/// </summary>
public class OverlayCueTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private const int Block = 512;
    private readonly AudioEngine _engine;
    private readonly MixBus _bus;
    private readonly float[] _mix = new float[Block * 2];

    public OverlayCueTests()
    {
        _engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(MaxBufferFrames: 4096, PlayerRingSeconds: 2));
        _bus = _engine.CreateBus("test");
    }

    public void Dispose() => _engine.Dispose();

    private static PlayerItem Item(string path) => new(path, TimeSpan.Zero, null, null, TimeSpan.Zero);

    private List<float> Render(int blocks)
    {
        var output = new List<float>(blocks * Block);
        for (int i = 0; i < blocks; i++) { _bus.Render(_mix, Block); for (int f = 0; f < Block; f++) output.Add(_mix[f * 2]); }
        return output;
    }

    private (Player Host, Player Voice) Pair(string host = "const:1:48000", string voice = "const:0.5:1000")
    {
        var h = _engine.CreatePlayer(_bus);
        var v = _engine.CreatePlayer(_bus);
        h.Load(Item(host));
        v.Load(Item(voice));
        h.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        v.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        return (h, v);
    }

    private AudioEvent? WaitEvent(AudioEventKind kind, int playerId)
    {
        var sw = Stopwatch.StartNew();
        while (sw.Elapsed < TimeSpan.FromSeconds(3))
        {
            if (_engine.Events.TryRead(out var e)) { if (e.Kind == kind && e.PlayerId == playerId) return e; continue; }
            Thread.Sleep(1);
        }
        return null;
    }

    [Fact]
    public void Voice_starts_on_the_exact_frame_and_the_host_is_ducked_around_it()
    {
        var (host, voice) = Pair();
        // Voix a la frame 2000 pendant 1000 frames, hote a 0.25 (-12 dB), descente et remontee de 500 frames.
        host.ArmOverlay(new OverlayCue(voice, 2000, 1000, 0.25f, 500, 500));
        host.Play();

        var output = Render(10);

        output.Take(1500).Should().OnlyContain(v => v == 1f, "rien ne bouge avant le debut de la descente");
        output[1500].Should().Be(1f, "la rampe en S part de l'unite a la frame exacte");
        output[1600].Should().BeLessThan(1f).And.BeGreaterThan(0.25f);
        output[1999].Should().BeApproximately(0.25f, 1e-3f, "l'hote est en bas juste avant la voix");
        output[2000].Should().BeApproximately(0.75f, 1e-5f, "la voix (0.5) part a la frame exacte, sur l'hote baisse (0.25)");
        output.Skip(2000).Take(1000).Should().OnlyContain(v => Math.Abs(v - 0.75f) < 1e-5f);
        output[3000].Should().BeApproximately(0.25f, 1e-5f, "fin de la voix : la remontee part de la baisse");
        output[3250].Should().BeInRange(0.3f, 0.95f);
        output.Skip(3500).Take(1000).Should().OnlyContain(v => v == 1f, "l'hote est revenu a l'unite");
        WaitEvent(AudioEventKind.PlayerStarted, voice.Id).Should().NotBeNull();
        WaitEvent(AudioEventKind.PlayerEnded, voice.Id).Should().NotBeNull();
        host.DuckGain.Should().Be(1f);
    }

    [Fact]
    public void Voice_created_before_its_host_still_starts_on_the_exact_frame()
    {
        // La voix est rendue AVANT l'hote dans le bloc : le second passage du bus rattrape son depart, comme pour un segue.
        var voice = _engine.CreatePlayer(_bus);
        var host = _engine.CreatePlayer(_bus);
        voice.Load(Item("const:0.5:2000"));
        host.Load(Item("silence:48000"));
        voice.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        host.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        host.ArmOverlay(new OverlayCue(voice, 700, 2000, 1f, 0, 0));
        host.Play();

        var output = Render(3);
        output.Take(700).Should().OnlyContain(v => v == 0f);
        output[700].Should().Be(0.5f);
    }

    [Fact]
    public void Render_path_with_an_overlay_and_ducks_allocates_zero_bytes()
    {
        var (host, voice) = Pair("const:1:96000", "const:0.5:20000");
        host.ArmOverlay(new OverlayCue(voice, 10_000, 20_000, 0.25f, 4800, 9600));
        host.ArmDuck(new OverlayCue(null, 60_000, 4000, 0.5f, 2000, 2000, releaseToSilence: true));
        host.Play();
        for (int i = 0; i < 10; i++) _bus.Render(_mix, Block); // echauffement

        long before = GC.GetAllocatedBytesForCurrentThread();
        for (int i = 0; i < 180; i++) _bus.Render(_mix, Block); // traverse la descente, la voix, la remontee, la baisse seule et l'extinction
        host.RampGain(0.5f, TimeSpan.FromMilliseconds(10));
        for (int i = 0; i < 5; i++) _bus.Render(_mix, Block);
        long after = GC.GetAllocatedBytesForCurrentThread();

        (after - before).Should().Be(0, "le thread audio ne doit jamais allouer, voix posee comprise");
    }

    [Fact]
    public void Duck_only_cue_from_frame_zero_ducks_the_first_sample_and_rises_after_the_hold()
    {
        // Suivant lance sous un voice track : il part baisse et remonte a la fin de la voix.
        var host = _engine.CreatePlayer(_bus);
        host.Load(Item("const:1:48000"));
        host.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        host.ArmDuck(new OverlayCue(null, 0, 1500, 0.25f, 0, 400));
        host.Play();

        var output = Render(5);
        output[0].Should().Be(0.25f, "baisse deja en place au premier echantillon");
        output.Take(1500).Should().OnlyContain(v => v == 0.25f);
        output[1700].Should().BeInRange(0.26f, 0.99f);
        output.Skip(1900).Take(500).Should().OnlyContain(v => v == 1f);
    }

    [Fact]
    public void Release_to_silence_ends_the_player_like_a_fade()
    {
        var host = _engine.CreatePlayer(_bus);
        host.Load(Item("const:1:48000"));
        host.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        // Precedent sous un voice track : descente avant la voix (frame 1000), tenue 500 frames, extinction en 300 frames.
        host.ArmDuck(new OverlayCue(null, 1000, 500, 0.25f, 200, 300, releaseToSilence: true));
        host.Play();

        var output = Render(6);
        output[799].Should().Be(1f);
        output[1200].Should().BeApproximately(0.25f, 1e-5f, "tenue sous la voix");
        output[1500].Should().BeApproximately(0.25f, 1e-5f, "l'extinction part de la baisse");
        output[1700].Should().BeLessThan(0.25f).And.BeGreaterThan(0f);
        output.Skip(1801).Should().OnlyContain(v => v == 0f, "eteint puis termine");
        host.State.Should().Be(PlayerState.Ended);
        WaitEvent(AudioEventKind.FadeCompleted, host.Id).Should().NotBeNull("la fin compte comme la fin d'un fondu (fin naturelle pour l'automation)");
    }

    [Fact]
    public void Disarming_before_the_voice_start_prevents_the_voice_and_RampGain_restores_the_host()
    {
        var (host, voice) = Pair();
        host.ArmOverlay(new OverlayCue(voice, 2000, 1000, 0.25f, 1000, 500));
        host.Play();
        Render(3); // 1536 frames : la descente a commence a 1000
        host.DuckGain.Should().BeLessThan(1f);

        host.ArmOverlay(null);
        host.RampGain(1f, Fmt.DurationFromFrames(256));
        var output = Render(6);

        voice.State.Should().Be(PlayerState.Ready, "la voix desarmee ne part jamais");
        output.Skip(256).Should().OnlyContain(v => v == 1f, "l'hote est remonte et le reste");
    }

    [Fact]
    public void RampGain_moves_the_duck_envelope_and_the_next_start_resets_it()
    {
        var host = _engine.CreatePlayer(_bus);
        host.Load(Item("const:1:48000"));
        host.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        host.Play();
        Render(1);
        host.RampGain(0.5f, Fmt.DurationFromFrames(512));
        var output = Render(2);
        output[0].Should().Be(1f);
        output[256].Should().BeInRange(0.6f, 0.9f, "mi-parcours de la rampe en S");
        output.Skip(512).Should().OnlyContain(v => v == 0.5f);

        host.Stop();
        Render(1);
        host.Load(Item("const:1:48000"));
        host.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        host.Play();
        Render(1)[0].Should().Be(1f, "la baisse ne survit pas a l'element");
    }

    [Fact]
    public void Cue_armed_late_shortens_the_descent_to_finish_at_the_voice()
    {
        var (host, voice) = Pair();
        host.Play();
        Render(3); // 1536 frames
        host.ArmOverlay(new OverlayCue(voice, 2000, 1000, 0.25f, 1000, 0)); // descente prevue a 1000 : deja passee
        var output = Render(2);
        output[2000 - 1536 - 1].Should().BeApproximately(0.25f, 2e-3f, "la descente raccourcie finit au depart de la voix");
        output[2000 - 1536].Should().BeApproximately(0.75f, 1e-5f);
    }

    [Fact]
    public void Unreadable_voice_never_ducks_the_host_whatever_the_delay_of_its_error_event()
    {
        // CI Linux du 2026-10-30 : l'evenement DecodeError de la voix arrivait apres le debut de la descente. La baisse ne depend que de l'etat
        // de la voix, lu par le thread audio : ici aucun evenement n'est meme lu.
        var host = _engine.CreatePlayer(_bus);
        var voice = _engine.CreatePlayer(_bus);
        host.Load(Item("const:1:48000"));
        voice.Load(Item("bad"));
        host.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        voice.WaitReady(TimeSpan.FromSeconds(5)).Should().BeFalse("fichier illisible");
        host.ArmOverlay(new OverlayCue(voice, 2000, 1000, 0.25f, 1000, 500));
        host.Play();

        Render(8).Should().OnlyContain(v => v == 1f, "ni baisse ni voix");
        host.DuckGain.Should().Be(1f);
        voice.State.Should().Be(PlayerState.Error);
    }

    [Fact]
    public void Duck_waits_for_a_loading_voice_and_a_voice_not_ready_at_its_start_never_plays()
    {
        var host = _engine.CreatePlayer(_bus);
        var voice = _engine.CreatePlayer(_bus);
        host.Load(Item("const:1:48000"));
        host.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        voice.Load(Item("slow:600:1000")); // ouverture bloquee 600 ms (partage reseau lent)
        host.ArmOverlay(new OverlayCue(voice, 2000, 1000, 0.25f, 1000, 500));
        host.Play();

        var output = Render(8); // 4096 frames rendues en quelques millisecondes : la voix charge encore a son depart (frame 2000)
        voice.State.Should().Be(PlayerState.Loading);
        output.Should().OnlyContain(v => v == 1f, "pas de baisse tant que la voix n'est pas prete");
        voice.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        Render(4).Should().OnlyContain(v => v == 1f, "prete apres son depart : elle ne part pas decalee, l'hote reste a son niveau");
        voice.State.Should().Be(PlayerState.Ready);
    }

    [Fact]
    public void Voice_ready_during_the_descent_ducks_late_and_still_starts_on_the_exact_frame()
    {
        var host = _engine.CreatePlayer(_bus);
        var voice = _engine.CreatePlayer(_bus);
        host.Load(Item("const:1:48000"));
        host.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        voice.Load(Item("slow:400:1000"));
        host.ArmOverlay(new OverlayCue(voice, 3000, 1000, 0.25f, 2000, 500)); // descente prevue a la frame 1000
        host.Play();

        Render(3).Should().OnlyContain(v => v == 1f, "1536 frames : la voix charge encore, la baisse l'attend");
        voice.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        var output = Render(4); // a partir de la frame 1536
        output[0].Should().Be(1f, "la descente part de l'unite, sans saut");
        output[3000 - 1536 - 1].Should().BeApproximately(0.25f, 2e-3f, "la descente raccourcie finit au depart de la voix");
        output[3000 - 1536].Should().BeApproximately(0.75f, 1e-5f, "la voix part a la frame exacte");
    }

    [Fact]
    public void OverlayCue_from_times_converts_to_frames_and_clamps_the_gain()
    {
        var cue = OverlayCue.FromTimes(Fmt, null, TimeSpan.FromSeconds(1.5), TimeSpan.FromSeconds(2), -12, TimeSpan.FromMilliseconds(400), TimeSpan.FromMilliseconds(800));
        cue.VoiceStartFrame.Should().Be(72_000);
        cue.VoiceFrames.Should().Be(96_000);
        cue.DuckStartFrame.Should().Be(72_000 - 19_200);
        cue.DuckEndFrame.Should().Be(168_000);
        cue.DuckGain.Should().BeApproximately(0.2512f, 1e-3f);
        OverlayCue.FromTimes(Fmt, null, TimeSpan.Zero, TimeSpan.Zero, +6, TimeSpan.Zero, TimeSpan.Zero).DuckGain.Should().Be(1f, "une baisse positive n'existe pas");
    }
}
