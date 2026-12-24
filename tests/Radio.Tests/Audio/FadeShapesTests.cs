using FluentAssertions;
using Radio.Audio.Fades;
using Xunit;

namespace Radio.Tests.Audio;

public class FadeShapesTests
{
    [Theory]
    [InlineData(FadeCurve.Linear)]
    [InlineData(FadeCurve.Logarithmic)]
    [InlineData(FadeCurve.SCurve)]
    public void FadeOut_starts_at_unity_ends_at_zero_and_is_monotonic(FadeCurve curve)
    {
        FadeShapes.FadeOut(curve, 0f).Should().Be(1f);
        FadeShapes.FadeOut(curve, 1f).Should().Be(0f);
        float previous = 1f;
        for (int i = 1; i <= 1000; i++)
        {
            float g = FadeShapes.FadeOut(curve, i / 1000f);
            g.Should().BeLessThanOrEqualTo(previous + 1e-6f, $"la courbe {curve} doit etre decroissante (t={i / 1000f})");
            g.Should().BeInRange(0f, 1f);
            previous = g;
        }
    }

    [Theory]
    [InlineData(FadeCurve.Linear)]
    [InlineData(FadeCurve.Logarithmic)]
    [InlineData(FadeCurve.SCurve)]
    public void FadeIn_is_mirror_of_FadeOut(FadeCurve curve)
    {
        for (int i = 0; i <= 100; i++)
        {
            float t = i / 100f;
            FadeShapes.FadeIn(curve, t).Should().BeApproximately(FadeShapes.FadeOut(curve, 1f - t), 1e-6f);
        }
    }

    [Fact]
    public void Linear_is_identity_complement()
    {
        FadeShapes.FadeOut(FadeCurve.Linear, 0.25f).Should().BeApproximately(0.75f, 1e-6f);
    }

    [Fact]
    public void SCurve_is_symmetric_around_half()
    {
        FadeShapes.FadeOut(FadeCurve.SCurve, 0.5f).Should().BeApproximately(0.5f, 1e-6f);
        (FadeShapes.FadeOut(FadeCurve.SCurve, 0.2f) + FadeShapes.FadeOut(FadeCurve.SCurve, 0.8f)).Should().BeApproximately(1f, 1e-6f);
    }

    [Fact]
    public void Logarithmic_drops_faster_in_dB_than_linear_at_start()
    {
        // A mi-parcours, la courbe log est deja a environ -30 dB, la lineaire a -6 dB.
        FadeShapes.LinearToDb(FadeShapes.FadeOut(FadeCurve.Logarithmic, 0.5f)).Should().BeLessThan(-25f);
        FadeShapes.LinearToDb(FadeShapes.FadeOut(FadeCurve.Linear, 0.5f)).Should().BeApproximately(-6.02f, 0.05f);
    }

    [Fact]
    public void Db_conversion_roundtrips()
    {
        FadeShapes.DbToLinear(0f).Should().Be(1f);
        FadeShapes.DbToLinear(-6.0206f).Should().BeApproximately(0.5f, 1e-4f);
        FadeShapes.LinearToDb(FadeShapes.DbToLinear(-23f)).Should().BeApproximately(-23f, 1e-3f);
    }
}
