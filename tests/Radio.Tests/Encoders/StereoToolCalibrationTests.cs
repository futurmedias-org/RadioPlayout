using FluentAssertions;
using Radio.Contracts;
using Radio.FakeStereoTool;
using Radio.Server.Encoders.Processing;
using Xunit;
using Xunit.Abstractions;

namespace Radio.Tests.Encoders;

/// <summary>
/// Calibration de la latence de Stereo Tool par un balayage au demarrage (complement ADR-0041 du 2026-10-03). Sur le staging, la mesure par
/// correlation de la musique (dance, 128 BPM) sautait d'un temps a l'autre (216, 23 159, 46 195 trames…) et chaque « realignement » sautait
/// ou rejouait un temps. Ici : le balayage est retrouve a l'echantillon malgre un traitement brutal, sa sortie n'atteint jamais les
/// encodeurs, la latence ne change jamais en cours de route (dix minutes simulees de musique tres reguliere), un balayage introuvable mene a
/// la mesure sur la musique avec un incident, une entree saturee ou un processeur qui ajoute du silence menent a une recalibration propre.
/// </summary>
public sealed class StereoToolCalibrationTests
{
    private const int Sr = 48000;
    private readonly ITestOutputHelper _out;

    public StereoToolCalibrationTests(ITestOutputHelper output) => _out = output;

    private static float[] ProcessMono(FakeProcessingSettings s, float[] mono)
    {
        var fp = new FakeProcessing(s);
        var inter = new float[mono.Length * 2];
        for (int i = 0; i < mono.Length; i++) { inter[2 * i] = mono[i]; inter[2 * i + 1] = mono[i]; }
        var o = new float[inter.Length];
        fp.Process(inter, o);
        var y = new float[mono.Length];
        for (int i = 0; i < y.Length; i++) y[i] = (o[2 * i] + o[2 * i + 1]) / 2;
        return y;
    }

    [Theory]
    [InlineData(0)]
    [InlineData(216)]
    [InlineData(2400)]
    [InlineData(23159)]
    [InlineData(46195)]
    [InlineData(150000)]
    public void The_sweep_is_found_to_the_sample_through_heavy_clipping_compression_and_gain_riding(int delay)
    {
        var signal = LatencyCalibrator.Signal(Sr);
        // Entree de Stereo Tool : le signal de calibration, puis la musique de l'antenne (tres reguliere, forte).
        var input = new float[signal.CaptureFrames];
        for (int i = 0; i < input.Length; i++) input[i] = i < signal.Frames ? signal.Mono[i] : 1.5f * KickPattern.Sample(i);
        var output = ProcessMono(FakeProcessingSettings.Heavy(delay) with { Wobble = 0.5f }, input);

        var result = LatencyCalibrator.Locate(signal, output, final: true);
        result.Outcome.Should().Be(CalibrationOutcome.Found, result.Note);
        result.LatencyFrames.Should().BeInRange(delay - 1, delay + 1, "latence exacte malgre l'ecretage, la compression et le gain qui flotte");
        result.PeakRatio.Should().BeGreaterThan(10, "un balayage n'a pas de pic concurrent a un temps de musique");

        var early = LatencyCalibrator.Locate(signal, output.AsSpan(0, signal.FirstAttemptFrames), final: false);
        if (delay + signal.ChirpEnd + Sr / 10 <= signal.FirstAttemptFrames)
            early.LatencyFrames.Should().BeInRange(delay - 1, delay + 1, "trouvee des le premier essai quand le balayage est deja sorti");
        else early.Outcome.Should().Be(CalibrationOutcome.NeedMore, "balayage pas encore sorti : attendre, ne rien deviner");
    }

    [Fact]
    public void A_destroyed_or_absent_sweep_is_reported_as_not_found_never_guessed()
    {
        var signal = LatencyCalibrator.Signal(Sr);
        var input = new float[signal.CaptureFrames];
        for (int i = 0; i < input.Length; i++) input[i] = i < signal.Frames ? signal.Mono[i] : KickPattern.Sample(i);
        var muted = ProcessMono(FakeProcessingSettings.Heavy(2400) with { MuteFrames = 4 * Sr }, input);
        LatencyCalibrator.Locate(signal, muted, final: true).Outcome.Should().Be(CalibrationOutcome.NotFound, "sortie muette pendant le balayage");
        var noise = new float[signal.CaptureFrames];
        var rnd = new Random(7);
        for (int i = 0; i < noise.Length; i++) noise[i] = (float)(rnd.NextDouble() - 0.5);
        var r = LatencyCalibrator.Locate(signal, noise, final: true);
        r.Outcome.Should().Be(CalibrationOutcome.NotFound, "du bruit sans balayage");
        r.PeakRatio.Should().BeLessThan(2);
        LatencyCalibrator.Locate(signal, new float[signal.CaptureFrames], final: true).Outcome.Should().Be(CalibrationOutcome.NotFound, "silence");
    }

    [Fact]
    public void The_calibration_output_never_reaches_the_encoders_even_when_processed_is_wanted_from_the_first_block()
    {
        var clock = new SimClock();
        using var router = new SignalRouter(new SilentSource());
        var processedOut = router.Subscribe(EncoderSignalSource.Processed);
        var dryOut = router.Subscribe(EncoderSignalSource.Dry);
        const int delayFrames = 2 * Sr, latency = 2400, liveSilenceFrames = 6 * Sr;
        router.OutputDelayFrames = delayFrames;
        router.OpenOutputsForTests(); // prises ouvertes des le debut, antenne muette comprise : tout echantillon non nul trahirait le balayage
        var signal = LatencyCalibrator.Signal(Sr);
        using var tool = new SimulatedStereoTool(new StereoToolLaunch("faux", null, null, 0), clock, new FakeProcessingSettings(latency, 0.5f), 10);
        tool.Start();
        tool.Link.SetCalibration(signal);
        // Pire cas : latence connue et traite voulu des le premier bloc. Seule la garde du routeur empeche le balayage de sortir.
        tool.Link.LatencyFrames = latency;
        router.Attach(tool.Link);
        router.WantProcessed = true;

        var p = new List<float>();
        var d = new List<float>();
        var block = new float[SimulatedStereoToolChain.Block * 2];
        var buf = new float[48000 * 2];
        long frame = 0;
        double maxGainDuringSilence = 0;
        for (int b = 0; b < 1200; b++)
        {
            for (int i = 0; i < SimulatedStereoToolChain.Block; i++)
            {
                // Antenne muette pendant 6 s, puis du son : tout echantillon non nul servi avant vient forcement du balayage.
                float v = frame + i < liveSilenceFrames ? 0 : ClockedTestSource.Sample(frame + i);
                block[2 * i] = v;
                block[2 * i + 1] = v;
            }
            frame += SimulatedStereoToolChain.Block;
            router.ProcessForTests(block);
            tool.Pump();
            int n = processedOut.Read(buf);
            for (int i = 0; i < n; i += 2) p.Add(buf[i]);
            n = dryOut.Read(buf);
            for (int i = 0; i < n; i += 2) d.Add(buf[i]);
            if (frame < liveSilenceFrames + delayFrames) maxGainDuringSilence = Math.Max(maxGainDuringSilence, router.Gain);
        }

        tool.Link.CalibrationRecorded.Should().Be(signal.CaptureFrames, "le balayage est bien passe dans Stereo Tool et revenu");
        tool.Link.CalibrationOutput(signal.CaptureFrames).Max(Math.Abs).Should().BeGreaterThan(0.05f, "la sortie de la calibration contient le balayage");
        maxGainDuringSilence.Should().Be(1, "le traite (de l'antenne muette) est servi bien avant la fin du silence : la garde ne bloque que la calibration");
        int silentOutputs = liveSilenceFrames + delayFrames; // sortie j = brut d'index j − retard
        p.Count.Should().BeGreaterThan(silentOutputs + Sr);
        p.Take(silentOutputs).Should().OnlyContain(v => v == 0f, "aucun echantillon du balayage dans le flux « traité » des encodeurs");
        d.Take(silentOutputs).Should().OnlyContain(v => v == 0f, "ni dans le flux « brut »");
        // Ensuite : du traite aligne (gain 0,5 du faux) sur la musique.
        int aligned = 0;
        for (int j = silentOutputs + Sr / 2; j < Math.Min(p.Count, d.Count); j++)
        {
            if (Math.Abs(d[j]) < 0.03f) continue;
            (p[j] / d[j]).Should().BeApproximately(0.5f, 0.01f, $"traite aligne a l'echantillon (#{j})");
            aligned++;
        }
        aligned.Should().BeGreaterThan(Sr / 2);
    }

    [Fact]
    public async Task Ten_minutes_of_128_bpm_music_never_change_the_calibrated_latency_even_when_the_music_check_is_fooled()
    {
        const int delay = 9600;
        var log = new ListLogger();
        var options = new StereoToolEngineOptions(RecheckEveryMs: 10_000);
        await using var chain = new SimulatedStereoToolChain(KickPattern.Sample, _ => FakeProcessingSettings.Heavy(delay) with { Wobble = 0.5f }, options, log: log);
        int? latency = null;
        double processedSince = -1;
        double minGain = 1;
        var changes = new List<string>();
        var states = new HashSet<ProcessingState>();
        chain.Run(600, onTick: () =>
        {
            var s = chain.Engine.Status;
            if (latency is null && s.State == ProcessingState.Processed)
            {
                latency = s.LatencyFrames;
                processedSince = chain.SimulatedSeconds;
            }
            if (latency is null) return;
            states.Add(s.State);
            if (s.LatencyFrames != latency) changes.Add($"{chain.SimulatedSeconds:F1} s : {s.LatencyFrames}");
            if (chain.SimulatedSeconds > processedSince + 0.5) minGain = Math.Min(minGain, chain.Router.Gain);
        });

        var status = chain.Engine.Status;
        _out.WriteLine($"latence {latency} trames, traite a {processedSince:F1} s, verifications {status.LatencyRechecks}, contradictions {status.LatencyMismatches}, derive {status.SampleDriftFrames} trames");
        foreach (var line in log.Lines.Where(l => l.Contains("diagnostic"))) _out.WriteLine(line);
        latency.Should().NotBeNull("traite atteint apres la calibration");
        latency!.Value.Should().BeInRange(delay - 1, delay + 1, "latence calibree exacte");
        processedSince.Should().BeLessThan(10, "calibration en quelques secondes");
        status.LatencyCalibrated.Should().BeTrue();
        status.Detail.Should().Contain("latence calibrée");
        changes.Should().BeEmpty("la latence ne change jamais pendant l'antenne");
        states.Should().Equal(new[] { ProcessingState.Processed }, "toujours TRAITÉ, jamais de passage par le brut");
        minGain.Should().Be(1, "aucun fondu vers le brut pendant dix minutes");
        chain.Router.Snapshot.HardSwitches.Should().Be(0);
        chain.Instances.Should().HaveCount(1, "jamais redemarre");
        status.Recalibrations.Should().Be(0);
        status.Restarts.Should().Be(0);
        chain.Incidents.Should().BeEmpty();
        // La verification sur la musique s'est bien trompee (comme l'ancien estimateur sur le staging), sans consequence.
        status.LatencyRechecks.Should().BeGreaterThan(50);
        status.LatencyMismatches.Should().BeGreaterThan(0, "la musique tres reguliere trompe la correlation d'au moins un temps");
        log.Lines.Should().Contain(l => l.Contains("verification sur la musique (diagnostic)") && l.Contains("forme d'onde") && l.Contains("latence inchangee"),
            "une mesure fausse mais donnee a l'echantillon : l'ancien superviseur aurait realigne");
        log.Lines.Should().NotContain(l => l.Contains("realignement"));
    }

    [Fact]
    public async Task A_long_output_delay_waits_for_the_live_audio_after_calibration_without_a_late_output_incident()
    {
        // Retard de 5 s : apres la calibration, la sortie retardee sert encore pendant plusieurs secondes des index dont l'entree de
        // Stereo Tool etait le balayage ; c'est une attente normale, pas une sortie « trop tard ».
        await using var chain = new SimulatedStereoToolChain(ClockedTestSource.Sample, _ => new FakeProcessingSettings(2400, 0.5f), new StereoToolEngineOptions(RecheckEveryMs: 0), outputDelayMs: 5000);
        double processedAt = -1;
        chain.Run(15, onTick: () =>
        {
            if (processedAt < 0 && chain.Engine.Status.State == ProcessingState.Processed) processedAt = chain.SimulatedSeconds;
        });
        processedAt.Should().BeInRange(7, 9, "2,4 s de calibration + 5 s de retard, puis le fondu");
        chain.Incidents.Should().BeEmpty("aucune alerte de marge pendant l'attente");
        chain.Engine.Status.State.Should().Be(ProcessingState.Processed);
        chain.Engine.Status.MarginMs.Should().BeGreaterThan(4000);
    }

    [Fact]
    public async Task A_sweep_that_never_comes_back_is_retried_once_then_the_music_estimate_is_used_with_an_incident()
    {
        const int delay = 2400;
        var options = new StereoToolEngineOptions(MeasureWindowMs: 1500, MaxLatencyMs: 500, MeasureEveryMs: 400, RecheckEveryMs: 0, HintAfterMs: 5000);
        // Chaque instance rend 4,5 s de silence au demarrage : le balayage n'en ressort jamais.
        await using var chain = new SimulatedStereoToolChain(ClockedTestSource.Sample, _ => new FakeProcessingSettings(delay, 0.5f, MuteFrames: 9 * Sr / 2), options);
        int instancesWhenFallback = -1;
        chain.Run(30, onTick: () =>
        {
            if (instancesWhenFallback < 0 && chain.Incidents.Count > 0) instancesWhenFallback = chain.Instances.Count;
        });

        instancesWhenFallback.Should().Be(2, "un seul nouvel essai, avec un processus neuf");
        chain.Instances.Should().HaveCount(2);
        chain.Incidents.Should().ContainSingle(i => !i.Recovered && i.Message.Contains("non calibrée"));
        var status = chain.Engine.Status;
        status.State.Should().Be(ProcessingState.Processed, "la mesure sur la musique, nette, prend le relais");
        status.LatencyCalibrated.Should().BeFalse();
        status.LatencyFrames.Should().Be(delay);
        status.Detail.Should().Contain("non calibrée");
        status.Restarts.Should().Be(0, "un balayage introuvable n'est pas une panne de Stereo Tool");
    }

    [Fact]
    public async Task A_feed_overflow_breaks_the_bookkeeping_and_triggers_a_clean_recalibration_never_a_live_realignment()
    {
        const int delay = 3000;
        var options = new StereoToolEngineOptions(RecheckEveryMs: 0);
        // Anneau d'entree minuscule (environ 20 ms) : quelques blocs non lus suffisent a perdre des trames.
        await using var chain = new SimulatedStereoToolChain(KickPattern.Sample, _ => FakeProcessingSettings.Heavy(delay), options, feedSeconds: 0.02);
        chain.Run(8);
        chain.Engine.Status.State.Should().Be(ProcessingState.Processed);
        var first = chain.Current!;
        first.Link.LatencyFrames.Should().Be(delay);

        double minGain = 1;
        var latencies = new HashSet<int?>();
        first.PauseReading = true;
        chain.Run(0.05, onTick: () => latencies.Add(first.Link.LatencyFrames));
        first.PauseReading = false;
        first.Link.FeedDropped.Should().BeGreaterThan(0);
        chain.Run(12, onTick: () =>
        {
            minGain = Math.Min(minGain, chain.Router.Gain);
            latencies.Add(first.Link.LatencyFrames);
        });

        minGain.Should().Be(0, "fondu vers le brut pendant la recalibration");
        latencies.Should().Equal(new int?[] { delay }, "la latence de l'instance d'origine n'a jamais ete touchee, ni effacee, ni realignee");
        chain.Instances.Should().HaveCount(2, "instance neuve, calibree");
        first.Disposed.Should().BeTrue();
        var status = chain.Engine.Status;
        status.State.Should().Be(ProcessingState.Processed);
        status.LatencyFrames.Should().Be(delay);
        status.LatencyCalibrated.Should().BeTrue();
        status.Recalibrations.Should().Be(1);
        status.Restarts.Should().Be(0, "pas une panne : une recalibration");
        chain.Router.Snapshot.HardSwitches.Should().Be(0, "toujours un fondu");
    }

    [Fact]
    public async Task A_processor_that_pads_with_silence_when_fed_late_is_caught_by_the_sample_count_check_and_recalibrated()
    {
        const int delay = 2400;
        var options = new StereoToolEngineOptions(RecheckEveryMs: 0, DriftWindowMs: 2000, DriftLimitMs: 100);
        // Premiere instance : complete par 1024 trames de silence des que son entree a 30 ms de retard (soupcon sur -l) ; la suivante non.
        await using var chain = new SimulatedStereoToolChain(ClockedTestSource.Sample,
            i => i == 0 ? new FakeProcessingSettings(delay, 0.5f, PadLateMs: 30, PadFrames: 1024) : new FakeProcessingSettings(delay, 0.5f), options);
        chain.Run(8);
        chain.Engine.Status.State.Should().Be(ProcessingState.Processed);
        chain.Run(3);
        for (int i = 0; i < 15 && chain.Instances.Count == 1; i++)
        {
            // Le bus a 60 ms de retard une fois par seconde (les blocs arrivent ensuite d'un coup).
            chain.HoldInput = true;
            chain.Run(0.06);
            chain.HoldInput = false;
            chain.Run(0.94);
        }
        chain.Instances[0].PaddedFrames.Should().BeGreaterThan(0);
        chain.Run(10);

        chain.Instances.Should().HaveCount(2, "recalibration sur une instance neuve");
        chain.Incidents.Should().Contain(i => i.Message.Contains("rend plus de trames"));
        var status = chain.Engine.Status;
        status.Recalibrations.Should().Be(1);
        status.State.Should().Be(ProcessingState.Processed);
        status.LatencyCalibrated.Should().BeTrue();
        status.LatencyFrames.Should().Be(delay);
    }
}
