namespace Radio.Contracts;

/// <summary>Nature d'un creneau d'horloge.</summary>
public enum ClockSlotKind
{
    /// <summary>Un element choisi dans une source (categorie / dossier virtuel + filtres) selon les regles de rotation.</summary>
    Pick = 0,
    /// <summary>Un element fixe de la mediatheque (jingle, indicatif, habillage).</summary>
    Item = 1,
    /// <summary>Les creneaux d'un modele musical, dans l'ordre.</summary>
    Template = 2,
    /// <summary>Repere horaire : l'element suivant recoit une heure fixe (hard) ou souple (soft) a OffsetMs.</summary>
    Marker = 3,
    /// <summary>Remplissage : elements choisis dans la source (ou le modele, en boucle) jusqu'au prochain repere ou a la fin de l'heure.</summary>
    Fill = 4,
    /// <summary>Écran publicitaire : les spots reserves par les campagnes pour cette liste, ce jour et cette heure, par priorite decroissante (MaxItems = plafond de spots).</summary>
    AdBreak = 5,
    /// <summary>« Extraits à venir » (ADR-0029) : montage des hooks des MaxItems prochains titres (3 par defaut), rendu par l'automation au prechargement ; duree nominale 8 s par titre.</summary>
    AutoHook = 6,
    /// <summary>
    /// « Écran (liste séparée) » (complement ADR-0011 du 2026-09-30, ecrans dans l'heure) : les lignes de l'heure de la liste LogListId (ecran
    /// pub H15, H45…), generee juste avant, recopiees a cette place dans l'heure principale, comme le conteneur AllFromSubPlaylist de mAirList.
    /// OffsetMs / Timing comme les autres creneaux (heure fixe : l'ecran part a son heure ; enchaine : il suit le bloc precedent). L'heure de
    /// l'ecran est alors marquee integree : son evenement InsertList ne l'insere pas une seconde fois.
    /// </summary>
    ListInsert = 7,
    /// <summary>
    /// « Voice track » (contrat 1.13, complement ADR-0014 du 2026-11-02) : emplacement d'une voix a enregistrer a l'avance. La generation pose une
    /// ligne Voicetrack sans media (LogEntryDto.VoiceSlotMs = duree nominale, ClockSlotDto.DurationMs, 20 s par defaut) comptee dans le minutage
    /// de l'heure ; l'animateur la remplit depuis le poste. Un emplacement encore vide au chargement de l'heure est retire, jamais diffuse.
    /// Liste principale seulement.
    /// </summary>
    VoiceTrack = 8,
    /// <summary>
    /// « Condition » (contrat 1.30, complement ADR-0011 du 2026-11-11) : le contenu du creneau depend du jour et de l'heure, a la
    /// minute. Le creneau porte une liste ordonnee de cas (<see cref="ClockSlotDto.Branches"/>) : le premier qui correspond gagne, le dernier est
    /// toujours « Sinon ». Un cas donne un element fixe, un titre tire dans une source, ou rien. OffsetMs / Timing / Label comme les autres creneaux ;
    /// les autres champs du creneau sont ignores. Regle du jugement : <see cref="ClockConditions"/>.
    /// </summary>
    Condition = 9,
}

public enum ScheduleConflictKind
{
    /// <summary>Aucune horloge dans la grille pour cette heure.</summary>
    NoClock = 0,
    /// <summary>La source d'un creneau ne contient aucun element utilisable.</summary>
    EmptySource = 1,
    /// <summary>Aucun candidat meme sans regle (dayparts, dates, duree maximale).</summary>
    NoCandidate = 2,
    /// <summary>Une regle de rotation a ete assouplie pour trouver un candidat.</summary>
    RuleRelaxed = 3,
    /// <summary>L'heure depasse 60 minutes.</summary>
    HourOverrun = 4,
    /// <summary>L'heure est trop courte.</summary>
    HourUnderrun = 5,
    /// <summary>L'element precedent deborde sur une heure fixe / souple.</summary>
    MarkerOverrun = 6,
    /// <summary>Trou avant une heure fixe / souple.</summary>
    MarkerGap = 7,
    /// <summary>Element fixe manquant ou fichier absent.</summary>
    MissingFile = 8,
    /// <summary>Element fixe desactive, hors dates ou introuvable.</summary>
    ItemUnavailable = 9,
    /// <summary>Heure deja chargee dans la playlist : non regeneree.</summary>
    HourLocked = 10,
    /// <summary>Note d'audit : l'heure a ete retouchee a la main (ligne remplacee, ajoutee, deplacee, voice track). Jamais une erreur.</summary>
    ManualEdit = 11,
    /// <summary>Écran pub plein : des passages reserves n'ont pas ete places (plafond de spots du creneau).</summary>
    ScreenFull = 12,
    /// <summary>
    /// Écran (liste separee) planifie a cette heure qu'aucun evenement InsertList n'insere a l'antenne : sa place n'est pas reservee
    /// dans l'heure principale (complement ADR-0020 du 2026-09-30).
    /// </summary>
    ScreenNotInserted = 13,
    /// <summary>
    /// Creneau Ecran de l'horloge sans rien a integrer : la liste de l'ecran n'a pas d'heure generee (avertissement) ou une heure vide (info)
    /// a cette heure (complement ADR-0011 du 2026-09-30, ecrans dans l'heure).
    /// </summary>
    ScreenMissing = 14,
}

public enum ConflictSeverity { Info = 0, Warning = 1, Error = 2 }

/// <summary>
/// Conflit de programmation, toujours explicite, rattache a une heure et si possible a une position. Trois morceaux lisibles par un
/// operateur : le libelle vient du catalogue (<see cref="ScheduleConflictText.Label"/>), <paramref name="Message"/> est une phrase en
/// heure locale de la station (jamais d'UTC), <paramref name="Advice"/> dit quoi faire (le catalogue fournit un conseil par defaut si
/// null), <paramref name="Detail"/> garde les chiffres techniques (fenetres, penalites, paliers) pour l'infobulle et le support.
/// Champs ajoutes le 2026-09-23 : optionnels, un client ou un serveur plus ancien les ignore.
/// </summary>
public sealed record ScheduleConflictDto(ScheduleConflictKind Kind, ConflictSeverity Severity, DateTime HourStartUtc, int? Position, string Message, string? Advice = null, string? Detail = null);

/// <summary>Une entree du vocabulaire des conflits : nature, gravite representative, libelle court, ce que cela veut dire, quoi faire.</summary>
public sealed record ScheduleConflictHelp(ScheduleConflictKind Kind, ConflictSeverity Severity, string Label, string Explanation, string Advice);

/// <summary>
/// Vocabulaire unique des conflits de programmation, en francais, partage par le client, la CLI et le serveur : un libelle court
/// qui nomme le probleme, une explication d'une phrase, un conseil. Les variantes par gravite (rotation assouplie / regles ignorees /
/// ecart accepte…) sont des entrees distinctes ; toute nature a au moins une entree (test de couverture).
/// </summary>
public static class ScheduleConflictText
{
    /// <summary>Le catalogue complet, dans l'ordre d'affichage de l'aide.</summary>
    public static IReadOnlyList<ScheduleConflictHelp> Catalogue { get; } = new[]
    {
        new ScheduleConflictHelp(ScheduleConflictKind.NoClock, ConflictSeverity.Error, "Aucune horloge",
            "La grille n'a pas d'horloge pour cette heure : rien ne peut être programmé.",
            "Affectez une horloge à cette case dans l'onglet GRILLE (ou posez une exception de date)."),
        new ScheduleConflictHelp(ScheduleConflictKind.EmptySource, ConflictSeverity.Error, "Catégorie vide",
            "Le créneau tire dans une catégorie ou un dossier qui ne contient aucun titre actif.",
            "Ajoutez des titres dans cette catégorie, ou changez la source du créneau dans l'onglet HORLOGES."),
        new ScheduleConflictHelp(ScheduleConflictKind.EmptySource, ConflictSeverity.Info, "Écran sans campagne",
            "Aucune campagne n'a réservé cet écran publicitaire à cette heure : il reste vide.",
            "Rien à faire si c'est voulu ; sinon réservez ce passage dans l'onglet CAMPAGNES."),
        new ScheduleConflictHelp(ScheduleConflictKind.NoCandidate, ConflictSeverity.Error, "Aucun titre possible",
            "Tous les titres de la source sont exclus à cette heure (masque de diffusion, dates de validité, durée maximale, fichier manquant).",
            "Élargissez le masque de diffusion ou les dates de validité des titres, ou ajoutez des titres à la source."),
        new ScheduleConflictHelp(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Warning, "Rotation assouplie",
            "Pour trouver un titre, la séparation demandée (artiste, titre, album ou énergie) a été réduite ; le message dit laquelle et de combien.",
            "Ajoutez des titres à la catégorie ou réduisez les séparations dans l'onglet RÈGLES ; sinon, acceptable tel quel."),
        new ScheduleConflictHelp(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Error, "Règles ignorées",
            "Aucun titre ne respectait les règles, même assouplies : le titre choisi repasse trop tôt.",
            "La catégorie est trop petite pour cette rotation : ajoutez des titres ou allégez les règles dans l'onglet RÈGLES."),
        new ScheduleConflictHelp(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Info, "Écart accepté",
            "Une règle est légèrement enfreinte, dans le budget de pénalité autorisé par les règles de la station.",
            "Rien à faire."),
        new ScheduleConflictHelp(ScheduleConflictKind.HourOverrun, ConflictSeverity.Warning, "Heure trop longue",
            "L'heure planifiée dépasse 60:00 : le dernier titre sera coupé par le repère de l'heure suivante ou la décalera.",
            "Retirez un titre ou raccourcissez un remplissage ; sinon l'antenne coupera en fondu au top de l'heure suivante."),
        new ScheduleConflictHelp(ScheduleConflictKind.HourUnderrun, ConflictSeverity.Error, "Heure trop courte",
            "Il manque du temps pour arriver à 60:00 : l'heure suivante partira en avance, ou un silence apparaîtra si un repère attend son heure.",
            "Ajoutez un titre, ou un remplissage automatique en fin d'horloge."),
        new ScheduleConflictHelp(ScheduleConflictKind.HourUnderrun, ConflictSeverity.Warning, "Écran incomplet",
            "L'écran publicitaire n'atteint pas sa durée cible.",
            "Réservez plus de spots pour cet écran, ou ajoutez un remplissage dans son horloge."),
        new ScheduleConflictHelp(ScheduleConflictKind.MarkerOverrun, ConflictSeverity.Warning, "Débordement sur un repère",
            "Le titre placé avant un repère déborde dessus : devant un repère fixe il sera coupé en fondu, devant un repère souple le repère est décalé d'autant.",
            "Réduisez le remplissage avant ce repère, ou déplacez le repère dans l'onglet HORLOGES."),
        new ScheduleConflictHelp(ScheduleConflictKind.MarkerGap, ConflictSeverity.Error, "Trou avant un repère",
            "Rien n'est prévu pendant un moment avant un repère : silence à l'antenne si le repère attend son heure.",
            "Ajoutez un titre ou un remplissage avant le repère, ou retirez l'heure du repère (simple enchaînement)."),
        new ScheduleConflictHelp(ScheduleConflictKind.MissingFile, ConflictSeverity.Error, "Fichier manquant",
            "Un élément est programmé mais son fichier est introuvable sur le serveur : l'antenne le sautera.",
            "Rescannez la médiathèque ou remplacez l'élément."),
        new ScheduleConflictHelp(ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Error, "Élément indisponible",
            "L'élément fixe du créneau (ou sa séquence musicale) est désactivé, hors dates, hors masque ou supprimé.",
            "Choisissez un autre élément dans l'horloge, ou réactivez-le dans la médiathèque."),
        new ScheduleConflictHelp(ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Warning, "Hors masque de diffusion",
            "Un élément placé à la main passe à une heure que son masque de diffusion ou ses dates de validité excluent ; il passera quand même.",
            "Déplacez-le à une heure autorisée, ou élargissez son masque dans la médiathèque."),
        new ScheduleConflictHelp(ScheduleConflictKind.HourLocked, ConflictSeverity.Warning, "Heure déjà à l'antenne",
            "Cette heure est déjà chargée dans la playlist : elle n'a pas été regénérée.",
            "Modifiez-la directement dans la playlist d'antenne."),
        new ScheduleConflictHelp(ScheduleConflictKind.HourLocked, ConflictSeverity.Info, "Heure conservée",
            "Cette heure modifiée à la main a été conservée telle quelle (option « conserver les heures modifiées à la main »).",
            "Rien à faire ; décochez l'option pour la regénérer."),
        new ScheduleConflictHelp(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, "Modifiée à la main",
            "L'heure a été retouchée par un opérateur (ligne remplacée, ajoutée, déplacée ou voice track) : le générateur ne l'écrase plus sans confirmation.",
            "Rien à faire."),
        new ScheduleConflictHelp(ScheduleConflictKind.ScreenFull, ConflictSeverity.Warning, "Écran plein",
            "L'écran publicitaire a atteint son nombre maximal de spots : des passages réservés n'ont pas été placés.",
            "Augmentez le plafond de spots de l'écran dans l'onglet HORLOGES, ou déplacez la réservation dans l'onglet CAMPAGNES."),
        new ScheduleConflictHelp(ScheduleConflictKind.ScreenNotInserted, ConflictSeverity.Warning, "Écran non inséré",
            "Un écran est planifié à cette heure mais aucun événement ne l'insère à l'antenne : il ne passera pas et sa place n'est pas réservée dans l'heure.",
            "Créez l'événement d'insertion de l'écran (action InsertList) dans les événements, ou supprimez la liste si elle ne sert plus."),
        new ScheduleConflictHelp(ScheduleConflictKind.ScreenMissing, ConflictSeverity.Warning, "Écran non généré",
            "L'horloge place un écran dans l'heure, mais la liste de cet écran n'a pas d'heure générée à cette heure : rien n'a été intégré.",
            "Générez toutes les listes (écrans puis principale) ; un écran généré plus tard est inséré par son événement, ou intégré en régénérant l'heure principale."),
        new ScheduleConflictHelp(ScheduleConflictKind.ScreenMissing, ConflictSeverity.Info, "Écran vide",
            "L'heure de l'écran existe mais ne contient aucune ligne : rien n'a été intégré dans l'heure principale.",
            "Rien à faire si c'est voulu ; sinon vérifiez l'horloge de l'écran (onglet HORLOGES, liste de l'écran)."),
    };

    /// <summary>Entree du catalogue pour cette nature et cette gravite ; a defaut, la premiere entree de la nature (toujours presente).</summary>
    public static ScheduleConflictHelp Entry(ScheduleConflictKind kind, ConflictSeverity severity)
    {
        ScheduleConflictHelp? first = null;
        foreach (var e in Catalogue)
        {
            if (e.Kind != kind) continue;
            if (e.Severity == severity) return e;
            first ??= e;
        }
        return first ?? new ScheduleConflictHelp(kind, severity, kind.ToString(), "Conflit de programmation.", "Vérifiez l'heure dans la fenêtre Programmation.");
    }

    /// <summary>Libelle court qui nomme le probleme : « Rotation assouplie », « Trou avant un repère »…</summary>
    public static string Label(ScheduleConflictKind kind, ConflictSeverity severity) => Entry(kind, severity).Label;

    /// <summary>Ce que le conflit veut dire, en une phrase (variante de la gravite si elle existe).</summary>
    public static string Explanation(ScheduleConflictKind kind, ConflictSeverity? severity = null) => Entry(kind, severity ?? RepresentativeSeverity(kind)).Explanation;

    /// <summary>Quoi faire, quand le serveur n'a pas ecrit de conseil plus precis.</summary>
    public static string DefaultAdvice(ScheduleConflictKind kind, ConflictSeverity? severity = null) => Entry(kind, severity ?? RepresentativeSeverity(kind)).Advice;

    /// <summary>Gravite de la premiere entree du catalogue pour la nature (la plus courante).</summary>
    public static ConflictSeverity RepresentativeSeverity(ScheduleConflictKind kind)
    {
        foreach (var e in Catalogue) if (e.Kind == kind) return e.Severity;
        return ConflictSeverity.Error;
    }

    /// <summary>Gravite en mots d'operateur : « À CORRIGER » (erreur), « À VÉRIFIER » (avertissement), « INFO ».</summary>
    public static string SeverityLabel(ConflictSeverity severity) => severity switch
    {
        ConflictSeverity.Error => "À CORRIGER",
        ConflictSeverity.Warning => "À VÉRIFIER",
        _ => "INFO",
    };

    /// <summary>Compteurs courts pour une ligne d'heure : « 2 à corriger · 1 à vérifier », « 1 à vérifier », vide quand tout est propre.</summary>
    public static string Counts(int errors, int warnings)
    {
        var parts = new List<string>(2);
        if (errors > 0) parts.Add($"{errors} à corriger");
        if (warnings > 0) parts.Add($"{warnings} à vérifier");
        return string.Join(" · ", parts);
    }

    /// <summary>Compteurs en phrase pour un resume : « 2 problèmes à corriger · 5 points à vérifier », « rien à corriger » quand tout est propre.</summary>
    public static string Summary(int errors, int warnings)
    {
        var parts = new List<string>(2);
        if (errors > 0) parts.Add(errors == 1 ? "1 problème à corriger" : $"{errors} problèmes à corriger");
        if (warnings > 0) parts.Add(warnings == 1 ? "1 point à vérifier" : $"{warnings} points à vérifier");
        return parts.Count == 0 ? "rien à corriger" : string.Join(" · ", parts);
    }

    /// <summary>
    /// Resume d'une generation : « 24 heures générées, 933 éléments · 2 problèmes à corriger · 5 points à vérifier · 1 heure ignorée · 1,2 s » ;
    /// toutes les listes : « 72 heures générées (Liste principale 24 · Écran pub H15 24 · Écran pub H45 24), 1 080 éléments · … ».
    /// </summary>
    public static string Describe(GenerationReportDto r)
    {
        string hours = r.HoursGenerated switch { 0 => "Aucune heure générée", 1 => "1 heure générée", var n => $"{n} heures générées" };
        if (r.Lists is { Count: > 1 } lists) hours += " (" + string.Join(" · ", lists.Select(l => $"{l.Name} {l.HoursGenerated}")) + ")";
        string entries = r.Entries == 1 ? "1 élément" : $"{r.Entries} éléments";
        string skipped = r.HoursSkipped switch { 0 => "", 1 => " · 1 heure ignorée", var n => $" · {n} heures ignorées" };
        return $"{hours}, {entries} · {Summary(r.Errors, r.Warnings)}{skipped} · {r.ElapsedSeconds.ToString("0.0", System.Globalization.CultureInfo.GetCultureInfo("fr-FR"))} s";
    }
}

/// <summary>
/// En-tete d'un groupe de lignes d'ecran (complement ADR-0011 du 2026-09-30, ecrans dans l'heure), partage par le poste (onglet LOG, playlist
/// d'antenne) et la CLI : « ÉCRAN PUB H15 · 1:35 » (nom de l'ecran en capitales, temps d'antenne total du groupe en m:ss).
/// </summary>
public static class ScreenGroupText
{
    private static readonly System.Globalization.CultureInfo Fr = System.Globalization.CultureInfo.GetCultureInfo("fr-FR");

    public static string Header(string name, long airMs)
    {
        var ts = TimeSpan.FromSeconds(Math.Round(Math.Max(0, airMs) / 1000.0, MidpointRounding.AwayFromZero));
        string length = ts.TotalHours >= 1 ? ts.ToString(@"h\:mm\:ss", Fr) : $"{(int)ts.TotalMinutes}:{ts.Seconds:00}";
        return $"{(string.IsNullOrWhiteSpace(name) ? "Écran" : name.Trim()).ToUpper(Fr)} · {length}";
    }
}

/// <summary>Source d'un choix : categorie (avec ses sous-categories) et/ou dossier virtuel (avec son sous-arbre), filtres optionnels.</summary>
public sealed record PickSourceDto(int? CategoryId, int? VirtualFolderId, int? YearFrom, int? YearTo, int? EnergyMin, int? EnergyMax, string? Genre, string? Mood);

/// <summary>
/// Creneau d'horloge. Timing : 0 Normal, 1 Hard, 2 Soft (applique au premier element produit, ou a l'element suivant pour un Marker).
/// LogListId (contrat 1.5) : liste inseree par un creneau Ecran (<see cref="ClockSlotKind.ListInsert"/>) ; null pour les autres natures.
/// DurationMs (contrat 1.13) : duree nominale d'un emplacement voice track (<see cref="ClockSlotKind.VoiceTrack"/>), null = 20 s ; ignoree
/// pour les autres natures.
/// Branches (contrat 1.30) : les cas d'un creneau Condition (<see cref="ClockSlotKind.Condition"/>), dans l'ordre ; null pour les autres natures
/// et avec un serveur ou un poste de moins de 1.30.
/// </summary>
public sealed record ClockSlotDto(
    int Id,
    int Position,
    ClockSlotKind Kind,
    string? Label,
    int OffsetMs,
    int Timing,
    long? MediaItemId,
    int? MusicTemplateId,
    PickSourceDto Source,
    int? FillUntilMs,
    int? MaxItems,
    int Block = 1,
    int? LogListId = null,
    int? DurationMs = null,
    IReadOnlyList<ClockSlotBranchDto>? Branches = null);

/// <summary>
/// Un cas d'un creneau Condition (contrat 1.30, complement ADR-0011 du 2026-11-11). <paramref name="DaysMask"/> : jours ou le cas vaut, bit n =
/// System.DayOfWeek n (bit 0 dimanche … bit 6 samedi), de 1 a 127. <paramref name="FromMinute"/> (0 a 1439, incluse) et <paramref name="ToMinute"/>
/// (1 a 1440, exclue ; 1440 = minuit en fin de journee) : plage en minutes du jour, heure locale de la station ; une fin avant le debut : la plage
/// passe minuit et appartient au jour ou elle commence. <paramref name="Kind"/> : contenu du cas, <see cref="ClockSlotKind.Item"/> (element fixe
/// <paramref name="MediaItemId"/>), <see cref="ClockSlotKind.Pick"/> (titre tire dans <paramref name="Source"/>) ou null (rien).
/// <paramref name="Label"/> : libelle des lignes que le cas produit (null : celui du creneau). « Sinon » n'a pas de drapeau : c'est le cas toujours
/// vrai (127, 0, 1440), toujours le dernier ; le serveur l'ajoute (contenu : rien) s'il manque.
/// </summary>
public sealed record ClockSlotBranchDto(int DaysMask, int FromMinute, int ToMinute, ClockSlotKind? Kind, long? MediaItemId, PickSourceDto? Source, string? Label = null);

/// <summary>
/// Jugement d'un creneau Condition pour une heure (<see cref="ClockConditions.Resolve"/>) : <paramref name="Branch"/>, index du cas retenu dans
/// <see cref="ClockSlotDto.Branches"/> (-1 : aucun cas ne correspond, donnee abimee) ; <paramref name="OffsetMs"/>, position jugee depuis le debut de
/// l'heure ; <paramref name="Local"/>, l'instant juge en heure locale de la station.
/// </summary>
public readonly record struct JudgedCondition(int Branch, int OffsetMs, DateTime Local);

/// <summary>
/// Regle unique des creneaux Condition (contrat 1.30, complement ADR-0011 du 2026-11-11), partagee par le serveur (generation,
/// validation) et le poste (editeur d'horloges, apercu) : quel instant est juge, quel cas gagne, ce qui est refuse, comment un cas se dit.
/// <list type="bullet">
/// <item><b>Instant juge</b> : la position prevue du creneau dans l'horloge, sans compter la duree des elements (<see cref="JudgedOffsetsMs"/>),
/// ajoutee au debut de l'heure en UTC puis convertie en heure locale de la station (<see cref="LocalAt"/>) : jamais « heure locale + position ».</item>
/// <item><b>Cas retenu</b> : le premier, dans l'ordre, dont les jours et la plage couvrent cet instant (<see cref="Match"/>) ; le dernier cas est
/// toujours « Sinon » (<see cref="IsAlways"/>).</item>
/// </list>
/// </summary>
public static class ClockConditions
{
    /// <summary>Premier contrat mineur qui connait les creneaux Condition : en dessous, le poste ne propose pas la nature et le serveur refuse l'ecrasement.</summary>
    public const int FirstContractMinor = 30;

    /// <summary>Nombre maximal de cas d'un creneau, « Sinon » compris.</summary>
    public const int MaxBranches = 12;

    /// <summary>Tous les jours (bits 0 a 6).</summary>
    public const int AllDays = 127;

    /// <summary>Minutes d'une journee : la fin exclue d'une plage qui va jusqu'a minuit.</summary>
    public const int DayMinutes = 1440;

    /// <summary>Longueur maximale du libelle d'un cas.</summary>
    public const int MaxLabelLength = 64;

    private const int HourMs = 3_600_000;

    /// <summary>Poste 1.30 face a un serveur plus ancien : la nature est grisee, avec cette phrase.</summary>
    public const string TooOldServer = "Ce serveur est trop ancien pour les créneaux « Condition » (contrat 1.30 requis) : mettez-le à jour.";

    /// <summary>Refus (409) de l'enregistrement d'une horloge qui contient un creneau Condition par un appelant qui annonce moins de 1.30.</summary>
    public const string TooOldPoste = "Cette horloge contient un créneau « Condition » que ce poste ne sait pas enregistrer (contrat 1.30 requis) : rien n'a été enregistré. "
        + "Mettez ce poste à jour, ou modifiez l'horloge depuis un poste à jour.";

    /// <summary>
    /// Refus d'un creneau Condition hors de la liste principale : l'heure d'un ecran passe a la minute d'insertion de sa
    /// liste, pas a son debut, et la condition y serait jugee au mauvais moment. Le serveur le dit a l'enregistrement (400, <see cref="ListProblem"/>)
    /// et a la generation (conflit en erreur, rien n'est joue pour ce creneau) ; le poste reprend la meme phrase.
    /// </summary>
    public const string MainListOnly = "Une condition se pose dans l'horloge de la liste principale, pas dans celle d'un écran : l'écran passe à sa minute d'insertion, "
        + "et la condition y serait jugée au début de l'heure.";

    /// <summary>
    /// Une horloge de la liste <paramref name="logListId"/> peut-elle porter ces creneaux ? <see cref="MainListOnly"/> si elle contient une condition
    /// sans etre de la liste principale, null sinon.
    /// </summary>
    public static string? ListProblem(int logListId, IEnumerable<ClockSlotDto>? slots)
        => logListId != LogListDto.MainId && HasCondition(slots) ? MainListOnly : null;

    /// <summary>Le cas « Sinon » : tous les jours, toute la journee, avec le contenu donne (rien par defaut).</summary>
    public static ClockSlotBranchDto Otherwise(ClockSlotKind? kind = null, long? mediaItemId = null, PickSourceDto? source = null, string? label = null)
        => new(AllDays, 0, DayMinutes, kind, mediaItemId, source, label);

    /// <summary>Cas toujours vrai (« Sinon ») : tous les jours, de 00:00 a minuit.</summary>
    public static bool IsAlways(ClockSlotBranchDto branch) => branch.DaysMask == AllDays && branch.FromMinute == 0 && branch.ToMinute == DayMinutes;

    /// <summary>L'horloge (ses creneaux) contient-elle au moins un creneau Condition ?</summary>
    public static bool HasCondition(IEnumerable<ClockSlotDto>? slots) => slots is not null && slots.Any(s => s.Kind == ClockSlotKind.Condition);

    /// <summary>L'appelant qui annonce ce contrat (« 1.30 ») connait-il les creneaux Condition ? Absent ou illisible : non.</summary>
    public static bool Understands(string? announcedContract)
    {
        if (string.IsNullOrWhiteSpace(announcedContract)) return false;
        var parts = announcedContract.Trim().Split('.');
        var style = System.Globalization.NumberStyles.None;
        var culture = System.Globalization.CultureInfo.InvariantCulture;
        return parts.Length >= 2 && int.TryParse(parts[0], style, culture, out int major) && int.TryParse(parts[1], style, culture, out int minor)
            && (major > ContractVersion.Major || (major == ContractVersion.Major && minor >= FirstContractMinor));
    }

    // ------------------------------------------------------------------ instant juge

    /// <summary>
    /// Position jugee de chaque creneau de l'horloge (ms depuis le debut de l'heure), <paramref name="slots"/> dans l'ordre de l'horloge : la position
    /// prevue par la structure, sans compter la duree des elements. Le dernier point de repere rencontre avant le creneau compte :
    /// son heure fixe ou souple (son OffsetMs) ; sinon celle du repere ou du creneau a heure dite qui le precede ; sinon la fin du remplissage
    /// qui le precede (son « jusqu'à », a defaut le prochain repere ou creneau a heure dite, a defaut <paramref name="targetMs"/>, moins 1 ms : le
    /// creneau appartient encore a ce qui finit la) ; sinon 0, le top. Un creneau a heure dite reste un point de repere meme quand il ne place rien
    /// (ecran sans campagne, cas « rien »). <paramref name="targetMs"/> : duree cible de la liste (l'heure ; la cible d'un ecran).
    /// </summary>
    public static int[] JudgedOffsetsMs(IReadOnlyList<ClockSlotDto> slots, int targetMs = HourMs)
    {
        var judged = new int[slots.Count];
        int anchor = 0;
        for (int i = 0; i < slots.Count; i++)
        {
            var s = slots[i];
            if (s.Kind == ClockSlotKind.Marker || s.Timing != 0) anchor = s.OffsetMs;
            judged[i] = anchor;
            if (s.Kind == ClockSlotKind.Fill) anchor = s.FillUntilMs ?? Math.Max(0, (NextTimedOffsetMs(slots, i) ?? targetMs) - 1);
        }
        return judged;
    }

    /// <summary>Prochain repere ou creneau a heure fixe / souple apres le creneau <paramref name="index"/> : la cible d'un remplissage sans « jusqu'à ».</summary>
    private static int? NextTimedOffsetMs(IReadOnlyList<ClockSlotDto> slots, int index)
    {
        for (int j = index + 1; j < slots.Count; j++)
            if (slots[j].Kind == ClockSlotKind.Marker || slots[j].Timing != 0) return slots[j].OffsetMs;
        return null;
    }

    /// <summary>
    /// Instant local de la station a <paramref name="offsetMs"/> du debut de l'heure <paramref name="hourStartUtc"/> : l'addition se fait en UTC, la
    /// conversion ensuite. Les nuits de changement d'heure ne demandent rien de plus : l'heure doublee est jugee deux fois sur la meme heure locale,
    /// l'heure absente n'est portee par aucun instant.
    /// </summary>
    public static DateTime LocalAt(DateTime hourStartUtc, int offsetMs, TimeZoneInfo timeZone)
        => TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc).AddMilliseconds(offsetMs), timeZone);

    // ------------------------------------------------------------------ cas retenu

    /// <summary>
    /// Le cas couvre-t-il l'instant local <paramref name="local"/> ? Jour coche et heure dans la plage, debut inclus, fin exclue. Une plage qui passe
    /// minuit (fin avant le debut) appartient au jour ou elle commence : jour coche et heure a partir du debut, ou veille cochee et heure avant la fin.
    /// Une plage vide (fin egale au debut) ne couvre rien.
    /// </summary>
    public static bool Covers(ClockSlotBranchDto branch, DateTime local)
    {
        if (branch.FromMinute == branch.ToMinute) return false;
        long at = local.TimeOfDay.Ticks, from = branch.FromMinute * TimeSpan.TicksPerMinute, to = branch.ToMinute * TimeSpan.TicksPerMinute;
        int day = (int)local.DayOfWeek;
        bool today = (branch.DaysMask & (1 << day)) != 0;
        if (branch.FromMinute < branch.ToMinute) return today && at >= from && at < to;
        bool yesterday = (branch.DaysMask & (1 << ((day + 6) % 7))) != 0;
        return (today && at >= from) || (yesterday && at < to);
    }

    /// <summary>Index du premier cas qui couvre l'instant local ; -1 si aucun (liste vide, ou sans « Sinon » : donnee abimee).</summary>
    public static int Match(IReadOnlyList<ClockSlotBranchDto>? branches, DateTime local)
    {
        if (branches is null) return -1;
        for (int i = 0; i < branches.Count; i++)
            if (Covers(branches[i], local)) return i;
        return -1;
    }

    /// <summary>
    /// Juge tous les creneaux Condition de l'horloge pour l'heure <paramref name="hourStartUtc"/> (UTC) dans le fuseau de la station : pour chacun, le
    /// cas retenu, la position jugee et l'instant local ; null pour les creneaux d'une autre nature. <paramref name="slots"/> dans l'ordre de l'horloge.
    /// C'est ce que la generation fait avant de derouler l'heure, et ce que l'apercu du poste montre.
    /// </summary>
    public static JudgedCondition?[] Resolve(IReadOnlyList<ClockSlotDto> slots, DateTime hourStartUtc, TimeZoneInfo timeZone, int targetMs = HourMs)
    {
        var result = new JudgedCondition?[slots.Count];
        int[]? judged = null;
        for (int i = 0; i < slots.Count; i++)
        {
            if (slots[i].Kind != ClockSlotKind.Condition) continue;
            judged ??= JudgedOffsetsMs(slots, targetMs);
            var local = LocalAt(hourStartUtc, judged[i], timeZone);
            result[i] = new JudgedCondition(Match(slots[i].Branches, local), judged[i], local);
        }
        return result;
    }

    /// <summary>
    /// Le creneau tel que l'heure le deroule quand le cas <paramref name="branch"/> est retenu : un creneau Element fixe ou Titre tire, meme place,
    /// meme heure fixe ou souple, libelle du cas (a defaut celui du creneau). Cas « rien », index hors liste ou autre nature : le creneau lui-meme.
    /// </summary>
    public static ClockSlotDto Effective(ClockSlotDto slot, int branch)
    {
        if (slot.Kind != ClockSlotKind.Condition || slot.Branches is not { } list || branch < 0 || branch >= list.Count) return slot;
        var b = list[branch];
        string? label = string.IsNullOrWhiteSpace(b.Label) ? slot.Label : b.Label;
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        return b.Kind switch
        {
            ClockSlotKind.Item => slot with { Kind = ClockSlotKind.Item, Label = label, MediaItemId = b.MediaItemId, MusicTemplateId = null, Source = none, FillUntilMs = null, MaxItems = null, Branches = null },
            ClockSlotKind.Pick when b.Source is not null => slot with { Kind = ClockSlotKind.Pick, Label = label, MediaItemId = null, MusicTemplateId = null, Source = b.Source, FillUntilMs = null, MaxItems = null, Branches = null },
            _ => slot,
        };
    }

    /// <summary>
    /// Pour chaque cas du creneau <paramref name="index"/>, le nombre d'heures de la semaine (sur 168 : jour × heure) ou il est retenu, la position
    /// du creneau jugee a chaque heure pleine. Zero : le cas n'est jamais atteint a cette position (heures prises par les cas au-dessus, ou plage qui
    /// ne contient jamais cette minute). Estimation d'editeur, sans date ni fuseau : la generation juge l'instant reel (<see cref="Resolve"/>).
    /// </summary>
    public static int[] Hits(IReadOnlyList<ClockSlotDto> slots, int index, int targetMs = HourMs)
    {
        var branches = slots[index].Branches ?? Array.Empty<ClockSlotBranchDto>();
        var hits = new int[branches.Count];
        if (branches.Count == 0) return hits;
        int offset = JudgedOffsetsMs(slots, targetMs)[index];
        var sunday = new DateTime(2024, 1, 7, 0, 0, 0, DateTimeKind.Unspecified); // un dimanche
        for (int day = 0; day < 7; day++)
            for (int hour = 0; hour < 24; hour++)
            {
                int k = Match(branches, sunday.AddDays(day).AddHours(hour).AddMilliseconds(offset));
                if (k >= 0) hits[k]++;
            }
        return hits;
    }

    // ------------------------------------------------------------------ ecriture : forme enregistree, refus

    /// <summary>
    /// Les cas tels qu'ils s'enregistrent : une fin saisie « 00:00 » vaut minuit en fin de journee (1440) ; le contenu ne garde que ce que sa nature
    /// utilise ; un libelle vide est null ; le cas « Sinon » (contenu : rien) est ajoute en dernier s'il manque. Une liste vide reste vide : un creneau
    /// Condition sans aucun cas est refuse (<see cref="Problem"/>), jamais complete (c'est ce qu'un poste de moins de 1.30 renverrait).
    /// </summary>
    public static IReadOnlyList<ClockSlotBranchDto> Normalize(IReadOnlyList<ClockSlotBranchDto>? branches)
    {
        if (branches is null || branches.Count == 0) return Array.Empty<ClockSlotBranchDto>();
        var list = new List<ClockSlotBranchDto>(branches.Count + 1);
        foreach (var b in branches)
        {
            list.Add(b with
            {
                ToMinute = b.ToMinute == 0 ? DayMinutes : b.ToMinute,
                MediaItemId = b.Kind == ClockSlotKind.Item ? b.MediaItemId : null,
                Source = b.Kind == ClockSlotKind.Pick ? b.Source : null,
                Label = string.IsNullOrWhiteSpace(b.Label) ? null : b.Label.Trim(),
            });
        }
        if (!IsAlways(list[^1])) list.Add(Otherwise());
        return list;
    }

    /// <summary>
    /// Ce qui empeche d'enregistrer le creneau Condition, en une phrase pour l'operateur (« cas 2 : la fin doit différer du début »), ou null s'il
    /// est bon (ou d'une autre nature). Les cas sont lus sous leur forme enregistree (<see cref="Normalize"/>). Le serveur en fait un refus (400), le
    /// poste le dit avant d'envoyer.
    /// </summary>
    public static string? Problem(ClockSlotDto slot)
    {
        if (slot.Kind != ClockSlotKind.Condition) return null;
        var list = Normalize(slot.Branches);
        if (list.Count == 0)
            return "aucun cas (un créneau « Condition » a au moins le cas « Sinon » ; un poste antérieur au contrat 1.30 ne sait pas enregistrer ce créneau : mettez-le à jour)";
        if (list.Count > MaxBranches) return $"{MaxBranches} cas au plus, « Sinon » compris ({list.Count} envoyés)";
        for (int i = 0; i < list.Count; i++)
        {
            var b = list[i];
            bool last = i == list.Count - 1;
            string name = last ? "cas « Sinon »" : $"cas {i + 1}";
            if (b.DaysMask == 0) return $"{name} : cochez au moins un jour";
            if (b.DaysMask is < 0 or > AllDays) return $"{name} : jours invalides ({b.DaysMask})";
            if (b.FromMinute is < 0 or >= DayMinutes || b.ToMinute is < 1 or > DayMinutes) return $"{name} : les heures vont de 00:00 à minuit";
            if (b.FromMinute == b.ToMinute) return $"{name} : la fin doit différer du début";
            if (!last && IsAlways(b)) return $"{name} : un cas valable tous les jours, toute la journée, ne peut être que le dernier (« Sinon »)";
            if (b.Label is { Length: > MaxLabelLength }) return $"{name} : libellé de {MaxLabelLength} caractères au plus";
            switch (b.Kind)
            {
                case null: break;
                case ClockSlotKind.Item when b.MediaItemId is not > 0: return $"{name} : choisissez un élément";
                case ClockSlotKind.Item: break;
                case ClockSlotKind.Pick when IsEmpty(b.Source): return $"{name} : choisissez une catégorie";
                case ClockSlotKind.Pick: break;
                default: return $"{name} : contenu non pris en charge (élément fixe, titre tiré dans une catégorie, ou rien)";
            }
        }
        return null;
    }

    /// <summary>Source absente ou sans aucun critere : un tirage y prendrait n'importe quoi dans la mediatheque.</summary>
    public static bool IsEmpty(PickSourceDto? s)
        => s is null || (s.CategoryId is null && s.VirtualFolderId is null && s.YearFrom is null && s.YearTo is null && s.EnergyMin is null && s.EnergyMax is null
            && string.IsNullOrWhiteSpace(s.Genre) && string.IsNullOrWhiteSpace(s.Mood));

    // ------------------------------------------------------------------ en mots

    private static readonly string[] DayNames = { "dim", "lun", "mar", "mer", "jeu", "ven", "sam" };
    private static readonly int[] WeekOrder = { 1, 2, 3, 4, 5, 6, 0 }; // la semaine commence le lundi

    /// <summary>« lun–ven », « sam, dim », « lun, mer, ven », « tous les jours » : trois jours qui se suivent ou plus font une plage.</summary>
    public static string Days(int daysMask)
    {
        int mask = daysMask & AllDays;
        if (mask == AllDays) return "tous les jours";
        if (mask == 0) return "aucun jour";
        var parts = new List<string>();
        for (int i = 0; i < 7;)
        {
            if ((mask & (1 << WeekOrder[i])) == 0) { i++; continue; }
            int j = i;
            while (j + 1 < 7 && (mask & (1 << WeekOrder[j + 1])) != 0) j++;
            if (j - i >= 2) parts.Add($"{DayNames[WeekOrder[i]]}–{DayNames[WeekOrder[j]]}");
            else for (int k = i; k <= j; k++) parts.Add(DayNames[WeekOrder[k]]);
            i = j + 1;
        }
        return string.Join(", ", parts);
    }

    /// <summary>« 06:30 » ; minuit en fin de journee (1440) se dit « 00:00 », comme il se saisit.</summary>
    public static string Time(int minute)
    {
        int m = ((minute % DayMinutes) + DayMinutes) % DayMinutes;
        return $"{m / 60:00}:{m % 60:00}";
    }

    /// <summary>« 06:30–09:15 », « 23:00–02:00 » (jusqu'au lendemain), « toute la journée ».</summary>
    public static string Hours(int fromMinute, int toMinute)
        => fromMinute == 0 && toMinute == DayMinutes ? "toute la journée" : $"{Time(fromMinute)}–{Time(toMinute)}";

    /// <summary>« lun–ven 06:30–09:15 », « sam, dim toute la journée ».</summary>
    public static string Describe(int daysMask, int fromMinute, int toMinute) => $"{Days(daysMask)} {Hours(fromMinute, toMinute)}";

    /// <summary>Quand le cas vaut : « lun–ven 06:30–09:15 » ; « sinon » pour le cas toujours vrai.</summary>
    public static string Describe(ClockSlotBranchDto branch) => IsAlways(branch) ? "sinon" : Describe(branch.DaysMask, branch.FromMinute, branch.ToMinute);

    /// <summary>Position jugee en mots : « +30:00 », « +59:59 ».</summary>
    public static string Offset(int offsetMs)
    {
        int seconds = Math.Max(0, offsetMs) / 1000;
        return $"+{seconds / 60:00}:{seconds % 60:00}";
    }
}

public sealed record ClockDto(int Id, int StationId, string Code, string Name, string? Color, string? Notes, IReadOnlyList<ClockSlotDto> Slots, int LogListId = 0);

/// <summary>Creneau d'une sequence musicale. Block : numero de bloc de l'heure (1, 2, 3…) que ce creneau alimente, comme les modeles musicaux de mAirList.</summary>
public sealed record MusicTemplateSlotDto(int Id, int Position, string? Label, PickSourceDto Source, int Block = 1);

/// <summary>
/// Une sequence musicale. DeleteBlockers (contrat 1.28) : ce qui empeche aujourd'hui de la supprimer (horloges qui la citent dans un creneau,
/// cases de grille et exceptions de date qui l'affectent), dans les mots du refus de DELETE S/templates/{id} ; vide : elle peut partir ; null :
/// serveur de moins de 1.28, qui ne sait pas supprimer une sequence par l'API. Ignore a l'ecriture (PUT S/templates).
/// </summary>
public sealed record MusicTemplateDto(int Id, int StationId, string Code, string Name, string? Notes, IReadOnlyList<MusicTemplateSlotDto> Slots, IReadOnlyList<string>? DeleteBlockers = null);

/// <summary>
/// Regle et phrases communes de la suppression d'une sequence musicale (contrat 1.28 ; serveur, demonstration du poste, poste) :
/// une sequence part seulement quand plus rien ne la cite. Le serveur en tire le refus de DELETE S/templates/{id} et
/// <see cref="MusicTemplateDto.DeleteBlockers"/> ; la demonstration du poste repond avec les memes mots.
/// </summary>
public static class SequenceDeletion
{
    /// <summary>Premier contrat mineur qui connait DELETE S/templates/{id} et DeleteBlockers : en dessous, le poste grise le geste et n'appelle pas la route.</summary>
    public const int FirstContractMinor = 28;

    public const string TooOld = "Ce serveur est trop ancien pour supprimer une séquence (contrat 1.28 requis) : mettez-le à jour.";

    /// <summary>
    /// Ce qui empeche de supprimer la sequence <paramref name="code"/>, dans l'ordre ou le refus le dit (la premiere raison est celle du refus) :
    /// les horloges qui la citent dans un creneau (<paramref name="clockCodes"/>, deja triees), le nombre de cases de grille qui l'affectent
    /// (toutes listes et toutes rotations), le nombre d'exceptions de date. Vide : elle peut partir.
    /// </summary>
    public static List<string> Blockers(string code, IReadOnlyCollection<string> clockCodes, int gridCells, int dateExceptions)
    {
        var reasons = new List<string>();
        if (clockCodes.Count > 0) reasons.Add($"La séquence {code} sert dans les horloges {string.Join(", ", clockCodes)} : changez ces créneaux d'abord.");
        if (gridCells > 0) reasons.Add($"La séquence {code} est affectée à {gridCells} case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord.");
        if (dateExceptions > 0) reasons.Add($"La séquence {code} sert dans {dateExceptions} exception(s) de date : supprimez-les ou changez-les d'abord.");
        return reasons;
    }
}

/// <summary>Case de la grille hebdomadaire. DayOfWeek : System.DayOfWeek (0 dimanche .. 6 samedi), heure locale de la station.</summary>
/// <summary>MusicTemplateId : sequence musicale de la case (null = celle des creneaux de l'horloge, sinon aucune) ; l'horloge donne la structure, la sequence la couleur.</summary>
public sealed record GridAssignmentDto(int DayOfWeek, int Hour, int ClockId, string Rotation = GridRotation.Default, int LogListId = 0, int? MusicTemplateId = null);

/// <summary>Exception de date : une journee entiere (Hour null) ou une heure precise, en heure locale de la station.</summary>
public sealed record GridExceptionDto(int Id, DateOnly Date, int? Hour, int ClockId, string? Note, int LogListId = 0, int? MusicTemplateId = null);

/// <summary>Regles de rotation d'une station (separations en minutes).</summary>
public sealed record RotationRulesDto(
    int ArtistSeparationMin,
    int TitleSeparationMin,
    int AlbumSeparationMin,
    bool NoConsecutiveSlow,
    int SlowEnergyMax,
    int RandomWindowPercent,
    int HourToleranceSec,
    int TrackSeparationMin = 180,
    /// <summary>Budget de penalite accepte sans assouplissement (0 = regles dures). ADR-0027.</summary>
    int MaxPenalty = 0,
    int TrackPenalty = 100,
    int TitlePenalty = 80,
    int ArtistPenalty = 50,
    int AlbumPenalty = 20,
    int EnergyPenalty = 10);

/// <summary>Regle par categorie (surcharge des separations, plafond par heure).</summary>
public sealed record CategoryRuleDto(int CategoryId, int? TitleSeparationMin, int? ArtistSeparationMin, int? MaxPerHour, int? TrackSeparationMin = null, int? AlbumSeparationMin = null, int? MaxPenalty = null)
{
    public bool IsEmpty => TitleSeparationMin is null && ArtistSeparationMin is null && MaxPerHour is null && TrackSeparationMin is null && AlbumSeparationMin is null && MaxPenalty is null;
}

/// <summary>
/// Ligne d'un log genere. State : 0 planifie, 1 charge dans la playlist. ScreenListId / ScreenName (contrat 1.5, ecrans dans l'heure) : la
/// ligne appartient a l'ecran de cette liste, integre a cette place par un creneau Ecran (libelle de groupe « Écran pub H15 ») ; null sinon.
/// Contrat 1.6 (complement ADR-0014 du 2026-10-01) : Overlay, voix posee pendant la ligne (n'entre pas dans AirLengthMs) ; Duck, baisse de
/// ce qui joue sous la voix d'une ligne voice track.
/// Contrat 1.13 (complement ADR-0014 du 2026-11-02) : VoiceSlotMs, la ligne est un emplacement voice track prevu par l'horloge (valeur = duree
/// nominale) ; vide (« à enregistrer ») tant que MediaItemId est null (Kind Voicetrack, FilePath vide, duree nominale), rempli sinon (le voice
/// track enregistre). Libelle de l'emplacement : SourceLabel. Null = ligne ordinaire (une voix libre posee avant / apres une ligne en est une).
/// </summary>
public sealed record LogEntryDto(
    long Id,
    DateTime HourStartUtc,
    int Position,
    long? MediaItemId,
    ItemKind Kind,
    string Title,
    string Artist,
    string FilePath,
    int DurationMs,
    CuePointsDto Cues,
    int Timing,
    DateTime? FixedTimeUtc,
    DateTime ScheduledAtUtc,
    int AirLengthMs,
    string? SourceLabel,
    string? Note,
    int State,
    int? ScreenListId = null,
    string? ScreenName = null,
    VoiceOverlayDto? Overlay = null,
    VoiceDuckDto? Duck = null,
    int? VoiceSlotMs = null)
{
    /// <summary>Emplacement voice track prevu par l'horloge (vide ou rempli).</summary>
    public bool IsVoiceSlot => VoiceSlotMs is not null;
    /// <summary>Emplacement encore « à enregistrer » : jamais diffuse, retire au chargement de l'heure.</summary>
    public bool IsEmptyVoiceSlot => VoiceSlotMs is not null && MediaItemId is null;
}

/// <summary>
/// Une heure de log : entete, lignes, conflits. State : 0 planifie, 1 charge dans la playlist, 2 (heure d'un ecran, contrat 1.5) integree a
/// l'heure principale par un creneau Ecran : ses lignes y sont recopiees et son evenement InsertList ne l'insere pas une seconde fois.
/// </summary>
public sealed record LogHourDto(
    int StationId,
    DateTime HourStartUtc,
    int? ClockId,
    string? ClockName,
    DateTime? GeneratedAtUtc,
    int PlannedMs,
    int DeltaMs,
    int State,
    IReadOnlyList<LogEntryDto> Entries,
    IReadOnlyList<ScheduleConflictDto> Conflicts,
    int LogListId = 0,
    bool IsManuallyEdited = false,
    string? MusicTemplateName = null,
    /// <summary>Audit (ADR-0031) : version de l'heure, dernier editeur, poste et date.</summary>
    int Version = 1,
    string? EditedBy = null,
    string? EditedFrom = null,
    DateTime? EditedAtUtc = null,
    /// <summary>
    /// Liste principale : temps d'antenne reserve aux ecrans inseres dans l'heure, compris dans PlannedMs et DeltaMs (complement
    /// ADR-0011 du 2026-09-30) ; 0 pour un ecran ou avec un serveur plus ancien.
    /// </summary>
    int ScreensMs = 0,
    /// <summary>
    /// Heure libre (contrat 1.29, <see cref="FreeHourRules"/>) : elle passe en entier, rien n'y est coupe ni saute, meme au-dela
    /// de 60:00, et l'heure suivante reprend calee sur l'heure a sa fin. Liste principale seulement ; faux avec un serveur plus ancien.
    /// </summary>
    bool IsFree = false,
    /// <summary>
    /// Version du log que la playlist d'antenne joue (contrat 1.35, <see cref="LoadedHourReload"/>) : celle de l'heure a son chargement, a
    /// « Régénérer la suite » et a « Recharger l'heure » ; null pour une heure non chargee (ou chargee avant ce suivi), et avec un serveur plus ancien.
    /// <c>Version &gt; LoadedVersion</c> : le log a ete modifie depuis, la playlist passe telle qu'elle etait chargee (<see cref="LoadedHourReload.ChangedSinceLoad"/>).
    /// </summary>
    int? LoadedVersion = null);

/// <summary>Marquer ou demarquer une heure libre (PUT S/log/hours/{hour}/free, contrat 1.29).</summary>
public sealed record FreeHourRequest(bool IsFree);

/// <summary>
/// Heure libre (contrat 1.29, complement ADR-0011 du 2026-11-11) : une heure de la liste principale marquee par l'operateur passe
/// EN ENTIER (rien n'y est coupe ni saute, meme au-dela de 60:00) ; ses heures fixes et souples internes (lignes d'indice 1 et plus) sont retirees,
/// elle part a son top. L'heure suivante reprend CALEE SUR L'HEURE a l'instant ou l'heure libre finit : la ligne prevue a cet instant part a la
/// suite, sans attendre ; ce qui etait prevu avant (top compris) ne passe pas ; les heures fixes et souples plus loin restent. Regles et phrases
/// communes au serveur (chargeur d'antenne, conflits), au poste (bandeau de l'editeur) et a sa demonstration.
/// </summary>
public static class FreeHourRules
{
    /// <summary>Premier contrat mineur qui connait l'heure libre (PUT S/log/hours/{hour}/free, DELETE S/log/hours/{hour}/screens/{listId}) : en dessous, le poste masque les gestes.</summary>
    public const int FirstContractMinor = 29;

    /// <summary>Nom du geste et de l'etat dans l'interface.</summary>
    public const string Label = "Heure libre";

    public const string TooOld = "ce serveur est trop ancien pour les heures libres et le retrait d'un écran d'une heure (contrat 1.29 requis) : mettez-le à jour.";

    /// <summary>
    /// Nombre de lignes de l'heure qui suit l'heure libre qui ne passeront pas quand elle reprend a <paramref name="resumeUtc"/> : celles dont la
    /// suivante aurait deja du commencer (la derniere : dont la fin est passee), dans l'ordre de l'heure. <paramref name="lines"/> : depart prevu et
    /// temps d'antenne de chaque ligne (duree du fichier quand le temps d'antenne est inconnu). La ligne d'indice rendu (s'il y en a une) est celle
    /// prevue a cet instant : elle part a la suite de l'heure libre. Meme regle que la reprise d'une heure entamee au demarrage du serveur.
    /// </summary>
    public static int ExpiredCount(IReadOnlyList<(DateTime StartUtc, int LengthMs)> lines, DateTime resumeUtc)
    {
        int n = 0;
        while (n < lines.Count)
        {
            var end = n + 1 < lines.Count ? lines[n + 1].StartUtc : lines[n].StartUtc.AddMilliseconds(Math.Max(0, lines[n].LengthMs));
            if (end > resumeUtc) break;
            n++;
        }
        return n;
    }

    /// <summary>
    /// Indice de la ligne de reprise de l'heure suivante (= nombre de lignes qui ne passent pas) : <see cref="ExpiredCount"/>, sauf qu'un ecran pub
    /// integre n'est jamais coupe : si la reprise tombe au milieu d'un ecran (<c>ScreenListId</c> egal a celui de la ligne d'avant), l'ecran repasse en
    /// entier depuis son debut, ouverture comprise. Meme regle au chargeur du serveur et au bandeau du poste.
    /// </summary>
    public static int ResumeIndex(IReadOnlyList<(DateTime StartUtc, int LengthMs, int? ScreenListId)> lines, DateTime resumeUtc)
    {
        int n = ExpiredCount(lines.Select(l => (l.StartUtc, l.LengthMs)).ToList(), resumeUtc);
        while (n > 0 && n < lines.Count && lines[n].ScreenListId is { } screen && lines[n - 1].ScreenListId == screen) n--;
        return n;
    }

    /// <summary>Duree d'une heure libre en minutes et secondes (« 63:20 », « 58:05 »).</summary>
    public static string Length(TimeSpan duration)
    {
        long s = (long)Math.Round(Math.Max(0, duration.TotalSeconds));
        return $"{s / 60}:{s % 60:00}";
    }

    /// <summary>Information de duree d'une heure libre qui deborde (conflit HourOverrun, gravite Info) : <paramref name="resumeLocal"/> en heure locale (« 21:03:20 »).</summary>
    public static string Overrun(TimeSpan length, string resumeLocal)
        => $"Heure libre : elle dure {Length(length)} et passera en entier. L'heure suivante reprendra à {resumeLocal}, sur ce qui est prévu à cet instant.";

    public const string OverrunAdvice = "Rien à faire : l'heure suivante reprendra à la fin réelle de l'heure libre, même si elle change (titre ajouté ou retiré, pause), "
        + "sur ce qu'elle prévoit à cet instant ; ce qu'elle prévoyait avant, top compris, ne passera pas. Un événement à heure fixe ne la coupe pas non plus : "
        + "un écran pub inséré à heure fixe passe après la ligne à l'antenne (retirez-le de l'heure s'il ne doit pas passer).";

    /// <summary>
    /// Bandeau de l'editeur sur une heure libre : sa duree, et ce que fera l'heure suivante (<paramref name="nextHour"/> : « 21 h »).
    /// <paramref name="resumeLocal"/> : reprise (« 21:03:20 ») quand l'heure libre deborde, null sinon (l'heure suivante part a son heure) ;
    /// <paramref name="resumeTitle"/> : la ligne prevue a cet instant (null : heure suivante pas encore generee, ou entierement couverte) ;
    /// <paramref name="skipped"/> : les lignes de l'heure suivante qui ne passeront pas, dans l'ordre ; <paramref name="nextLines"/> : son nombre de lignes ;
    /// <paramref name="nextFree"/> : l'heure suivante est libre elle aussi (elle part a la suite, en entier).
    /// </summary>
    public static string Banner(TimeSpan length, string nextHour, string? resumeLocal, string? resumeTitle, IReadOnlyList<string> skipped, int nextLines, bool nextFree = false)
    {
        string head = $"Heure libre : elle dure {Length(length)} et passera en entier.";
        if (resumeLocal is null) return $"{head} L'heure de {nextHour} partira à son heure.";
        if (nextFree) return $"{head} L'heure de {nextHour}, libre elle aussi, partira à la suite, à {resumeLocal}, en entier.";
        if (nextLines > 0 && skipped.Count >= nextLines)
            return $"{head} Elle couvre toute l'heure de {nextHour} : {(nextLines == 1 ? "sa ligne ne passera pas" : $"aucune de ses {nextLines} lignes ne passera")}.";
        string text = $"{head} L'heure de {nextHour} reprendra à {resumeLocal}{(resumeTitle is null ? "" : $" sur « {resumeTitle} »")}";
        if (skipped.Count > 0)
        {
            const int Shown = 4;
            var names = skipped.Take(Shown).Select(t => $"« {t} »").ToList();
            if (skipped.Count > Shown) names.Add(skipped.Count - Shown == 1 ? "1 autre" : $"{skipped.Count - Shown} autres");
            text += skipped.Count == 1 ? $" ; 1 ligne de {nextHour} ne passera pas ({names[0]})" : $" ; {skipped.Count} lignes de {nextHour} ne passeront pas ({string.Join(", ", names)})";
        }
        return text + ".";
    }
}

/// <summary>Deplacer un ecran entier dans son heure (POST S/log/hours/{hour}/screens/{listId}/move, contrat 1.34) : <paramref name="Position"/> = indice
/// voulu dans les lignes de l'heure sans celles de l'ecran ; <paramref name="ExpectedVersion"/> = version de l'heure lue par le poste (409 si elle a change) ;
/// <paramref name="Timing"/> = que faire de l'heure fixe de l'ecran si la ligne qui en herite couperait celle qui la precede (<see cref="ScreenMoveTiming"/>).</summary>
public sealed record ScreenMoveRequest(int Position, int? ExpectedVersion = null, ScreenMoveTiming Timing = ScreenMoveTiming.Ask);

/// <summary>
/// Heure fixe d'un ecran deplace : elle reste au meme instant, la ligne qui prend la place en herite. Si ce repere
/// couperait la ligne d'avant : <see cref="Ask"/> refuse (409, code <see cref="ApiErrorCodes.ScreenMoveCut"/>, rien n'est ecrit), <see cref="KeepFixed"/>
/// garde l'heure fixe (la ligne d'avant est coupee), <see cref="MakeSoft"/> la rend souple (elle attend la fin de la ligne d'avant : pas de coupure).
/// Sans coupure, les trois font la meme chose.
/// </summary>
public enum ScreenMoveTiming { Ask = 0, KeepFixed = 1, MakeSoft = 2 }

/// <summary>
/// Apercu d'un deplacement d'ecran (POST S/log/hours/{hour}/screens/{listId}/move/preview, rien n'est ecrit) : <paramref name="Position"/> = place
/// finale de l'ecran dans l'heure ; <paramref name="FixedTimeUtc"/> = son heure fixe (null sans heure fixe) ; <paramref name="Heir"/> = la ligne qui en
/// heriterait (« Artiste - Titre », null si aucune : l'ecran la perd) ; <paramref name="CutTitle"/> / <paramref name="CutMs"/> = la ligne que le repere
/// couperait et de combien (null / 0 : aucune coupure).
/// </summary>
public sealed record ScreenMovePreviewDto(int Position, DateTime? FixedTimeUtc, string? Heir, string? CutTitle, int CutMs);

/// <summary>
/// Ecrans dans une heure du LOG (contrat 1.34, complement ADR-0026 du 2026-11-17) : retirer un spot de l'ecran depuis l'heure
/// (DELETE S/log/hours/{hour}/screens/{listId}/entries/{entryId}) et deplacer l'ecran entier (POST S/log/hours/{hour}/screens/{listId}/move).
/// </summary>
public static class ScreenInHourRules
{
    /// <summary>Premier contrat mineur qui connait les deux routes : en dessous, le poste grise les gestes avec <see cref="TooOld"/>.</summary>
    public const int FirstContractMinor = 34;

    public const string TooOld = "Ce serveur ne sait pas retirer un spot d'un écran ni déplacer un écran entier depuis l'heure (contrat 1.34 requis) : mettez-le à jour.";

    /// <summary>Phrase commune : un ecran est un bloc, rien ne se glisse au milieu (meme regle que l'edition en direct de la playlist).</summary>
    public const string NotCut = "un écran ne se coupe pas";
}

/// <summary>
/// Bloc d'un ecran dans les lignes d'une heure (complement ADR-0026 du 2026-11-17) : les lignes consecutives du meme ecran (<c>ScreenListId</c>),
/// habillage d'entree et de sortie compris. Regle partagee par le serveur (insertion, deplacement) et le poste (glisser-deposer, Monter / Descendre),
/// generique sur le type de ligne : <c>screen</c> rend l'ecran d'une ligne, null hors ecran.
/// </summary>
public static class ScreenBlocks
{
    /// <summary>Bornes [Start, End[ du bloc qui contient la ligne <paramref name="index"/> ; une ligne hors ecran est son propre bloc.</summary>
    public static (int Start, int End) Range<T>(IReadOnlyList<T> list, int index, Func<T, int?> screen)
    {
        if (index < 0 || index >= list.Count || screen(list[index]) is not { } id) return (index, index + 1);
        int start = index, end = index + 1;
        while (start > 0 && screen(list[start - 1]) == id) start--;
        while (end < list.Count && screen(list[end]) == id) end++;
        return (start, end);
    }

    /// <summary>
    /// Indice d'insertion dans <paramref name="list"/> ramene au bord d'un ecran quand il tombe au milieu de ses lignes : son debut si
    /// <paramref name="before"/>, sa fin sinon. Hors d'un ecran (ou a son bord), l'indice ne bouge pas (borne a [0, Count]).
    /// </summary>
    public static int Snap<T>(IReadOnlyList<T> list, int position, Func<T, int?> screen, bool before)
    {
        position = Math.Clamp(position, 0, list.Count);
        if (position == 0 || position == list.Count || screen(list[position - 1]) is not { } id || screen(list[position]) != id) return position;
        var (start, end) = Range(list, position, screen);
        return before ? start : end;
    }

    /// <summary>Indices des lignes de l'ecran <paramref name="listId"/>, dans l'ordre.</summary>
    public static List<int> Lines<T>(IReadOnlyList<T> list, int listId, Func<T, int?> screen)
    {
        var at = new List<int>();
        for (int i = 0; i < list.Count; i++) if (screen(list[i]) == listId) at.Add(i);
        return at;
    }

    /// <summary>Vrai si les lignes de l'ecran sont d'un seul tenant (au moins une).</summary>
    public static bool IsContiguous<T>(IReadOnlyList<T> list, int listId, Func<T, int?> screen)
    {
        var at = Lines(list, listId, screen);
        return at.Count > 0 && at[^1] - at[0] + 1 == at.Count;
    }
}

/// <summary>
/// Heure libre, suite (contrat 1.31, complement ADR-0011 du 2026-11-17) : une heure deja chargee dans la playlist d'antenne se marque (ou se
/// demarque) tant qu'elle n'a pas commence. Le serveur applique la regle a ses lignes en attente (heures fixes et souples internes retirees, son top garde), sans
/// toucher a ce qui joue ni a ce qui part dans moins de <see cref="ImminentGuard"/>, et refuse avec la raison sinon. Meme route que l'heure planifiee
/// (PUT S/log/hours/{hour}/free).
/// </summary>
public static class FreeHourOnAirRules
{
    /// <summary>Premier contrat mineur qui marque une heure deja chargee : en dessous, le poste grise le geste sur une heure chargee, comme avant.</summary>
    public const int FirstContractMinor = 31;

    /// <summary>Une heure dont la premiere ligne part dans moins de ce delai a commence pour le marquage (meme garde que les gestes du direct).</summary>
    public static readonly TimeSpan ImminentGuard = LoadedHourRegeneration.ImminentGuard;

    public const string TooOld = "ce serveur est trop ancien pour passer en heure libre une heure déjà chargée dans la playlist d'antenne (contrat 1.31 requis) : mettez-le à jour.";

    /// <summary>
    /// L'heure chargee peut-elle encore etre marquee, d'apres l'horloge seule (le poste grise le geste au-dela) : son top est a plus de
    /// <see cref="ImminentGuard"/>. Le serveur juge sur la playlist (une heure chargee « en suivant » part avant son heure) et dit la raison d'un refus.
    /// </summary>
    public static bool BeforeItsStart(DateTime hourStartUtc, DateTime nowUtc) => hourStartUtc - nowUtc >= ImminentGuard;
}

/// <summary>
/// Rapport d'une generation : ce qui a ete produit et tous les conflits, jamais masques. Generation de toutes les listes (ecrans puis
/// principale, complement ADR-0020 du 2026-09-30) : les compteurs sont les totaux et Lists detaille chaque liste.
/// </summary>
public sealed record GenerationReportDto(
    int StationId,
    DateTime FromUtc,
    DateTime ToUtc,
    int HoursGenerated,
    int HoursSkipped,
    int Entries,
    IReadOnlyList<ScheduleConflictDto> Conflicts,
    double ElapsedSeconds,
    IReadOnlyList<GenerationListReportDto>? Lists = null)
{
    public int Errors => Conflicts.Count(c => c.Severity == ConflictSeverity.Error);
    public int Warnings => Conflicts.Count(c => c.Severity == ConflictSeverity.Warning);
}

/// <summary>
/// Rotation d'une case de grille : « default » vaut toutes les semaines ; « w2of3 » = 2e semaine d'un cycle de 3 ;
/// « month-first » / « month-last » = premier / dernier jour de ce nom dans le mois (1er lundi, dernier vendredi).
/// Le cycle de semaines est compte depuis le lundi 1er janvier 2024 (semaine ISO 1) : aucune rupture au changement d'annee.
/// </summary>
public static class GridRotation
{
    public const string Default = "default";
    public const string MonthFirst = "month-first";
    public const string MonthLast = "month-last";
    private static readonly DateOnly Epoch = new(2024, 1, 1); // lundi

    /// <summary>Toutes les rotations proposees, la plus generale d'abord.</summary>
    public static IReadOnlyList<string> All { get; } = BuildAll();

    private static IReadOnlyList<string> BuildAll()
    {
        var list = new List<string> { Default };
        for (int n = 2; n <= 4; n++) for (int k = 1; k <= n; k++) list.Add($"w{k}of{n}");
        list.Add(MonthFirst);
        list.Add(MonthLast);
        return list;
    }

    public static bool IsValid(string? key) => key is not null && All.Contains(key, StringComparer.OrdinalIgnoreCase);

    /// <summary>Numero de semaine dans le cycle (1..n) pour la date, ou null si la cle n'est pas une rotation de semaines.</summary>
    public static (int Week, int Of)? WeekCycle(string key)
    {
        if (key.Length < 5 || key[0] != 'w') return null;
        int of = key.IndexOf("of", StringComparison.OrdinalIgnoreCase);
        if (of < 2 || !int.TryParse(key.AsSpan(1, of - 1), out int k) || !int.TryParse(key.AsSpan(of + 2), out int n) || n < 2 || k < 1 || k > n) return null;
        return (k, n);
    }

    /// <summary>La case s'applique-t-elle a cette date locale ?</summary>
    public static bool Matches(string key, DateOnly date)
    {
        if (string.Equals(key, Default, StringComparison.OrdinalIgnoreCase)) return true;
        if (string.Equals(key, MonthFirst, StringComparison.OrdinalIgnoreCase)) return date.Day <= 7;
        if (string.Equals(key, MonthLast, StringComparison.OrdinalIgnoreCase)) return date.Day > DateTime.DaysInMonth(date.Year, date.Month) - 7;
        if (WeekCycle(key) is { } c) return (WeekIndex(date) % c.Of) + 1 == c.Week;
        return false;
    }

    /// <summary>Semaines ecoulees depuis le lundi 1er janvier 2024 (les semaines commencent le lundi).</summary>
    public static int WeekIndex(DateOnly date) => Math.Max(0, date.DayNumber - Epoch.DayNumber) / 7;

    /// <summary>Priorite de resolution : une rotation mensuelle bat une rotation de semaines, qui bat la valeur par defaut.</summary>
    public static int Specificity(string key) => key.Equals(Default, StringComparison.OrdinalIgnoreCase) ? 0 : WeekCycle(key) is not null ? 1 : 2;

    public static string Label(string key)
    {
        if (string.Equals(key, Default, StringComparison.OrdinalIgnoreCase)) return "Toutes les semaines";
        if (string.Equals(key, MonthFirst, StringComparison.OrdinalIgnoreCase)) return "1er du mois";
        if (string.Equals(key, MonthLast, StringComparison.OrdinalIgnoreCase)) return "Dernier du mois";
        if (WeekCycle(key) is { } c) return $"Semaine {c.Week} sur {c.Of}";
        return key;
    }
}

/// <summary>Liste de log separee : la liste principale a l'identifiant 0 et n'est pas stockee ; les autres (ecrans pub…) sont des lignes.</summary>
public sealed record LogListDto(int Id, int StationId, string Code, string Name, int? InsertOffsetMin, int SortOrder, int? TargetMs = null)
{
    public const int MainId = 0;
    public static LogListDto Main(int stationId) => new(MainId, stationId, "MAIN", "Liste principale", null, -1);
    public bool IsMain => Id == MainId;
}

/// <summary>Une heure de l'apercu de generation : ce qui existe et ce que la grille donnerait.</summary>
public sealed record GenerationPreviewHourDto(DateTime HourStartUtc, int? ClockId, string? ClockName, bool Exists, int State, bool IsManuallyEdited, string? ExceptionNote, int? MusicTemplateId = null, string? MusicTemplateName = null);

public sealed record GenerationPreviewDto(int StationId, int LogListId, DateTime FromUtc, DateTime ToUtc, IReadOnlyList<GenerationPreviewHourDto> Hours);

/// <summary>Une liste dans le rapport d'une generation de toutes les listes : heures generees, ignorees, elements.</summary>
public sealed record GenerationListReportDto(int LogListId, string Code, string Name, int HoursGenerated, int HoursSkipped, int Entries);

// ------------------------------------------------------------------ regenerer la suite d'une heure chargee (contrat 1.26)

/// <summary>
/// « Régénérer la suite » d'une heure deja chargee dans la playlist d'antenne (contrat 1.26, complement ADR-0011 du 2026-11-08). Confirmed faux :
/// apercu, rien n'est ecrit ni retire ; vrai : la suite de l'heure est tiree a nouveau et remplace, dans la playlist, les lignes a venir de l'heure
/// venues du log que personne n'a retouchees, jusqu'a la premiere ligne gardee. PreviewToken : celui de l'apercu confirme ; la playlist a change
/// depuis (autre suite, ligne partie, retouche) : refus, rien ne bouge. Absent : pas de comparaison (appel direct a l'API).
/// </summary>
public sealed record LoadedHourRegenerationRequest(bool Confirmed = false, string? PreviewToken = null);

/// <summary>
/// Une ligne de l'apercu ou du resultat : ligne de playlist (null si elle n'y est pas), nature, titre, artiste, depart prevu, temps d'antenne et,
/// pour une ligne gardee, pourquoi (<see cref="LoadedHourRegeneration"/>).
/// </summary>
public sealed record LoadedHourLineDto(long? PlaylistEntryId, ItemKind Kind, string Title, string Artist, DateTime? StartUtc, int AirLengthMs, string? Reason = null);

/// <summary>
/// Apercu ou resultat de « Régénérer la suite » (contrat 1.26). <paramref name="Refusal"/> : pourquoi rien ne peut se faire (rien n'a bouge).
/// Sinon <paramref name="FromUtc"/> est l'instant ou la suite regeneree commence (fin de ce qui joue et de ce qui est garde devant),
/// <paramref name="UntilUtc"/> celui ou elle s'arrete, au depart de la premiere ligne gardee qui suit (null : jusqu'a la fin de l'heure),
/// <paramref name="Untouched"/> le nombre de lignes de l'heure qui suivent cet arret et ne changent pas, <paramref name="Replaced"/> les lignes a
/// venir remplacees (ou qui le seront), <paramref name="Kept"/> les lignes a venir de l'heure gardees avec leur raison, <paramref name="Done"/> le
/// nombre de lignes de l'heure deja passees ou a l'antenne (jamais touchees), <paramref name="Added"/> les lignes tirees (resultat seulement).
/// Horloge et sequence : celles que la grille donne maintenant a l'heure. ConfirmQuestion / ConfirmDetail : les phrases de la confirmation, ecrites
/// par le serveur dans l'apercu ; <paramref name="PreviewToken"/> : a renvoyer avec la confirmation.
/// </summary>
public sealed record LoadedHourRegenerationDto(
    DateTime HourStartUtc,
    bool Applied,
    string? Refusal,
    DateTime? FromUtc,
    string? ClockName,
    string? SequenceName,
    int Done,
    IReadOnlyList<LoadedHourLineDto> Replaced,
    IReadOnlyList<LoadedHourLineDto> Kept,
    IReadOnlyList<LoadedHourLineDto> Added,
    IReadOnlyList<ScheduleConflictDto> Conflicts,
    string? Message = null,
    string? ConfirmQuestion = null,
    string? ConfirmDetail = null,
    DateTime? UntilUtc = null,
    int Untouched = 0,
    string? PreviewToken = null)
{
    public int Errors => Conflicts.Count(c => c.Severity == ConflictSeverity.Error);
    public int Warnings => Conflicts.Count(c => c.Severity == ConflictSeverity.Warning);

    /// <summary>Refus sans rien d'autre (heure inconnue, pas chargee, studio local…).</summary>
    public static LoadedHourRegenerationDto Refused(DateTime hourStartUtc, string refusal) => new(hourStartUtc, false, refusal, null, null, null, 0,
        Array.Empty<LoadedHourLineDto>(), Array.Empty<LoadedHourLineDto>(), Array.Empty<LoadedHourLineDto>(), Array.Empty<ScheduleConflictDto>());
}

/// <summary>Regles et phrases communes de « Régénérer la suite » (serveur, demonstration du poste, poste).</summary>
public static class LoadedHourRegeneration
{
    /// <summary>Premier contrat mineur qui connait POST S/log/hours/{hour}/regenerate-loaded : en dessous, le poste grise le geste.</summary>
    public const int FirstContractMinor = 26;

    /// <summary>Une ligne qui doit partir dans moins de ce delai n'est jamais remplacee (son enchainement va s'armer).</summary>
    public static readonly TimeSpan ImminentGuard = TimeSpan.FromSeconds(20);

    /// <summary>Droits du geste : generer (la suite est un tirage) et charger les heures (elle entre dans la playlist d'antenne).</summary>
    public static readonly IReadOnlyList<string> Permissions = new[] { Perm.ProgrammationGenerer, Perm.AntenneHeures };

    public const string TooOld = "ce serveur est trop ancien pour régénérer une heure chargée (contrat 1.26 requis) : mettez-le à jour.";
    public const string PreviewChanged = "la playlist a changé depuis l'aperçu (une ligne est partie, a été retouchée ou ajoutée) : rien n'a été remplacé, relisez l'aperçu";

    // Raisons d'une ligne a venir gardee telle quelle.
    public const string KeptManual = "ajouté à la main";
    public const string KeptMoved = "déplacé à la main";
    public const string KeptCues = "marqueurs retouchés à la main";
    public const string KeptVoice = "voix enregistrée";
    public const string KeptNextToVoice = "enchaîné avec une voix enregistrée";
    public const string KeptImminent = "part dans quelques secondes";
    public const string KeptPreloaded = "déjà préchargé à l'antenne";
    public const string KeptScreenStarted = "écran pub déjà commencé";
    public const string KeptScreenSplit = "écran pub à cheval sur une ligne gardée";
    public const string KeptScreenInserted = "écran pub inséré par son événement";
    public const string KeptUnknown = "inconnu du log de l'heure";
    public const string KeptFiller = "bouche-trou de l'automation";
    public const string KeptAfterStop = "après une ligne gardée";
    public const string KeptAnnounced = "annoncé par les extraits à venir";
    public const string KeptAfterPassed = "après une ligne déjà passée au milieu de l'heure";
    public const string KeptOther = "hors de cette heure";

    /// <summary>« Régénérer la suite de l'heure 14:00 ? ».</summary>
    public static string Question(string hourLabel) => $"Régénérer la suite de l'heure {hourLabel} ?";

    /// <summary>
    /// Ce que l'operateur doit savoir avant de confirmer : a partir de quand, combien de lignes tirees a nouveau et avec quoi, ou la suite s'arrete
    /// (<paramref name="untilLocal"/>, avant la ligne gardee <paramref name="stop"/>, les <paramref name="untouched"/> lignes suivantes ne changent pas),
    /// ce qui ne bouge pas (ce qui joue, le deja passe, les lignes gardees et pourquoi, les heures suivantes). Heures locales de la station (« 14:23:40 »).
    /// </summary>
    public static string Detail(string fromLocal, int replaced, string? clockName, int done, IReadOnlyList<LoadedHourLineDto> kept,
        string? untilLocal = null, LoadedHourLineDto? stop = null, int untouched = 0)
    {
        string what = replaced == 1 ? "l'élément à venir de l'heure est tiré à nouveau" : $"les {replaced} éléments à venir de l'heure sont tirés à nouveau";
        string clock = string.IsNullOrWhiteSpace(clockName) ? "avec la grille" : $"avec l'horloge « {clockName.Trim()} »";
        var parts = new List<string> { $"À partir de {fromLocal}, {what} {clock} et les règles actuelles, puis remplacés dans la playlist d'antenne." };
        if (untilLocal is not null && stop is not null)
        {
            string after = untouched switch { 0 => "", 1 => " : l'élément de l'heure qui suit ne change pas", _ => $" : les {untouched} éléments de l'heure qui suivent ne changent pas" };
            parts.Add($"La suite s'arrête à {untilLocal}, avant « {MediaDeleteRules.Label(stop.Artist, stop.Title)} » ({stop.Reason ?? KeptOther}){after}.");
        }
        string past = done switch { 0 => "", 1 => " ; l'élément déjà passé de l'heure non plus", _ => $" ; les {done} éléments déjà passés de l'heure non plus" };
        parts.Add($"Ce qui est à l'antenne va au bout et n'est pas touché{past}.");
        var named = kept.Where(k => k.Reason != KeptAfterStop && (stop is null || k.PlaylistEntryId != stop.PlaylistEntryId)).ToList();
        if (named.Count > 0)
        {
            const int Shown = 4;
            var list = named.Take(Shown).Select(k => $"« {MediaDeleteRules.Label(k.Artist, k.Title)} » ({k.Reason ?? KeptOther})").ToList();
            if (named.Count > Shown) list.Add(named.Count - Shown == 1 ? "1 autre" : $"{named.Count - Shown} autres");
            parts.Add($"Restent aussi en place : {string.Join(", ", list)}.");
        }
        parts.Add("Les heures suivantes ne bougent pas.");
        return string.Join(" ", parts);
    }
}



// ------------------------------------------------------------------ log modifiable apres chargement et « Recharger l'heure » (contrat 1.35)

/// <summary>
/// « Recharger l'heure » (POST S/log/hours/{hour}/reload, contrat 1.35, complement ADR-0011 du 2026-11-17) : la playlist d'antenne d'une heure chargee
/// est rapprochee de son log modifie depuis le chargement. Confirmed faux : apercu, rien n'est ecrit ni retire (avec un PreviewToken) ; vrai : le
/// rapprochement est fait, a condition que l'apercu confirme (PreviewToken) decrive encore les memes changements. KeepManual : les lignes ajoutees a la
/// main dans la playlist restent (vrai par defaut ; faux les retire avec le reste).
/// </summary>
public sealed record LoadedHourReloadRequest(bool Confirmed = false, string? PreviewToken = null, bool KeepManual = true);

/// <summary>
/// Apercu ou resultat de « Recharger l'heure » (contrat 1.35). <paramref name="Refusal"/> : pourquoi rien ne peut se faire (rien n'a bouge). Sinon :
/// <paramref name="Added"/> les lignes du log qui entrent dans la playlist, <paramref name="Removed"/> les lignes de playlist qui en sortent (ligne retiree
/// ou remplacee dans le log, ajout a la main sans KeepManual), <paramref name="Moved"/> celles qui changent de place, <paramref name="Retimed"/> celles dont
/// l'heure imposee change, <paramref name="Kept"/> les lignes ajoutees a la main gardees (avec leur raison), <paramref name="TooLate"/> les lignes ajoutees
/// au log apres leur place (elles ne passent pas, le log le note), <paramref name="Frozen"/> le nombre de lignes de l'heure qui ne bougent pas (deja
/// passees, a l'antenne, prechargees ou sur le point de partir), <paramref name="FromUtc"/> le depart prevu de la premiere ligne qui peut changer.
/// <paramref name="Warnings"/> : ce que l'operateur doit savoir (voix calee sur une voisine qui change). ConfirmQuestion / ConfirmDetail : les phrases de la
/// confirmation, ecrites par le serveur dans l'apercu ; <paramref name="PreviewToken"/> : a renvoyer avec la confirmation.
/// </summary>
public sealed record LoadedHourReloadDto(
    DateTime HourStartUtc,
    bool Applied,
    string? Refusal,
    DateTime? FromUtc,
    int Frozen,
    IReadOnlyList<LoadedHourLineDto> Added,
    IReadOnlyList<LoadedHourLineDto> Removed,
    IReadOnlyList<LoadedHourLineDto> Moved,
    IReadOnlyList<LoadedHourLineDto> Retimed,
    IReadOnlyList<LoadedHourLineDto> Kept,
    IReadOnlyList<LoadedHourLineDto> TooLate,
    IReadOnlyList<string> Warnings,
    string? Message = null,
    string? ConfirmQuestion = null,
    string? ConfirmDetail = null,
    string? PreviewToken = null)
{
    /// <summary>Un spot sort de la playlist : la confirmation est destructive et le nomme.</summary>
    public bool RemovesSpot => Removed.Any(r => r.Kind == ItemKind.Ad);

    /// <summary>Le rechargement change la playlist d'antenne (sinon il ne fait que mettre le log a jour : lignes trop tardives, suivi).</summary>
    public bool ChangesPlaylist => Added.Count + Removed.Count + Moved.Count + Retimed.Count > 0;

    /// <summary>Refus sans rien d'autre (heure inconnue, pas chargee, studio local…).</summary>
    public static LoadedHourReloadDto Refused(DateTime hourStartUtc, string refusal) => new(hourStartUtc, false, refusal, null, 0,
        Array.Empty<LoadedHourLineDto>(), Array.Empty<LoadedHourLineDto>(), Array.Empty<LoadedHourLineDto>(), Array.Empty<LoadedHourLineDto>(),
        Array.Empty<LoadedHourLineDto>(), Array.Empty<LoadedHourLineDto>(), Array.Empty<string>());
}

/// <summary>
/// Log modifiable sur une heure deja chargee et « Recharger l'heure » (contrat 1.35, complement ADR-0011 du 2026-11-17) : regles et phrases
/// communes au serveur et au poste. Le log d'une heure chargee de la liste principale se modifie comme celui d'une heure planifiee (remplacer, retirer,
/// deplacer, inserer) ; la playlist d'antenne ne change pas tant que l'operateur ne recharge pas l'heure : rien ne bouge a l'antenne sans son geste.
/// </summary>
public static class LoadedHourReload
{
    /// <summary>Premier contrat mineur qui connait le log modifiable d'une heure chargee et POST S/log/hours/{hour}/reload : en dessous, le log d'une heure chargee reste en lecture seule.</summary>
    public const int FirstContractMinor = 35;

    /// <summary>Droit du geste : la playlist d'antenne change, comme « Charger une heure ».</summary>
    public static readonly IReadOnlyList<string> Permissions = new[] { Perm.AntenneHeures };

    /// <summary>Libelles de l'interface.</summary>
    public const string Label = "Recharger l'heure";
    public const string ChangedChip = "LOG MODIFIÉ";

    public const string TooOld = "ce serveur est trop ancien pour modifier le log d'une heure déjà chargée et la recharger (contrat 1.35 requis) : mettez-le à jour.";
    public const string PreviewChanged = "la playlist ou le log ont changé depuis l'aperçu (une ligne est partie, a été retouchée, ajoutée ou retirée) : rien n'a été rechargé, relisez l'aperçu";

    /// <summary>Note d'une ligne ajoutee au log apres sa place : elle ne passe pas.</summary>
    /// <summary>Refus de « Régénérer la suite » sur une heure dont le LOG a ete modifie depuis son chargement.</summary>
    public const string RegenerateAfterEdit = "le LOG de cette heure a été modifié depuis son chargement : rechargez d'abord l'heure (« Recharger l'heure »), ou annulez vos retouches. Rien n'a été régénéré";

    public const string TooLateNote = "non diffusé : ajouté au LOG après son passage";
    /// <summary>Note d'une ligne ajoutee au log dont l'element n'est plus jouable (supprime de la mediatheque, fichier manquant, hors diffusion) : elle n'entre pas.</summary>
    public const string MissingNote = "non diffusé : élément absent de la médiathèque";
    /// <summary>Raison d'une ligne de <see cref="LoadedHourReloadDto.TooLate"/> dont l'element n'est plus jouable.</summary>
    public const string MissingReason = "élément absent de la médiathèque";

    /// <summary>Note d'information ecrite a chaque modification du log d'une heure chargee.</summary>
    public const string EditedWhileLoaded = "Heure déjà chargée : la playlist d'antenne passe telle qu'elle était chargée. « Recharger l'heure » y applique les modifications du LOG.";

    /// <summary>Le log de l'heure a ete modifie depuis son chargement : la playlist ne le suit pas encore.</summary>
    public static bool ChangedSinceLoad(LogHourDto hour) => hour.State == 1 && hour.LogListId == LogListDto.MainId && hour.LoadedVersion is { } loaded && hour.Version > loaded;

    // Raisons d'une ligne gardee.
    public const string KeptManual = "ajouté à la main dans la playlist";
    public const string KeptFiller = "bouche-trou de l'automation";
    public const string KeptUnknown = "inconnu du LOG de l'heure";
    public const string KeptOther = "hors de cette heure";

    /// <summary>« Recharger l'heure 14:00 ? ».</summary>
    public static string Question(string hourLabel) => $"Recharger l'heure {hourLabel} ?";

    /// <summary>
    /// Ce que l'operateur doit savoir avant de confirmer : a partir de quand la playlist change, ce qui entre, sort (spots nommes), change de place ou
    /// d'heure imposee, ce qui ne passera pas, ce qui reste, et ce qui ne bouge jamais. Heures locales de la station (« 14:23:40 »).
    /// </summary>
    public static string Detail(string? fromLocal, int frozen, IReadOnlyList<LoadedHourLineDto> added, IReadOnlyList<LoadedHourLineDto> removed,
        IReadOnlyList<LoadedHourLineDto> moved, IReadOnlyList<LoadedHourLineDto> retimed, IReadOnlyList<LoadedHourLineDto> kept, IReadOnlyList<LoadedHourLineDto> tooLate)
    {
        static string Names(IReadOnlyList<LoadedHourLineDto> lines)
        {
            const int Shown = 4;
            var list = lines.Take(Shown).Select(l => (l.Kind == ItemKind.Ad ? "spot " : "") + $"« {MediaDeleteRules.Label(l.Artist, l.Title)} »").ToList();
            if (lines.Count > Shown) list.Add(lines.Count - Shown == 1 ? "1 autre" : $"{lines.Count - Shown} autres");
            return string.Join(", ", list);
        }
        var parts = new List<string> { fromLocal is null ? "La playlist d'antenne de l'heure suit le LOG." : $"À partir de {fromLocal}, la playlist d'antenne de l'heure suit le LOG." };
        if (added.Count > 0) parts.Add($"Entre{(added.Count > 1 ? "nt" : "")} : {Names(added)}.");
        if (removed.Count > 0) parts.Add($"Sor{(removed.Count > 1 ? "tent" : "t")} : {Names(removed)}.");
        if (moved.Count > 0) parts.Add($"Change{(moved.Count > 1 ? "nt" : "")} de place : {Names(moved)}.");
        if (retimed.Count > 0) parts.Add($"Heure imposée changée : {Names(retimed)}.");
        var late = tooLate.Where(l => l.Reason is null).ToList();
        var absent = tooLate.Where(l => l.Reason is not null).ToList();
        if (late.Count > 0) parts.Add($"Ne passe{(late.Count > 1 ? "nt" : "")} pas (ajouté{(late.Count > 1 ? "s" : "")} au LOG avant ce qui est déjà parti) : {Names(late)}.");
        if (absent.Count > 0) parts.Add($"N'entre{(absent.Count > 1 ? "nt" : "")} pas ({MissingReason}) : {Names(absent)}.");
        if (kept.Count > 0) parts.Add($"Reste{(kept.Count > 1 ? "nt" : "")} à leur place : {Names(kept)} ({kept[0].Reason ?? KeptManual}).");
        string past = frozen switch { 0 => "", 1 => " ; l'élément de l'heure déjà passé, à l'antenne ou préchargé non plus", _ => $" ; les {frozen} éléments de l'heure déjà passés, à l'antenne, préchargés ou sur le point de partir non plus" };
        parts.Add($"Ce qui est à l'antenne va au bout et n'est pas touché{past}. Les autres heures ne bougent pas.");
        return string.Join(" ", parts);
    }
}

/// <summary>
/// Demande de generation (API et client). KeepManual : ne pas ecraser les heures modifiees a la main. AllLists (complement ADR-0020 du
/// 2026-09-30) : toutes les listes de la station, ecrans d'abord puis la principale ; absent (poste plus ancien), la liste principale
/// (LogListId 0) vaut toutes les listes et un ecran se genere seul. JobToken (contrat 1.27) : jeton choisi par le poste au lancement d'une
/// generation suivie (POST S/log/generate/jobs) ; la meme demande renvoyee avec le meme jeton (reponse perdue, rejeu) rend la meme generation au
/// lieu d'en lancer une seconde (une autre demande avec le meme jeton n'est jamais prise pour elle). HourFrom / HourTo (contrat 1.27) : plage
/// d'heures locales de la station appliquee a chaque jour de la periode (HourTo incluse, 0 a 23) ; absentes, toute la journee. Une seule
/// generation couvre ainsi « de 06:00 à 10:00 pendant 7 jours ». Le poste ne les envoie qu'a un serveur 1.27 : un serveur plus ancien les
/// ignorerait et genererait les journees entieres.
/// </summary>
public sealed record GenerationRequestDto(DateTime FromUtc, DateTime ToUtc, bool Overwrite = true, bool KeepManual = false, int? Seed = null, int LogListId = 0, bool? AllLists = null,
    string? JobToken = null, int? HourFrom = null, int? HourTo = null)
{
    /// <summary>Toutes les listes : demande explicite, sinon quand la liste demandee est la principale.</summary>
    public bool GeneratesAllLists => AllLists ?? LogListId == LogListDto.MainId;
}

// ------------------------------------------------------------------ generation suivie en tache de fond (contrat 1.27)

/// <summary>Etat d'une generation suivie (contrat 1.27) : en cours, terminee (rapport), interrompue (erreur, avec ce qui est deja ecrit).</summary>
public enum GenerationJobState { Running = 0, Succeeded = 1, Failed = 2 }

/// <summary>
/// Etape d'une generation suivie : lecture de la grille, de la mediatheque et de l'historique d'une liste, tirage heure par heure, ecriture des heures
/// de la liste en base, recalcul de la duree des heures principales gardees (ecrans generes), terminee.
/// </summary>
public enum GenerationStep { Preparing = 0, Generating = 1, Saving = 2, Finishing = 3, Done = 4 }

/// <summary>
/// Generation suivie en tache de fond (contrat 1.27, complement ADR-0011 du 2026-11-09) : POST S/log/generate/jobs la lance et rend 202 avec cet
/// etat sans attendre la fin ; GET S/log/generate/jobs/{id} et GET S/log/generate/jobs/current le relisent. La generation ne depend jamais de la
/// requete qui l'a lancee : un poste qui coupe, se ferme ou perd le reseau la retrouve ici. <paramref name="HoursTotal"/> : heures a parcourir,
/// toutes listes comprises (heures de la periode × listes) ; <paramref name="HoursDone"/> : celles deja parcourues (tirees ou laissees telles
/// quelles) ; <paramref name="ListName"/>, <paramref name="ListIndex"/> (a partir de 1) et <paramref name="ListCount"/> : la liste en cours ;
/// <paramref name="HourUtc"/> : la derniere heure tiree. <paramref name="Report"/> : le rapport final (Succeeded), null sinon ; <paramref name="Error"/>
/// (Failed) : pourquoi elle s'est arretee et ce qui est deja ecrit (les listes terminees le restent, la liste en cours n'est pas modifiee).
/// <paramref name="Request"/> : la demande telle que le serveur l'a recue (periode, liste, options, jeton du poste).
/// </summary>
public sealed record GenerationJobDto(
    string Id,
    int StationId,
    GenerationJobState State,
    string RequestedBy,
    string? RequestedFrom,
    DateTime StartedUtc,
    DateTime? FinishedUtc,
    GenerationRequestDto Request,
    GenerationStep Step,
    int HoursTotal,
    int HoursDone,
    string? ListName = null,
    int ListIndex = 0,
    int ListCount = 0,
    DateTime? HourUtc = null,
    GenerationReportDto? Report = null,
    string? Error = null);

/// <summary>Regles et phrases communes de la generation suivie (serveur, poste, demonstration du poste).</summary>
public static class TrackedGeneration
{
    /// <summary>Premier contrat mineur qui connait POST S/log/generate/jobs : en dessous, le poste garde l'ancienne route avec un delai long.</summary>
    public const int FirstContractMinor = 27;

    /// <summary>Periode la plus longue d'une generation lancee par un poste (POST S/log/generate/jobs et POST S/log/generate) : au-dela, 400.</summary>
    public const int MaxDays = 62;

    /// <summary>Refus d'une periode trop longue (serveur, 400) et rappel du dialogue.</summary>
    public const string TooLong = "62 jours au plus par génération : découpez la période.";

    /// <summary>
    /// Plage d'heures d'une demande : null pour la journee entiere ; sinon (debut, fin incluse). ArgumentException si elle est incomplete ou hors
    /// de 0 a 23, ou si la fin precede le debut.
    /// </summary>
    public static (int From, int To)? Window(GenerationRequestDto request)
    {
        if (request.HourFrom is null && request.HourTo is null) return null;
        if (request.HourFrom is not { } from || request.HourTo is not { } to || from is < 0 or > 23 || to is < 0 or > 23 || to < from)
            throw new ArgumentException("Plage d'heures invalide : de 0 à 23, la fin (incluse) après le début.");
        return from == 0 && to == 23 ? null : (from, to);
    }

    /// <summary>L'heure (UTC) tombe dans la plage d'heures locales (fin incluse) dans le fuseau de la station ; toujours vrai sans plage.</summary>
    public static bool InWindow(DateTime hourUtc, TimeZoneInfo tz, (int From, int To)? window)
    {
        if (window is not { } w) return true;
        int h = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(hourUtc, DateTimeKind.Utc), tz).Hour;
        return h >= w.From && h <= w.To;
    }

    private static readonly System.Globalization.CultureInfo Fr = System.Globalization.CultureInfo.GetCultureInfo("fr-FR");

    /// <summary>Part faite, de 0 a 1 (heures parcourues sur heures a parcourir ; 1 une fois terminee).</summary>
    public static double Fraction(GenerationJobDto job)
        => job.State != GenerationJobState.Running ? 1 : job.HoursTotal <= 0 ? 0 : Math.Clamp((double)job.HoursDone / job.HoursTotal, 0, 1);

    private static string Heures(int n) => n > 1 ? $"{n} heures" : $"{n} heure";

    /// <summary>« jeu. 19/11 14:00 » dans le fuseau de la station.</summary>
    public static string Hour(DateTime utc, TimeZoneInfo tz)
    {
        var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), tz);
        return local.ToString("ddd dd/MM HH:mm", Fr);
    }

    /// <summary>« 12:28:03 » (aujourd'hui) ou « le 09/11 à 12:28:03 », dans le fuseau de la station.</summary>
    public static string When(DateTime utc, TimeZoneInfo tz, DateTime nowUtc)
    {
        var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), tz);
        var today = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(nowUtc, DateTimeKind.Utc), tz).Date;
        return local.Date == today ? "à " + local.ToString("HH:mm:ss", Fr) : $"le {local.ToString("dd/MM", Fr)} à {local.ToString("HH:mm:ss", Fr)}";
    }

    /// <summary>« admin (10.1.2.3) ».</summary>
    public static string Who(GenerationJobDto job) => job.RequestedFrom is { Length: > 0 } from ? $"{job.RequestedBy} ({from})" : job.RequestedBy;

    /// <summary>
    /// Ou en est la generation, pour la barre d'avancement : « Liste principale (3/3) : 412 heures sur 1545 · jeu. 19/11 14:00 », « Écran pub H15 (1/3) :
    /// préparation (grille, médiathèque, historique)… », « Liste principale (3/3) : écriture des 515 heures en base… », « Durée des heures gardées
    /// recalculée avec les écrans… ».
    /// </summary>
    public static string Progress(GenerationJobDto job, TimeZoneInfo tz)
    {
        string list = job.ListName is { Length: > 0 } name ? (job.ListCount > 1 ? $"{name} ({job.ListIndex}/{job.ListCount})" : name) : "Génération";
        string done = $"{job.HoursDone} heure{(job.HoursDone > 1 ? "s" : "")} sur {job.HoursTotal}";
        return job.Step switch
        {
            GenerationStep.Preparing => $"{list} : préparation (grille, médiathèque, historique)… · {done}",
            GenerationStep.Saving => $"{list} : écriture des heures en base… · {done}",
            GenerationStep.Finishing => "Durée des heures gardées recalculée avec les écrans…",
            GenerationStep.Done => $"Génération terminée · {done}",
            _ => $"{list} : {done}" + (job.HourUtc is { } h ? " · " + Hour(h, tz) : ""),
        };
    }

    /// <summary>
    /// Refus d'une seconde generation (409 <see cref="ApiErrorCodes.GenerationBusy"/>) : « Une génération est déjà en cours pour cette station : lancée par
    /// admin (10.1.2.3) à 12:28:03, 412 heures sur 1545 (Liste principale). Attendez qu'elle se termine : elle se suit dans Programmation › Générer. »
    /// </summary>
    public static string Busy(GenerationJobDto job, TimeZoneInfo tz, DateTime nowUtc)
        => $"Une génération est déjà en cours pour cette station : lancée par {Who(job)} {When(job.StartedUtc, tz, nowUtc)}, {job.HoursDone} heure{(job.HoursDone > 1 ? "s" : "")} sur {job.HoursTotal}"
           + (job.ListName is { Length: > 0 } l ? $" ({l})" : "") + ". Attendez qu'elle se termine : elle se suit dans Programmation › Générer.";

    /// <summary>Pas de reponse dans le delai (ancienne route), liaison coupee, ou rien de lisible : jamais « refusée », le serveur continue peut-être.</summary>
    public const string Unknown = "Le serveur n'a pas répondu à temps : il continue peut-être la génération de son côté. Les heures sont relues ; vérifiez-les dans un instant avant de relancer.";

    /// <summary>Le serveur ne connait plus la generation suivie (il a redemarre entre-temps) : une partie a pu etre ecrite.</summary>
    public const string Lost = "Le serveur ne connaît plus cette génération (il a sans doute redémarré) : une partie a pu être écrite. Les heures sont relues ; vérifiez-les avant de relancer.";

    /// <summary>Session du poste expiree pendant le suivi : la generation, elle, continue sur le serveur.</summary>
    public const string SessionLost = "Session expirée pendant le suivi : la génération continue sur le serveur. Reconnectez-vous, puis rouvrez Générer pour la retrouver.";

    /// <summary>Liaison perdue pendant le suivi, le poste reessaie : rien n'est arrete sur le serveur.</summary>
    public const string Reconnecting = "Liaison perdue avec le serveur : la génération continue de son côté, nouvel essai…";
}

// ------------------------------------------------------------------ campagnes publicitaires

/// <summary>Un passage reserve : jour de semaine (System.DayOfWeek, 0 dimanche), heure locale, ecran (liste de log, 0 = principale), nombre de passages dans l'ecran.</summary>
public sealed record AdCampaignSlotDto(int DayOfWeek, int Hour, int LogListId = 0, int Count = 1);

/// <summary>Campagne : un spot, une periode (bornes incluses, dates locales de la station), une priorite (plus grand = place en premier dans l'ecran), la grille des passages reserves.</summary>
public sealed record AdCampaignDto(int Id, int StationId, string Name, string? Advertiser, long MediaItemId, DateOnly StartDate, DateOnly EndDate, int Priority, bool IsActive, string? Notes,
    IReadOnlyList<AdCampaignSlotDto> Slots, string? MediaTitle = null, int? MediaDurationMs = null)
{
    public int WeeklyBookings => Slots.Sum(s => s.Count);
}

public sealed record AdCampaignPlayDto(DateTime StartedAtUtc, int PlayedMs, string Source, string? Note);

/// <summary>Preuve de passage : reservations de la periode (grille × jours de la campagne) et passages reels du spot (as-run).</summary>
public sealed record AdCampaignReportDto(int CampaignId, string Name, long MediaItemId, string MediaTitle, DateTime FromUtc, DateTime ToUtc, int Booked, int Played, IReadOnlyList<AdCampaignPlayDto> Plays);
