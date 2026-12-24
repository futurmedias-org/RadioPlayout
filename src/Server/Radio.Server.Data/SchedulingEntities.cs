using System.ComponentModel.DataAnnotations;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;

namespace Radio.Server.Data;

/// <summary>Source d'un choix musical (type possede : colonnes Source_* sur la ligne porteuse).</summary>
[Owned]
public sealed class PickSource
{
    public int? CategoryId { get; set; }
    public int? VirtualFolderId { get; set; }
    public int? YearFrom { get; set; }
    public int? YearTo { get; set; }
    public int? EnergyMin { get; set; }
    public int? EnergyMax { get; set; }
    [MaxLength(64)] public string? Genre { get; set; }
    [MaxLength(32)] public string? Mood { get; set; }

    public bool IsEmpty => CategoryId is null && VirtualFolderId is null && YearFrom is null && YearTo is null && EnergyMin is null && EnergyMax is null && Genre is null && Mood is null;

    public PickSourceDto ToDto() => new(CategoryId, VirtualFolderId, YearFrom, YearTo, EnergyMin, EnergyMax, Genre, Mood);

    public static PickSource From(PickSourceDto? d) => d is null ? new PickSource() : new PickSource
    {
        CategoryId = d.CategoryId,
        VirtualFolderId = d.VirtualFolderId,
        YearFrom = d.YearFrom,
        YearTo = d.YearTo,
        EnergyMin = d.EnergyMin,
        EnergyMax = d.EnergyMax,
        Genre = d.Genre,
        Mood = d.Mood,
    };

    public PickSource Clone() => (PickSource)MemberwiseClone();

    public override string ToString()
    {
        var parts = new List<string>();
        if (CategoryId is { } c) parts.Add("cat " + c);
        if (VirtualFolderId is { } f) parts.Add("dossier " + f);
        if (YearFrom is not null || YearTo is not null) parts.Add($"{YearFrom?.ToString() ?? ""}-{YearTo?.ToString() ?? ""}");
        if (EnergyMin is not null || EnergyMax is not null) parts.Add($"energie {EnergyMin?.ToString() ?? ""}-{EnergyMax?.ToString() ?? ""}");
        if (Genre is not null) parts.Add(Genre);
        if (Mood is not null) parts.Add(Mood);
        return parts.Count == 0 ? "toute la mediatheque" : string.Join(", ", parts);
    }
}

/// <summary>Modele musical : suite ordonnee de choix (sources) reutilisable dans plusieurs horloges.</summary>
public sealed class MusicTemplate
{
    public int Id { get; set; }
    public int StationId { get; set; }
    [MaxLength(32)] public string Code { get; set; } = "";
    [MaxLength(128)] public string Name { get; set; } = "";
    [MaxLength(1024)] public string? Notes { get; set; }
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;
    public List<MusicTemplateSlot> Slots { get; set; } = new();
}

public sealed class MusicTemplateSlot
{
    public int Id { get; set; }
    public int MusicTemplateId { get; set; }
    public int Position { get; set; }
    [MaxLength(64)] public string? Label { get; set; }
    public PickSource Source { get; set; } = new();
    /// <summary>Bloc de l'heure que ce creneau alimente (1 = premier bloc musical).</summary>
    public int Block { get; set; } = 1;
}

/// <summary>Horloge (hour template) : suite ordonnee de creneaux couvrant une heure.</summary>
public sealed class Clock
{
    public int Id { get; set; }
    public int StationId { get; set; }
    [MaxLength(32)] public string Code { get; set; } = "";
    [MaxLength(128)] public string Name { get; set; } = "";
    [MaxLength(16)] public string? Color { get; set; }
    /// <summary>Liste de log a laquelle l'horloge appartient (0 = liste principale).</summary>
    public int LogListId { get; set; }
    [MaxLength(1024)] public string? Notes { get; set; }
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;
    public List<ClockSlot> Slots { get; set; } = new();
}

public sealed class ClockSlot
{
    public int Id { get; set; }
    public int ClockId { get; set; }
    public int Position { get; set; }
    public ClockSlotKind Kind { get; set; }
    [MaxLength(64)] public string? Label { get; set; }
    /// <summary>Decalage depuis le debut de l'heure (ms). Obligatoire pour un Marker ou un creneau a heure fixe / souple.</summary>
    public int OffsetMs { get; set; }
    /// <summary>0 Normal, 1 Hard, 2 Soft (Radio.Automation.EntryTiming).</summary>
    public int Timing { get; set; }
    public long? MediaItemId { get; set; }
    public int? MusicTemplateId { get; set; }
    public PickSource Source { get; set; } = new();
    /// <summary>Fill : cible de remplissage (ms depuis le debut de l'heure) ; null = prochain repere ou fin d'heure.</summary>
    public int? FillUntilMs { get; set; }
    /// <summary>Fill : nombre maximal d'elements.</summary>
    public int? MaxItems { get; set; }
    /// <summary>Template / Fill : bloc de la sequence musicale a utiliser (1, 2, 3…) ; MusicTemplateId null = sequence de la case de grille.</summary>
    public int Block { get; set; } = 1;
    /// <summary>ListInsert (creneau Ecran, complement ADR-0011 du 2026-09-30) : liste separee dont l'heure est recopiee a cette place ; null sinon.</summary>
    public int? LogListId { get; set; }
    /// <summary>VoiceTrack (complement ADR-0014 du 2026-11-02) : duree nominale de l'emplacement (ms), null = 20 s ; null pour les autres natures.</summary>
    public int? DurationMs { get; set; }
    /// <summary>
    /// Condition (complement ADR-0011 du 2026-11-11) : les cas du creneau, dans l'ordre de <see cref="ClockSlotBranch.Position"/> ; vide pour les autres
    /// natures. Toujours charges avec le creneau (AutoInclude dans <see cref="RadioDbContext"/>) : un Include oublie ne peut pas vider une condition.
    /// </summary>
    public List<ClockSlotBranch> Branches { get; set; } = new();
}

/// <summary>
/// Un cas d'un creneau Condition (contrat 1.30, complement ADR-0011 du 2026-11-11) : quand il vaut (jours, plage en minutes du jour, heure locale de la
/// station) et ce qu'il donne (element fixe, titre tire dans une source, ou rien). Le premier cas qui correspond gagne ; le dernier est « Sinon »
/// (127, 0, 1440). Table fille et non JSON : les controles de reference (suppression d'un media, d'une categorie, d'un dossier, purge des voice
/// tracks, deplacement) sont des requetes sur ces colonnes.
/// </summary>
public sealed class ClockSlotBranch
{
    public int Id { get; set; }
    public int ClockSlotId { get; set; }
    public int Position { get; set; }
    /// <summary>Libelle des lignes que le cas produit ; null = celui du creneau.</summary>
    [MaxLength(64)] public string? Label { get; set; }
    /// <summary>Jours ou le cas vaut : bit n = System.DayOfWeek n (bit 0 dimanche … bit 6 samedi), 1 a 127.</summary>
    public int DaysMask { get; set; }
    /// <summary>Debut de la plage, inclus, en minutes depuis minuit (0 a 1439).</summary>
    public int FromMinute { get; set; }
    /// <summary>Fin de la plage, exclue (1 a 1440 ; 1440 = minuit en fin de journee). Avant le debut : la plage passe minuit.</summary>
    public int ToMinute { get; set; }
    /// <summary>Contenu : Item (element fixe <see cref="MediaItemId"/>), Pick (titre tire dans <see cref="Source"/>), null = rien.</summary>
    public ClockSlotKind? Kind { get; set; }
    public long? MediaItemId { get; set; }
    public PickSource Source { get; set; } = new();
}

/// <summary>Grille hebdomadaire : une horloge par jour de semaine et heure locale.</summary>
public sealed class GridAssignment
{
    public int Id { get; set; }
    public int StationId { get; set; }
    /// <summary>System.DayOfWeek : 0 dimanche .. 6 samedi.</summary>
    public int DayOfWeek { get; set; }
    public int Hour { get; set; }
    public int ClockId { get; set; }
    /// <summary>Rotation (GridRotation) : « default », « w1of2 », « month-first »… Une case par rotation.</summary>
    [MaxLength(16)] public string Rotation { get; set; } = "default";
    /// <summary>Liste de log (0 = principale).</summary>
    public int LogListId { get; set; }
    /// <summary>Sequence musicale de la case (null = aucune : les creneaux Template / Fill sans sequence propre sont en erreur).</summary>
    public int? MusicTemplateId { get; set; }
}

/// <summary>Exception de date (jour ferie, evenement) : prioritaire sur la grille. Hour null = toute la journee.</summary>
public sealed class GridException
{
    public int Id { get; set; }
    public int StationId { get; set; }
    public DateOnly Date { get; set; }
    public int? Hour { get; set; }
    public int ClockId { get; set; }
    [MaxLength(256)] public string? Note { get; set; }
    public int LogListId { get; set; }
    public int? MusicTemplateId { get; set; }
}

/// <summary>Regles de rotation d'une station. Une ligne par station (valeurs par defaut du metier sinon).</summary>
public sealed class RotationRules
{
    public int StationId { get; set; }
    public int ArtistSeparationMin { get; set; } = 60;
    public int TitleSeparationMin { get; set; } = 180;
    public int AlbumSeparationMin { get; set; } = 30;
    /// <summary>Jamais deux titres lents (energie &lt;= SlowEnergyMax) a la suite.</summary>
    public bool NoConsecutiveSlow { get; set; } = true;
    public int SlowEnergyMax { get; set; } = 3;
    /// <summary>Le tirage se fait au hasard parmi les N % les moins recemment diffuses des candidats eligibles.</summary>
    public int RandomWindowPercent { get; set; } = 15;
    /// <summary>Tolerance de duree d'heure et de trou / debordement avant un repere.</summary>
    public int HourToleranceSec { get; set; } = 30;
    /// <summary>Separation « piste » (meme fichier), distincte du titre (meme artiste + titre, reprises comprises). ADR-0027.</summary>
    public int TrackSeparationMin { get; set; } = 180;
    /// <summary>Budget de penalite accepte sans assouplissement (0 = regles dures : jamais d'assouplissement).</summary>
    public int MaxPenalty { get; set; }
    public int TrackPenalty { get; set; } = 100;
    public int TitlePenalty { get; set; } = 80;
    public int ArtistPenalty { get; set; } = 50;
    public int AlbumPenalty { get; set; } = 20;
    public int EnergyPenalty { get; set; } = 10;

    public RotationRulesDto ToDto() => new(ArtistSeparationMin, TitleSeparationMin, AlbumSeparationMin, NoConsecutiveSlow, SlowEnergyMax, RandomWindowPercent, HourToleranceSec,
        TrackSeparationMin, MaxPenalty, TrackPenalty, TitlePenalty, ArtistPenalty, AlbumPenalty, EnergyPenalty);

    public static RotationRules From(int stationId, RotationRulesDto d) => new()
    {
        StationId = stationId,
        ArtistSeparationMin = d.ArtistSeparationMin,
        TitleSeparationMin = d.TitleSeparationMin,
        AlbumSeparationMin = d.AlbumSeparationMin,
        NoConsecutiveSlow = d.NoConsecutiveSlow,
        SlowEnergyMax = d.SlowEnergyMax,
        RandomWindowPercent = d.RandomWindowPercent,
        HourToleranceSec = d.HourToleranceSec,
        TrackSeparationMin = d.TrackSeparationMin,
        MaxPenalty = d.MaxPenalty,
        TrackPenalty = d.TrackPenalty,
        TitlePenalty = d.TitlePenalty,
        ArtistPenalty = d.ArtistPenalty,
        AlbumPenalty = d.AlbumPenalty,
        EnergyPenalty = d.EnergyPenalty,
    };
}

/// <summary>Surcharge des regles pour une categorie.</summary>
public sealed class CategoryRule
{
    public int CategoryId { get; set; }
    public int? TitleSeparationMin { get; set; }
    public int? ArtistSeparationMin { get; set; }
    public int? MaxPerHour { get; set; }
    public int? TrackSeparationMin { get; set; }
    public int? AlbumSeparationMin { get; set; }
    /// <summary>Budget de penalite propre a la categorie (null = celui de la station).</summary>
    public int? MaxPenalty { get; set; }

    public bool IsEmpty => TitleSeparationMin is null && ArtistSeparationMin is null && MaxPerHour is null && TrackSeparationMin is null && AlbumSeparationMin is null && MaxPenalty is null;
    public CategoryRuleDto ToDto() => new(CategoryId, TitleSeparationMin, ArtistSeparationMin, MaxPerHour, TrackSeparationMin, AlbumSeparationMin, MaxPenalty);
}

/// <summary>
/// Entete d'une heure de log generee. State : 0 planifie, 1 charge dans la playlist (lignes : 3 = sautee au chargement, heure deja entamee),
/// 2 = heure d'un ecran integree a l'heure principale par un creneau Ecran (ses lignes y sont recopiees ; l'evenement InsertList ne l'insere pas).
/// </summary>
public sealed class LogHourRow
{
    public long Id { get; set; }
    public int StationId { get; set; }
    public DateTime HourStartUtc { get; set; }
    public int? ClockId { get; set; }
    [MaxLength(128)] public string? ClockName { get; set; }
    public DateTime GeneratedAtUtc { get; set; } = DateTime.UtcNow;
    /// <summary>Duree planifiee de l'heure ; pour la liste principale, ecrans reserves compris (complement ADR-0011 du 2026-09-30).</summary>
    public int PlannedMs { get; set; }
    public int DeltaMs { get; set; }
    /// <summary>Liste principale : temps d'antenne reserve aux ecrans (listes separees) inseres dans l'heure ; 0 pour un ecran.</summary>
    public int ScreensMs { get; set; }
    public int State { get; set; }
    public string ConflictsJson { get; set; } = "[]";
    /// <summary>Liste de log (0 = principale ; les ecrans pub ont leur propre serie d'heures).</summary>
    public int LogListId { get; set; }
    /// <summary>Vrai des qu'un operateur a remplace, retire, insere ou deplace une ligne : « Generer » peut la conserver.</summary>
    public bool IsManuallyEdited { get; set; }
    /// <summary>Sequence musicale qui a produit l'heure (tracabilite), null si l'horloge portait ses propres sequences.</summary>
    public int? MusicTemplateId { get; set; }
    [MaxLength(128)] public string? MusicTemplateName { get; set; }
    /// <summary>Audit (ADR-0031) : version (1 a la generation, +1 a chaque edition ou regeneration), auteur, poste et date de la derniere modification.</summary>
    public int Version { get; set; } = 1;
    [MaxLength(128)] public string? EditedBy { get; set; }
    [MaxLength(128)] public string? EditedFrom { get; set; }
    public DateTime? EditedAtUtc { get; set; }
    /// <summary>
    /// Heure libre (contrat 1.29, complement ADR-0011 du 2026-11-11), liste principale seulement : elle passe en entier, l'heure
    /// suivante reprend calee sur l'heure a sa fin. Pose par l'operateur, jamais par le serveur ; une generation qui recree l'heure la remet a faux.
    /// </summary>
    public bool IsFree { get; set; }
    /// <summary>
    /// Version du log que la playlist d'antenne joue (contrat 1.35, complement ADR-0011 du 2026-11-17) : <see cref="Version"/> au chargement de
    /// l'heure, a « Régénérer la suite » et a « Recharger l'heure » ; null quand l'heure est rendue (planifiee) ou chargee avant ce suivi. Version plus grande :
    /// le log a ete modifie depuis, la playlist passe telle qu'elle etait chargee jusqu'a « Recharger l'heure ».
    /// </summary>
    public int? LoadedVersion { get; set; }
    /// <summary>
    /// Lignes de playlist dont la ligne de log a ete retiree ou remplacee depuis le chargement (identifiants separes par des virgules) : « Recharger l'heure »
    /// les retire de la playlist. Sans borne. Null : aucune.
    /// </summary>
    public string? DroppedEntryIds { get; set; }
    public List<LogEntryRow> Entries { get; set; } = new();
}

/// <summary>Ligne d'une heure de log : copie figee des champs de l'element, comme une ligne de playlist.</summary>
public sealed class LogEntryRow : IVoiceOverlayColumns
{
    public long Id { get; set; }
    public int StationId { get; set; }
    public long LogHourId { get; set; }
    public LogHourRow? LogHour { get; set; }
    public int Position { get; set; }
    public long? MediaItemId { get; set; }
    public ItemKind Kind { get; set; }
    [MaxLength(256)] public string Title { get; set; } = "";
    [MaxLength(256)] public string Artist { get; set; } = "";
    [MaxLength(1024)] public string FilePath { get; set; } = "";
    public int DurationMs { get; set; }
    public int CueInMs { get; set; }
    public int? CueOutMs { get; set; }
    public int? SegueMs { get; set; }
    public int? IntroEndMs { get; set; }
    public int? OutroStartMs { get; set; }
    public int FadeOutMs { get; set; } = 3000;
    public float GainDb { get; set; }
    public int Timing { get; set; }
    public DateTime? FixedTimeUtc { get; set; }
    public DateTime ScheduledAtUtc { get; set; }
    public int AirLengthMs { get; set; }
    public int? ClockSlotId { get; set; }
    [MaxLength(64)] public string? SourceLabel { get; set; }
    [MaxLength(256)] public string? Note { get; set; }
    public long? PlaylistEntryId { get; set; }
    public int State { get; set; }
    /// <summary>
    /// Ligne d'un ecran integre a l'heure principale par un creneau Ecran (complement ADR-0011 du 2026-09-30) : liste d'origine et son nom
    /// (libelle du groupe, copie figee) ; null pour les autres lignes. Les lignes d'un ecran se modifient dans la liste de l'ecran.
    /// </summary>
    public int? ScreenListId { get; set; }
    [MaxLength(128)] public string? ScreenName { get; set; }

    // Voix posee pendant la ligne et baisse sous la voix d'une ligne VT (complement ADR-0014 du 2026-10-01) : voir IVoiceOverlayColumns.
    public long? OverlayMediaItemId { get; set; }
    [MaxLength(1024)] public string? OverlayFilePath { get; set; }
    [MaxLength(256)] public string? OverlayTitle { get; set; }
    public int OverlayDurationMs { get; set; }
    public int OverlayCueInMs { get; set; }
    public int OverlayCueOutMs { get; set; }
    public int OverlayOffsetMs { get; set; }
    public float OverlayDuckDb { get; set; }
    public int OverlayDuckDownMs { get; set; }
    public int OverlayDuckUpMs { get; set; }
    public float OverlayGainDb { get; set; }
    public float? DuckDb { get; set; }
    public int? DuckDownMs { get; set; }
    public int? DuckUpMs { get; set; }

    /// <summary>
    /// Emplacement voice track prevu par l'horloge (complement ADR-0014 du 2026-11-02) : duree nominale ; null = ligne ordinaire. Vide tant que
    /// MediaItemId est null (Kind Voicetrack, chemin vide, duree nominale) ; rempli : copie figee du voice track enregistre, a la meme place.
    /// </summary>
    public int? VoiceSlotMs { get; set; }
    /// <summary>
    /// Ligne jouable precedente dont le remplissage de l'emplacement a revise les marqueurs (segue, fondu, fin d'intro), et leurs valeurs d'avant :
    /// restaurees quand l'emplacement est vide ou reenregistre. Null quand rien n'a ete revise.
    /// </summary>
    public long? VoiceSlotPrevEntryId { get; set; }
    public int? VoiceSlotPrevSegueMs { get; set; }
    public int? VoiceSlotPrevFadeOutMs { get; set; }
    public int? VoiceSlotPrevIntroEndMs { get; set; }
}

/// <summary>Liste de log separee (ecran pub H15, H45…). La liste principale (id 0) n'a pas de ligne.</summary>
public sealed class LogList
{
    public int Id { get; set; }
    public int StationId { get; set; }
    [MaxLength(32)] public string Code { get; set; } = "";
    [MaxLength(128)] public string Name { get; set; } = "";
    /// <summary>Minute de l'heure a laquelle la liste est inseree a l'antenne par l'action InsertList (information, l'evenement fait foi).</summary>
    public int? InsertOffsetMin { get; set; }
    public int SortOrder { get; set; }
    /// <summary>Duree cible d'un ecran (ms) : le remplissage et les conflits de duree se calculent dessus au lieu de l'heure (null = 60 min).</summary>
    public int? TargetMs { get; set; }
}

/// <summary>Campagne publicitaire : un spot, une periode, une priorite, des passages reserves jour × heure × ecran.</summary>
public sealed class AdCampaign
{
    public int Id { get; set; }
    public int StationId { get; set; }
    [MaxLength(128)] public string Name { get; set; } = "";
    [MaxLength(128)] public string? Advertiser { get; set; }
    public long MediaItemId { get; set; }
    public DateOnly StartDate { get; set; }
    public DateOnly EndDate { get; set; }
    /// <summary>Plus grand = place en premier dans l'ecran.</summary>
    public int Priority { get; set; }
    public bool IsActive { get; set; } = true;
    [MaxLength(512)] public string? Notes { get; set; }
    public DateTime CreatedAtUtc { get; set; } = DateTime.UtcNow;
    public List<AdCampaignSlot> Slots { get; set; } = new();
}

/// <summary>Passage reserve d'une campagne : jour de semaine (System.DayOfWeek), heure locale, ecran (liste de log), nombre de passages.</summary>
public sealed class AdCampaignSlot
{
    public int Id { get; set; }
    public int AdCampaignId { get; set; }
    public int DayOfWeek { get; set; }
    public int Hour { get; set; }
    public int LogListId { get; set; }
    public int Count { get; set; } = 1;
}
