using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Analysis;
using Xunit;

namespace Radio.Tests.Audio;

public class AnalysisTests
{
    private const int Rate = 48000;

    private static float[] Sine(double seconds, float amplitude, double freq = 997, int channels = 2, Func<double, double>? envelope = null)
    {
        int frames = (int)(Rate * seconds);
        var buf = new float[frames * channels];
        for (int n = 0; n < frames; n++)
        {
            double t = n / (double)Rate;
            float v = (float)(Math.Sin(2 * Math.PI * freq * t) * amplitude * (envelope?.Invoke(t) ?? 1.0));
            for (int c = 0; c < channels; c++) buf[n * channels + c] = v;
        }
        return buf;
    }

    private static float[] Concat(params float[][] parts)
    {
        var all = new float[parts.Sum(p => p.Length)];
        int o = 0;
        foreach (var p in parts) { p.CopyTo(all, o); o += p.Length; }
        return all;
    }

    private static LoudnessMeter Measure(float[] stereo)
    {
        var m = new LoudnessMeter(Rate, 2);
        m.Process(stereo, stereo.Length / 2);
        return m;
    }

    [Fact]
    public void Stereo_997Hz_sine_at_minus_20_dBFS_reads_minus_20_LUFS()
    {
        // BS.1770 : 0 dBFS sur un canal = -3,01 LUFS ; sur les deux canaux l'energie double : -20 dBFS -> -20,0 LUFS.
        var m = Measure(Sine(10, 0.1f));
        m.IntegratedLufs.Should().BeApproximately(-20.0, 0.3);
        m.SamplePeakDbfs.Should().BeApproximately(-20.0, 0.1);
        m.TruePeakDbtp.Should().BeInRange(-20.1, -19.6);
        m.ReplayGainDb.Should().BeApproximately(2.0, 0.3, "reference -18 LUFS");
    }

    [Fact]
    public void Silence_is_minus_infinity_and_replaygain_is_zero()
    {
        var m = Measure(new float[Rate * 2 * 3]);
        double.IsNegativeInfinity(m.IntegratedLufs).Should().BeTrue();
        m.ReplayGainDb.Should().Be(0);
    }

    [Fact]
    public void Relative_gate_ignores_quiet_passages()
    {
        // 10 s a -20 dBFS puis 10 s a -60 dBFS : la partie faible est sous le gate relatif (-10 LU) et n'abaisse pas la mesure.
        var m = Measure(Concat(Sine(10, 0.1f), Sine(10, 0.001f)));
        m.IntegratedLufs.Should().BeApproximately(-20.0, 0.5);
    }

    [Fact]
    public void Absolute_gate_excludes_near_silence_from_integration()
    {
        // -20 dBFS pendant 5 s puis quasi-silence (-90 dBFS) 20 s : l'integree reste -20 (le silence est hors gate absolu -70).
        var m = Measure(Concat(Sine(5, 0.1f), Sine(20, 0.00003f)));
        m.IntegratedLufs.Should().BeApproximately(-20.0, 0.5);
    }

    [Fact]
    public void Loudness_range_grows_with_dynamic_contrast()
    {
        var flat = Measure(Sine(20, 0.1f));
        var dynamic = Measure(Concat(Sine(10, 0.1f), Sine(10, 0.02f))); // -20 puis -34 dBFS : ecart 14 dB
        flat.LoudnessRangeLu.Should().BeLessThan(1.0);
        dynamic.LoudnessRangeLu.Should().BeInRange(8, 15);
    }

    [Fact]
    public void K_weighting_attenuates_low_frequencies()
    {
        var low = Measure(Sine(10, 0.1f, freq: 40));
        var mid = Measure(Sine(10, 0.1f, freq: 997));
        (mid.IntegratedLufs - low.IntegratedLufs).Should().BeGreaterThan(5, "passe-haut (-3 dB a 38 Hz) + plateau (+4 dB dans le medium) : environ 6 dB d'ecart a 40 Hz");
    }

    [Fact]
    public void True_peak_exceeds_sample_peak_on_intersample_overs()
    {
        // Sinus a fs/4 dephase : les echantillons tombent a +-0,707 alors que la crete reelle vaut 1,0.
        int frames = Rate * 2;
        var buf = new float[frames * 2];
        for (int n = 0; n < frames; n++)
        {
            float v = (float)Math.Sin(2 * Math.PI * n / 4.0 + Math.PI / 4);
            buf[n * 2] = v; buf[n * 2 + 1] = v;
        }
        var m = Measure(buf);
        m.SamplePeakDbfs.Should().BeApproximately(-3.01, 0.05);
        m.TruePeakDbtp.Should().BeGreaterThan(-1.0, "le sur-echantillonnage retrouve la crete inter-echantillons");
    }

    [Fact]
    public void Cue_points_are_detected_on_a_song_with_silence_and_fade_out()
    {
        // 1 s silence | 6 s plateau | 4 s fondu lineaire | 1 s silence
        var song = Concat(
            new float[Rate * 2 * 1],
            Sine(6, 0.3f),
            Sine(4, 0.3f, envelope: t => 1.0 - t / 4.0),
            new float[Rate * 2 * 1]);
        var r = new AudioAnalyzer(new NullDecoderFactory(), new AudioFormat(Rate, 2)).Analyze(song);

        r.DurationMs.Should().Be(12_000);
        r.Cues.CueInMs.Should().BeInRange(990, 1020);
        r.Cues.CueOutMs.Should().BeInRange(10_800, 11_010, "la queue du fondu passe sous -50 dBFS juste avant 11 s");
        r.Cues.OutroStartMs.Should().NotBeNull();
        r.Cues.OutroStartMs!.Value.Should().BeInRange(8_000, 10_800);
        r.Cues.SegueMs.Should().Be(r.Cues.OutroStartMs);
        r.Cues.FadeInEndMs.Should().BeNull("depart franc");
        r.IntegratedLufs.Should().BeInRange(-13, -9);
    }

    [Fact]
    public void Fade_in_is_detected_and_long_outros_are_clamped()
    {
        var song = Concat(
            Sine(3, 0.3f, envelope: t => t / 3.0),   // fondu d'entree 3 s
            Sine(10, 0.3f),
            Sine(30, 0.3f, envelope: t => 1.0 - t / 30.0)); // tres long fondu de sortie
        var r = new AudioAnalyzer(new NullDecoderFactory(), new AudioFormat(Rate, 2)).Analyze(song);
        r.Cues.FadeInEndMs.Should().NotBeNull();
        r.Cues.FadeInEndMs!.Value.Should().BeInRange(1_000, 4_000);
        (r.Cues.CueOutMs - r.Cues.OutroStartMs!.Value).Should().BeLessThanOrEqualTo(15_000, "outro borne a 15 s");
    }

    [Fact]
    public void Full_silence_yields_zero_length_cue_window()
    {
        var r = new AudioAnalyzer(new NullDecoderFactory(), new AudioFormat(Rate, 2)).Analyze(new float[Rate * 2 * 2]);
        r.Cues.CueInMs.Should().Be(0);
        r.Cues.SegueMs.Should().BeNull();
        double.IsNegativeInfinity(r.IntegratedLufs).Should().BeTrue();
    }

    private sealed class NullDecoderFactory : Radio.Audio.Decoding.IAudioDecoderFactory
    {
        public bool Supports(string path) => false;
        public Radio.Audio.Decoding.IAudioDecoder Open(string path, AudioFormat target) => throw new NotSupportedException();
    }
}
