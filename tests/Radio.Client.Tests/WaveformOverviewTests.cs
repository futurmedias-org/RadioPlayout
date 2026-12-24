using FluentAssertions;
using Radio.Client.Presentation.Waveforms;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>La vue d'ensemble d'un deck : une musique limitee ne fait plus un bloc plein, sans inventer de son la ou il n'y en a pas.</summary>
public sealed class WaveformOverviewTests
{
    private const int MsPerColumn = 20;

    /// <summary>Musique limitee : le plafond revient sans cesse, ce qui change est l'energie entre deux cretes. high et low : octets alternes.</summary>
    private static IEnumerable<byte> Section(int columns, byte high, byte low) => Enumerable.Range(0, columns).Select(i => i % 8 == 0 ? high : low);

    private static WaveformSampler.Columns Over(byte[] peaks, int columns = 800)
        => WaveformSampler.Overview(peaks, MsPerColumn, 0, peaks.Length * MsPerColumn, columns);

    private static double Mean(double[] v, int from, int to) => v.Skip(from).Take(to - from).Average();

    [Fact]
    public void A_limited_track_shows_its_quiet_section_where_the_old_view_drew_a_block()
    {
        // Couplet et refrain au meme plafond : seule l'energie entre deux cretes change, d'environ 8 dB.
        var peaks = Section(5000, 255, 150).Concat(Section(5000, 255, 200)).ToArray();
        var old = WaveformSampler.Sample(peaks, MsPerColumn, 0, peaks.Length * MsPerColumn, 800);
        var now = Over(peaks);

        (Mean(old.Body, 450, 750) - Mean(old.Body, 50, 350)).Should().BeLessThan(0.01, "le maximum par pixel ne voit rien");
        (Mean(now.Body, 450, 750) - Mean(now.Body, 50, 350)).Should().BeGreaterThan(0.2, "le couplet se lit, en hauteur");
    }

    [Fact]
    public void Silence_stays_at_zero_and_a_very_quiet_passage_stays_visible()
    {
        var peaks = new byte[3000].Concat(Section(3000, 40, 30)).Concat(Section(6000, 255, 200)).ToArray();
        var s = Over(peaks);

        s.Envelope.Take(190).Should().OnlyContain(v => v == 0, "aucun son inventé");
        s.Body.Take(190).Should().OnlyContain(v => v == 0);
        Mean(s.Body, 210, 390).Should().BeGreaterThanOrEqualTo(WaveformSampler.OverviewFloor, "un passage doux ne disparaît pas");
        Mean(s.Body, 450, 750).Should().BeGreaterThan(Mean(s.Body, 210, 390) + 0.3, "et reste plus bas que le fort");
    }

    [Theory]
    [InlineData(0)]
    [InlineData(1)]
    [InlineData(128)]
    [InlineData(255)]
    public void A_flat_file_stays_finite_in_range_with_the_body_inside_the_envelope(byte value)
    {
        var s = Over(Enumerable.Repeat(value, 6000).ToArray());
        s.Envelope.Should().OnlyContain(v => !double.IsNaN(v) && v >= 0 && v <= 1);
        s.Body.Should().OnlyContain(v => !double.IsNaN(v) && v >= 0 && v <= 1);
        s.Body.Zip(s.Envelope).Should().OnlyContain(p => p.First <= p.Second);
    }

    [Fact]
    public void Random_peaks_keep_the_body_inside_the_envelope_and_never_go_out_of_range()
    {
        var rnd = new Random(42);
        var peaks = new byte[10_000];
        rnd.NextBytes(peaks);
        var s = Over(peaks, 1600);
        s.Count.Should().Be(1600);
        s.Envelope.Should().OnlyContain(v => v >= 0 && v <= 1);
        s.Body.Zip(s.Envelope).Should().OnlyContain(p => p.First >= 0 && p.First <= p.Second);
    }

    [Fact]
    public void A_view_finer_than_the_data_keeps_the_exact_drawing()
    {
        var peaks = Section(400, 255, 150).ToArray();
        var over = WaveformSampler.Overview(peaks, MsPerColumn, 0, peaks.Length * MsPerColumn, 800);
        var exact = WaveformSampler.Sample(peaks, MsPerColumn, 0, peaks.Length * MsPerColumn, 800);
        over.Envelope.Should().Equal(exact.Envelope);
        over.Interpolated.Should().BeTrue();
    }

    [Fact]
    public void Nothing_to_draw_gives_empty_columns()
    {
        WaveformSampler.Overview(ReadOnlySpan<byte>.Empty, MsPerColumn, 0, 1000, 100).Envelope.Should().OnlyContain(v => v == 0);
        WaveformSampler.Overview(new byte[] { 200 }, MsPerColumn, 0, 1000, 0).Count.Should().Be(0);
    }
}
