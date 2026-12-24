using Radio.Contracts;

namespace Radio.Automation.VoiceTracking;

/// <summary>
/// Construit le plan d'insertion d'un voice track a partir de l'enregistrement et de la chronologie mesuree pendant la
/// session : element VT pret pour la playlist (rognage des silences, segue = depart du suivant) et marqueurs revises du
/// precedent (segue avance a l'instant ou la voix devient audible). La prise peut se poser entre deux elements, apres un
/// precedent seul (pas de suivant : la voix s'arrete au STOP, le VT enchaine a sa fin) ou avant un suivant seul (pas de
/// precedent : rien n'est retouche, PreviousCues est null). <see cref="Revise"/> recale un plan existant (poignees de la
/// fenetre : depart de B dans la prise, position de A au debut de la voix) sans refaire le rognage.
/// Logique pure, sans E/S ; aucune exception pour des donnees incoherentes : tout est borne et signale par un avertissement.
/// </summary>
public static class VoiceTrackPlanner
{
    /// <summary>
    /// Fondu de sortie du VT lui-meme : aucun. Au segue, le moteur lance le suivant ET entame le fondu de l'element courant sur
    /// FadeOutMs ; un fondu non nul couperait la voix quelques centaines de ms apres le depart de B (fin du talk-over). Avec 0 la voix
    /// continue jusqu'a son cue-out ; le rognage garde 250 ms de silence en queue, il n'y a pas de clic a eviter.
    /// </summary>
    public const int VoiceTrackFadeOutMs = 0;
    /// <summary>Longueur maximale du titre genere.</summary>
    public const int MaxTitleLength = 120;
    /// <summary>En dessous, le suivant est considere lance "en meme temps" que la voix.</summary>
    public const int MinNextDelayMs = 300;
    /// <summary>Au-dela, la coupe du precedent est signalee.</summary>
    public const int PreviousCutWarningMs = 20_000;
    /// <summary>En dessous, l'enregistrement rogne est considere vide.</summary>
    public const int MinVoiceMs = 500;
    /// <summary>Au-dela, le silence de tete est signale (il est rogne quand meme).</summary>
    public const int LongLeadingSilenceMs = 5000;
    /// <summary>Marge sous le cue-out du precedent en deca de laquelle on considere que la voix coupe vraiment le titre.</summary>
    public const int PreviousCutToleranceMs = 500;

    public static VoiceTrackPlanResult Build(PlaylistEntry? previous, PlaylistEntry? next, RecordingResult recording, VoiceTrackTimeline timeline, VoiceTrackOptions options)
    {
        if (previous is null && next is null) throw new ArgumentException("Un voice track se pose sur au moins un élément (précédent ou suivant).", nameof(previous));
        ArgumentNullException.ThrowIfNull(recording);
        ArgumentNullException.ThrowIfNull(timeline);
        ArgumentNullException.ThrowIfNull(options);

        // --- Rognage des silences (tout est borne dans [0, duree] ; silences qui se recouvrent : tout le fichier est garde) ---
        int duration = Math.Max(0, recording.DurationMs);
        var (cueIn, cueOut, warnings) = Trim(recording, options);

        var voiceTrack = new PlaylistEntry
        {
            Kind = ItemKind.Voicetrack,
            Title = TitleFor(previous, next),
            Artist = "Voice track",
            FilePath = recording.FilePath,
            DurationMs = duration,
            Cues = new CuePointsDto(cueIn, cueOut, null, null, cueOut, null, VoiceTrackFadeOutMs, 0),
            Timing = EntryTiming.Normal,
            FadeOutMs = VoiceTrackFadeOutMs,
            Origin = EntryOrigin.Manual, // pose par l'animateur
        };
        return Place(voiceTrack, previous, next, timeline, options, warnings);
    }

    /// <summary>
    /// Recale un plan existant apres coup, sans toucher au rognage : nouveau depart du suivant dans la prise et/ou nouvelle position
    /// du precedent au debut de la voix (poignees et boutons ±0,1 s de la fenetre). Les avertissements de placement sont recalcules,
    /// les autres (rognage, session) sont conserves. Les valeurs hors bornes sont ramenees dans les bornes, comme dans <see cref="Build"/>.
    /// </summary>
    public static VoiceTrackPlanResult Revise(VoiceTrackPlanResult plan, PlaylistEntry? previous, PlaylistEntry? next, VoiceTrackTimeline timeline, VoiceTrackOptions options)
    {
        ArgumentNullException.ThrowIfNull(plan);
        ArgumentNullException.ThrowIfNull(timeline);
        ArgumentNullException.ThrowIfNull(options);
        if (previous is null && next is null) throw new ArgumentException("Un voice track se pose sur au moins un élément (précédent ou suivant).", nameof(previous));

        var stale = Placement(plan.VoiceTrack, previous, next, plan.Timeline, options).Warnings;
        var kept = new List<string>();
        foreach (var w in plan.Warnings)
        {
            if (!stale.Remove(w)) kept.Add(w);
        }
        return Place(plan.VoiceTrack, previous, next, timeline, options, kept);
    }

    /// <summary>Bornes (ms dans le fichier de la prise) du depart du suivant : du debut de la voix rognee a sa fin.</summary>
    public static (int Min, int Max) NextStartRange(VoiceTrackPlanResult plan)
    {
        ArgumentNullException.ThrowIfNull(plan);
        return (plan.VoiceTrack.CueInMs, Math.Max(plan.VoiceTrack.CueInMs, plan.VoiceTrack.CueOutMs));
    }

    /// <summary>
    /// Bornes de la position du precedent au debut de la prise pour que la voix reste posee sur lui : de son debut a son
    /// enchainement d'origine (moins le rognage de tete, la voix devenant audible cueIn ms apres le debut de la prise). null sans precedent.
    /// </summary>
    public static (int Min, int Max)? PreviousPositionRange(VoiceTrackPlanResult plan, PlaylistEntry? previous)
    {
        ArgumentNullException.ThrowIfNull(plan);
        if (previous is null) return null;
        int cueIn = plan.VoiceTrack.CueInMs;
        int max = previous.NextStartMs - cueIn;
        int min = Math.Min(max, previous.CueInMs - cueIn);
        return (min, max);
    }

    private static VoiceTrackPlanResult Place(PlaylistEntry voiceTrack, PlaylistEntry? previous, PlaylistEntry? next, VoiceTrackTimeline timeline, VoiceTrackOptions options, List<string> warnings)
    {
        var placement = Placement(voiceTrack, previous, next, timeline, options);
        warnings.AddRange(placement.Warnings);
        var placed = Copy(voiceTrack, voiceTrack.Cues with { SegueMs = placement.SegueMs });
        return new VoiceTrackPlanResult(placed, placement.PreviousCues, timeline, warnings);
    }

    /// <summary>Segue du VT, marqueurs revises du precedent et avertissements de placement pour une chronologie donnee.</summary>
    private static (int SegueMs, CuePointsDto? PreviousCues, List<string> Warnings) Placement(PlaylistEntry voiceTrack, PlaylistEntry? previous, PlaylistEntry? next, VoiceTrackTimeline timeline, VoiceTrackOptions options)
    {
        var warnings = new List<string>();
        int cueIn = voiceTrack.CueInMs;
        int cueOut = Math.Max(cueIn, voiceTrack.CueOutMs);

        // --- Segue du VT = instant ou le suivant demarre (a la fin de la voix s'il n'a pas ete lance ou s'il n'y en a pas) ---
        int segue = cueOut;
        if (next is not null && timeline.NextStartOffsetInRecordingMs is { } nextOffset)
        {
            segue = Math.Clamp(nextOffset, cueIn, cueOut);
            if (nextOffset < cueIn + MinNextDelayMs)
                warnings.Add($"« {next.Title} » a été lancé moins de {MinNextDelayMs} ms après le début de la voix : vous parlez dès l'intro.");
            if (next.IntroMs is { } intro && cueOut - segue > intro)
                warnings.Add($"La voix dépasse la fin d'intro de « {next.Title} » de {FormatSeconds(cueOut - segue - intro)} : le début du chant sera couvert.");
        }

        // --- Marqueurs revises du precedent (aucun sans precedent) ---
        CuePointsDto? previousCues = previous?.Cues;
        if (previous is not null && timeline.PreviousPositionAtRecordStartMs is { } startPos && startPos < previous.NextStartMs)
        {
            int currentSegue = previous.NextStartMs;
            // La voix devient audible a startPos + cueIn dans le precedent (le VT est rogne de cueIn).
            int newSegue = Math.Clamp((int)Math.Min((long)startPos + cueIn, int.MaxValue), previous.CueInMs, currentSegue);
            int? fadeOut = previous.Cues.FadeOutMs;
            if (newSegue < previous.CueOutMs - PreviousCutToleranceMs)
                fadeOut = Math.Max(0, options.PreviousFadeOutMs);
            // La voix a pu commencer pendant l'intro du precedent (element court) : la fin d'intro est ramenee au nouveau
            // segue pour que les marqueurs revises restent coherents (CueRules : la fin d'intro precede le segue).
            int? introEnd = previous.Cues.IntroEndMs is { } ie && ie > newSegue ? newSegue : previous.Cues.IntroEndMs;
            previousCues = previous.Cues with { SegueMs = newSegue, FadeOutMs = fadeOut, IntroEndMs = introEnd };

            int cut = currentSegue - newSegue;
            if (cut > PreviousCutWarningMs)
                warnings.Add($"« {previous.Title} » est coupé de {FormatSeconds(cut)} par la voix : son enchaînement est avancé.");
        }

        return (segue, previousCues, warnings);
    }

    private static string TitleFor(PlaylistEntry? previous, PlaylistEntry? next) => Truncate((previous, next) switch
    {
        ({ } p, { } n) => $"VT : {p.Title} -> {n.Title}",
        ({ } p, null) => $"VT : après {p.Title}",
        _ => $"VT : avant {next!.Title}",
    }, MaxTitleLength);

    private static PlaylistEntry Copy(PlaylistEntry e, CuePointsDto cues) => new()
    {
        Id = e.Id,
        MediaItemId = e.MediaItemId,
        Kind = e.Kind,
        Title = e.Title,
        Artist = e.Artist,
        FilePath = e.FilePath,
        DurationMs = e.DurationMs,
        Cues = cues,
        Timing = e.Timing,
        FixedTimeUtc = e.FixedTimeUtc,
        FadeOutMs = e.FadeOutMs,
        Status = e.Status,
        Note = e.Note,
        Origin = e.Origin,
        Duck = e.Duck,
    };

    /// <summary>
    /// Reglages de son d'un plan (complement ADR-0014 du 2026-10-01) : gain de la voix (marqueur GainDb du VT) et baisse de ce qui joue sous
    /// elle (null ou 0 dB = comportement d'avant). Les valeurs sont ramenees dans leurs bornes ; le placement et le rognage ne changent pas.
    /// </summary>
    public static VoiceTrackPlanResult WithSound(VoiceTrackPlanResult plan, double voiceGainDb, VoiceDuckDto? duck)
    {
        ArgumentNullException.ThrowIfNull(plan);
        var vt = plan.VoiceTrack;
        var placed = Copy(vt, vt.Cues with { GainDb = (float)VoiceOverlayRules.ClampGain(voiceGainDb) });
        placed.Duck = duck is null ? null : VoiceOverlayRules.Normalize(duck);
        return plan with { VoiceTrack = placed };
    }

    /// <summary>
    /// Rognage des silences d'une prise (marges de tete et de queue), commun au VT pose entre deux elements et a la voix posee pendant un
    /// element : cue-in / cue-out bornes dans le fichier, avertissements (silence de tete, prise vide, prise longue) en francais.
    /// </summary>
    internal static (int CueIn, int CueOut, List<string> Warnings) Trim(RecordingResult recording, VoiceTrackOptions options)
    {
        var warnings = new List<string>();
        int duration = Math.Max(0, recording.DurationMs);
        int leading = Math.Clamp(recording.LeadingSilenceMs, 0, duration);
        int trailing = Math.Clamp(recording.TrailingSilenceMs, 0, duration);
        int cueIn = Math.Clamp(leading - Math.Max(0, options.HeadroomMs), 0, duration);
        int cueOut = Math.Clamp(duration - trailing + Math.Max(0, options.TailMs), 0, duration);
        bool silent = cueOut <= cueIn;
        if (silent) { cueIn = 0; cueOut = duration; }
        if (leading > LongLeadingSilenceMs)
            warnings.Add($"Silence de tête de {FormatSeconds(leading)} avant la voix : il a été rogné, vérifiez le début de la prise.");
        int voiceMs = cueOut - cueIn;
        if (silent) warnings.Add("Prise presque vide : aucune voix détectée, le fichier est gardé sans rognage.");
        else if (voiceMs < MinVoiceMs) warnings.Add($"Prise presque vide : {voiceMs} ms de voix après rognage.");
        if (voiceMs > options.LongTrackWarningMs)
            warnings.Add($"Voice track long : {FormatSeconds(voiceMs)} de voix (seuil {FormatSeconds(options.LongTrackWarningMs)}).");
        return (cueIn, cueOut, warnings);
    }

    // Ne coupe jamais une paire de substitution (emoji dans un titre) : une chaine UTF-16 invalide ferait echouer la serialisation JSON.
    private static string Truncate(string s, int max)
    {
        if (s.Length <= max) return s;
        if (max > 0 && char.IsHighSurrogate(s[max - 1])) max--;
        return s[..max];
    }

    private static string FormatSeconds(int ms) => $"{ms / 1000.0:0.#} s";
}
