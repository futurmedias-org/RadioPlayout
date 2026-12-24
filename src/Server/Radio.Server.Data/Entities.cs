using System.ComponentModel.DataAnnotations;
using Radio.Contracts;

namespace Radio.Server.Data;

/// <summary>Une antenne. Toutes les donnees metier sont rattachees a une station.</summary>
public sealed class Station
{
    public int Id { get; set; }
    [MaxLength(32)] public string Code { get; set; } = "";
    [MaxLength(128)] public string Name { get; set; } = "";
    [MaxLength(64)] public string TimeZone { get; set; } = "Europe/Paris";
    public DateTime CreatedAt { get; set; } = DateTime.UtcNow;
    public bool IsEnabled { get; set; } = true;

    public List<Category> Categories { get; set; } = new();
    public List<VirtualFolder> VirtualFolders { get; set; } = new();
    public List<ScanRoot> ScanRoots { get; set; } = new();
}

/// <summary>Categorie (Classiques, Nouveautes, Jingles, Pub...) ; arbre a un niveau de sous-categories.</summary>
public sealed class Category
{
    public int Id { get; set; }
    public int StationId { get; set; }
    public Station? Station { get; set; }
    public int? ParentId { get; set; }
    public Category? Parent { get; set; }
    [MaxLength(32)] public string Code { get; set; } = "";
    [MaxLength(128)] public string Name { get; set; } = "";
    public ItemKind Kind { get; set; } = ItemKind.Music;
    [MaxLength(16)] public string? Color { get; set; }
    public int SortOrder { get; set; }
}

/// <summary>Dossier virtuel : arbre independant du disque, base de la programmation musicale.</summary>
public sealed class VirtualFolder
{
    public int Id { get; set; }
    public int StationId { get; set; }
    public Station? Station { get; set; }
    public int? ParentId { get; set; }
    public VirtualFolder? Parent { get; set; }
    [MaxLength(128)] public string Name { get; set; } = "";
    /// <summary>Chemin materialise "/Musique/Classiques/Annees 80" pour les requetes de sous-arbre.</summary>
    [MaxLength(512)] public string Path { get; set; } = "/";
    public int SortOrder { get; set; }
    public List<VirtualFolderItem> Items { get; set; } = new();
}

public sealed class VirtualFolderItem
{
    public int VirtualFolderId { get; set; }
    public VirtualFolder? VirtualFolder { get; set; }
    public long MediaItemId { get; set; }
    public MediaItem? MediaItem { get; set; }
    public DateTime AddedAt { get; set; } = DateTime.UtcNow;
    public int SortOrder { get; set; }
}

/// <summary>
/// Appartenance d'un element a une categorie secondaire (complement ADR-0006 du 2026-11-17) : la categorie peut tirer le titre,
/// qui reste range dans sa categorie principale (<see cref="MediaItem.CategoryId"/>). Une ligne par couple, jamais la categorie principale.
/// </summary>
public sealed class MediaItemCategory
{
    public long MediaItemId { get; set; }
    public MediaItem? MediaItem { get; set; }
    public int CategoryId { get; set; }
    public Category? Category { get; set; }
    public DateTime AddedAt { get; set; } = DateTime.UtcNow;
}

/// <summary>Racine de scan (dossier physique surveille) pour une station.</summary>
public sealed class ScanRoot
{
    public int Id { get; set; }
    public int StationId { get; set; }
    public Station? Station { get; set; }
    [MaxLength(1024)] public string Path { get; set; } = "";
    public bool Recursive { get; set; } = true;
    public bool IsEnabled { get; set; } = true;
    public bool Watch { get; set; } = true;
    /// <summary>Categorie attribuee par defaut aux nouveaux fichiers de cette racine.</summary>
    public int? DefaultCategoryId { get; set; }
    public ItemKind DefaultKind { get; set; } = ItemKind.Music;
    public DateTime? LastScanAt { get; set; }
}

/// <summary>Un element de mediatheque. Les marqueurs viennent de la base, jamais des tags du fichier.</summary>
public sealed class MediaItem
{
    public long Id { get; set; }
    public int StationId { get; set; }
    public Station? Station { get; set; }
    public int? CategoryId { get; set; }
    public Category? Category { get; set; }
    public ItemKind Kind { get; set; } = ItemKind.Music;

    // --- Fichier ---
    [MaxLength(1024)] public string FilePath { get; set; } = "";
    /// <summary>SHA-256 hex du chemin normalise : cle d'unicite indexable (le chemin lui-meme est trop long pour un index MariaDB).</summary>
    [MaxLength(64)] public string FilePathHash { get; set; } = "";
    public long FileSize { get; set; }
    public DateTime FileModifiedAt { get; set; }
    /// <summary>Empreinte du contenu (taille + debut + fin) pour le dedoublonnage.</summary>
    [MaxLength(64)] public string? ContentHash { get; set; }
    public long? DuplicateOfId { get; set; }
    public bool IsMissing { get; set; }
    public bool IsEnabled { get; set; } = true;

    // --- Tags ---
    [MaxLength(256)] public string Title { get; set; } = "";
    [MaxLength(256)] public string Artist { get; set; } = "";
    [MaxLength(256)] public string? Album { get; set; }
    [MaxLength(256)] public string? AlbumArtist { get; set; }
    public int? Year { get; set; }
    [MaxLength(64)] public string? Genre { get; set; }
    [MaxLength(128)] public string? Label { get; set; }
    [MaxLength(128)] public string? Publisher { get; set; }
    /// <summary>Auteur(s) des paroles, pour les declarations de droits (SACEM / SABAM / SUISA).</summary>
    [MaxLength(256)] public string? Author { get; set; }
    /// <summary>Compositeur(s), pour les declarations de droits.</summary>
    [MaxLength(256)] public string? Composer { get; set; }
    [MaxLength(16)] public string? Isrc { get; set; }
    [MaxLength(8)] public string? Language { get; set; }
    public int? Bpm { get; set; }
    [MaxLength(8)] public string? MusicalKey { get; set; }
    [MaxLength(32)] public string? Mood { get; set; }
    /// <summary>Energie 0..10.</summary>
    public int? Energy { get; set; }
    [MaxLength(1024)] public string? Comment { get; set; }
    /// <summary>artiste + titre + album normalises (minuscules, sans accents) pour la recherche instantanee.</summary>
    [MaxLength(768)] public string SearchText { get; set; } = "";

    // --- Format ---
    public int DurationMs { get; set; }
    public int? SampleRate { get; set; }
    public int? Channels { get; set; }
    public int? BitrateKbps { get; set; }
    [MaxLength(32)] public string? Codec { get; set; }

    // --- Analyse (valeurs automatiques) ---
    public double? LoudnessLufs { get; set; }
    public double? LoudnessRangeLu { get; set; }
    public double? TruePeakDbtp { get; set; }
    public double? ReplayGainDb { get; set; }
    public DateTime? AnalyzedAt { get; set; }
    /// <summary>Forme d'onde compacte (un pic 0..255 par colonne de WaveformMsPerColumn ms), calculee au scan.</summary>
    public byte[]? WaveformPeaks { get; set; }
    public int WaveformMsPerColumn { get; set; } = 20;
    public int? AutoCueInMs { get; set; }
    public int? AutoCueOutMs { get; set; }
    public int? AutoSegueMs { get; set; }
    public int? AutoOutroStartMs { get; set; }
    public int? AutoFadeInMs { get; set; }

    // --- Marqueurs manuels (prioritaires) ---
    public int? CueInMs { get; set; }
    public int? CueOutMs { get; set; }
    public int? IntroEndMs { get; set; }
    public int? OutroStartMs { get; set; }
    public int? SegueMs { get; set; }
    public int? FadeInMs { get; set; }
    public int? FadeOutMs { get; set; }
    public double? GainOverrideDb { get; set; }
    // Marqueurs etendus (contrat 1.1) : manuels, et detection automatique du hook.
    public int? Intro2Ms { get; set; }
    public int? Intro3Ms { get; set; }
    public int? HookInMs { get; set; }
    public int? HookFadeMs { get; set; }
    public int? HookOutMs { get; set; }
    public int? LoopInMs { get; set; }
    public int? LoopOutMs { get; set; }
    public int? AnchorMs { get; set; }
    /// <summary>
    /// « Aucun » (contrat 1.37) : fin d'intro, debut d'outro, enchainement absents meme quand l'analyse en propose un. Jamais vrai avec
    /// une valeur manuelle du meme marqueur (elle l'emporte et l'efface). Colonnes non nulles, defaut 0 : une image plus ancienne cree encore des elements
    /// et, en retour arriere, lit l'automatique.
    /// </summary>
    public bool NoIntro { get; set; }
    public bool NoOutro { get; set; }
    public bool NoSegue { get; set; }
    public int? AutoHookInMs { get; set; }
    public int? AutoHookOutMs { get; set; }

    // --- Exploitation ---
    public DateTime AddedAt { get; set; } = DateTime.UtcNow;
    public DateTime UpdatedAt { get; set; } = DateTime.UtcNow;
    public DateTime? LastPlayedAt { get; set; }
    public int PlayCount { get; set; }
    public DateTime? StartDate { get; set; }
    public DateTime? EndDate { get; set; }
    /// <summary>Dayparting : bit h (0..23) = diffusable a l'heure locale h ; 0 = toutes les heures.</summary>
    public int DaypartHoursMask { get; set; }
    /// <summary>Dayparting : bit d (System.DayOfWeek, 0 dimanche) = diffusable ce jour ; 0 = tous les jours.</summary>
    public int DaypartDaysMask { get; set; }
    /// <summary>Masque de diffusion de 168 h (ADR-0028, WeekMasks) ; null = aucune restriction, les deux masques ci-dessus s'appliquent alors.</summary>
    [MaxLength(168)] public string? WeekMask { get; set; }

    public List<VirtualFolderItem> Folders { get; set; } = new();
    /// <summary>
    /// Categories secondaires (complement ADR-0006 du 2026-11-17) : elles tirent aussi le titre, qui n'est pas deplace.
    /// <see cref="CategoryId"/> reste la categorie principale (rangement, regles de categorie, plafonds) ; jamais repetee ici.
    /// </summary>
    public List<MediaItemCategory> SecondaryCategories { get; set; } = new();

    /// <summary>Marqueurs effectifs : manuel, sinon automatique, sinon defaut ; « aucun » (contrat 1.37) : absent.</summary>
    public CuePointsDto EffectiveCues() => new(
        CueInMs ?? AutoCueInMs ?? 0,
        CueOutMs ?? AutoCueOutMs ?? (DurationMs > 0 ? DurationMs : null),
        CueNoneRules.Resolve(IntroEndMs, NoIntro, null),
        CueNoneRules.Resolve(OutroStartMs, NoOutro, AutoOutroStartMs),
        CueNoneRules.Resolve(SegueMs, NoSegue, AutoSegueMs),
        FadeInMs ?? AutoFadeInMs,
        FadeOutMs,
        (float)(GainOverrideDb ?? ReplayGainDb ?? 0),
        Intro2Ms, Intro3Ms,
        HookInMs ?? AutoHookInMs, HookFadeMs ?? ((HookInMs ?? AutoHookInMs) is null ? null : 1500), HookOutMs ?? AutoHookOutMs,
        LoopInMs, LoopOutMs, AnchorMs);
}

/// <summary>Journal d'un passage de scan.</summary>
public sealed class ScanRun
{
    public long Id { get; set; }
    public int StationId { get; set; }
    public int? ScanRootId { get; set; }
    public DateTime StartedAt { get; set; } = DateTime.UtcNow;
    public DateTime? FinishedAt { get; set; }
    public int FilesSeen { get; set; }
    public int Added { get; set; }
    public int Updated { get; set; }
    public int Missing { get; set; }
    public int Duplicates { get; set; }
    public int Errors { get; set; }
    [MaxLength(2048)] public string? Notes { get; set; }
}
