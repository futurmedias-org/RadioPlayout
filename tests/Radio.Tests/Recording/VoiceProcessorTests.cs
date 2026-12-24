using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Recording;
using Xunit;

namespace Radio.Tests.Audio.Recording;

/// <summary>Chaine voix : gate (seuil, attaque, maintien, relachement), compresseur (ratio, seuil), limiteur (plafond), contrat RT.</summary>
public sealed class VoiceProcessorTests
{
    private static readonly AudioFormat Fmt = new(48000, 2);

    private static float[] Sine(double dbfs, int frames, double hz = 1000, int channels = 2)
    {
        var buf = new float[frames * channels];
        float amp = (float)Math.Pow(10, dbfs / 20);
        for (int f = 0; f < frames; f++)
        {
            float v = amp * (float)Math.Sin(2 * Math.PI * hz * f / Fmt.SampleRate);
            for (int c = 0; c < channels; c++) buf[f * channels + c] = v;
        }
        return buf;
    }

    private static double PeakDb(ReadOnlySpan<float> buf)
    {
        float peak = 0f;
        foreach (var v in buf) { float a = Math.Abs(v); if (a > peak) peak = a; }
        return peak <= 0 ? double.NegativeInfinity : 20 * Math.Log10(peak);
    }

    private static int Frames(int ms) => Fmt.SampleRate * ms / 1000;

    [Fact]
    public void Gate_closes_below_threshold_and_opens_above_with_attack_hold_and_release()
    {
        var settings = VoiceProcessorSettings.Bypass with
        {
            GateEnabled = true,
            GateThresholdDbfs = -40,
            GateAttackMs = 5,
            GateHoldMs = 50,
            GateReleaseMs = 50,
            GateFloorDb = -40,
        };
        var p = new VoiceProcessor(settings);
        p.Prepare(Fmt);

        // Sous le seuil : gate ferme, signal attenue au plancher (-40 dB).
        var quiet = Sine(-60, Frames(200));
        p.Process(quiet, Frames(200));
        p.GateOpen.Should().BeFalse();
        PeakDb(quiet.AsSpan(Frames(150) * 2)).Should().BeLessThan(-95);

        // Au-dessus : le gate s'ouvre. Attaque : la premiere milliseconde est encore attenuee, apres 50 ms le signal passe entier.
        var loud = Sine(-20, Frames(300));
        p.Process(loud, Frames(300));
        p.GateOpen.Should().BeTrue();
        PeakDb(loud.AsSpan(0, Frames(1) * 2)).Should().BeLessThan(-30, "l'attaque de 5 ms lisse l'ouverture");
        PeakDb(loud.AsSpan(Frames(50) * 2)).Should().BeApproximately(-20, 0.2);

        // Retour au silence : maintien 50 ms (toujours ouvert, gain plein), puis relachement vers le plancher.
        var tail = Sine(-70, Frames(30));
        p.Process(tail, Frames(30));
        p.GateOpen.Should().BeTrue("le maintien de 50 ms n'est pas ecoule");
        PeakDb(tail).Should().BeApproximately(-70, 0.5);

        var later = Sine(-70, Frames(400));
        p.Process(later, Frames(400));
        p.GateOpen.Should().BeFalse();
        // Fermeture vers 80 ms (detecteur puis maintien), puis relachement de 50 ms : a 300 ms le gain est sous -30 dB.
        PeakDb(later.AsSpan(Frames(300) * 2)).Should().BeLessThan(-100, "-70 dBFS attenue vers le plancher de -40 dB");
    }

    [Fact]
    public void Gate_floor_minus_infinity_mutes_completely()
    {
        var p = new VoiceProcessor(VoiceProcessorSettings.Bypass with { GateEnabled = true, GateThresholdDbfs = -40, GateFloorDb = double.NegativeInfinity, GateReleaseMs = 10 });
        p.Prepare(Fmt);
        var quiet = Sine(-60, Frames(200));
        p.Process(quiet, Frames(200));
        quiet.AsSpan(Frames(150) * 2).ToArray().Should().OnlyContain(v => v == 0f);
    }

    [Fact]
    public void Compressor_reduces_above_threshold_by_the_ratio_and_passes_below()
    {
        var settings = VoiceProcessorSettings.Bypass with
        {
            CompressorEnabled = true,
            CompressorThresholdDbfs = -20,
            CompressorRatio = 4,
            CompressorKneeDb = 0,
            CompressorAttackMs = 5,
            CompressorReleaseMs = 50,
            MakeupGainDb = 0,
        };
        var p = new VoiceProcessor(settings);
        p.Prepare(Fmt);

        // 12 dB au-dessus du seuil a 4:1 -> 3 dB au-dessus en sortie (-17 dBFS), une fois l'attaque passee.
        var hot = Sine(-8, Frames(500));
        p.Process(hot, Frames(500));
        PeakDb(hot.AsSpan(Frames(400) * 2)).Should().BeApproximately(-17, 0.5);
        p.GainReductionDb.Should().BeApproximately(9, 0.5);

        // Sous le seuil : intact une fois le relachement passe.
        var soft = Sine(-30, Frames(600));
        p.Process(soft, Frames(600));
        PeakDb(soft.AsSpan(Frames(500) * 2)).Should().BeApproximately(-30, 0.2);
        p.GainReductionDb.Should().BeLessThan(0.2);
    }

    [Fact]
    public void Compressor_makeup_gain_applies_and_soft_knee_is_gentle_at_threshold()
    {
        var p = new VoiceProcessor(VoiceProcessorSettings.Bypass with
        {
            CompressorEnabled = true,
            CompressorThresholdDbfs = -20,
            CompressorRatio = 4,
            CompressorKneeDb = 6,
            MakeupGainDb = 6,
            CompressorAttackMs = 1,
            CompressorReleaseMs = 10,
        });
        p.Prepare(Fmt);
        // Pile au seuil avec un genou de 6 dB : reduction = (1/4 - 1) * 3^2 / 12 = -0.5625 dB, plus 6 dB de compensation.
        var atThreshold = Sine(-20, Frames(300));
        p.Process(atThreshold, Frames(300));
        PeakDb(atThreshold.AsSpan(Frames(200) * 2)).Should().BeApproximately(-20 - 0.5625 + 6, 0.3);
    }

    [Fact]
    public void Limiter_never_exceeds_its_ceiling()
    {
        var p = new VoiceProcessor(VoiceProcessorSettings.Bypass with { LimiterEnabled = true, LimiterCeilingDbfs = -3 });
        p.Prepare(Fmt);
        var square = new float[Frames(100) * 2];
        for (int i = 0; i < square.Length; i++) square[i] = (i / 2 / 48) % 2 == 0 ? 1f : -1f; // carre a 0 dBFS
        p.Process(square, Frames(100));
        float ceiling = (float)Math.Pow(10, -3 / 20.0);
        square.Should().OnlyContain(v => Math.Abs(v) <= ceiling + 1e-6f);
        p.GainReductionDb.Should().BeApproximately(3, 0.5);
    }

    [Fact]
    public void High_pass_removes_rumble_and_keeps_voice_band()
    {
        var p = new VoiceProcessor(VoiceProcessorSettings.Bypass with { HighPassHz = 80 });
        p.Prepare(Fmt);
        var rumble = Sine(-20, Frames(1000), hz: 20);
        p.Process(rumble, Frames(1000));
        PeakDb(rumble.AsSpan(Frames(800) * 2)).Should().BeLessThan(-40, "20 Hz est 2 octaves sous la coupure, -24 dB au moins");

        var voice = Sine(-20, Frames(500), hz: 1000);
        p.Process(voice, Frames(500));
        PeakDb(voice.AsSpan(Frames(400) * 2)).Should().BeApproximately(-20, 0.3);
    }

    [Fact]
    public void Full_chain_reports_input_peak_and_defaults_are_sane_on_speech_level()
    {
        var p = new VoiceProcessor();
        p.Prepare(Fmt);
        var voice = Sine(-18, Frames(500));
        p.Process(voice, Frames(500));
        p.PeakDbfs.Should().BeApproximately(-18, 0.1);
        p.GateOpen.Should().BeTrue();
        // -18 dBFS = seuil du compresseur, genou 6 dB (-0.67 dB), +4 dB de compensation : un peu au-dessus de -15 dBFS, sous le plafond.
        PeakDb(voice.AsSpan(Frames(400) * 2)).Should().BeInRange(-16, -1);

        var silence = new float[Frames(100) * 2];
        p.Process(silence, Frames(100));
        p.PeakDbfs.Should().Be(double.NegativeInfinity);
    }

    [Fact]
    public void Process_allocates_zero_bytes()
    {
        var p = new VoiceProcessor();
        p.Prepare(Fmt);
        var block = Sine(-18, 480);
        var work = new float[block.Length];
        // Chauffe longue : le JIT par paliers recompile la methode apres quelques dizaines d'appels (sur les runners CI aussi).
        for (int i = 0; i < 300; i++) { block.CopyTo(work, 0); p.Process(work, 480); }
        GC.Collect();
        GC.WaitForPendingFinalizers();

        // Trois mesures : la premiere peut encore absorber une promotion de palier ; au moins une doit etre strictement nulle.
        long best = long.MaxValue;
        for (int round = 0; round < 3; round++)
        {
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 500; i++)
            {
                block.AsSpan().CopyTo(work);
                p.Process(work, 480);
            }
            long after = GC.GetAllocatedBytesForCurrentThread();
            best = Math.Min(best, after - before);
            if (best == 0) break;
        }
        best.Should().Be(0, "le traitement voix est soumis au contrat RT");
    }
}
