using System.Globalization;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Textes d'une voix posee pendant un element et de la baisse sous un voice track (complement ADR-0014 du 2026-10-01), les memes dans la
/// Programmation et dans la playlist d'antenne : « 🎙 voix 0:12 à 1:30 · −12 dB » sous la ligne hote, le detail en infobulle.
/// </summary>
public static class VoiceOverlayText
{
    /// <summary>Badge sous la ligne : duree de la voix, ou elle commence dans l'element, baisse.</summary>
    public static string Badge(VoiceOverlayDto o) => "🎙 " + Short(o);

    /// <summary>« voix 0:12 à 1:30 · −12 dB » : le badge sans pictogramme (le poste Avalonia dessine l'icone du micro a cote).</summary>
    public static string Short(VoiceOverlayDto o) => $"voix {TimeText.Duration(o.VoiceMs)} à {TimeText.Duration(o.OffsetMs)} · {Duck(o.DuckDb)}";

    /// <summary>« −12 dB » ; « sans baisse » a 0 dB.</summary>
    public static string Duck(double db) => db > -0.05 ? "sans baisse" : TimeText.Minus + Math.Abs(db).ToString("0", CultureInfo.InvariantCulture) + " dB";

    /// <summary>Infobulle : le voice track, ou il commence et finit, la baisse et ses temps, le gain ; le debordement sur le suivant s'il y en a un.</summary>
    public static string Detail(VoiceOverlayDto o, int hostAirMs)
    {
        var fr = CultureInfo.GetCultureInfo("fr-FR");
        string gain = Math.Abs(o.GainDb) < 0.05 ? "0 dB" : (o.GainDb > 0 ? "+" : TimeText.Minus) + Math.Abs(o.GainDb).ToString("0.#", fr) + " dB";
        string text = $"{o.Title} : de {TimeText.Precise(o.OffsetMs)} à {TimeText.Precise(o.OffsetMs + o.VoiceMs)} dans l'élément · élément baissé de {Duck(o.DuckDb)} "
            + $"(descente {TimeText.Seconds(o.DuckDownMs)}, remontée {TimeText.Seconds(o.DuckUpMs)}) · gain de la voix {gain}";
        int overflow = o.OffsetMs + o.VoiceMs - hostAirMs;
        if (hostAirMs > 0 && overflow > 0) text += $" · la voix dépasse la fin de l'élément de {TimeText.Seconds(overflow)} : elle continue seule sur le suivant, qui n'est pas baissé";
        return text;
    }

    /// <summary>Puce d'une ligne voice track : « dessous −12 dB » (ce qui joue sous la voix baisse).</summary>
    public static string DuckChip(VoiceDuckDto d) => "dessous " + Duck(d.DuckDb);

    public static string DuckChipDetail(VoiceDuckDto d)
        => $"Ce qui joue sous la voix baisse de {Duck(d.DuckDb)} : la fin du précédent descend en {TimeText.Seconds(d.DownMs)} avant la voix, le suivant lancé dessous remonte en {TimeText.Seconds(d.UpMs)} après elle.";
}
