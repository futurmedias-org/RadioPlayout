using System.Globalization;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Module unique des formats de temps et du libelle d'un element (regles T2 et T7 de docs/ux/PRINCIPES.md, socle de la refonte
/// 2026-10). Toute valeur de temps ou tout nom d'element ecrit a l'ecran passe par ici : une seule ecriture pour la meme chose,
/// dans toutes les fenetres. Sans dependance a un framework d'interface, independant de la langue de la machine.
/// <list type="bullet">
/// <item>Heure du jour : <see cref="TimeOfDay(DateTime)"/> « 13:21:00 » (<see cref="HourMinute(DateTime)"/> « 13:21 » pour une heure de grille).</item>
/// <item>Duree : <see cref="Duration(TimeSpan)"/> « 3:14 », « 0:07 », « 1:02:50 » ; jamais « 03:14 ».</item>
/// <item>Ecart signe : <see cref="Signed(TimeSpan)"/> « +0:12 », « −1:30 » (vrai signe moins).</item>
/// <item>Reste : <see cref="Remaining(TimeSpan, bool)"/> « −3:03 », dixiemes seulement sous 10 s : « −7.9 ».</item>
/// <item>Compte a rebours a la seconde superieure (intro) : <see cref="Countdown(TimeSpan)"/> « 0:07 ».</item>
/// <item>Precision (cue et mix seulement) : <see cref="Precise(TimeSpan, int)"/> « 3:01.0 ».</item>
/// <item>Unites ecrites : <see cref="Seconds(TimeSpan, int)"/> « 2,8 s », <see cref="Milliseconds(int)"/> « 120 ms »,
/// <see cref="Minutes(TimeSpan)"/> « 34 min », <see cref="Words(TimeSpan)"/> « 1 h 05 min ».</item>
/// <item>Element : <see cref="ItemLabel(string?, string?)"/> « Artiste — Titre », ou « Titre » seul (jamais de tiret orphelin).</item>
/// </list>
/// Conventions : les chiffres d'horloge s'ecrivent avec deux-points et point decimal (« 3:01.0 », comme sur une console) ; les quantites
/// en unites avec la virgule francaise (« 2,8 s »). Les durees et restes sont tronques a l'unite affichee (une duree de 3:14,9 s'ecrit
/// « 3:14 », comme mAirList) ; le compte a rebours d'intro arrondit a la seconde superieure (« 0:01 » tant qu'il reste du temps).
/// </summary>
public static class TimeText
{
    /// <summary>Vrai signe moins (U+2212), de la largeur d'un chiffre en police mono : « −3:03 ».</summary>
    public const string Minus = "−";

    /// <summary>Tiret cadratin entoure d'espaces entre l'artiste et le titre : « Artiste — Titre ».</summary>
    public const string ItemSeparator = " — ";

    /// <summary>Libelle d'un element sans artiste ni titre.</summary>
    public const string Untitled = "Sans titre";

    private static readonly CultureInfo Fr = CultureInfo.GetCultureInfo("fr-FR");
    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    // ------------------------------------------------------------------ heure du jour

    /// <summary>Heure du jour « 13:21:00 » (24 h, secondes comprises).</summary>
    public static string TimeOfDay(DateTime time) => time.ToString("HH:mm:ss", Inv);

    /// <summary>Heure du jour « 13:21:00 ».</summary>
    public static string TimeOfDay(DateTimeOffset time) => time.ToString("HH:mm:ss", Inv);

    /// <summary>Heure du jour depuis minuit « 13:21:00 » (au-dela de 24 h, l'heure repart de 00).</summary>
    public static string TimeOfDay(TimeSpan sinceMidnight)
    {
        long s = (long)Math.Floor(sinceMidnight.TotalSeconds);
        s = ((s % 86_400) + 86_400) % 86_400;
        return $"{s / 3600:00}:{s / 60 % 60:00}:{s % 60:00}";
    }

    /// <summary>Heure et minute « 16:00 » : une heure de log, de grille, un top.</summary>
    public static string HourMinute(DateTime time) => time.ToString("HH:mm", Inv);

    /// <summary>Jour court « jeu. 01/10 » (liste de journees, historique).</summary>
    public static string Day(DateTime date) => date.ToString("ddd dd/MM", Fr);

    /// <summary>Jour et heure « jeu. 01/10/2026 13:21:00 » (historique de diffusion : l'heure de passage n'est jamais coupee de la date).</summary>
    public static string DayAndTime(DateTime time) => time.ToString("ddd dd/MM/yyyy", Fr) + " " + TimeOfDay(time);

    // ------------------------------------------------------------------ durees

    /// <summary>Duree « 3:14 », « 0:07 », « 1:02:50 » : minutes sans zero de tete, heures au-dela de 60 min, tronquee a la seconde. Negative : « −3:14 ».</summary>
    public static string Duration(TimeSpan duration)
    {
        string sign = duration < TimeSpan.Zero ? Minus : "";
        return sign + Clock(WholeSeconds(duration));
    }

    /// <summary>Duree en millisecondes, voir <see cref="Duration(TimeSpan)"/>.</summary>
    public static string Duration(long milliseconds) => Duration(TimeSpan.FromMilliseconds(milliseconds));

    /// <summary>Duree estimee « ≈ 3:10 » (moyenne d'une categorie, duree par defaut).</summary>
    public static string Approx(TimeSpan duration) => "≈ " + Duration(duration);

    /// <summary>Ecart signe « +0:12 », « −1:30 », « +0:00 » : decalage, trou ou debordement, toujours avec son signe.</summary>
    public static string Signed(TimeSpan delta) => (delta < TimeSpan.Zero ? Minus : "+") + Clock(WholeSeconds(delta));

    /// <summary>Ecart signe en millisecondes, voir <see cref="Signed(TimeSpan)"/>.</summary>
    public static string Signed(long milliseconds) => Signed(TimeSpan.FromMilliseconds(milliseconds));

    /// <summary>
    /// Reste d'un element a l'antenne : « −3:03 » ; sous 10 s, secondes et dixiemes « −7.9 » (jamais « −0:07.9 »). Un reste negatif vaut
    /// zero (« −0.0 »). Sans signe (<paramref name="withSign"/> faux) : « 3:03 », « 7.9 ».
    /// </summary>
    public static string Remaining(TimeSpan remaining, bool withSign = true)
    {
        if (remaining < TimeSpan.Zero) remaining = TimeSpan.Zero;
        string sign = withSign ? Minus : "";
        if (Math.Round(remaining.TotalMilliseconds, 3) < 10_000)
        {
            long tenths = (long)Math.Floor(Math.Round(remaining.TotalMilliseconds, 3) / 100.0);
            return $"{sign}{tenths / 10}.{tenths % 10}";
        }
        return sign + Clock(WholeSeconds(remaining));
    }

    /// <summary>Compte a rebours a la seconde superieure « 0:07 » (intro : « 0:01 » tant qu'il reste du temps, « 0:00 » a la fin).</summary>
    public static string Countdown(TimeSpan remaining)
    {
        if (remaining < TimeSpan.Zero) remaining = TimeSpan.Zero;
        return Clock((long)Math.Ceiling(Math.Round(remaining.TotalMilliseconds, 3) / 1000.0));
    }

    /// <summary>
    /// Temps precis, reserve au cue et au mix : « 3:01.0 », « 0:00.5 », « 1:02:03.4 » (<paramref name="decimals"/> = 1 a 3 : « 2:35.120 »).
    /// Tronque a la decimale affichee ; negatif : « −0:02.7 ».
    /// </summary>
    public static string Precise(TimeSpan time, int decimals = 1)
    {
        decimals = Math.Clamp(decimals, 1, 3);
        string sign = time < TimeSpan.Zero ? Minus : "";
        long unit = decimals switch { 1 => 100, 2 => 10, _ => 1 };
        long ticks = (long)Math.Floor(Math.Abs(Math.Round(time.TotalMilliseconds, 3)) / unit);
        long perSecond = 1000 / unit;
        long seconds = ticks / perSecond, fraction = ticks % perSecond;
        return $"{sign}{Clock(seconds)}.{fraction.ToString(new string('0', decimals), Inv)}";
    }

    /// <summary>Temps precis en millisecondes, voir <see cref="Precise(TimeSpan, int)"/>.</summary>
    public static string Precise(long milliseconds, int decimals = 1) => Precise(TimeSpan.FromMilliseconds(milliseconds), decimals);

    // ------------------------------------------------------------------ unites ecrites

    /// <summary>Secondes avec l'unite : « 3 s », « 2,8 s », « 0,25 s » (<paramref name="decimals"/> au plus, zeros finaux retires).</summary>
    public static string Seconds(TimeSpan time, int decimals = 1)
    {
        decimals = Math.Clamp(decimals, 0, 3);
        double s = Math.Round(time.TotalSeconds, decimals, MidpointRounding.AwayFromZero);
        string format = decimals == 0 ? "0" : "0." + new string('#', decimals);
        return (s < 0 ? Minus : "") + Math.Abs(s).ToString(format, Fr) + " s";
    }

    /// <summary>Secondes avec l'unite depuis des millisecondes : 3000 → « 3 s », 2800 → « 2,8 s ».</summary>
    public static string Seconds(long milliseconds, int decimals = 1) => Seconds(TimeSpan.FromMilliseconds(milliseconds), decimals);

    /// <summary>Millisecondes avec l'unite « 120 ms » (reglage fin seulement ; au-dela d'une seconde, preferer <see cref="Seconds(long, int)"/>).</summary>
    public static string Milliseconds(int milliseconds) => (milliseconds < 0 ? Minus : "") + Math.Abs((long)milliseconds).ToString("0", Inv) + " ms";

    /// <summary>Minutes entieres avec l'unite « 34 min » (separations, fenetres de tirage) ; tronque a la minute.</summary>
    public static string Minutes(TimeSpan time) => (time < TimeSpan.Zero ? Minus : "") + ((long)Math.Floor(time.Duration().TotalMinutes)).ToString("0", Inv) + " min";

    /// <summary>
    /// Duree en toutes lettres pour une phrase ou un total : « 12 s », « 4 min 05 s », « 1 h 05 min », « 612 h 04 min ». Tronquee.
    /// </summary>
    public static string Words(TimeSpan time)
    {
        string sign = time < TimeSpan.Zero ? Minus : "";
        long s = WholeSeconds(time);
        if (s >= 3600) return $"{sign}{(s / 3600).ToString("0", Inv)} h {s / 60 % 60:00} min";
        if (s >= 60) return $"{sign}{s / 60} min {s % 60:00} s";
        return $"{sign}{s} s";
    }

    // ------------------------------------------------------------------ element

    /// <summary>
    /// Nom d'un element, partout le meme : « Artiste — Titre » ; « Titre » seul sans artiste (jingle, spot) ; « Artiste » seul sans titre ;
    /// « Sans titre » sans l'un ni l'autre. Les espaces en trop sont retires ; jamais de tiret orphelin (« – Titre »).
    /// </summary>
    public static string ItemLabel(string? artist, string? title)
    {
        string a = Clean(artist), t = Clean(title);
        if (a.Length > 0 && t.Length > 0) return a + ItemSeparator + t;
        if (t.Length > 0) return t;
        return a.Length > 0 ? a : Untitled;
    }

    /// <summary>Nom d'un element entre guillemets francais, pour une phrase ou une confirmation : « « Artiste — Titre » ».</summary>
    public static string ItemQuoted(string? artist, string? title) => "« " + ItemLabel(artist, title) + " »";

    // ------------------------------------------------------------------ interne

    /// <summary>Secondes entieres d'une duree (valeur absolue, tronquee ; une erreur d'arrondi d'une milliseconde ne fait pas perdre une seconde).</summary>
    private static long WholeSeconds(TimeSpan t) => (long)Math.Floor(Math.Round(Math.Abs(t.TotalMilliseconds), 3) / 1000.0);

    /// <summary>« m:ss » ou « h:mm:ss » pour un nombre de secondes positif.</summary>
    private static string Clock(long seconds)
        => seconds >= 3600 ? $"{seconds / 3600}:{seconds / 60 % 60:00}:{seconds % 60:00}" : $"{seconds / 60}:{seconds % 60:00}";

    private static string Clean(string? s) => string.IsNullOrWhiteSpace(s) ? "" : string.Join(' ', s.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries));
}
