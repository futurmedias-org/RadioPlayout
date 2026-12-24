using FluentAssertions;
using Radio.Contracts;
using Radio.Server.Encoders.Processing;
using Xunit;

namespace Radio.Tests.Encoders;

/// <summary>
/// Chaine Stereo Tool integree (ADR-0041) de bout en bout avec un faux stereo_tool_cmd (processus reel, tube stdin / stdout, retard fixe de
/// 2 400 trames et gain 0,5 pour reconnaitre le traite) : alignement du traite et du brut a l'echantillon pendant un fondu de bypass, secours
/// brut sur plantage, blocage et binaire absent (incident, relance, jamais de trou), nouveau preset applique sans silence, preset refuse au
/// demarrage, licence passee a chaque demarrage mais jamais ecrite au journal, latence calibree par balayage a travers le vrai tube.
/// <para>Methode : deux prises du routeur abonnees avant son demarrage (« traité » et « brut ») recoivent les memes blocs ; le rapport
/// traite / brut a chaque echantillon vaut 0,5 en TRAITÉ, 1 en brut, et reste entre les deux pendant un fondu seulement si les deux signaux
/// sont alignes (desalignes, c'est du bruit). Un trou se voit comme une fenetre de 10 ms muette cote traite alors que le brut a du son.</para>
/// </summary>
public sealed class StereoToolChainTests
{
    private static readonly StereoToolEngineOptions Fast = new(TickMs: 20, StallMs: 500, StartupGraceMs: 8000, InitialBackoffMs: 300, MaxBackoffMs: 2000,
        MissingRetryMs: 1000, MeasureWindowMs: 1500, MaxLatencyMs: 500, MeasureEveryMs: 400, RecheckEveryMs: 0, HintAfterMs: 5000);

    private sealed class Chain : IAsyncDisposable
    {
        public Chain(FakeStereoToolHarness fake, ListLogger? log = null)
        {
            Fake = fake;
            Router = new SignalRouter(Source);
            Processed = new OutputRecorder(Router.Subscribe(EncoderSignalSource.Processed));
            Dry = new OutputRecorder(Router.Subscribe(EncoderSignalSource.Dry));
            Router.Start();
            Engine = new StereoToolEngine(Router, Fast, log) { OutputDelayMs = 500 };
            Engine.Incident += (m, recovered) => { lock (Incidents) Incidents.Add((m, recovered)); };
        }

        public FakeStereoToolHarness Fake { get; }
        public ClockedTestSource Source { get; } = new();
        public SignalRouter Router { get; }
        public OutputRecorder Processed { get; }
        public OutputRecorder Dry { get; }
        public StereoToolEngine Engine { get; }
        public List<(string Message, bool Recovered)> Incidents { get; } = new();

        public bool HasIncident(Func<string, bool> match, bool recovered) { lock (Incidents) return Incidents.Any(i => i.Recovered == recovered && match(i.Message)); }
        public int IncidentCount { get { lock (Incidents) return Incidents.Count; } }

        public (float[] P, float[] D) Stop()
        {
            Processed.Dispose();
            Dry.Dispose();
            var p = Processed.Snapshot();
            var d = Dry.Snapshot();
            int n = Math.Min(p.Length, d.Length);
            return (p[..n], d[..n]);
        }

        public async ValueTask DisposeAsync()
        {
            Processed.Dispose();
            Dry.Dispose();
            await Engine.DisposeAsync();
            Router.Dispose();
        }
    }

    private static async Task WaitFor(Func<bool> condition, TimeSpan timeout, string because)
    {
        var end = DateTime.UtcNow + timeout;
        while (!condition())
        {
            if (DateTime.UtcNow > end) throw new TimeoutException("delai depasse : " + because);
            await Task.Delay(20);
        }
    }

    /// <summary>Rapport traite / brut la ou le brut est franc ; hors de [gain, 1] = desalignement.</summary>
    private static List<(int Index, float Ratio)> Ratios(float[] p, float[] d)
    {
        var list = new List<(int, float)>(p.Length);
        for (int i = 0; i < p.Length; i++) if (Math.Abs(d[i]) > 0.03f) list.Add((i, p[i] / d[i]));
        return list;
    }

    private static void AssertAligned(float[] p, float[] d, float gain, string because)
    {
        var ratios = Ratios(p, d);
        ratios.Count.Should().BeGreaterThan(48000, because + " : assez de son analyse");
        var outside = ratios.Where(r => r.Ratio < gain - 0.02f || r.Ratio > 1.02f).ToList();
        outside.Should().BeEmpty(because + $" : traite et brut alignes a l'echantillon (premiers ecarts : {string.Join(", ", outside.Take(5).Select(o => $"#{o.Index} = {o.Ratio:F3}"))})");
    }

    /// <summary>Aucune fenetre de 10 ms ou le traite se tait alors que le brut a du son.</summary>
    private static void AssertNoGap(float[] p, float[] d, float gain, string because)
    {
        int gaps = 0;
        for (int start = 0; start + 480 <= p.Length; start += 480)
        {
            double rd = 0, rp = 0;
            for (int i = start; i < start + 480; i++) { rd += d[i] * d[i]; rp += p[i] * p[i]; }
            rd = Math.Sqrt(rd / 480);
            rp = Math.Sqrt(rp / 480);
            if (rd > 0.05 && rp < 0.5 * gain * rd) gaps++;
        }
        gaps.Should().Be(0, because + " : jamais de trou dans le flux traite");
    }

    [Fact]
    public async Task Bypass_crossfades_between_time_aligned_processed_and_dry_signals_while_stereo_tool_keeps_running()
    {
        using var fake = new FakeStereoToolHarness(delayFrames: 2400, gain: 0.5f);
        await using var chain = new Chain(fake);
        chain.Engine.Configure(fake.Launch());
        chain.Engine.Start();
        await WaitFor(() => chain.Engine.Status.State == ProcessingState.Processed, TimeSpan.FromSeconds(25), "passage au traite apres mesure de la latence");
        chain.Engine.Status.LatencyFrames.Should().Be(2400, "la latence du faux est calibree a l'echantillon");
        int? pid = chain.Engine.Status.ProcessId;
        await Task.Delay(800);
        int bypassAt = chain.Processed.Count;
        chain.Engine.Bypass = true;
        await WaitFor(() => chain.Engine.Status.State == ProcessingState.Bypass && chain.Router.Gain == 0, TimeSpan.FromSeconds(3), "bypass");
        await Task.Delay(800);
        chain.Engine.Status.ProcessId.Should().Be(pid, "Stereo Tool continue de tourner pendant le bypass");
        chain.Engine.Status.Running.Should().BeTrue();
        chain.Engine.Bypass = false;
        await WaitFor(() => chain.Engine.Status.State == ProcessingState.Processed, TimeSpan.FromSeconds(3), "retour immediat au traite");
        await Task.Delay(500);
        var (p, d) = chain.Stop();

        AssertAligned(p, d, 0.5f, "bypass aller-retour");
        AssertNoGap(p, d, 0.5f, "bypass aller-retour");
        chain.Router.Snapshot.HardSwitches.Should().Be(0, "toujours un fondu, jamais une coupure franche");
        var ratios = Ratios(p, d);
        ratios.Count(r => Math.Abs(r.Ratio - 0.5f) < 0.01f).Should().BeGreaterThan(48000, "du traite avant et apres le bypass");
        ratios.Count(r => Math.Abs(r.Ratio - 1f) < 0.01f).Should().BeGreaterThan(24000, "du brut pendant le bypass");
        // Duree du fondu de bypass : du premier echantillon qui quitte 0,5 au premier qui atteint 1 (300 ms, courbe en S).
        int left = ratios.First(r => r.Index > bypassAt - 24000 && r.Ratio > 0.52f).Index;
        int arrived = ratios.First(r => r.Index > left && r.Ratio > 0.98f).Index;
        (arrived - left).Should().BeInRange(48000 * 15 / 100, 48000 * 45 / 100, "fondu de bypass entre 200 et 500 ms (mesure entre 2 % et 98 %)");
        fake.Starts.Should().HaveCount(1, "le bypass ne redemarre pas Stereo Tool");
    }

    [Fact]
    public async Task Crash_falls_back_to_dry_with_a_short_crossfade_raises_an_incident_and_restarts()
    {
        using var fake = new FakeStereoToolHarness();
        await using var chain = new Chain(fake);
        chain.Engine.Configure(fake.Launch());
        chain.Engine.Start();
        await WaitFor(() => chain.Engine.Status.State == ProcessingState.Processed, TimeSpan.FromSeconds(25), "traite");
        int? pid = chain.Engine.Status.ProcessId;
        await Task.Delay(500);
        fake.SetControl("crash");
        await WaitFor(() => chain.HasIncident(m => m.Contains("s'est arrêté"), false), TimeSpan.FromSeconds(5), "incident de plantage");
        fake.SetControl("run");
        chain.Engine.Status.State.Should().Be(ProcessingState.Failsafe, "secours brut pendant la relance");
        chain.Engine.Status.Detail.Should().Contain("Son brut");
        await WaitFor(() => chain.Engine.Status.State == ProcessingState.Processed, TimeSpan.FromSeconds(25), "relance puis retour au traite");
        chain.Engine.Status.ProcessId.Should().NotBe(pid, "un nouveau processus");
        chain.Engine.Status.Restarts.Should().Be(1);
        chain.HasIncident(m => m.Contains("rétabli"), true).Should().BeTrue("le retour est signale");
        await Task.Delay(300);
        var (p, d) = chain.Stop();
        AssertAligned(p, d, 0.5f, "plantage et relance");
        AssertNoGap(p, d, 0.5f, "plantage et relance");
        chain.Router.Snapshot.HardSwitches.Should().Be(0, "le secours fond sur ce qui reste de traite en avance");
    }

    [Fact]
    public async Task Stall_without_output_for_half_a_second_falls_back_to_dry_and_restarts()
    {
        using var fake = new FakeStereoToolHarness();
        await using var chain = new Chain(fake);
        chain.Engine.Configure(fake.Launch());
        chain.Engine.Start();
        await WaitFor(() => chain.Engine.Status.State == ProcessingState.Processed, TimeSpan.FromSeconds(25), "traite");
        int? pid = chain.Engine.Status.ProcessId;
        fake.SetControl("stall");
        await WaitFor(() => chain.HasIncident(m => m.Contains("ne répond plus"), false), TimeSpan.FromSeconds(5), "blocage detecte");
        fake.SetControl("run");
        await WaitFor(() => chain.Engine.Status.State == ProcessingState.Processed && chain.Engine.Status.ProcessId != pid, TimeSpan.FromSeconds(25), "processus tue, relance, traite");
        await Task.Delay(300);
        var (p, d) = chain.Stop();
        AssertAligned(p, d, 0.5f, "blocage");
        AssertNoGap(p, d, 0.5f, "blocage");
    }

    [Fact]
    public async Task Missing_binary_keeps_the_dry_signal_on_the_processed_outputs_with_a_single_incident()
    {
        using var fake = new FakeStereoToolHarness();
        await using var chain = new Chain(fake);
        string missing = Path.Combine(fake.WorkDir, "absent", "stereo_tool_cmd");
        chain.Engine.Configure(fake.Launch(executable: missing));
        chain.Engine.Start();
        await WaitFor(() => chain.Engine.Status.State == ProcessingState.Failsafe, TimeSpan.FromSeconds(3), "secours brut");
        await Task.Delay(2500);
        var status = chain.Engine.Status;
        status.BinaryFound.Should().BeFalse();
        status.Detail.Should().Contain("introuvable");
        chain.IncidentCount.Should().Be(1, "un incident, pas un par nouvelle tentative");
        var (p, d) = chain.Stop();
        Ratios(p, d).Should().OnlyContain(r => Math.Abs(r.Ratio - 1f) < 0.001f, "les sorties traitees passent le brut");
        AssertNoGap(p, d, 1f, "binaire absent");
    }

    [Fact]
    public async Task A_new_preset_restarts_stereo_tool_through_the_dry_signal_without_silence_and_the_licence_is_never_logged()
    {
        using var fake = new FakeStereoToolHarness();
        var log = new ListLogger();
        await using var chain = new Chain(fake, log);
        const string key = "<ABCD-EFGH-IJKL-5678>";
        string a = fake.WritePreset("a.sts", "[Stereo Tool]\nPreset=A\n");
        string b = fake.WritePreset("b.sts", "[Stereo Tool]\nPreset=B\n");
        chain.Engine.Configure(fake.Launch(sts: a, key: key, webPort: 8091));
        chain.Engine.Start();
        await WaitFor(() => chain.Engine.Status.State == ProcessingState.Processed, TimeSpan.FromSeconds(25), "traite avec le preset A");
        int? pid = chain.Engine.Status.ProcessId;
        await Task.Delay(500);
        chain.Engine.Configure(fake.Launch(sts: b, key: key, webPort: 8091));
        await WaitFor(() => chain.Engine.Status.State == ProcessingState.Starting, TimeSpan.FromSeconds(2), "redemarrage voulu");
        await WaitFor(() => chain.Engine.Status.State == ProcessingState.Processed && chain.Engine.Status.ProcessId != pid, TimeSpan.FromSeconds(25), "traite avec le preset B");
        await Task.Delay(300);
        var (p, d) = chain.Stop();
        AssertAligned(p, d, 0.5f, "changement de preset");
        AssertNoGap(p, d, 0.5f, "changement de preset");
        chain.Router.Snapshot.HardSwitches.Should().Be(0);
        chain.IncidentCount.Should().Be(0, "un changement de preset voulu n'est pas une panne");

        var starts = fake.Starts;
        starts.Should().HaveCount(2);
        starts[0].Should().Equal("-", "-", "-b", "32f", "-r", "48000", "-s", a, "-k", key, "-w", "8091", "-l", "1024", "-q");
        starts[1].Should().Contain(b).And.Contain(key, "la licence est passee a chaque demarrage (Stereo Tool ne la garde pas)");
        log.Lines.Should().NotContain(l => l.Contains("ABCD-EFGH"), "la licence n'apparait jamais au journal");
        log.Lines.Should().Contain(l => l.Contains("<…5678>"), "seule sa fin est ecrite");
        chain.Engine.Status.Command.Should().NotContain("ABCD").And.Contain("-k <…5678>");
    }

    [Fact]
    public async Task A_preset_refused_by_stereo_tool_at_start_leaves_the_dry_signal_and_says_why()
    {
        using var fake = new FakeStereoToolHarness();
        await using var chain = new Chain(fake);
        string bad = fake.WritePreset("casse.sts", "[Stereo Tool]\nFAIL\n");
        chain.Engine.Configure(fake.Launch(sts: bad));
        chain.Engine.Start();
        await WaitFor(() => chain.HasIncident(m => m.Contains("code 2") && m.Contains("Cannot load sts"), false), TimeSpan.FromSeconds(8), "refus du preset au demarrage");
        chain.Engine.Status.State.Should().Be(ProcessingState.Failsafe);
        var (p, d) = chain.Stop();
        AssertNoGap(p, d, 1f, "preset refuse");
    }

    [Fact]
    public async Task Without_integrated_processing_both_outputs_carry_the_bus_without_delay()
    {
        var source = new ClockedTestSource();
        using var router = new SignalRouter(source);
        using var proc = new OutputRecorder(router.Subscribe(EncoderSignalSource.Processed));
        using var dry = new OutputRecorder(router.Subscribe(EncoderSignalSource.Dry));
        router.Start();
        await using var engine = new StereoToolEngine(router, Fast);
        engine.Configure(null);
        engine.Start();
        await Task.Delay(1500);
        engine.Status.State.Should().Be(ProcessingState.Off);
        router.OutputDelayFrames.Should().Be(0);
        proc.Dispose();
        dry.Dispose();
        var p = proc.Snapshot();
        var d = dry.Snapshot();
        int n = Math.Min(p.Length, d.Length);
        n.Should().BeGreaterThan(48000);
        for (int i = 0; i < n; i++) p[i].Should().Be(d[i]);
        // Sans retard : la premiere trame servie est la trame 0 du bus.
        p[0].Should().Be(ClockedTestSource.Sample(0));
        p[1000].Should().Be(ClockedTestSource.Sample(1000));
    }

    [Fact]
    public void Latency_estimator_finds_a_fixed_delay_to_the_sample_through_processing_and_refuses_silence()
    {
        const int maxLag = 24000, w = 72000, delay = 1234;
        var x = new float[w + maxLag];
        for (int i = 0; i < x.Length; i++) x[i] = ClockedTestSource.Sample(i + 5000);
        // y[j] = traitement(x[j + maxLag - delay]) : ecretage doux et gain, comme un processeur d'antenne.
        var y = new float[w];
        for (int j = 0; j < w; j++) y[j] = (float)Math.Tanh(3 * x[j + maxLag - delay]) * 0.7f;
        var est = LatencyEstimator.Estimate(new LatencyWindow(x, y, maxLag, 48000));
        est.Should().NotBeNull();
        est!.LatencyFrames.Should().Be(delay);
        est.SampleAccurate.Should().BeTrue();
        LatencyEstimator.Estimate(new LatencyWindow(new float[w + maxLag], new float[w], maxLag, 48000)).Should().BeNull("le silence ne se mesure pas");
    }

    [Fact]
    public void Sts_check_is_lenient_but_refuses_what_cannot_be_a_preset()
    {
        byte[] text = System.Text.Encoding.UTF8.GetBytes("[Stereo Tool Configuration]\nVersion=11.05\n[Input]\nGain=0\n");
        var ok = StsValidator.Check(text, text.Length, "preset principal 2024.sts");
        ok.Accepted.Should().BeTrue();
        ok.Warnings.Should().BeEmpty();
        ok.LooksLikeStereoTool.Should().BeTrue();

        var noExt = StsValidator.Check(text, text.Length, "preset.txt");
        noExt.Accepted.Should().BeTrue("indulgent : l'extension n'est qu'un avertissement");
        noExt.Warnings.Should().ContainSingle(wn => wn.Contains(".txt"));

        byte[] binary = new byte[256];
        binary[10] = 1;
        StsValidator.Check(binary, binary.Length, "protege.sts").Accepted.Should().BeTrue("un preset protege peut etre binaire");

        StsValidator.Check(new byte[] { 0x7F, (byte)'E', (byte)'L', (byte)'F', 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9 }, 17, "x.sts").Refusal.Should().Contain("programme Linux");
        StsValidator.Check(System.Text.Encoding.UTF8.GetBytes("<!DOCTYPE html><html><body>404</body></html>"), 44, "x.sts").Refusal.Should().Contain("page web");
        StsValidator.Check(new byte[] { (byte)'P', (byte)'K', 3, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0 }, 17, "x.sts").Refusal.Should().Contain("ZIP");
        StsValidator.Check(System.Text.Encoding.UTF8.GetBytes("ID3xxxxxxxxxxxxxxxxxxx"), 22, "x.sts").Refusal.Should().Contain("MP3");
        StsValidator.Check(new byte[4], 4, "x.sts").Refusal.Should().Contain("vide");
        StsValidator.Check(text, StsValidator.MaxBytes + 1, "x.sts").Refusal.Should().Contain("trop gros");
    }

    [Fact]
    public void Launch_follows_the_stereo_tool_cmd_usage_and_masks_the_key()
    {
        var launch = new StereoToolLaunch("/opt/stereotool/stereo_tool_cmd", "/var/lib/radio-server/stereotool/RADIO/sts/a.sts", "<ABCD EFGH 1234>", 8091);
        launch.Arguments().Should().Equal(new[] { "-", "-", "-b", "32f", "-r", "48000", "-s", "/var/lib/radio-server/stereotool/RADIO/sts/a.sts", "-k", "<ABCD EFGH 1234>", "-w", "8091", "-q" },
            "-l n'est plus passe par defaut (complement ADR-0041 du 2026-10-03)");
        (launch with { LowLatencySamples = 2048 }).Arguments().Should().Contain("-l").And.Contain("2048", "toujours possible si on le demande");
        launch.Describe().Should().NotContain("ABCD").And.Contain("-k <…1234>");
        StereoToolLaunch.KeySuffix("<ABCD EFGH 1234>").Should().Be("1234");
        new StereoToolLaunch("x", null, null, 0, 0).Arguments().Should().Equal("-", "-", "-b", "32f", "-r", "48000", "-q");
        launch.Signature().Should().Be((launch with { }).Signature());
        launch.Signature().Should().NotBe((launch with { LicenceKey = "<AUTRE>" }).Signature(), "une autre licence redemarre");
        launch.Signature().Should().NotContain("ABCD", "la signature ne contient pas la licence en clair");
    }

    [Fact]
    public async Task The_latency_is_calibrated_through_the_real_pipe_to_the_sample_despite_heavy_processing()
    {
        // Faux binaire avec un traitement brutal (attaque x6, compresseur 8:1, ecretage dur, gain qui flotte) : la calibration par balayage
        // passe par le vrai tube stdin / stdout et retrouve le retard a l'echantillon, sans jamais diffuser le balayage.
        const int delay = 3000;
        var env = (Radio.FakeStereoTool.FakeProcessingSettings.Heavy(delay) with { Wobble = 0.5f }).ToEnvironment();
        using var fake = new FakeStereoToolHarness(delayFrames: delay, gain: 0.9f, environment: env);
        await using var chain = new Chain(fake);
        chain.Engine.Configure(fake.Launch());
        chain.Engine.Start();
        await WaitFor(() => chain.Engine.Status.State == ProcessingState.Processed, TimeSpan.FromSeconds(25), "passage au traite apres calibration");
        var status = chain.Engine.Status;
        status.LatencyFrames.Should().BeInRange(delay - 1, delay + 1, "latence calibree a l'echantillon");
        status.LatencyCalibrated.Should().BeTrue();
        status.Detail.Should().Contain("latence calibrée");
        status.LatencyNote.Should().Contain("balayage retrouve");
        chain.Router.Snapshot.HardSwitches.Should().Be(0);
        chain.IncidentCount.Should().Be(0);
    }
}
