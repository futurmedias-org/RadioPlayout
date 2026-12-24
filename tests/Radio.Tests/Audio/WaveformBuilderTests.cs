using FluentAssertions;
using Radio.Audio.Analysis;
using Xunit;

namespace Radio.Tests.Audio;

public class WaveformBuilderTests
{
    private const int Rate = 48000;

    private static float[] Stereo(double seconds, Func<double, float> f)
    {
        int frames = (int)(Rate * seconds);
        var buf = new float[frames * 2];
        for (int n = 0; n < frames; n++) { float v = f(n / (double)Rate); buf[n * 2] = v; buf[n * 2 + 1] = v; }
        return buf;
    }

    [Fact]
    public void One_column_per_20ms_and_duration_is_reported()
    {
        var b = new WaveformBuilder(Rate, 2);
        var s = Stereo(2.0, t => 0.5f);
        b.Process(s, s.Length / 2);
        var w = b.Build();
        w.Columns.Should().Be(100);
        w.MsPerColumn.Should().Be(20);
        w.DurationMs.Should().Be(2000);
    }

    [Fact]
    public void Peaks_follow_the_envelope_with_square_root_scale()
    {
        var b = new WaveformBuilder(Rate, 2);
        // 1 s silence, 1 s a 0.25, 1 s a 1.0
        var s = Stereo(3.0, t => t < 1 ? 0f : t < 2 ? 0.25f : 1f);
        b.Process(s, s.Length / 2);
        var w = b.Build();
        w.Peaks.Take(50).Should().OnlyContain(p => p == 0);
        w.Peaks[75].Should().Be(WaveformBuilder.Encode(0.25f));
        WaveformBuilder.Encode(0.25f).Should().Be(128, "racine carree : 0,25 -> 0,5 -> 128");
        w.Peaks[125].Should().Be(255);
        WaveformBuilder.Decode(w.Peaks[75]).Should().BeApproximately(0.25f, 0.01f);
    }

    [Fact]
    public void Streaming_in_odd_chunks_gives_the_same_result_as_one_shot()
    {
        var s = Stereo(1.3, t => (float)Math.Sin(2 * Math.PI * 3 * t) * 0.8f);
        var one = new WaveformBuilder(Rate, 2);
        one.Process(s, s.Length / 2);
        var chunked = new WaveformBuilder(Rate, 2);
        int pos = 0, frames = s.Length / 2;
        var rng = new Random(1);
        while (pos < frames)
        {
            int n = Math.Min(frames - pos, rng.Next(1, 700));
            chunked.Process(s.AsSpan(pos * 2, n * 2), n);
            pos += n;
        }
        chunked.Build().Peaks.Should().Equal(one.Build().Peaks);
    }

    [Fact]
    public void Reduce_keeps_maxima_and_scales_resolution()
    {
        var w = new Waveform(2000, 20, Enumerable.Range(0, 100).Select(i => (byte)(i % 4 == 0 ? 200 : 10)).ToArray());
        var r = w.Reduce(25);
        r.Columns.Should().Be(25);
        r.MsPerColumn.Should().Be(80);
        r.Peaks.Should().OnlyContain(p => p == 200, "chaque groupe de 4 contient un pic");
        w.Reduce(1000).Should().BeSameAs(w);
        r.PeakAt(1999).Should().BeApproximately(200 / 255f, 1e-6f);
    }

    [Fact]
    public void Analyzer_returns_the_waveform_alongside_loudness()
    {
        var s = Stereo(1.0, t => 0.1f);
        var r = new AudioAnalyzer(new NullDecoderFactory(), new Radio.Audio.AudioFormat(Rate, 2)).Analyze(s);
        r.Waveform.Columns.Should().Be(50);
        r.Waveform.DurationMs.Should().Be(1000);
        r.DurationMs.Should().Be(1000);
    }

    private sealed class NullDecoderFactory : Radio.Audio.Decoding.IAudioDecoderFactory
    {
        public bool Supports(string path) => false;
        public Radio.Audio.Decoding.IAudioDecoder Open(string path, Radio.Audio.AudioFormat target) => throw new NotSupportedException();
    }
}
