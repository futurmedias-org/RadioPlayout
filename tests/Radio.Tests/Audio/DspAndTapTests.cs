using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Mixing;
using Xunit;

namespace Radio.Tests.Audio;

/// <summary>Chaine DSP post-master et prise de bus : effet, securite (etage en defaut), contrat RT (zero allocation).</summary>
public sealed class DspAndTapTests
{
    private static readonly AudioFormat Fmt = new(48000, 2);

    private sealed class ThrowingStage : IDspStage
    {
        public string Name => "Casse";
        public void Prepare(AudioFormat format) { }
        public void Process(Span<float> interleaved, int frames) => throw new InvalidOperationException("plug-in en panne");
    }

    [Fact]
    public void Gain_stage_scales_and_limiter_never_exceeds_its_ceiling()
    {
        var gain = new GainStage(6.0206);
        var buf = new float[8];
        Array.Fill(buf, 0.25f);
        gain.Prepare(Fmt);
        gain.Process(buf, 4);
        buf.Should().OnlyContain(v => Math.Abs(v - 0.5f) < 1e-4f);

        var limiter = new SoftLimiterStage(ceilingDbfs: -6, releaseMs: 50);
        limiter.Prepare(Fmt);
        var loud = new float[4800]; // 50 ms de carre a 0 dBFS
        for (int i = 0; i < loud.Length; i++) loud[i] = (i / 2 / 48) % 2 == 0 ? 1f : -1f;
        limiter.Process(loud, loud.Length / 2);
        float ceiling = (float)Math.Pow(10, -6 / 20.0);
        loud.Should().OnlyContain(v => Math.Abs(v) <= ceiling + 1e-6f);
        limiter.GainReductionDb.Should().BeApproximately(6, 0.5);

        // Signal faible : intact, le gain remonte a 1 apres le relachement.
        var quiet = new float[48000];
        Array.Fill(quiet, 0.1f);
        limiter.Process(quiet, quiet.Length / 2);
        quiet[^1].Should().BeApproximately(0.1f, 1e-3f);
        limiter.GainReductionDb.Should().BeLessThan(0.1);
    }

    [Fact]
    public void Faulty_stage_bypasses_the_chain_and_the_bus_keeps_rendering()
    {
        using var engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 1));
        var bus = engine.CreateBus("test");
        var chain = new DspChain(new GainStage(-6), new ThrowingStage());
        bus.Dsp = chain;
        var buf = new float[960];
        ((IAudioRenderCallback)bus).Render(buf, 480);
        chain.IsFaulted.Should().BeTrue();
        bus.Stats.DspFaults.Should().Be(1);
        ((IAudioRenderCallback)bus).Render(buf, 480);
        bus.Stats.DspFaults.Should().Be(1, "la chaine en defaut est contournee, pas re-executee");
        bus.Stats.Callbacks.Should().Be(2);
        chain.ResetFault();
        chain.IsFaulted.Should().BeFalse();
    }

    [Fact]
    public void Tap_receives_the_bus_output_and_counts_drops_without_blocking()
    {
        using var engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 1));
        var bus = engine.CreateBus("test");
        var tap = bus.AddTap("enc", seconds: 0.1); // 4 800 frames
        bus.Taps.Should().ContainSingle();
        var block = new float[960];
        // Sans player le bus rend du silence : la prise le recoit quand meme (flux vivant en veille).
        for (int i = 0; i < 5; i++) ((IAudioRenderCallback)bus).Render(block, 480);
        tap.AvailableFrames.Should().Be(2400);
        tap.WrittenFrames.Should().Be(2400);
        var read = new float[1000];
        tap.Read(read).Should().Be(1000);
        tap.AvailableFrames.Should().Be(1900);
        // Consommateur a l'arret : la prise sature, les blocs sont perdus et comptes, le rendu ne bloque jamais.
        for (int i = 0; i < 20; i++) ((IAudioRenderCallback)bus).Render(block, 480);
        tap.DroppedBlocks.Should().BeGreaterThan(0);
        tap.AvailableFrames.Should().BeLessThanOrEqualTo(tap.CapacityFrames);
        bus.Stats.Callbacks.Should().Be(25);
    }

    [Fact]
    public void Render_with_dsp_and_tap_does_not_allocate()
    {
        using var engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 1));
        var bus = engine.CreateBus("test");
        bus.Dsp = new DspChain(new GainStage(-3), new SoftLimiterStage(-1));
        var tap = bus.AddTap("enc", 2);
        var block = new float[960];
        var sink = new float[960];
        var cb = (IAudioRenderCallback)bus;
        for (int i = 0; i < 50; i++) { cb.Render(block, 480); tap.Read(sink); }
        long before = GC.GetAllocatedBytesForCurrentThread();
        for (int i = 0; i < 500; i++) { cb.Render(block, 480); tap.Read(sink); }
        long after = GC.GetAllocatedBytesForCurrentThread();
        (after - before).Should().Be(0, "le chemin de rendu avec DSP et prise n'alloue pas");
    }
}
