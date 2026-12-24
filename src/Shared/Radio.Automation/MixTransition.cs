using Radio.Contracts;

namespace Radio.Automation;

/// <summary>
/// Transition entre deux elements consecutifs (editeur de mix) : ce qui se regle sur la ligne, pas sur le titre.
/// Toutes les valeurs sont en millisecondes de fichier. Le suivant demarre a PrevSegueMs du precedent ; le precedent
/// s'eteint en PrevFadeOutMs a partir de ce point (ou coupe net a son cue-out si aucun fondu) ; le suivant entre a
/// NextCueInMs avec un fondu d'entree NextFadeInMs. Immuable : chaque reglage rend une nouvelle transition bornee.
/// </summary>
public sealed record MixTransition(
    int PrevCueInMs,
    int PrevCueOutMs,
    int PrevSegueMs,
    int PrevFadeOutMs,
    int PrevDurationMs,
    int NextCueInMs,
    int? NextCueOutMs,
    int NextFadeInMs,
    int NextDurationMs)
{
    public const int MinFadeMs = 0;
    public const int MaxFadeMs = 30_000;

    /// <summary>Transition telle que l'automation la jouera avec les marqueurs actuels des deux lignes.</summary>
    public static MixTransition From(CuePointsDto prev, int prevDurationMs, int prevFadeOutMs, CuePointsDto next, int nextDurationMs)
    {
        int cueOut = prev.CueOutMs ?? prevDurationMs;
        int segue = AirTime.NextStartMs(prev, prevDurationMs); // le point de depart que le moteur utilisera
        return new MixTransition(prev.CueInMs, cueOut, segue, Math.Clamp(prev.FadeOutMs ?? prevFadeOutMs, MinFadeMs, MaxFadeMs), prevDurationMs,
            next.CueInMs, next.CueOutMs, Math.Clamp(next.FadeInMs ?? 0, MinFadeMs, MaxFadeMs), nextDurationMs);
    }

    /// <summary>Duree pendant laquelle les deux elements se chevauchent a l'antenne (0 = enchainement sec).</summary>
    public int OverlapMs => Math.Max(0, PrevCueOutMs - PrevSegueMs);
    /// <summary>Temps d'antenne du precedent jusqu'au depart du suivant.</summary>
    public int PrevAirLengthMs => Math.Max(0, PrevSegueMs - PrevCueInMs);
    /// <summary>Le fondu de sortie s'arrete de lui-meme avant le cue-out ? (sinon la coupure au cue-out est nette)</summary>
    public bool FadeEndsBeforeCueOut => PrevFadeOutMs > 0 && PrevSegueMs + PrevFadeOutMs < PrevCueOutMs;

    public MixTransition WithSegue(int ms) => this with { PrevSegueMs = Math.Clamp(ms, PrevCueInMs, PrevCueOutMs) };
    /// <summary>Deplace le cue-out du precedent ; le segue ne peut pas le depasser.</summary>
    public MixTransition WithPrevCueOut(int ms)
    {
        int cueOut = Math.Clamp(ms, PrevCueInMs + 10, Math.Max(PrevCueInMs + 10, PrevDurationMs));
        return this with { PrevCueOutMs = cueOut, PrevSegueMs = Math.Min(PrevSegueMs, cueOut) };
    }
    public MixTransition WithPrevFadeOut(int ms) => this with { PrevFadeOutMs = Math.Clamp(ms, MinFadeMs, MaxFadeMs) };
    /// <summary>Fin du fondu de sortie exprimee en position fichier du precedent (poignee sur la forme d'onde).</summary>
    public MixTransition WithPrevFadeEnd(int ms) => WithPrevFadeOut(ms - PrevSegueMs);
    public MixTransition WithNextCueIn(int ms) => this with { NextCueInMs = Math.Clamp(ms, 0, Math.Max(0, (NextCueOutMs ?? NextDurationMs) - 10)) };
    public MixTransition WithNextFadeIn(int ms) => this with { NextFadeInMs = Math.Clamp(ms, MinFadeMs, MaxFadeMs) };
    /// <summary>Fin du fondu d'entree en position fichier du suivant.</summary>
    public MixTransition WithNextFadeEnd(int ms) => WithNextFadeIn(ms - NextCueInMs);
    /// <summary>Decale le depart du suivant de delta ms (positif = plus tard) sans toucher aux autres reglages.</summary>
    public MixTransition Shift(int deltaMs) => WithSegue(PrevSegueMs + deltaMs);

    /// <summary>Marqueurs revises du precedent (les autres marqueurs sont conserves).</summary>
    public CuePointsDto ApplyToPrevious(CuePointsDto prev) => prev with
    {
        CueOutMs = PrevCueOutMs,
        SegueMs = PrevSegueMs,
        FadeOutMs = PrevFadeOutMs,
        IntroEndMs = prev.IntroEndMs is { } ie && ie > PrevSegueMs ? PrevSegueMs : prev.IntroEndMs,
        OutroStartMs = prev.OutroStartMs is { } os && os > PrevCueOutMs ? PrevCueOutMs : prev.OutroStartMs
    };
    /// <summary>Marqueurs revises du suivant.</summary>
    public CuePointsDto ApplyToNext(CuePointsDto next) => next with
    {
        CueInMs = NextCueInMs,
        FadeInMs = NextFadeInMs > 0 ? NextFadeInMs : null,
        IntroEndMs = next.IntroEndMs is { } ie && ie < NextCueInMs ? NextCueInMs : next.IntroEndMs
    };

    /// <summary>Position de depart d'une pre-ecoute de la transition : leadMs avant le segue, jamais avant le cue-in.</summary>
    public int PreviewStartMs(int leadMs = 10_000) => Math.Max(PrevCueInMs, PrevSegueMs - leadMs);

    /// <summary>Texte lisible pour la regie : « chevauchement 4,2 s · fondu 3,0 s · suivant à 0,5 s ».</summary>
    public string Describe()
    {
        // Texte d'interface en francais : virgule decimale quelle que soit la langue de la machine (serveur Linux, CI en anglais).
        var fr = System.Globalization.CultureInfo.GetCultureInfo("fr-FR");
        string S(int ms) => (ms / 1000.0).ToString("0.0", fr);
        string overlap = OverlapMs > 0 ? $"chevauchement {S(OverlapMs)} s" : "enchaînement sec";
        string fade = PrevFadeOutMs > 0 ? $"fondu sortie {S(PrevFadeOutMs)} s" : "sans fondu de sortie";
        string fadeIn = NextFadeInMs > 0 ? $"fondu entrée {S(NextFadeInMs)} s" : "entrée sèche";
        return $"{overlap} · {fade} · {fadeIn}";
    }

    public IReadOnlyList<string> Validate()
    {
        var errors = new List<string>();
        if (PrevSegueMs < PrevCueInMs || PrevSegueMs > PrevCueOutMs) errors.Add("Le départ du suivant doit être entre le cue-in et le cue-out du précédent.");
        if (PrevCueOutMs > PrevDurationMs && PrevDurationMs > 0) errors.Add("Le cue-out du précédent dépasse le fichier.");
        if (NextCueInMs < 0 || (NextCueOutMs is { } nco && NextCueInMs >= nco)) errors.Add("Le cue-in du suivant doit précéder son cue-out.");
        if (PrevFadeOutMs is < MinFadeMs or > MaxFadeMs || NextFadeInMs is < MinFadeMs or > MaxFadeMs) errors.Add("Les fondus doivent être entre 0 et 30 s.");
        return errors;
    }
}
