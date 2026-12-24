using FluentAssertions;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Mathematiques du rendu de forme d'onde (sans framework d'interface) : reduction, courbe lisse, corps, normalisation, graduations, partage joue / restant.</summary>
public sealed class WaveformSamplerTests
{
    // ------------------------------------------------------------------ reduction (dezoome)

    [Fact]
    public void Zoomed_out_each_pixel_takes_the_max_of_the_data_columns_it_covers()
    {
        byte[] peaks = { 10, 200, 30, 40 };                              // 4 colonnes de 20 ms = 80 ms
        var s = WaveformSampler.Sample(peaks, 20, 0, 80, 2);            // 2 pixels de 40 ms
        s.Interpolated.Should().BeFalse();
        s.Count.Should().Be(2);
        s.Envelope[0].Should().BeApproximately(200 / 255.0, 1e-9, "max de 10 et 200");
        s.Envelope[1].Should().BeApproximately(40 / 255.0, 1e-9, "max de 30 et 40");
    }

    [Fact]
    public void Zoomed_out_no_peak_is_lost_between_pixels()
    {
        var peaks = new byte[1000];
        peaks[377] = 255;                                                // une crete isolee
        var s = WaveformSampler.Sample(peaks, 20, 0, 20_000, 300);      // 3,33 colonnes par pixel, pas entier
        s.Envelope.Max().Should().BeApproximately(1.0, 1e-9, "la crete est dans exactement un pixel");
        s.Envelope.Count(v => v > 0).Should().Be(1);
    }

    [Fact]
    public void Outside_the_file_the_envelope_is_silent()
    {
        byte[] peaks = { 100, 100 };                                     // 40 ms de fichier
        var s = WaveformSampler.Sample(peaks, 20, -40, 120, 6);          // de −40 ms a +80 ms, 20 ms par pixel
        s.Envelope.Should().Equal(0, 0, 100 / 255.0, 100 / 255.0, 0, 0);
    }

    // ------------------------------------------------------------------ courbe lisse (zoome)

    [Fact]
    public void Zoomed_in_draws_one_point_per_pixel_along_a_smooth_curve_never_steps()
    {
        byte[] peaks = { 50, 50, 50, 200, 200, 200 };                    // 120 ms ; marche de 50 a 200 entre les centres 50 ms et 70 ms
        var s = WaveformSampler.Sample(peaks, 20, 0, 120, 120);          // 1 px = 1 ms : bien plus fin que les donnees
        s.Interpolated.Should().BeTrue();
        s.Count.Should().Be(120, "un point par pixel, pas un point par colonne de donnees");
        var ramp = s.Envelope.Skip(50).Take(20).ToArray();               // pixels 50..69 = entre les deux centres
        ramp.Should().BeInAscendingOrder();
        ramp.Distinct().Count().Should().BeGreaterThanOrEqualTo(15, "la transition passe par des valeurs intermediaires");
        s.Envelope[60].Should().BeApproximately(125 / 255.0, 0.03, "a mi-chemin, la courbe passe a mi-hauteur");
        s.Envelope[10].Should().BeApproximately(50 / 255.0, 1e-6, "sur un plateau la courbe reste a plat");
    }

    [Fact]
    public void Zoomed_in_curve_is_clamped_and_hits_the_data_points()
    {
        byte[] peaks = { 0, 0, 255, 255, 0, 0 };
        var s = WaveformSampler.Sample(peaks, 20, 0, 120, 1200);         // 10 px par ms
        s.Envelope.Should().OnlyContain(v => v >= 0 && v <= 1, "Catmull-Rom peut depasser, l'affichage jamais");
        s.Envelope[(int)(50 * 10 + 5)].Should().BeApproximately(1.0, 0.01, "au centre de la colonne 2 (50 ms), la valeur de la donnee");
        s.Envelope[(int)(10 * 10 + 5)].Should().BeApproximately(0.0, 0.01, "au centre de la colonne 0");
    }

    [Fact]
    public void Catmull_rom_interpolates_the_end_points_and_is_symmetric()
    {
        WaveformSampler.CatmullRom(0, 10, 20, 30, 0).Should().Be(10);
        WaveformSampler.CatmullRom(0, 10, 20, 30, 1).Should().Be(20);
        WaveformSampler.CatmullRom(0, 10, 20, 30, 0.5).Should().BeApproximately(15, 1e-9, "lineaire sur des points alignes");
    }

    // ------------------------------------------------------------------ corps

    [Fact]
    public void Body_is_a_moving_average_scaled_and_never_above_the_envelope()
    {
        var flat = Enumerable.Repeat(1.0, 20).ToArray();
        WaveformSampler.Body(flat).Should().OnlyContain(v => Math.Abs(v - WaveformSampler.BodyScale) < 1e-9);

        double[] impulse = { 0, 0, 1, 0, 0 };
        var body = WaveformSampler.Body(impulse);
        body[2].Should().BeApproximately(1.0 / WaveformSampler.BodyWindow * WaveformSampler.BodyScale, 1e-9, "moyenne sur 5 colonnes");
        body[0].Should().Be(0, "jamais au-dessus de l'enveloppe, meme lissee");
        body[1].Should().Be(0);
        for (int i = 0; i < impulse.Length; i++) body[i].Should().BeLessThanOrEqualTo(impulse[i]);
    }

    [Fact]
    public void Body_scale_and_window_are_in_the_agreed_ranges()
    {
        WaveformSampler.BodyScale.Should().BeInRange(0.6, 0.7);
        WaveformSampler.BodyWindow.Should().BeInRange(3, 5);
        (WaveformSampler.BodyWindow % 2).Should().Be(1, "fenetre centree");
    }

    // ------------------------------------------------------------------ normalisation

    [Fact]
    public void Normalised_view_fills_the_height_for_a_quiet_file_and_one_to_one_does_not()
    {
        var quiet = new byte[500];
        for (int i = 0; i < quiet.Length; i++) quiet[i] = (byte)(20 + i % 45);          // pic 64
        byte peak = WaveformSampler.FilePeak(quiet);
        peak.Should().Be(64);
        WaveformSampler.Sample(quiet, 20, 0, 10_000, 250, WaveformSampler.DisplayScale(peak, normalize: true)).Envelope.Max().Should().BeApproximately(1.0, 1e-9);
        WaveformSampler.Sample(quiet, 20, 0, 10_000, 250, WaveformSampler.DisplayScale(peak, normalize: false)).Envelope.Max().Should().BeApproximately(64 / 255.0, 1e-9);
        WaveformSampler.DisplayScale(0, true).Should().Be(1.0, "fichier silencieux : pas de division par zero");
        WaveformSampler.DisplayScale(255, true).Should().Be(1.0, "fichier deja a pleine echelle");
    }

    [Fact]
    public void Display_scale_is_the_same_whatever_the_zoom()
    {
        var peaks = new byte[2000];
        for (int i = 0; i < peaks.Length; i++) peaks[i] = 30;
        peaks[1000] = 120;                                                                // la crete du fichier a 20 s
        double scale = WaveformSampler.DisplayScale(WaveformSampler.FilePeak(peaks), true);
        var whole = WaveformSampler.Sample(peaks, 20, 0, 40_000, 800, scale);              // tout le fichier
        var zoomed = WaveformSampler.Sample(peaks, 20, 19_000, 2_000, 800, scale);        // 2 s autour de la crete
        whole.Envelope.Max().Should().BeApproximately(1.0, 1e-9);
        zoomed.Envelope.Max().Should().BeApproximately(1.0, 0.01);
        whole.Envelope.Min().Should().BeApproximately(30 / 120.0, 1e-9, "le plancher est a un quart du pic du fichier");
        zoomed.Envelope[10].Should().BeApproximately(30 / 120.0, 1e-6, "loin de la crete, le plateau a la meme hauteur dans la vue zoomee");
    }

    // ------------------------------------------------------------------ graduations

    [Theory]
    [InlineData(185_000, 1400, 10_000, 2000)]   // un titre entier a 1400 px : 10 s (5 s ferait 38 px par etiquette)
    [InlineData(2_000, 1400, 100, 50)]          // zoom maximal 2 s : dixiemes
    [InlineData(20_000, 1400, 1000, 200)]       // 20 s autour d'un marqueur : la seconde
    [InlineData(60_000, 700, 10_000, 2000)]     // une minute sur un petit ecran : 5 s ne laisserait que 58 px
    [InlineData(3_600_000, 1400, 300_000, 60_000)] // une heure d'emission : 5 min
    public void Tick_step_is_the_finest_that_keeps_labels_apart(int viewLen, double width, int major, int minor)
    {
        WaveformSampler.ChooseTickStep(viewLen, width, labelWidthPx: 48).Should().Be((major, minor));
    }

    [Fact]
    public void Tick_labels_never_collide_at_any_zoom_or_width()
    {
        const double label = 48;
        foreach (var viewLen in new[] { 1000, 2000, 5000, 20_000, 60_000, 185_000, 600_000, 3_600_000 })
            foreach (var width in new[] { 300.0, 700, 1400, 2560, 3840 })
            {
                var (major, minor) = WaveformSampler.ChooseTickStep(viewLen, width, label);
                double pxPerLabel = width * major / viewLen;
                pxPerLabel.Should().BeGreaterThanOrEqualTo(label + WaveformSampler.TickLabelGap, $"{viewLen} ms sur {width} px");
                WaveformSampler.TickSteps.Should().Contain(major);
                (major % minor).Should().Be(0, "les traits fins tombent sur les etiquettes");
                minor.Should().BeLessThan(major);
            }
    }

    [Theory]
    [InlineData(65_400, 500, "1:05.4")]
    [InlineData(65_400, 1000, "1:05")]
    [InlineData(0, 5000, "0:00")]
    [InlineData(600_000, 60_000, "10:00")]
    [InlineData(1_500, 100, "0:01.5")]
    public void Tick_labels_are_m_ss_with_tenths_under_one_second(int ms, int major, string expected)
    {
        WaveformSampler.FormatTick(ms, major).Should().Be(expected);
    }

    // ------------------------------------------------------------------ joue / restant

    [Theory]
    [InlineData(5000, 0, 10_000, 200, 100)]     // au milieu
    [InlineData(-100, 0, 10_000, 200, 0)]       // avant la fenetre : rien de joue
    [InlineData(12_000, 0, 10_000, 200, 200)]   // apres : tout
    [InlineData(2_500, 2_000, 2_000, 400, 100)] // fenetre decalee (deck : cue-in → cue-out)
    [InlineData(5000, 0, 0, 200, 0)]            // fenetre vide : rien
    public void Played_width_splits_the_view_at_the_playhead(int playhead, int viewStart, int viewLen, double width, double expected)
    {
        WaveformSampler.PlayedWidth(playhead, viewStart, viewLen, width).Should().BeApproximately(expected, 1e-9);
    }

    // ------------------------------------------------------------------ bords

    [Fact]
    public void Empty_input_yields_silence_without_throwing()
    {
        WaveformSampler.Sample(Array.Empty<byte>(), 20, 0, 1000, 10).Envelope.Should().OnlyContain(v => v == 0);
        WaveformSampler.Sample(new byte[] { 1 }, 0, 0, 1000, 10).Envelope.Should().OnlyContain(v => v == 0);
        WaveformSampler.Sample(new byte[] { 1 }, 20, 0, 1000, 0).Count.Should().Be(0);
        WaveformSampler.FilePeak(ReadOnlySpan<byte>.Empty).Should().Be(0);
    }
}
