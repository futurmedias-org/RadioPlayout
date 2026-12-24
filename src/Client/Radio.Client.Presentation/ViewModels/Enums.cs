namespace Radio.Client.Presentation.ViewModels;

public enum PlayoutMode { Auto, Assist, Live }

public enum ItemType { Music, Jingle, Ad, News, Voicetrack, Bed, Hook, Stream, Command }

public enum ItemTiming { Normal, Hard, Soft }

public enum ItemStatus { Queued, Playing, Played, Missing }

public enum DeckState { Empty, Loading, Ready, Playing, Fading, Error }

/// <summary>Etat visuel d'une carte de deck (badge, barre de couleur, boutons) : l'etat moteur croise avec la pause.</summary>
public enum DeckVisualState { Empty, Loading, Ready, OnAir, Paused, Fading, Error }

/// <summary>
/// Libelles historiques des ViewModels. Depuis le socle de la refonte 2026-10, ils delegent au vocabulaire (<see cref="Services.Wording"/>)
/// et au module unique de formats (<see cref="TimeText"/>) : meme API, format unique (regles T1 et T2). Les lots migrent leurs appels
/// directs vers TimeText / Wording, qui disent ce qu'ils formatent (duree, ecart, reste…).
/// </summary>
public static class Labels
{
    /// <summary>Mode d'antenne : AUTO, ASSIST, LIVE (voir <see cref="Services.Wording.ModeName"/>).</summary>
    public static string Mode(PlayoutMode m) => Services.Wording.ModeName(m);

    /// <summary>Code court de la pastille de type : MUS, JIN, PUB, INFO, VT, TAPIS… (voir <see cref="Services.Wording.TypeCode"/>).</summary>
    public static string Type(ItemType t) => Services.Wording.TypeCode(t);

    public static string Timing(ItemTiming t) => t switch
    {
        ItemTiming.Hard => "H",
        ItemTiming.Soft => "S",
        _ => "",
    };

    /// <summary>Duree « 3:05 », « 1:05:09 » (<see cref="TimeText.Duration(TimeSpan)"/>) ; avec <paramref name="signed"/>, ecart « +0:12 », « −1:30 » (<see cref="TimeText.Signed(TimeSpan)"/>).</summary>
    public static string Clock(TimeSpan t, bool signed = false) => signed ? TimeText.Signed(t) : TimeText.Duration(t);

    /// <summary>Duree courte « 3:31 », « 0:07 », « 1:02:50 » (valeur absolue) : <see cref="TimeText.Duration(TimeSpan)"/>.</summary>
    public static string ShortClock(TimeSpan t) => TimeText.Duration(t.Duration());

    /// <summary>Reste sans signe : « 3:26 », dixiemes sous 10 s « 7.9 » (<see cref="TimeText.Remaining(TimeSpan, bool)"/>).</summary>
    public static string Countdown(TimeSpan t) => TimeText.Remaining(t, withSign: false);
}
