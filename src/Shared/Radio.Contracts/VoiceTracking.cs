namespace Radio.Contracts;

/// <summary>Conventions de rangement des voice tracks en mediatheque : un VT est un MediaItem ordinaire de Kind Voicetrack.</summary>
public static class VoiceTrackConventions
{
    /// <summary>Artiste attribue a tous les voice tracks.</summary>
    public const string Artist = "Voice track";
    /// <summary>Prefixe du champ Comment : « VT par Julie ».</summary>
    public const string CommentPrefix = "VT par ";
    /// <summary>Code de la categorie facultative qui accueille les voice tracks, si la station l'a creee.</summary>
    public const string CategoryCode = "VT";
    /// <summary>Extension imposee des fichiers enregistres.</summary>
    public const string FileExtension = ".wav";

    public static string Comment(string recordedBy) => CommentPrefix + recordedBy.Trim();

    /// <summary>Nom de l'auteur a partir du champ Comment, chaine vide si le format n'est pas reconnu.</summary>
    public static string RecordedByFromComment(string? comment)
        => comment is not null && comment.StartsWith(CommentPrefix, StringComparison.Ordinal) ? comment[CommentPrefix.Length..].Trim() : "";
}

/// <summary>
/// Demande d'enregistrement d'un voice track en mediatheque, envoyee par le client avec le contenu WAV.
/// PreviousCues : marqueurs revises de l'element precedent (segue avance a l'instant ou la voix a commence, fondu),
/// tels que produits par la session de voice tracking. LogEntryIdBefore / PlaylistEntryIdBefore : ligne apres
/// laquelle inserer le VT, dans le log genere ou dans la playlist (l'un ou l'autre, ou aucun).
/// Contrat 1.6 (complement ADR-0014 du 2026-10-01, voice track libre ; ajouts compatibles) : LogEntryIdAfter / PlaylistEntryIdAfter,
/// ligne AVANT laquelle inserer le VT (voix « avant B », meme quand B ouvre son heure) ; Duck, baisse de ce qui joue sous la voix.
/// La voix « pendant » un element ne passe pas par ici : le WAV est enregistre seul, puis pose par PUT .../log/entries/{id}/overlay.
/// Contrat 1.13 (complement ADR-0014 du 2026-11-02) : LogEntryIdSlot, emplacement voice track (ligne de log VoiceSlotMs) que la prise remplit, a
/// la meme position ; PreviousCues revise alors la ligne jouable qui precede l'emplacement dans son heure, Duck regle la baisse. Exclusif des
/// autres placements.
/// </summary>
public sealed record RegisterVoiceTrackRequest(
    int StationId,
    /// <summary>Nom de fichier propose par le client (sans chemin) ; le serveur le securise et le date.</summary>
    string FileName,
    int DurationMs,
    /// <summary>Marqueurs du VT : cue-in / cue-out (rognage des silences), segue (instant ou le suivant demarre), fondu.</summary>
    CuePointsDto Cues,
    long? PreviousMediaItemId,
    CuePointsDto? PreviousCues,
    long? LogEntryIdBefore,
    long? PlaylistEntryIdBefore,
    string RecordedBy,
    DateTime RecordedAtUtc,
    string Title,
    long? LogEntryIdAfter = null,
    long? PlaylistEntryIdAfter = null,
    VoiceDuckDto? Duck = null,
    long? LogEntryIdSlot = null);

/// <summary>
/// Baisse de ce qui joue sous un voice track pose AVANT ou APRES un element (complement ADR-0014 du 2026-10-01) : la fin du precedent
/// descend de DuckDb en DownMs juste avant la voix, y reste, puis s'eteint en UpMs quand le suivant part (ou a la fin de la voix) ;
/// le debut du suivant lance sous la voix part a DuckDb et remonte en UpMs a la fin de la voix. 0 dB = pas de baisse (comportement
/// d'avant : la fin du precedent fond a son segue). Portee par la ligne du VT, jamais par ses voisins.
/// </summary>
public sealed record VoiceDuckDto(double DuckDb = VoiceOverlayRules.DefaultDuckDb, int DownMs = VoiceOverlayRules.DefaultDownMs, int UpMs = VoiceOverlayRules.DefaultUpMs)
{
    public bool IsActive => DuckDb < -0.05;
}

/// <summary>
/// Voix posee PENDANT un element (complement ADR-0014 du 2026-10-01) : rattachee a sa ligne hote (log ou playlist), elle ne prend
/// aucun temps d'antenne. Elle demarre OffsetMs apres le cue-in de l'hote, a l'echantillon pres ; l'hote descend de DuckDb en DuckDownMs
/// juste avant elle, reste baisse pendant la voix (CueInMs..CueOutMs du fichier) et remonte en DuckUpMs ensuite. GainDb : gain propre
/// de la voix. FilePath / Title / DurationMs sont une copie figee du voice track (MediaItemId) comme pour toute ligne de log.
/// </summary>
public sealed record VoiceOverlayDto(
    long? MediaItemId,
    string FilePath,
    string Title,
    int DurationMs,
    int CueInMs,
    int CueOutMs,
    int OffsetMs,
    double DuckDb = VoiceOverlayRules.DefaultDuckDb,
    int DuckDownMs = VoiceOverlayRules.DefaultDownMs,
    int DuckUpMs = VoiceOverlayRules.DefaultUpMs,
    double GainDb = 0)
{
    /// <summary>Duree audible de la voix (cue-in a cue-out).</summary>
    public int VoiceMs => Math.Max(0, CueOutMs - CueInMs);
}

/// <summary>Bornes et valeurs par defaut du son d'une voix posee (pendant, avant ou apres), partagees poste / serveur / moteur.</summary>
public static class VoiceOverlayRules
{
    public const double DefaultDuckDb = -12;
    public const double MinDuckDb = -30;
    public const double MaxDuckDb = 0;
    public const int DefaultDownMs = 400;
    public const int DefaultUpMs = 800;
    public const int MaxFadeMs = 5000;
    public const double MinGainDb = -12;
    public const double MaxGainDb = 12;

    /// <summary>Valeurs ramenees dans leurs bornes (profondeur, temps de descente / remontee, gain, cue-in / cue-out, decalage).</summary>
    public static VoiceOverlayDto Normalize(VoiceOverlayDto o)
    {
        ArgumentNullException.ThrowIfNull(o);
        int duration = Math.Max(0, o.DurationMs);
        int cueIn = Math.Clamp(o.CueInMs, 0, duration);
        int cueOut = Math.Clamp(o.CueOutMs <= 0 ? duration : o.CueOutMs, cueIn, Math.Max(cueIn, duration));
        return o with
        {
            DurationMs = duration,
            CueInMs = cueIn,
            CueOutMs = cueOut,
            OffsetMs = Math.Max(0, o.OffsetMs),
            DuckDb = ClampDuck(o.DuckDb),
            DuckDownMs = ClampFade(o.DuckDownMs),
            DuckUpMs = ClampFade(o.DuckUpMs),
            GainDb = ClampGain(o.GainDb),
        };
    }

    public static VoiceDuckDto Normalize(VoiceDuckDto d)
    {
        ArgumentNullException.ThrowIfNull(d);
        return new VoiceDuckDto(ClampDuck(d.DuckDb), ClampFade(d.DownMs), ClampFade(d.UpMs));
    }

    public static double ClampDuck(double db) => double.IsFinite(db) ? Math.Clamp(db, MinDuckDb, MaxDuckDb) : DefaultDuckDb;
    public static int ClampFade(int ms) => Math.Clamp(ms, 0, MaxFadeMs);
    public static double ClampGain(double db) => double.IsFinite(db) ? Math.Clamp(db, MinGainDb, MaxGainDb) : 0;

    /// <summary>
    /// Ce qui empeche de poser la voix sur un hote de duree d'antenne <paramref name="hostAirMs"/> (cue-in au depart du suivant) : fichier,
    /// duree, voix vide, decalage hors de l'hote, reglages hors bornes. Liste vide = acceptable. Phrases d'operateur, en francais.
    /// </summary>
    public static IReadOnlyList<string> Validate(VoiceOverlayDto o, int hostAirMs)
    {
        var errors = new List<string>();
        if (o is null) { errors.Add("Aucune voix à poser."); return errors; }
        if (string.IsNullOrWhiteSpace(o.FilePath) && o.MediaItemId is null) errors.Add("La voix n'a pas de fichier.");
        if (o.DurationMs <= 0) errors.Add("La durée de la voix doit être positive.");
        if (o.CueInMs < 0 || o.CueOutMs > o.DurationMs || o.CueOutMs <= o.CueInMs) errors.Add("Le début et la fin de la voix sont incohérents.");
        if (o.OffsetMs < 0) errors.Add("La voix ne peut pas commencer avant l'élément.");
        else if (hostAirMs > 0 && o.OffsetMs > hostAirMs) errors.Add("La voix commence après la fin de l'élément.");
        if (!double.IsFinite(o.DuckDb) || o.DuckDb < MinDuckDb || o.DuckDb > MaxDuckDb) errors.Add($"La baisse de l'élément doit être entre {MinDuckDb:0} et {MaxDuckDb:0} dB.");
        if (o.DuckDownMs is < 0 or > MaxFadeMs || o.DuckUpMs is < 0 or > MaxFadeMs) errors.Add($"Les temps de descente et de remontée doivent être entre 0 et {MaxFadeMs / 1000} s.");
        if (!double.IsFinite(o.GainDb) || o.GainDb < MinGainDb || o.GainDb > MaxGainDb) errors.Add($"Le gain de la voix doit être entre {MinGainDb:0} et +{MaxGainDb:0} dB.");
        return errors;
    }

    /// <summary>Elements qui ne peuvent pas porter de voix : commandes (jamais a l'antenne), voice tracks eux-memes.</summary>
    public static bool CanHost(ItemKind kind, string? filePath)
        => kind is not (ItemKind.Command or ItemKind.Voicetrack) && !(filePath?.StartsWith("command:", StringComparison.Ordinal) ?? false);
}

/// <summary>Un voice track enregistre en mediatheque.</summary>
public sealed record VoiceTrackDto(
    long MediaItemId,
    string FilePath,
    int DurationMs,
    CuePointsDto Cues,
    DateTime RecordedAtUtc,
    string RecordedBy,
    string Title);

/// <summary>Resultat d'un enregistrement suivi d'une insertion dans le log : l'heure est null si aucune ligne de log n'etait visee.</summary>
public sealed record VoiceTrackPlacementDto(VoiceTrackDto Track, LogHourDto? Hour);

// ------------------------------------------------------------------ voix preparees a l'avance (contrat 1.13, complement ADR-0014 du 2026-11-02)

/// <summary>Bornes et textes des emplacements voice track (creneau d'horloge <see cref="ClockSlotKind.VoiceTrack"/>), partages poste / serveur.</summary>
public static class VoiceSlotRules
{
    /// <summary>Duree nominale par defaut d'un emplacement : 20 s.</summary>
    public const int DefaultNominalMs = 20_000;
    public const int MinNominalMs = 1_000;
    public const int MaxNominalMs = 600_000;
    /// <summary>Titre d'une ligne d'emplacement encore vide, sans libelle.</summary>
    public const string PendingTitle = "Voice track à enregistrer";
    /// <summary>Note d'une ligne d'emplacement vide.</summary>
    public const string PendingNote = "à enregistrer";
    /// <summary>Periode maximale d'une lecture des voix a preparer (jours).</summary>
    public const int MaxDays = 14;

    /// <summary>Duree nominale effective : celle du creneau, ramenee dans ses bornes, 20 s si absente.</summary>
    public static int Nominal(int? ms) => ms is { } v && v > 0 ? Math.Clamp(v, MinNominalMs, MaxNominalMs) : DefaultNominalMs;

    /// <summary>Titre de la ligne d'un emplacement vide : son libelle, sinon « Voice track à enregistrer ».</summary>
    public static string Title(string? label) => string.IsNullOrWhiteSpace(label) ? PendingTitle : label.Trim();
}

/// <summary>
/// Remplissage d'un emplacement voice track avec un voice track deja enregistre (PUT S/log/entries/{id}/voicetrack, contrat 1.13) : la voix
/// prend la place de l'emplacement. PreviousCues : marqueurs revises de la ligne jouable qui precede l'emplacement dans son heure (segue
/// avance a l'instant ou la voix commence, fondu, comme pour une voix libre) ; Duck : baisse de ce qui joue sous la voix.
/// </summary>
public sealed record VoiceSlotFillRequest(long MediaItemId, CuePointsDto? PreviousCues = null, VoiceDuckDto? Duck = null);

/// <summary>Nature d'une voix de la liste des voix a preparer.</summary>
public enum VoiceTrackScheduleKind
{
    /// <summary>Emplacement prevu par l'horloge (vide ou rempli).</summary>
    Slot = 0,
    /// <summary>Voix libre posee avant ou apres une ligne (ligne voice track hors emplacement).</summary>
    Free = 1,
    /// <summary>Voix posee pendant une ligne (Host = la ligne qui la porte).</summary>
    Overlay = 2,
}

/// <summary>Etat d'une voix : a enregistrer (emplacement vide) ou enregistree.</summary>
public enum VoiceTrackScheduleState { ToRecord = 0, Recorded = 1 }

/// <summary>
/// Ligne voisine d'une voix (precedent, suivant) ou ligne qui porte une voix posee : ce qu'il faut au poste pour jouer la fin de A et le debut de
/// B (fichier par GET /api/media/{mediaItemId}/file). Cues : pour le precedent d'un emplacement deja rempli, les marqueurs d'avant sa revision
/// par la voix (ceux sur lesquels caler une nouvelle prise) ; sinon ceux de la ligne. IntroMs / OutroMs : duree de l'intro (cue-in a fin
/// d'intro) et de l'outro (debut d'outro a cue-out), null si inconnues. HourStartUtc : heure de log de la ligne (le precedent d'une voix en tete
/// d'heure est la derniere ligne de l'heure d'avant).
/// </summary>
public sealed record VoiceTrackContextDto(
    long LogEntryId,
    long? MediaItemId,
    ItemKind Kind,
    string Title,
    string Artist,
    int DurationMs,
    CuePointsDto Cues,
    int AirLengthMs,
    DateTime ScheduledAtUtc,
    DateTime HourStartUtc)
{
    public int? IntroMs => Cues.IntroEndMs is { } i && i > Cues.CueInMs ? i - Cues.CueInMs : null;
    public int? OutroMs => Cues.OutroStartMs is { } o && (Cues.CueOutMs ?? DurationMs) > o ? (Cues.CueOutMs ?? DurationMs) - o : null;
}

/// <summary>
/// Une voix de la liste : ligne de log (emplacement, voix libre, ou ligne hote d'une voix posee), position dans l'heure (Position = rang de la
/// ligne, OffsetMs = depart prevu depuis le debut de l'heure), depart prevu, libelle, etat, auteur et date d'enregistrement, duree (nominale si
/// a enregistrer, du voice track sinon), voice track, contexte. Editable : faux pour une heure deja chargee dans la playlist ou commencee.
/// Voix posee : Host = la ligne qui la porte, OverlayOffsetMs = depart de la voix depuis le cue-in de l'hote ; Previous / Next entourent l'hote.
/// </summary>
public sealed record VoiceTrackScheduleItemDto(
    long LogEntryId,
    VoiceTrackScheduleKind Kind,
    VoiceTrackScheduleState State,
    DateTime HourStartUtc,
    int Position,
    int OffsetMs,
    DateTime ScheduledAtUtc,
    string? Label,
    int DurationMs,
    int? NominalMs,
    long? MediaItemId,
    string? Title,
    string? RecordedBy,
    DateTime? RecordedAtUtc,
    bool Editable,
    VoiceTrackContextDto? Previous,
    VoiceTrackContextDto? Next,
    VoiceTrackContextDto? Host = null,
    int? OverlayOffsetMs = null);

/// <summary>
/// Une heure qui porte au moins une voix (heure locale Hour du jour Date) : etat de l'heure de log (0 planifiee, 1 chargee), Editable (planifiee
/// et pas commencee), raison sinon, totaux (voix a enregistrer et leur duree nominale, voix enregistrees et leur duree), voix dans l'ordre.
/// </summary>
public sealed record VoiceTrackScheduleHourDto(
    DateTime HourStartUtc,
    DateOnly Date,
    int Hour,
    int State,
    bool Editable,
    string? ReadOnlyReason,
    int ToRecord,
    int Recorded,
    int ToRecordMs,
    int RecordedMs,
    IReadOnlyList<VoiceTrackScheduleItemDto> Items);

/// <summary>Une journee locale de la periode : heures de log generees, totaux du jour, heures qui portent des voix (les autres sont omises).</summary>
public sealed record VoiceTrackScheduleDayDto(
    DateOnly Date,
    int GeneratedHours,
    int ToRecord,
    int Recorded,
    int ToRecordMs,
    int RecordedMs,
    IReadOnlyList<VoiceTrackScheduleHourDto> Hours);

/// <summary>
/// Voix a preparer d'une station sur une periode (GET S/log/voicetracks, contrat 1.13) : dates locales From..To incluses (14 jours au plus),
/// fuseau de la station, totaux, journees dans l'ordre (toutes, meme sans voix).
/// </summary>
public sealed record VoiceTrackScheduleDto(
    int StationId,
    string StationCode,
    string TimeZone,
    DateOnly From,
    DateOnly To,
    DateTime GeneratedAtUtc,
    int ToRecord,
    int Recorded,
    int ToRecordMs,
    int RecordedMs,
    IReadOnlyList<VoiceTrackScheduleDayDto> Days);
