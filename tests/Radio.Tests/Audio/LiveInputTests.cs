using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Mixing;
using Radio.Audio.Decoding;
using Radio.Audio.Players;
using Radio.Audio.Recording;
using Xunit;

namespace Radio.Tests.Audio;

/// <summary>
/// Entree en direct (micro a l'antenne) melangee par un bus : melange apres les players, rampe d'ouverture et de fermeture, derive d'horloge
/// entre carte d'entree et carte de sortie, sous-remplissage (silence), sortie arretee (blocs perdus, saut de rattrapage), contrat temps reel.
/// Le test est a la fois le thread de capture et le thread du bus : tout est deterministe, rien n'ouvre de peripherique.
/// </summary>
public sealed class LiveInputTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private const int Block = 480; // 10 ms
    private readonly AudioEngine _engine;
    private readonly MixBus _bus;
    private readonly float[] _mix = new float[Block * 2];
    private readonly float[] _capture = new float[Block * 2];

    public LiveInputTests()
    {
        _engine = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(MaxBufferFrames: 4096, PlayerRingSeconds: 2));
        _bus = _engine.CreateBus("AIR");
    }

    public void Dispose() => _engine.Dispose();

    private LiveInputSource NewInput(IDspStage? processing = null, LiveInputOptions? options = null)
    {
        var input = new LiveInputSource("MICRO", Fmt, _bus.MaxBufferFrames, options, processing);
        _bus.AddLiveInput(input);
        return input;
    }

    private void Capture(LiveInputSource input, float value)
    {
        Array.Fill(_capture, value);
        input.Capture(_capture, Block);
    }

    private void Render() => _bus.Render(_mix, Block);

    /// <summary>Un bloc de capture puis un bloc de rendu ; rend le canal gauche du bloc rendu.</summary>
    private float[] Step(LiveInputSource input, float value)
    {
        Capture(input, value);
        Render();
        return Left();
    }

    private float[] Left()
    {
        var left = new float[Block];
        for (int f = 0; f < Block; f++) left[f] = _mix[f * 2];
        return left;
    }

    /// <summary>Amorce : l'anneau atteint sa cible, le fondu de reprise est passe ; l'entree tourne a vide (fermee).</summary>
    private void Prime(LiveInputSource input, float value)
    {
        for (int i = 0; i < 8; i++) Step(input, value);
        input.IsStreaming.Should().BeTrue("la cible de remplissage est atteinte");
    }

    // ------------------------------------------------------------------ melange

    [Fact]
    public void Input_is_added_after_the_players_at_its_on_air_level()
    {
        var player = _engine.CreatePlayer(_bus);
        player.Load(new PlayerItem("const:0.25:480000", TimeSpan.Zero, null, null, TimeSpan.Zero));
        player.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        player.Play();
        var mic = NewInput();
        Prime(mic, 0.5f);
        Left().Should().OnlyContain(v => Math.Abs(v - 0.25f) < 1e-6f, "micro ferme : seule la musique sort");

        mic.Open();
        for (int i = 0; i < 3; i++) Step(mic, 0.5f);
        Left().Should().OnlyContain(v => Math.Abs(v - 0.75f) < 1e-5f, "musique + micro au niveau 0 dB");

        mic.LevelDb = -6.0206;
        for (int i = 0; i < 3; i++) Step(mic, 0.5f);
        Left().Should().OnlyContain(v => Math.Abs(v - 0.5f) < 1e-4f, "micro a -6 dB : 0,25 ajoute");
        _bus.LiveInputs.Should().ContainSingle().Which.Should().BeSameAs(mic);

        _bus.RemoveLiveInput(mic).Should().BeTrue();
        Step(mic, 0.5f);
        Left().Should().OnlyContain(v => Math.Abs(v - 0.25f) < 1e-6f, "retire du bus, le micro ne sort plus");
    }

    [Fact]
    public void A_live_input_must_match_the_bus_and_is_added_once()
    {
        var act = () => _bus.AddLiveInput(new LiveInputSource("MICRO", new AudioFormat(44100, 2), 4096));
        act.Should().Throw<ArgumentException>().WithMessage("*format du bus*");
        var small = () => _bus.AddLiveInput(new LiveInputSource("MICRO", Fmt, 1024));
        small.Should().Throw<ArgumentException>().WithMessage("*4096*");

        var mic = NewInput();
        _bus.AddLiveInput(mic);
        _bus.LiveInputs.Should().HaveCount(1);
        _bus.RemoveLiveInput(mic).Should().BeTrue();
        _bus.RemoveLiveInput(mic).Should().BeFalse();
    }

    // ------------------------------------------------------------------ rampe

    [Fact]
    public void Opening_and_closing_ramp_in_10_ms_without_a_step()
    {
        var mic = NewInput();
        Prime(mic, 1f);
        Left().Should().OnlyContain(v => v == 0f, "ferme : rien");

        mic.Open();
        var opening = Step(mic, 1f).Concat(Step(mic, 1f)).ToArray();
        opening[0].Should().BeLessThan(0.01f, "l'ouverture part de zero");
        opening[239].Should().BeApproximately(0.5f, 0.01f, "mi-parcours a 5 ms");
        opening.Skip(480).Should().OnlyContain(v => Math.Abs(v - 1f) < 1e-6f, "ouvert en 10 ms (480 frames a 48 kHz)");
        for (int i = 1; i < opening.Length; i++)
        {
            (opening[i] - opening[i - 1]).Should().BeGreaterThanOrEqualTo(-1e-6f, "la rampe ne redescend jamais");
            (opening[i] - opening[i - 1]).Should().BeLessThanOrEqualTo(1f / 480 + 1e-5f, "aucune marche : pas de clic");
        }

        mic.Close();
        var closing = Step(mic, 1f).Concat(Step(mic, 1f)).ToArray();
        closing[0].Should().BeGreaterThan(0.99f);
        closing[239].Should().BeApproximately(0.5f, 0.01f);
        closing.Skip(480).Should().OnlyContain(v => v == 0f, "ferme en 10 ms");
        for (int i = 1; i < closing.Length; i++)
            (closing[i - 1] - closing[i]).Should().BeInRange(-1e-6f, 1f / 480 + 1e-5f);
    }

    // ------------------------------------------------------------------ derive d'horloge

    [Theory]
    [InlineData(500)]
    [InlineData(-500)]
    [InlineData(100)]
    public void Clock_drift_between_input_and_output_is_absorbed_by_a_tiny_resampling(int ppm)
    {
        var mic = NewInput();
        mic.Open();
        double drift = ppm / 1e6, credit = 0, phase = 0;
        long underrunsAfterWarmup = -1;
        double minFill = double.MaxValue, maxFill = 0, ratioSum = 0;
        int ratioCount = 0;
        var buf = new float[Block * 2];
        // 120 s de sortie : la carte d'entree livre (1 + derive) fois plus d'echantillons que la sortie n'en consomme.
        for (int b = 0; b < 12000; b++)
        {
            credit += Block * (1 + drift);
            while (credit >= Block)
            {
                for (int f = 0; f < Block; f++) { float v = 0.5f * (float)Math.Sin(phase); buf[f * 2] = v; buf[f * 2 + 1] = v; phase += 2 * Math.PI * 440 / 48000; }
                mic.Capture(buf, Block);
                credit -= Block;
            }
            Render();
            if (b == 2000) underrunsAfterWarmup = mic.Underruns;
            if (b >= 2000)
            {
                minFill = Math.Min(minFill, mic.FillMs);
                maxFill = Math.Max(maxFill, mic.FillMs);
                ratioSum += mic.Ratio;
                ratioCount++;
            }
        }

        mic.Underruns.Should().Be(underrunsAfterWarmup, "plus aucun sous-remplissage une fois la derive rattrapee");
        mic.Resyncs.Should().Be(0, "une derive de quelques centaines de ppm ne demande jamais de saut");
        mic.DroppedFrames.Should().Be(0);
        (ratioSum / ratioCount).Should().BeApproximately(1 + drift, 2e-4, "en moyenne, le pas de lecture suit la derive");
        mic.Ratio.Should().BeInRange(1 - 0.005, 1 + 0.005, "correction bornee a 0,5 %");
        minFill.Should().BeGreaterThan(mic.TargetMs - 12, "le remplissage reste pres de la cible");
        maxFill.Should().BeLessThan(mic.TargetMs + 12);
        mic.TargetMs.Should().BeInRange(20, 40, "cible faible : 20 a 40 ms");
        _mix.Max(Math.Abs).Should().BeLessThan(0.51f, "le reechantillonnage ne deborde pas");
    }

    // ------------------------------------------------------------------ sous-remplissage et sortie arretee

    [Fact]
    public void An_underrun_renders_silence_then_resumes_with_a_fade()
    {
        var mic = NewInput();
        Prime(mic, 0.5f);
        mic.Open();
        for (int i = 0; i < 3; i++) Step(mic, 0.5f);
        Left().Should().OnlyContain(v => Math.Abs(v - 0.5f) < 1e-6f);

        // La carte d'entree se tait : la reserve s'epuise, puis silence, sans exception.
        var silent = new List<float>();
        for (int i = 0; i < 8; i++) { Render(); silent.AddRange(Left()); }
        mic.Underruns.Should().BeGreaterThan(0);
        silent.Skip(silent.Count - 4 * Block).Should().OnlyContain(v => v == 0f, "sous-remplissage = silence");
        silent.Should().OnlyContain(v => v == 0f || Math.Abs(v - 0.5f) < 1e-6f, "la reserve sort intacte, puis le silence : rien d'autre");

        // Retour de l'entree : amorce (silence) puis fondu de reprise.
        var resumed = new List<float>();
        for (int i = 0; i < 8; i++) resumed.AddRange(Step(mic, 0.5f));
        resumed.Should().OnlyContain(v => v >= 0f && v <= 0.5f + 1e-6f);
        int first = resumed.FindIndex(v => v > 0f);
        first.Should().BeGreaterThan(0, "l'amorce attend la cible en silence");
        resumed[first].Should().BeLessThan(0.01f, "la reprise part de zero (fondu)");
        resumed.TakeLast(Block).Should().OnlyContain(v => Math.Abs(v - 0.5f) < 1e-6f);
    }

    [Fact]
    public void A_stalled_output_drops_capture_blocks_then_jumps_back_to_the_target_without_a_spike()
    {
        var mic = NewInput();
        Prime(mic, 0.5f);
        mic.Open();
        for (int i = 0; i < 3; i++) Step(mic, 0.5f);

        // Sortie arretee 2 s, capture continue : l'anneau (500 ms) deborde, les blocs en trop sont perdus et comptes.
        for (int i = 0; i < 200; i++) Capture(mic, 0.5f);
        mic.DroppedFrames.Should().BeGreaterThan(0);

        var after = new List<float>();
        for (int i = 0; i < 20; i++) after.AddRange(Step(mic, 0.5f));
        mic.Resyncs.Should().Be(1, "un seul saut ramene le remplissage a la cible");
        after.Should().OnlyContain(v => v >= 0f && v <= 0.5f + 1e-6f, "fondu de 5 ms autour du saut : aucun pic");
        mic.FillMs.Should().BeLessThan(mic.TargetMs + 15, "la latence du micro redevient faible");
        after.TakeLast(Block).Should().OnlyContain(v => Math.Abs(v - 0.5f) < 1e-6f);
    }

    [Fact]
    public void A_faulty_processing_stage_is_bypassed_and_the_voice_still_passes()
    {
        var mic = NewInput(processing: new ThrowingStage());
        Prime(mic, 0.5f);
        mic.IsProcessingFaulted.Should().BeTrue();
        mic.Open();
        for (int i = 0; i < 3; i++) Step(mic, 0.5f);
        Left().Should().OnlyContain(v => Math.Abs(v - 0.5f) < 1e-6f, "le son brut passe");
    }

    private sealed class ThrowingStage : IDspStage
    {
        public string Name => "Casse";
        public void Prepare(AudioFormat format) { }
        public void Process(Span<float> interleaved, int frames) => throw new InvalidOperationException("etage en panne");
    }

    // ------------------------------------------------------------------ contrat temps reel

    [Fact]
    public void Capture_and_render_paths_allocate_nothing_through_drift_underrun_and_resync()
    {
        var player = _engine.CreatePlayer(_bus);
        player.Load(new PlayerItem("const:0.25:4800000", TimeSpan.Zero, null, null, TimeSpan.Zero));
        player.WaitReady(TimeSpan.FromSeconds(5)).Should().BeTrue();
        player.Play();
        var mic = NewInput(processing: new VoiceProcessor());
        var buf = new float[Block * 2];
        double credit = 0;

        void Scenario(int blocks)
        {
            for (int b = 0; b < blocks; b++)
            {
                credit += Block * 1.0007; // derive de 700 ppm
                // Sous-remplissage : la carte d'entree se tait 6 blocs (la reserve n'en tient que 3).
                bool inputSilent = b % 97 < 6;
                while (credit >= Block)
                {
                    for (int i = 0; i < buf.Length; i++) buf[i] = 0.3f * MathF.Sin(i * 0.05f + b);
                    if (!inputSilent) ((IAudioCaptureCallback)mic).Capture(buf, Block);
                    credit -= Block;
                }
                if (b % 50 == 10) mic.Open();
                if (b % 50 == 40) mic.Close();
                if (b % 70 == 0) mic.LevelDb = b % 140 == 0 ? -3 : 0;
                // Sortie arretee : 600 ms de capture sans rendu (anneau plein, blocs perdus, puis saut de rattrapage).
                if (b % 131 == 50) { for (int k = 0; k < 60; k++) ((IAudioCaptureCallback)mic).Capture(buf, Block); continue; }
                Render();
            }
        }

        Scenario(300); // echauffement : JIT, premieres branches
        long before = GC.GetAllocatedBytesForCurrentThread();
        Scenario(600);
        long after = GC.GetAllocatedBytesForCurrentThread();

        (after - before).Should().Be(0, "ni le thread de capture ni celui du bus n'allouent");
        mic.Underruns.Should().BeGreaterThan(0, "le scenario passe par le sous-remplissage");
        mic.Resyncs.Should().BeGreaterThan(0, "et par le saut de rattrapage");
        _bus.Stats.LiveInputFaults.Should().Be(0);
    }

    // ------------------------------------------------------------------ canaux d'entree

    [Fact]
    public void A_chosen_channel_is_duplicated_left_and_right_and_a_pair_stays_stereo()
    {
        // 2 frames d'une entree 4 canaux (Dante, matrice) : valeur = frame * 10 + canal.
        float[] device = { 0f, 1f, 2f, 3f, 10f, 11f, 12f, 13f };
        var stereo = new float[4];
        InputChannelMap.Extract(device, 4, stereo, 2, 2, offset: 1, count: 1);
        stereo.Should().Equal(1f, 1f, 11f, 11f);

        InputChannelMap.Extract(device, 4, stereo, 2, 2, offset: 2, count: 2);
        stereo.Should().Equal(2f, 3f, 12f, 13f);

        var mono = new float[2];
        InputChannelMap.Extract(device, 4, mono, 1, 2, offset: 0, count: 2);
        mono.Should().Equal(0.5f, 10.5f);

        InputChannelMap.Label(1, 1).Should().Be("Canal 2");
        InputChannelMap.Label(0, 2).Should().Be("1-2");
        new AudioInputSettings(AudioApi.WasapiShared, null, Fmt, 20, ChannelOffset: 2, ChannelCount: 2).LastChannel.Should().Be(4);
        new AudioInputSettings(AudioApi.WasapiShared, null, Fmt, 20).SelectsChannels.Should().BeFalse("defaut : tous les canaux, comme avant");
    }
}
