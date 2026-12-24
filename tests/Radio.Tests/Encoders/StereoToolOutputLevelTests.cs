using FluentAssertions;
using Radio.Audio;
using Radio.Contracts;
using Radio.FakeStereoTool;
using Radio.Server.Encoders;
using Radio.Server.Encoders.Processing;
using Xunit;

namespace Radio.Tests.Encoders;

/// <summary>
/// Niveau regle dans l'administration (<see cref="SignalRouter.ProcessedGainDb"/>), en temps simule avec un faux Stereo Tool de gain 0,5 : il vaut pour
/// tout ce qui part sur les sorties « traité » (complement ADR-0041 du 2026-11-05), le traite comme le brut qui le remplace (demarrage, calibration,
/// panne, bypass), acquis des la premiere trame, ensuite par une rampe courte et monotone ; les sorties « brut » gardent le bus intact.
/// </summary>
public sealed class StereoToolOutputLevelTests
{
    private const int Sr = 48000;
    private static readonly float Minus6 = (float)Math.Pow(10, -6 / 20.0);

    /// <summary>Rapports « traité » / « brut » (canal gauche) la ou le brut est franc, avec l'index de trame.</summary>
    private static List<(int Frame, float Ratio)> Ratios(List<float> p, List<float> d, int fromFrame)
    {
        var list = new List<(int, float)>();
        int frames = Math.Min(p.Count, d.Count) / 2;
        for (int f = fromFrame; f < frames; f++) if (Math.Abs(d[2 * f]) > 0.03f) list.Add((f, p[2 * f] / d[2 * f]));
        return list;
    }

    private sealed class Outputs
    {
        public readonly List<float> P = new(), D = new();
        public int Frames => P.Count / 2;
        public void Collect(float[] pb, int pn, float[] db, int dn) { P.AddRange(pb.AsSpan(0, pn).ToArray()); D.AddRange(db.AsSpan(0, dn).ToArray()); }
        public List<(int Frame, float Ratio)> RatiosFrom(int frame) => Ratios(P, D, frame);
    }

    private static SimulatedStereoToolChain Chain(int outputDelayMs = 500)
        => new(ClockedTestSource.Sample, _ => new FakeProcessingSettings(2400, 0.5f), new StereoToolEngineOptions(RecheckEveryMs: 0), outputDelayMs: outputDelayMs);

    [Fact]
    public async Task The_reduction_lowers_the_processed_signal_through_a_short_monotonic_ramp_and_a_bypass_keeps_it_on_the_dry()
    {
        await using var chain = Chain();
        var o = new Outputs();

        chain.Run(8, onOutput: o.Collect);
        chain.Engine.Status.State.Should().Be(ProcessingState.Processed);
        int before = o.Frames;
        chain.Run(1, onOutput: o.Collect);
        o.RatiosFrom(before).Should().OnlyContain(r => Math.Abs(r.Ratio - 0.5f) < 0.005f, "sans réduction, le traité du faux vaut la moitié du brut");

        int changed = o.Frames;
        chain.Router.ProcessedGainDb = -6;
        chain.Run(1, onOutput: o.Collect);
        float reduced = 0.5f * Minus6;
        var ramp = o.RatiosFrom(changed);
        ramp.Should().OnlyContain(r => r.Ratio > reduced - 0.005f && r.Ratio < 0.505f, "aucun dépassement pendant la rampe");
        for (int i = 1; i < ramp.Count; i++) ramp[i].Ratio.Should().BeLessThanOrEqualTo(ramp[i - 1].Ratio + 0.002f, "rampe monotone");
        int left = ramp.First(r => r.Ratio < 0.49f).Frame;
        int arrived = ramp.First(r => r.Ratio < reduced + 0.005f).Frame;
        (arrived - left).Should().BeInRange(Sr * 20 / 1000, Sr * 80 / 1000, "rampe de 50 ms environ pour 6 dB (100 ms par écart de gain linéaire de 1)");
        ramp.Where(r => r.Frame > arrived + Sr / 50).Should().OnlyContain(r => Math.Abs(r.Ratio - reduced) < 0.003f, "6 dB de moins sur le traité, le brut reste la référence");
        chain.Router.ProcessedGainDb.Should().Be(-6);

        // Bypass : le brut part sur les sorties « traité » au meme niveau regle, dans un fondu aligne (entre 0,5 et 1, a 6 dB de moins).
        int bypassAt = o.Frames;
        chain.Engine.Bypass = true;
        chain.Run(1.5, onOutput: o.Collect);
        chain.Engine.Status.State.Should().Be(ProcessingState.Bypass);
        var fade = o.RatiosFrom(bypassAt);
        fade.Should().OnlyContain(r => r.Ratio > reduced - 0.005f && r.Ratio < Minus6 + 0.005f, "le fondu reste entre le traité réduit et le brut réduit : les deux sont alignés");
        for (int i = 1; i < fade.Count; i++) fade[i].Ratio.Should().BeGreaterThanOrEqualTo(fade[i - 1].Ratio - 0.002f, "fondu monotone");
        int bypassed = o.Frames;
        chain.Run(1, onOutput: o.Collect);
        o.RatiosFrom(bypassed).Should().OnlyContain(r => Math.Abs(r.Ratio - Minus6) < 0.003f, "bypass : le brut garde la réduction");
    }

    [Fact]
    public async Task The_level_is_acquired_from_the_first_frame_when_the_dry_replaces_the_processed_signal()
    {
        await using var chain = Chain();
        chain.Router.ProcessedGainDb = -20; // pose avant le premier bloc, comme l'hote
        var o = new Outputs();
        chain.Run(2, onOutput: o.Collect);
        chain.Engine.Status.State.Should().Be(ProcessingState.Starting, "Stereo Tool calibre : son brut en attendant");

        o.Frames.Should().BeGreaterThan(Sr);
        o.RatiosFrom(0).Should().OnlyContain(r => Math.Abs(r.Ratio - 0.1f) < 0.0005f, "-20 dB dès la première trame : aucune pointe à plein niveau, aucune rampe depuis 1");
        for (int f = 0; f < o.Frames; f += 997) o.D[2 * f].Should().NotBe(0f, "que du vrai son sur la sortie « brut »");
    }

    [Fact]
    public async Task The_dry_outputs_keep_the_bus_untouched_whatever_the_level()
    {
        await using var chain = Chain();
        chain.Router.ProcessedGainDb = -20;
        var o = new Outputs();
        chain.Run(10, onOutput: o.Collect);
        chain.Engine.Bypass = true;
        chain.Run(2, onOutput: o.Collect);

        o.D.Count.Should().BeGreaterThan(9 * 2 * Sr);
        int offset = 0;
        while (Math.Abs(o.D[0] - ClockedTestSource.Sample(offset)) > 1e-6f) offset++;
        for (int f = 0; f < o.D.Count / 2; f++)
        {
            float expected = ClockedTestSource.Sample(offset + f);
            if (o.D[2 * f] != expected) o.D[2 * f].Should().Be(expected, $"sortie « brut », trame {f} : le bus, à l'échantillon");
            if (o.D[2 * f + 1] != 0.8f * expected) o.D[2 * f + 1].Should().Be(0.8f * expected, $"sortie « brut », trame {f}, canal droit");
        }
    }

    [Fact]
    public async Task A_failure_of_stereo_tool_stays_at_the_set_level()
    {
        await using var chain = Chain();
        chain.Router.ProcessedGainDb = -6;
        float reduced = 0.5f * Minus6;
        var o = new Outputs();
        chain.Run(8, onOutput: o.Collect);
        chain.Engine.Status.State.Should().Be(ProcessingState.Processed);

        int failedAt = o.Frames;
        chain.Current!.PauseReading = true; // plus rien ne sort de Stereo Tool : garde du routeur, panne, relance
        chain.Run(1, onOutput: o.Collect);
        chain.Incidents.Should().Contain(i => !i.Recovered && i.Message.Contains("ne répond plus"));
        chain.Engine.Status.State.Should().Be(ProcessingState.Failsafe);
        int fallen = o.Frames;
        chain.Run(0.5, onOutput: o.Collect);

        o.RatiosFrom(failedAt).Should().OnlyContain(r => r.Ratio > reduced - 0.005f && r.Ratio < Minus6 + 0.005f, "jamais plus fort que le brut réduit, même pendant le fondu du secours");
        o.RatiosFrom(fallen).Should().OnlyContain(r => Math.Abs(r.Ratio - Minus6) < 0.003f, "le secours automatique passe le brut à -6 dB, pas à plein niveau");
    }

    [Fact]
    public async Task Changing_the_level_during_a_bypass_goes_through_the_ramp_without_a_jump()
    {
        await using var chain = Chain();
        chain.Engine.Bypass = true;
        var o = new Outputs();
        chain.Run(3, onOutput: o.Collect);
        o.RatiosFrom(0).Should().OnlyContain(r => Math.Abs(r.Ratio - 1f) < 0.001f, "aucune réduction réglée : le brut tel quel");

        int changed = o.Frames;
        chain.Router.ProcessedGainDb = -6;
        chain.Run(1, onOutput: o.Collect);
        var ramp = o.RatiosFrom(changed);
        ramp.Should().OnlyContain(r => r.Ratio > Minus6 - 0.003f && r.Ratio < 1.001f);
        for (int i = 1; i < ramp.Count; i++)
        {
            float jump = ramp[i - 1].Ratio - ramp[i].Ratio;
            jump.Should().BeInRange(-0.001f, (ramp[i].Frame - ramp[i - 1].Frame) * (1f / 4800) + 0.001f, "même pente que la rampe du traité : 100 ms par écart de gain de 1");
        }
        ramp[^1].Ratio.Should().BeApproximately(Minus6, 0.003f);
    }

    [Fact]
    public async Task Without_integrated_processing_the_level_still_holds_and_the_state_says_so()
    {
        using var router = new SignalRouter(new SilentSource());
        router.ProcessedGainDb = -6;
        using var processed = router.Subscribe(EncoderSignalSource.Processed);
        using var dry = router.Subscribe(EncoderSignalSource.Dry);
        await using var engine = new StereoToolEngine(router);
        engine.Configure(null);
        engine.Tick();
        engine.Status.State.Should().Be(ProcessingState.Off);
        engine.Status.Detail.Should().Contain("réduit de 6 dB");

        var block = new float[480 * 2];
        for (int i = 0; i < 480; i++) block[2 * i] = block[2 * i + 1] = ClockedTestSource.Sample(i);
        router.ProcessForTests(block);
        var p = new float[block.Length];
        var d = new float[block.Length];
        processed.Read(p).Should().Be(block.Length);
        dry.Read(d).Should().Be(block.Length);
        d.Should().Equal(block, "la sortie « brut » : le bus");
        for (int i = 0; i < block.Length; i++) p[i].Should().BeApproximately(Minus6 * block[i], 1e-5f, "-6 dB dès la première trame");

        router.ProcessedGainDb = 0;
        engine.Tick();
        engine.Status.Detail.Should().Contain("tel quel");
    }

    [Fact]
    public void The_router_does_not_allocate_while_it_serves_the_reduced_dry_and_the_untouched_bus()
    {
        using var router = new SignalRouter(new SilentSource());
        using var processed = router.Subscribe(EncoderSignalSource.Processed);
        using var dry = router.Subscribe(EncoderSignalSource.Dry);
        var block = new float[480 * 2];
        for (int i = 0; i < block.Length; i++) block[i] = ClockedTestSource.Sample(i);
        var buf = new float[480 * 2];
        void Step()
        {
            router.ProcessForTests(block);
            processed.Read(buf);
            dry.Read(buf);
        }
        for (int i = 0; i < 200; i++) Step();

        router.ProcessedGainDb = -12; // rampe, puis regime etabli
        long before = GC.GetAllocatedBytesForCurrentThread();
        for (int i = 0; i < 2000; i++) Step();
        (GC.GetAllocatedBytesForCurrentThread() - before).Should().Be(0, "le thread du routeur n'alloue rien par bloc");
    }

    [Fact]
    public void The_router_keeps_the_level_within_minus_sixty_and_zero_decibels()
    {
        using var router = new SignalRouter(new SilentSource());
        router.ProcessedGainDb.Should().Be(0);
        router.ProcessedGainDb = 6;
        router.ProcessedGainDb.Should().Be(0, "jamais d'amplification après le limiteur de Stereo Tool");
        router.ProcessedGainDb = -90;
        router.ProcessedGainDb.Should().Be(-60);
        router.ProcessedGainDb = double.NaN;
        router.ProcessedGainDb.Should().Be(0);
    }
}
