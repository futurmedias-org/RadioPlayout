using Radio.Contracts;

namespace Radio.Automation;

/// <summary>
/// Duree d'antenne effective (complement ADR-0011 du 2026-09-29) : une seule verite pour le generateur de log, la projection des
/// heures, le backtiming, le bouche-trou, l'affichage du poste et le moteur. Le temps d'antenne d'une ligne est l'ecart entre son
/// depart et celui de la ligne suivante, tel que le moteur l'enchaine :
///  - le suivant part au segue de la ligne, sinon a son cue-out ; jamais de point de mix par defaut (sans segue, rien ne chevauche,
///    le suivant part a la fin) ; le fondu de sortie commence au segue et ne decale rien ;
///  - une ligne « Commande » ne prend pas l'antenne (0 ms) : ce qui la suit part au segue de la ligne jouable precedente ;
///  - un suivant a heure fixe part a son heure (depart d'ancre compris) : la ligne est coupee, ou un trou reste avant lui ;
///  - un suivant a heure souple part au segue de la ligne, mais jamais avant son heure (le moteur le lance a son heure meme si la
///    ligne joue encore sa fin apres le segue).
/// Le moteur pose ce point de depart dans le player (enchainement a l'echantillon) ; si le suivant n'etait pas pret au segue, il part
/// des qu'il l'est, sans attendre la fin de la ligne.
/// </summary>
public static class AirTime
{
    /// <summary>Point de depart du suivant, en ms de fichier : segue, sinon cue-out (sinon fin du fichier), borne au [cue-in, cue-out].</summary>
    public static int NextStartMs(CuePointsDto cues, int durationMs)
    {
        int cueOut = cues.CueOutMs ?? durationMs;
        return Math.Clamp(cues.SegueMs ?? cueOut, cues.CueInMs, Math.Max(cues.CueInMs, cueOut));
    }

    /// <summary>Temps d'antenne d'une ligne enchainee (ms) : du cue-in au depart du suivant ; 0 pour une ligne « Commande ».</summary>
    public static int LineMs(ItemKind kind, string? filePath, CuePointsDto cues, int durationMs)
        => IsCommand(kind, filePath) ? 0 : Math.Max(0, NextStartMs(cues, durationMs) - cues.CueInMs);

    /// <summary>Ligne « Commande » (ADR-0030) : jamais a l'antenne, 0 ms.</summary>
    public static bool IsCommand(ItemKind kind, string? filePath)
        => kind == ItemKind.Command || (filePath?.StartsWith(PlaylistEntry.CommandScheme, StringComparison.Ordinal) ?? false);

    /// <summary>
    /// Depart du suivant (ms depuis une origine commune, le debut de l'heure pour le generateur) : ligne partie a <paramref name="lineStartMs"/>,
    /// de temps d'antenne <paramref name="lineMs"/> ; suivant enchaine, a heure fixe ou a heure souple (<paramref name="nextAtMs"/> : son
    /// heure, depart d'ancre compris pour une heure fixe).
    /// </summary>
    public static long NextStartAt(long lineStartMs, long lineMs, EntryTiming nextTiming, long? nextAtMs) => nextTiming switch
    {
        EntryTiming.Hard when nextAtMs is { } h => h,
        EntryTiming.Soft when nextAtMs is { } s => Math.Max(lineStartMs + lineMs, s),
        _ => lineStartMs + lineMs,
    };

    /// <summary>Meme regle en temps UTC (backtiming, poste).</summary>
    public static DateTime NextStartAt(DateTime lineStartUtc, TimeSpan line, EntryTiming nextTiming, DateTime? nextAtUtc) => nextTiming switch
    {
        EntryTiming.Hard when nextAtUtc is { } h => h,
        EntryTiming.Soft when nextAtUtc is { } s => lineStartUtc + line > s ? lineStartUtc + line : s,
        _ => lineStartUtc + line,
    };

    /// <summary>
    /// Temps d'antenne effectif d'une ligne suivie de <paramref name="next"/> : instant de depart du suivant moins depart de la ligne.
    /// Sans suivant (fin de liste) : son temps d'antenne enchaine. Une ligne « Commande » suivante ne compte pas : c'est la ligne
    /// jouable d'apres qui part, a la meme regle (l'appelant la passe en <paramref name="next"/>).
    /// </summary>
    public static TimeSpan Effective(PlaylistEntry line, DateTime lineStartUtc, PlaylistEntry? next)
    {
        var own = line.AirLength;
        if (next is null) return own;
        var at = NextStartAt(lineStartUtc, own, next.Timing, next.Timing == EntryTiming.Hard ? next.HardStartUtc : next.FixedTimeUtc);
        return at - lineStartUtc;
    }
}
