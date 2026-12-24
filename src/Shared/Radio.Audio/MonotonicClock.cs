using System.Diagnostics;

namespace Radio.Audio;

/// <summary>
/// Horloge monotone (Stopwatch en production, injectable dans les tests) et conversions d'ecarts de ticks sans debordement.
/// <para>Incident du 2026-10-06 (complement ADR-0013 du 2026-10-08) : « (maintenant - depart) * 48000 / Stopwatch.Frequency » deborde un long
/// au bout de 2^63 / 48000 ns = 192 153 s (53 h 22 min) sous Linux, ou Stopwatch.Frequency vaut 10^9 ; le resultat devient negatif et une pompe
/// au rythme reel cesse pour toujours d'alimenter FFmpeg (sous Windows, 10^7 ticks/s, il faudrait 222 jours). Toute conversion d'un ecart de ticks
/// en trames ou en millisecondes passe donc par <see cref="Scale"/>, qui divise avant de multiplier.</para>
/// </summary>
public sealed class MonotonicClock
{
    private readonly Func<long> _now;

    public MonotonicClock(Func<long> now, long frequency)
    {
        if (frequency <= 0) throw new ArgumentOutOfRangeException(nameof(frequency));
        _now = now;
        Frequency = frequency;
    }

    /// <summary>L'horloge du systeme (Stopwatch).</summary>
    public static MonotonicClock Default { get; } = new(Stopwatch.GetTimestamp, Stopwatch.Frequency);

    /// <summary>Ticks par seconde.</summary>
    public long Frequency { get; }

    public long Now() => _now();

    /// <summary>Trames ecoulees depuis <paramref name="startTicks"/> a <paramref name="sampleRate"/> (exact, sans debordement avant des millions d'annees).</summary>
    public long FramesSince(long startTicks, int sampleRate) => Scale(Now() - startTicks, sampleRate, Frequency);

    /// <summary>Millisecondes ecoulees depuis <paramref name="startTicks"/>.</summary>
    public long MsSince(long startTicks) => Scale(Now() - startTicks, 1000, Frequency);

    /// <summary>Secondes ecoulees depuis <paramref name="startTicks"/> (affichage).</summary>
    public double SecondsSince(long startTicks) => (Now() - startTicks) / (double)Frequency;

    /// <summary>Ticks correspondant a une duree.</summary>
    public long TicksFor(TimeSpan duration) => Scale(duration.Ticks, Frequency, TimeSpan.TicksPerSecond);

    /// <summary>
    /// ticks * multiplier / frequency sans debordement intermediaire : partie entiere des secondes multipliee, puis le reste
    /// (|reste| &lt; frequency, donc reste * multiplier tient dans un long pour tout multiplier raisonnable : 10^9 * 384 000 = 3,8e14).
    /// Arrondi vers zero comme la division entiere.
    /// </summary>
    public static long Scale(long ticks, long multiplier, long frequency)
    {
        long whole = Math.DivRem(ticks, frequency, out long rest);
        return whole * multiplier + rest * multiplier / frequency;
    }
}
