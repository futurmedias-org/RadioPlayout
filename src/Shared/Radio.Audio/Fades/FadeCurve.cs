namespace Radio.Audio.Fades;

public enum FadeCurve
{
    Linear = 0,
    Logarithmic = 1,
    SCurve = 2,
}

/// <summary>
/// Forme des fondus. Toutes les fonctions sont pures, sans allocation, monotones,
/// et verifient Shape(0) = 1 et Shape(1) = 0 pour un fade-out.
/// </summary>
public static class FadeShapes
{
    private const float LogRangeDb = 60f;

    /// <summary>Gain lineaire d'un fade-out a la progression t dans [0,1].</summary>
    public static float FadeOut(FadeCurve curve, float t)
    {
        if (t <= 0f) return 1f;
        if (t >= 1f) return 0f;
        return curve switch
        {
            FadeCurve.Linear => 1f - t,
            // Descente reguliere en dB (perception constante), coupee a -60 dB puis ramenee a 0 en fin.
            FadeCurve.Logarithmic => DbToLinear(-LogRangeDb * t) * (1f - t * t * t),
            FadeCurve.SCurve => 0.5f * (1f + MathF.Cos(MathF.PI * t)),
            _ => 1f - t,
        };
    }

    /// <summary>Gain lineaire d'un fade-in a la progression t dans [0,1].</summary>
    public static float FadeIn(FadeCurve curve, float t) => FadeOut(curve, 1f - t);

    public static float DbToLinear(float db) => MathF.Pow(10f, db / 20f);
    public static float LinearToDb(float linear) => linear <= 1e-9f ? -180f : 20f * MathF.Log10(linear);
}
