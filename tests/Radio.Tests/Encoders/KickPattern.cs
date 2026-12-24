namespace Radio.Tests.Encoders;

/// <summary>
/// Musique de test tres reguliere, comme une station dance : 128 BPM exactement a 48 kHz (un temps = 22 500 trames), grosse caisse sur chaque
/// temps (clic puis sinus qui descend de 150 a 50 Hz), clap sur les temps 2 et 4, charleston sur les contretemps ; amplitude de chaque coup
/// variable (deterministe), mais chaque coup est le meme echantillon, comme une boucle. C'est le cas ou la correlation entree / sortie hesite d'un temps a l'autre (staging, 2026-10-03).
/// </summary>
public static class KickPattern
{
    public const int SampleRate = 48000;
    public const int BeatFrames = 22500;

    /// <summary>Echantillon mono a l'index absolu <paramref name="n"/>.</summary>
    public static float Sample(long n)
    {
        long beat = n / BeatFrames;
        long k = n - beat * BeatFrames; // position dans le temps : chaque coup est le meme echantillon (boucle), seule son amplitude varie
        double t = (n - beat * BeatFrames) / (double)SampleRate;
        double v = 0;
        // Grosse caisse : clic de 2 ms puis frequence 50 + 100·e^(−t/0,03) Hz, decroissance 40 ms.
        double kickAmp = 0.5 * (1 + 0.3 * Rand(beat * 3 + 1));
        double phase = 2 * Math.PI * (50 * t + 100 * 0.03 * (1 - Math.Exp(-t / 0.03)));
        v += kickAmp * (Math.Exp(-t / 0.04) * Math.Sin(phase) + 0.6 * Math.Exp(-t / 0.002) * Noise(k * 3 + 1));
        // Clap sur les temps 2 et 4 (bruit, 8 ms).
        if (beat % 4 is 1 or 3) v += 0.35 * (1 + 0.3 * Rand(beat * 3 + 2)) * Math.Exp(-t / 0.008) * Noise(k);
        // Charleston sur le contretemps (bruit, 3 ms).
        double th = t - BeatFrames / 2.0 / SampleRate;
        if (th >= 0) v += 0.3 * (1 + 0.3 * Rand(beat * 3 + 3)) * Math.Exp(-th / 0.003) * Noise(k * 7 + 3);
        return (float)v;
    }

    /// <summary>Valeur deterministe dans [−1, 1].</summary>
    private static double Rand(long k) => (Hash(k) % 20001) / 10000.0 - 1.0;

    private static double Noise(long n) => (Hash(n ^ 0x5DEECE66DL) % 20001) / 10000.0 - 1.0;

    private static ulong Hash(long x)
    {
        ulong z = (ulong)x + 0x9E3779B97F4A7C15UL;
        z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9UL;
        z = (z ^ (z >> 27)) * 0x94D049BB133111EBUL;
        return z ^ (z >> 31);
    }
}
