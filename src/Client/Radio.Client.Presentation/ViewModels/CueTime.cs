using System.Globalization;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Temps de l'editeur de cue et de l'editeur de mix (refonte 2026-10, lot D, regle T2) : un seul format, la precision de
/// <see cref="TimeText.Precise(long, int)"/> au centieme — « 0:00.18 », « 3:04.57 », « 1:02:03.40 » — sur les boutons, dans la
/// bulle de la tete de lecture, dans les champs d'« Avancé » et sur les poignees du mix (les pas fins de 10 ms restent visibles).
/// Sans dependance a un framework d'interface. La saisie accepte les formes courantes de regie : « 2:35.120 », « 2:35.12 », « 2:35 », « 35.5 », « 95 »
/// (secondes), « 1:02:35.120 », virgule ou point pour les decimales.
/// </summary>
public static class CueTime
{
    /// <summary>Decimales des temps du cue et du mix (centiemes).</summary>
    public const int Decimals = 2;

    /// <summary>« 0:00.18 », « 3:04.57 » (jamais « 00:00.180 ») ; un temps negatif vaut zero.</summary>
    public static string Format(int ms) => TimeText.Precise(Math.Max(0, ms), Decimals);

    /// <summary>Duree courte pour les etiquettes, unite ecrite : « 12,5 s », « 0,12 s », « 1:05 » au-dela d'une minute.</summary>
    public static string FormatShort(int ms)
    {
        ms = Math.Max(0, ms);
        return ms >= 60_000 ? TimeText.Duration(ms) : TimeText.Seconds(ms, 2);
    }

    /// <summary>Analyse une saisie ; false si le texte n'est pas un temps. Les valeurs negatives sont refusees.</summary>
    public static bool TryParse(string? text, out int ms)
    {
        ms = 0;
        if (string.IsNullOrWhiteSpace(text)) return false;
        string t = text.Trim().Replace(',', '.').Replace(" ", "");
        if (t.EndsWith("s", StringComparison.OrdinalIgnoreCase) && !t.Contains(':')) t = t[..^1];
        if (t.Length == 0 || t.StartsWith('-')) return false;

        string[] parts = t.Split(':');
        if (parts.Length > 3) return false;
        double seconds;
        if (!double.TryParse(parts[^1], NumberStyles.AllowDecimalPoint, CultureInfo.InvariantCulture, out seconds) || seconds < 0) return false;
        if (parts.Length >= 2 && !parts[^1].Contains('.') && parts[^1].Length is not (1 or 2)) return false;
        if (parts.Length >= 2 && seconds >= 60) return false;
        long total = (long)Math.Round(seconds * 1000);
        if (parts.Length >= 2)
        {
            if (!int.TryParse(parts[^2], NumberStyles.None, CultureInfo.InvariantCulture, out int minutes)) return false;
            if (parts.Length == 3 && minutes >= 60) return false;
            total += minutes * 60_000L;
        }
        if (parts.Length == 3)
        {
            if (!int.TryParse(parts[0], NumberStyles.None, CultureInfo.InvariantCulture, out int hours)) return false;
            total += hours * 3_600_000L;
        }
        if (total > int.MaxValue) return false;
        ms = (int)total;
        return true;
    }
}
