namespace Radio.Contracts;

/// <summary>Forme d'onde compacte : un pic 0..255 par colonne de MsPerColumn ms.</summary>
public sealed record WaveformDto(int DurationMs, int MsPerColumn, byte[] Peaks);

/// <summary>
/// Marqueurs manuels d'un element, tels que saisis dans l'editeur de cue. null = pas de surcharge (valeur automatique).
/// Millisecondes depuis le debut du fichier.
/// <para>
/// Contrat 1.37 (complement ADR-0009 du 2026-12-01) : <see cref="NoIntro"/>, <see cref="NoOutro"/> et <see cref="NoSegue"/> disent
/// « aucun » pour la fin d'intro, le debut d'outro et l'enchainement : le marqueur effectif est absent, meme quand l'analyse en propose un. Une valeur
/// manuelle du meme marqueur l'emporte (le drapeau est alors efface). Cue-in et cue-out n'ont jamais « aucun ». En lecture (serveur 1.37 et plus) :
/// toujours vrai ou faux ; null = serveur plus ancien. En ecriture : null = inchange (un poste plus ancien ne les envoie pas et ne les efface donc
/// pas), vrai = aucun, faux = de nouveau automatique (ou la valeur manuelle donnee).
/// </para>
/// </summary>
public sealed record ManualCuesDto(
    int? CueInMs,
    int? CueOutMs,
    int? IntroEndMs,
    int? OutroStartMs,
    int? SegueMs,
    int? FadeInMs,
    int? FadeOutMs,
    double? GainOverrideDb,
    // Contrat 1.1 : marqueurs etendus.
    int? Intro2Ms = null,
    int? Intro3Ms = null,
    int? HookInMs = null,
    int? HookFadeMs = null,
    int? HookOutMs = null,
    int? LoopInMs = null,
    int? LoopOutMs = null,
    int? AnchorMs = null,
    // Contrat 1.37 : marqueur « aucun » (voir CueNoneRules).
    bool? NoIntro = null,
    bool? NoOutro = null,
    bool? NoSegue = null)
{
    public static readonly ManualCuesDto Empty = new(null, null, null, null, null, null, null, null);
}

/// <summary>
/// Marqueur « aucun » (contrat 1.37, complement ADR-0009 du 2026-12-01) : la fin d'intro, le debut d'outro et l'enchainement peuvent etre
/// supprimes pour de bon, au lieu de revenir a la valeur de l'analyse. Le marqueur effectif est alors null, comme pour un titre ou l'analyse n'a rien
/// trouve : le moteur, le generateur et les voix le lisent deja ainsi (enchainement absent = le suivant part a la fin, sans fondu).
/// </summary>
public static class CueNoneRules
{
    /// <summary>Premier contrat mineur qui enregistre « aucun » : en dessous, le poste n'offre pas « Supprimer » (le serveur ignorerait le drapeau).</summary>
    public const int FirstContractMinor = 37;

    public const string TooOld = "Ce serveur est trop ancien pour supprimer un marqueur (contrat 1.37 requis) : « Revenir à l'automatique » reste possible. Mettez le serveur à jour.";

    /// <summary>Marqueur effectif : la valeur manuelle, sinon rien si « aucun », sinon l'automatique.</summary>
    public static int? Resolve(int? manual, bool? none, int? auto) => manual ?? (none == true ? null : auto);

    /// <summary>
    /// Drapeau a enregistrer : une valeur manuelle l'efface ; null (poste plus ancien) garde l'etat enregistre <paramref name="stored"/>.
    /// </summary>
    public static bool Merge(int? manual, bool? requested, bool stored) => manual is null && (requested ?? stored);
}

/// <summary>Tout ce que l'editeur de cue a besoin de savoir sur un element.</summary>
public sealed record MediaCueDto(
    long MediaItemId,
    string Title,
    string Artist,
    string FilePath,
    int DurationMs,
    CuePointsDto Auto,
    ManualCuesDto Manual,
    CuePointsDto Effective,
    double? LoudnessLufs,
    double? ReplayGainDb,
    WaveformDto? Waveform);

/// <summary>Regles de coherence des marqueurs, partagees par le serveur (validation) et le client (editeur).</summary>
public static class CueRules
{
    public const int MinFadeMs = 0;
    public const int MaxFadeMs = 30_000;

    /// <summary>Verifie l'ordre cue-in ≤ intro ≤ outro/segue ≤ cue-out et les bornes. Retourne les messages d'erreur (vide si valide).</summary>
    public static IReadOnlyList<string> Validate(CuePointsDto c, int durationMs)
    {
        var errors = new List<string>();
        int cueIn = c.CueInMs;
        int cueOut = c.CueOutMs ?? durationMs;
        if (cueIn < 0) errors.Add("Le cue-in ne peut pas etre negatif.");
        if (durationMs > 0 && cueOut > durationMs + 1) errors.Add("Le cue-out depasse la fin du fichier.");
        if (cueOut <= cueIn) errors.Add("Le cue-out doit etre apres le cue-in.");
        if (c.IntroEndMs is { } intro && (intro < cueIn || intro > cueOut)) errors.Add("La fin d'intro doit etre entre le cue-in et le cue-out.");
        if (c.SegueMs is { } segue && (segue < cueIn || segue > cueOut)) errors.Add("Le point de segue doit etre entre le cue-in et le cue-out.");
        if (c.OutroStartMs is { } outro && (outro < cueIn || outro > cueOut)) errors.Add("Le debut d'outro doit etre entre le cue-in et le cue-out.");
        if (c.IntroEndMs is { } i2 && c.SegueMs is { } s2 && i2 > s2) errors.Add("La fin d'intro doit preceder le segue.");
        if (c.FadeInMs is { } fi && (fi < MinFadeMs || fi > MaxFadeMs)) errors.Add("Le fondu d'entree doit etre entre 0 et 30 s.");
        if (c.FadeOutMs is { } fo && (fo < MinFadeMs || fo > MaxFadeMs)) errors.Add("Le fondu de sortie doit etre entre 0 et 30 s.");
        if (c.GainDb is < -30f or > 20f) errors.Add("Le gain doit etre entre -30 et +20 dB.");

        // Contrat 1.1 : marqueurs etendus.
        int introEnd = c.IntroEndMs ?? cueIn;
        if (c.Intro2Ms is { } i2m && (i2m < introEnd || i2m > cueOut)) errors.Add("Intro 2 doit suivre la fin d'intro et preceder le cue-out.");
        if (c.Intro3Ms is { } i3m && (i3m < (c.Intro2Ms ?? introEnd) || i3m > cueOut)) errors.Add("Intro 3 doit suivre Intro 2 et preceder le cue-out.");
        if (c.HookInMs is { } hi && (hi < cueIn || hi > cueOut)) errors.Add("Le debut du hook doit etre entre le cue-in et le cue-out.");
        if (c.HookOutMs is { } ho && (ho <= (c.HookInMs ?? cueIn) || ho > cueOut)) errors.Add("La fin du hook doit suivre son debut et preceder le cue-out.");
        if (c.HookFadeMs is { } hf && (hf < MinFadeMs || hf > MaxFadeMs)) errors.Add("Le fondu du hook doit etre entre 0 et 30 s.");
        if (c.HookInMs is null != c.HookOutMs is null) errors.Add("Le hook demande un debut et une fin.");
        if (c.LoopInMs is { } li && (li < cueIn || li > cueOut)) errors.Add("Le debut de boucle doit etre entre le cue-in et le cue-out.");
        if (c.LoopOutMs is { } lo && (lo <= (c.LoopInMs ?? cueIn) + 100 || lo > cueOut)) errors.Add("La fin de boucle doit suivre son debut d'au moins 100 ms et preceder le cue-out.");
        if (c.LoopInMs is null != c.LoopOutMs is null) errors.Add("La boucle demande un debut et une fin.");
        if (c.AnchorMs is { } an && (an < cueIn || an > cueOut)) errors.Add("L'ancre doit etre entre le cue-in et le cue-out.");
        return errors;
    }

    /// <summary>Marqueurs effectifs = manuel, sinon automatique ; intro, outro et enchainement « aucun » (contrat 1.37) : absents.</summary>
    public static CuePointsDto Effective(CuePointsDto auto, ManualCuesDto manual, int durationMs) => new(
        manual.CueInMs ?? auto.CueInMs,
        manual.CueOutMs ?? auto.CueOutMs ?? (durationMs > 0 ? durationMs : null),
        CueNoneRules.Resolve(manual.IntroEndMs, manual.NoIntro, auto.IntroEndMs),
        CueNoneRules.Resolve(manual.OutroStartMs, manual.NoOutro, auto.OutroStartMs),
        CueNoneRules.Resolve(manual.SegueMs, manual.NoSegue, auto.SegueMs),
        manual.FadeInMs ?? auto.FadeInMs,
        manual.FadeOutMs ?? auto.FadeOutMs,
        (float)(manual.GainOverrideDb ?? auto.GainDb),
        manual.Intro2Ms ?? auto.Intro2Ms,
        manual.Intro3Ms ?? auto.Intro3Ms,
        manual.HookInMs ?? auto.HookInMs,
        manual.HookFadeMs ?? auto.HookFadeMs,
        manual.HookOutMs ?? auto.HookOutMs,
        manual.LoopInMs ?? auto.LoopInMs,
        manual.LoopOutMs ?? auto.LoopOutMs,
        manual.AnchorMs ?? auto.AnchorMs);

    /// <summary>Points de parole de l'intro, tries, relatifs au cue-in (pour le compte a rebours du deck).</summary>
    public static int[] IntroPointsFromCueIn(CuePointsDto c)
        => new[] { c.IntroEndMs, c.Intro2Ms, c.Intro3Ms }.Where(v => v is { } x && x > c.CueInMs).Select(v => v!.Value - c.CueInMs).Distinct().OrderBy(v => v).ToArray();

    /// <summary>Avance a appliquer a une heure fixe : l'ancre (sinon le cue-in) tombe sur l'heure.</summary>
    public static int AnchorOffsetMs(CuePointsDto c) => c.AnchorMs is { } a && a > c.CueInMs ? a - c.CueInMs : 0;
}

/// <summary>Extrait « hook » d'un element (contrat 1.1) : pour les teasers et les jingles de programmation.</summary>
public sealed record HookDto(long MediaItemId, int HookInMs, int HookOutMs, int HookFadeMs, bool IsManual)
{
    public int LengthMs => HookOutMs - HookInMs;
}
