using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.Globalization;
using System.Text;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shortcuts;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Ou envoyer un element choisi dans la mediatheque : la playlist d'antenne, ou l'heure selectionnee de l'editeur de log.</summary>
public interface IMediaInsertTarget
{
    /// <summary>Libelle ecrit sur les boutons (« playlist », « heure 16:00 »).</summary>
    string Label { get; }
    bool CanInsert { get; }
    /// <summary>Retourne null si l'insertion a reussi, sinon le message a afficher.</summary>
    Task<string?> InsertAsync(long mediaItemId, bool atEnd, CancellationToken ct = default);
    /// <summary>Libelle du bouton principal (« En suivant · playlist » par defaut, casse de phrase ; « PLACER SUR LE CART » pour un cart).</summary>
    string NextLabel => "En suivant · " + Label;
    /// <summary>Faux quand la cible n'a pas de « fin » (un cart) : le bouton EN FIN disparait.</summary>
    bool SupportsEnd => true;
    /// <summary>Message ecrit apres une insertion reussie.</summary>
    string Confirmation(string title, bool atEnd) => $"« {title} » ajouté {(atEnd ? "en fin" : "en suivant")} ({Label})";
    /// <summary>Insertion a une position precise (glisser-deposer) ; par defaut la cible ignore la position et insere en suivant.</summary>
    Task<string?> InsertAtAsync(long mediaItemId, int index, CancellationToken ct = default) => InsertAsync(mediaItemId, false, ct);
    /// <summary>Avertissement de la derniere insertion reussie (hors masque de diffusion, hors periode…) : ecrit apres la confirmation, n'empeche rien.</summary>
    string? LastWarning => null;
    /// <summary>Avis de recalage de la derniere insertion reussie par les gardes du direct (« placé après … ») ; null sinon.</summary>
    string? LastNotice => null;
}

/// <summary>Filtre rapide par type dans la mediatheque (barre de pastilles au-dessus des resultats).</summary>
public sealed partial class KindChip : ObservableObject
{
    public KindChip(string label, ItemKind? kind) { Label = label; Kind = kind; }
    public string Label { get; }
    public ItemKind? Kind { get; }
    [ObservableProperty] private bool _isSelected;
}

/// <summary>
/// Filtre rapide du volet gauche (Nouveautés, Récemment ajoutés, Fichier manquant, Non analysé, Jamais diffusé). Les filtres
/// « serveur » changent la requete ; les filtres « locaux » s'appliquent aux lignes deja chargees (le serveur ne les connait pas).
/// </summary>
public sealed partial class QuickFilter : ObservableObject
{
    public QuickFilter(string key, string label, string hint, bool isLocal) { Key = key; Label = label; Hint = hint; IsLocal = isLocal; }
    public string Key { get; }
    public string Label { get; }
    public string Hint { get; }
    public bool IsLocal { get; }
    [ObservableProperty] private bool _isSelected;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CountText))] private int? _count;
    /// <summary>Faux quand le filtre n'a pas de sens sur cette station (aucune categorie « Nouveautés ») : la pastille disparait.</summary>
    [ObservableProperty] private bool _isAvailable = true;
    public string CountText => Count is { } c ? c.ToString("N0", MediaBrowserFormat.Fr) : "";
}

/// <summary>
/// Noeud de l'arbre de navigation, aplati avec son niveau pour une liste. Le compteur se met a jour sur place apres un ajout ou une
/// suppression. Une categorie qui a des sous-categories affichees porte un chevron (<see cref="IsExpandable"/>) et se deplie ou se replie
/// (<see cref="IsExpanded"/>).
/// </summary>
public sealed partial class MediaNodeViewModel : ObservableObject
{
    /// <summary>Largeur d'un cran d'indentation : celle du chevron, pour que les enfants s'alignent sous le libelle du parent.</summary>
    public const double IndentStep = 16;

    public MediaNodeViewModel(MediaTreeNodeDto dto, int level, MediaNodeViewModel? parent = null)
    {
        Dto = dto;
        Level = level;
        Parent = parent;
        _count = dto.Count;
        _secondaryCount = dto.SecondaryCount;
        parent?.Children.Add(this);
    }

    public MediaTreeNodeDto Dto { get; }
    /// <summary>Parent affiche (null a la racine, et pour une categorie de premier niveau : l'enveloppe « Catégories » n'est pas affichee).</summary>
    public MediaNodeViewModel? Parent { get; }
    /// <summary>Enfants affiches, dans l'ordre de l'arbre (categories en tri naturel).</summary>
    public List<MediaNodeViewModel> Children { get; } = new();
    /// <summary>Deplie : ses enfants se voient. Par defaut tout est replie.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ExpandLabel))] private bool _isExpanded;
    /// <summary>Categorie dont au moins un enfant est affiche (les categories vides masquees ne comptent pas) : elle porte un chevron.</summary>
    [ObservableProperty] private bool _isExpandable;
    /// <summary>Libelle du chevron (infobulle, lecteur d'ecran) : « Déplier Bruitages » ou « Replier Bruitages ».</summary>
    public string ExpandLabel => (IsExpanded ? "Replier " : "Déplier ") + DisplayLabel;
    /// <summary>Vrai si rien de diffusable dans ce noeud ni dans ses descendants (compteurs remontes ou non par le serveur).</summary>
    public bool IsEmptySubtree => Count == 0 && SecondaryCount == 0 && Children.All(c => c.IsEmptySubtree);
    /// <summary>Vrai si <paramref name="ancestor"/> est un parent (direct ou non) de ce noeud.</summary>
    public bool IsDescendantOf(MediaNodeViewModel ancestor)
    {
        for (var p = Parent; p is not null; p = p.Parent) if (ReferenceEquals(p, ancestor)) return true;
        return false;
    }
    public string Key => Dto.Key;
    public string Label => Dto.Label;
    /// <summary>
    /// Libelle ecrit dans l'arbre : pour une categorie, son nom seul (« Nouveautés » plutot que « CURRENT · Nouveautés » : le code double le
    /// nom et l'anglais des codes fuit a l'ecran) ; le code reste en infobulle (<see cref="Hint"/>). Les autres noeuds gardent leur libelle.
    /// </summary>
    public string DisplayLabel => NameOf(Dto);
    /// <summary>Nom affiche d'un noeud : le nom seul pour une categorie (« CODE · Nom » -> « Nom »), le libelle sinon.</summary>
    public static string NameOf(MediaTreeNodeDto dto) => dto.CategoryId is not null && dto.Label.IndexOf(" · ", StringComparison.Ordinal) is var i and > 0 ? dto.Label[(i + 3)..] : dto.Label;
    /// <summary>Infobulle du noeud : le libelle complet (code de categorie compris).</summary>
    public string Hint => IsCategory && Dto.Label.IndexOf(" · ", StringComparison.Ordinal) is var i and > 0 ? $"{Dto.Label[(i + 3)..]} (code {Dto.Label[..i]})" : Dto.Label;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CountText))] private int _count;
    public int Level { get; }
    public double Indent => Level * IndentStep;
    /// <summary>Attenue a l'ecran : rien de diffusable dedans, ou simple parent d'un dossier trouve par le filtre. Il garde sa place : le tri ne bouge pas quand on montre les vides.</summary>
    [ObservableProperty] private bool _isDimmed;
    /// <summary>Un dossier virtuel (une appartenance), a distinguer d'une categorie (unique par element).</summary>
    public bool IsFolder => Dto.FolderId is not null;
    /// <summary>Peut recevoir des lignes : une categorie ou un dossier virtuel.</summary>
    public bool IsMoveTarget => IsCategory || IsFolder;
    private string? _pathLabel, _searchKey;
    /// <summary>Chemin ecrit depuis la racine (« Bruitages › Foule ») ; les groupes (« Dossiers ») n'en font pas partie.</summary>
    public string PathLabel => _pathLabel ??= Parent is { IsMoveTarget: true } p ? p.PathLabel + CategoryOrder.Separator + DisplayLabel : DisplayLabel;
    /// <summary>Le chemin sans casse ni accents, pour le filtre de l'arbre.</summary>
    public string SearchKey => _searchKey ??= CategoryOrder.Fold(PathLabel);
    /// <summary>Titre de groupe (Tout, Dossiers, États…), en gras ; les categories de premier niveau sont des dossiers, pas des titres.</summary>
    public bool IsGroup => Level == 0 && !IsCategory;
    /// <summary>« 120 », ou « 120 + 4 » quand des titres d'autres categories y sont aussi (contrat 1.33, <see cref="SecondaryCountHint"/>).</summary>
    public string CountText => SecondaryCount > 0 ? $"{Count.ToString("N0", MediaBrowserFormat.Fr)} + {SecondaryCount.ToString("N0", MediaBrowserFormat.Fr)}" : Count.ToString("N0", MediaBrowserFormat.Fr);
    /// <summary>Titres d'autres categories qui y sont aussi (contrat 1.33) ; suit le compteur a chaque relecture de l'arbre.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CountText), nameof(SecondaryCountHint))] private int _secondaryCount;
    /// <summary>Infobulle du compteur : ce que veut dire le second nombre ; aucune sans titre secondaire.</summary>
    public string? SecondaryCountHint => SecondaryCount switch { 0 => null, 1 => "1 titre rangé ailleurs est aussi dans cette catégorie", var n => $"{n.ToString("N0", MediaBrowserFormat.Fr)} titres rangés ailleurs sont aussi dans cette catégorie" };
    public string? Color => Dto.Color;
    /// <summary>Un depot de fichiers sur ce noeud a une cible : une categorie. Sur un type ou un filtre, la categorie se choisit dans la bande IMPORTS.</summary>
    public bool IsCategory => Dto.CategoryId is not null;
}

/// <summary>Une ligne de resultats. Immuable sauf l'indicateur de pre-ecoute ; tout ce que la liste affiche est precalcule (8 800 lignes).</summary>
public sealed partial class MediaRowViewModel : ObservableObject
{
    public MediaRowViewModel(MediaItemDto dto, string? categoryName, string? categoryColor = null, bool isDisabled = false, DateTime? nowUtc = null)
    {
        var now = nowUtc ?? DateTime.UtcNow;
        IsExpired = dto.EndDate is { } end && end < now;
        IsUpcoming = !IsExpired && dto.StartDate is { } start && start > now;
        Dto = dto;
        CategoryName = categoryName ?? "";
        CategoryColor = categoryColor;
        IsDisabled = isDisabled;
        Type = ToType(dto.Kind);
        Duration = TimeSpan.FromMilliseconds(Math.Max(0, (dto.Cues.CueOutMs ?? dto.DurationMs) - dto.Cues.CueInMs));
        DurationText = TimeText.Duration(Duration);
        Intro = dto.Cues.IntroEndMs is { } i && i > dto.Cues.CueInMs ? TimeSpan.FromMilliseconds(i - dto.Cues.CueInMs) : TimeSpan.Zero;
        IntroText = Intro > TimeSpan.Zero ? TimeText.Duration(Intro) : "";
        LastPlayedText = dto.LastPlayedAt is { } d ? d.ToLocalTime().ToString("dd/MM HH:mm", MediaBrowserFormat.Fr) : "jamais";
        AddedText = dto.AddedAt.ToLocalTime().ToString("dd/MM/yyyy", MediaBrowserFormat.Fr);
        StatusHint = IsDisabled ? "Hors diffusion : jamais tiré ni diffusé · clic droit › Remettre en diffusion, ou Supprimer…" : dto.IsMissing ? "Fichier manquant : ne se programme pas"
            : IsExpired ? $"Périmé depuis le {dto.EndDate!.Value.ToLocalTime().ToString("dd/MM/yyyy", MediaBrowserFormat.Fr)} : ne se programme plus · changez la date de fin dans la fiche pour le remettre en rotation"
            : IsUpcoming ? $"À venir : se programme à partir du {dto.StartDate!.Value.ToLocalTime().ToString("dd/MM/yyyy", MediaBrowserFormat.Fr)}"
            : !IsAnalyzed ? "Sonie non mesurée : pas de gain de lecture, forme d'onde à générer" : "";
    }

    /// <summary>Ligne de liste construite depuis une fiche complete (fiche renvoyee par un ajout, insertion locale).</summary>
    public static MediaItemDto ToItem(MediaDetailDto d) => new(d.Id, d.StationId, d.Kind, d.CategoryId, d.Title, d.Artist, d.Album, d.Year, d.DurationMs, d.Cues,
        d.LoudnessLufs, d.FilePath, d.IsMissing, d.AddedAt, d.LastPlayedAt, d.PlayCount, d.StartDate, d.EndDate);

    public MediaItemDto Dto { get; }
    public long Id => Dto.Id;
    public ItemKind Kind => Dto.Kind;
    public ItemType Type { get; }
    /// <summary>Pastille de type : la nature « Autre » (bruitage, chronique…) se joue comme de la musique, mais n'en affiche pas le code.</summary>
    public string TypeLabel => Kind == ItemKind.Other ? "AUT" : Labels.Type(Type);
    public string Title => Dto.Title;
    public string Artist => Dto.Artist;
    public string Album => Dto.Album ?? "";
    public int? Year => Dto.Year;
    public string YearText => Dto.Year?.ToString() ?? "";
    public TimeSpan Duration { get; }
    public string DurationText { get; }
    public TimeSpan Intro { get; }
    public string IntroText { get; }
    public string CategoryName { get; }
    /// <summary>Couleur « #RRGGBB » de la categorie (bande de gauche) ; null = couleur du type.</summary>
    public string? CategoryColor { get; }
    /// <summary>
    /// Contrat 1.33 : la ligne est dans la categorie affichee par une categorie secondaire, pas par sa categorie principale (ecrite dans la
    /// colonne Catégorie) ; marque « AUSSI ICI ». « Retirer de cette catégorie » ne vaut que pour elle.
    /// </summary>
    public bool IsSecondaryHere { get; init; }
    /// <summary>Noms des categories secondaires, dans l'ordre de leur ajout (vide sans categorie secondaire, ou face a un serveur plus ancien).</summary>
    public IReadOnlyList<string> SecondaryNames { get; init; } = Array.Empty<string>();
    public bool HasSecondary => SecondaryNames.Count > 0;
    /// <summary>« +2 » apres le nom de la categorie principale, hors de la marque « AUSSI ICI ».</summary>
    public bool ShowSecondaryCount => HasSecondary && !IsSecondaryHere;
    public string SecondaryCountText => "+" + SecondaryNames.Count;
    /// <summary>Infobulle de la colonne Catégorie : la categorie principale et les autres.</summary>
    public string CategoryHint => !HasSecondary ? CategoryName
        : IsSecondaryHere ? $"Rangé dans « {CategoryName} », aussi dans cette catégorie · toutes ses catégories secondaires : {string.Join(", ", SecondaryNames)}"
        : $"Rangé dans « {CategoryName} » · aussi dans : {string.Join(", ", SecondaryNames)}";
    public string LastPlayedText { get; }
    public int PlayCount => Dto.PlayCount;
    public bool IsMissing => Dto.IsMissing;
    /// <summary>Vrai dans la vue Hors diffusion (fiche desactivee : ancienne corbeille, migration) : ligne grisee, badge HORS DIFFUSION, pas d'insertion.</summary>
    public bool IsDisabled { get; }
    /// <summary>Faux tant que l'analyse de niveau n'a pas tourne (pas de LUFS) : la ligne l'ecrit.</summary>
    public bool IsAnalyzed => Dto.LoudnessLufs is not null;
    /// <summary>Date de fin passee (meme regle que le filtre « Périmés » de l'arbre) : le dossier le montre, le tirage ne le prend plus.</summary>
    public bool IsExpired { get; }
    /// <summary>Date de debut a venir : le dossier le montre, le tirage attend cette date.</summary>
    public bool IsUpcoming { get; }
    /// <summary>Un seul etat a la fois dans la colonne, le plus utile d'abord : hors diffusion ou manquant, puis periode, puis analyse.</summary>
    public bool ShowExpired => IsExpired && !IsMissing && !IsDisabled;
    public bool ShowUpcoming => IsUpcoming && !IsMissing && !IsDisabled;
    public bool ShowUnanalyzed => !IsAnalyzed && !IsMissing && !IsDisabled && !IsExpired && !IsUpcoming;
    public bool NeverPlayed => Dto.PlayCount == 0;
    public string StatusHint { get; }
    public string FilePath => Dto.FilePath;
    public string OutroText => Dto.Cues.OutroStartMs is { } o && o > Dto.Cues.CueInMs ? TimeText.Duration(Duration - TimeSpan.FromMilliseconds(Math.Max(0, o - Dto.Cues.CueInMs))) : "";
    /// <summary>« intro 0:27 · outro 0:15 », ce qui existe seulement ; « aucune » sans l'un ni l'autre.</summary>
    public string IntroOutroText => string.Join(" · ", new[] { IntroText.Length > 0 ? "intro " + IntroText : "", OutroText.Length > 0 ? "outro " + OutroText : "" }.Where(s => s.Length > 0)) is { Length: > 0 } s ? s : "aucune";
    public string AddedText { get; }
    public string FileDurationText => TimeText.Duration(TimeSpan.FromMilliseconds(Math.Max(0, Dto.DurationMs)));
    /// <summary>Sonie (glossaire : jamais « loudness ») : « −12,2 LUFS », vrai signe moins et virgule.</summary>
    public string LoudnessText => Dto.LoudnessLufs is { } l ? $"{(l < 0 ? TimeText.Minus : "")}{Math.Abs(l).ToString("0.0", MediaBrowserFormat.Fr)} LUFS" : "non analysée";
    public string PlayCountText => Dto.PlayCount == 0 ? "jamais diffusé" : Dto.PlayCount == 1 ? "1 passage" : $"{Dto.PlayCount.ToString("N0", MediaBrowserFormat.Fr)} passages";
    /// <summary>Resume d'une ligne pour le volet de details : « Artiste — Titre » (le titre seul sans artiste).</summary>
    public string Headline => TimeText.ItemLabel(Artist, Title);
    public string SubHeadline => string.Join(" · ", new[] { Album, YearText, CategoryName }.Where(x => !string.IsNullOrWhiteSpace(x)));
    /// <summary>Vrai pendant la pre-ecoute de cette ligne (badge « PFL » sur la ligne).</summary>
    [ObservableProperty] private bool _isAuditioning;

    public static ItemType ToType(ItemKind k) => k switch
    {
        ItemKind.Jingle or ItemKind.Id or ItemKind.Sweeper => ItemType.Jingle,
        ItemKind.Ad => ItemType.Ad,
        ItemKind.News => ItemType.News,
        ItemKind.Voicetrack => ItemType.Voicetrack,
        ItemKind.Bed => ItemType.Bed,
        ItemKind.Hook => ItemType.Hook,
        ItemKind.Stream => ItemType.Stream,
        ItemKind.Command => ItemType.Command,
        _ => ItemType.Music,
    };

    /// <summary>Ligne de playlist equivalente (pre-ecoute, insertion locale en demonstration).</summary>
    public PlaylistItemViewModel ToPlaylistItem(long id) => new(id, Type, Artist, Title, Duration, Intro,
        Dto.Cues.OutroStartMs is { } o ? Duration - TimeSpan.FromMilliseconds(Math.Max(0, o - Dto.Cues.CueInMs)) : TimeSpan.Zero, CategoryName)
    { MediaItemId = Id, FilePath = FilePath, Status = ItemStatus.Queued };
}

/// <summary>Collection observable qui sait remplacer tout son contenu en une seule notification (re-tri ou re-filtrage de milliers de lignes).</summary>
public sealed class BulkObservableCollection<T> : ObservableCollection<T>
{
    public void ReplaceAll(IEnumerable<T> items)
    {
        Items.Clear();
        foreach (var i in items) Items.Add(i);
        OnPropertyChanged(new System.ComponentModel.PropertyChangedEventArgs(nameof(Count)));
        OnPropertyChanged(new System.ComponentModel.PropertyChangedEventArgs("Item[]"));
        OnCollectionChanged(new NotifyCollectionChangedEventArgs(NotifyCollectionChangedAction.Reset));
    }
}

/// <summary>Formats propres a la mediatheque.</summary>
public static class MediaBrowserFormat
{
    public static readonly CultureInfo Fr = CultureInfo.GetCultureInfo("fr-FR");

    /// <summary>Duree cumulee lisible : « 612 h 04 min », « 45 min 12 s », « 8 s » (TimeText.Words, regle T2).</summary>
    public static string Total(TimeSpan t) => TimeText.Words(t < TimeSpan.Zero ? TimeSpan.Zero : t);

    /// <summary>Sans accents ni casse, pour reconnaitre une categorie « Nouveautés » quelle que soit son ecriture.</summary>
    public static string Fold(string s)
    {
        var sb = new StringBuilder(s.Length);
        foreach (char c in s.Normalize(NormalizationForm.FormD))
            if (CharUnicodeInfo.GetUnicodeCategory(c) != UnicodeCategory.NonSpacingMark) sb.Append(char.ToUpperInvariant(c));
        return sb.ToString();
    }
}

/// <summary>
/// Navigateur de mediatheque : arbre et filtres rapides a gauche, resultats a droite, recherche au clavier temporisee (200 ms sur
/// l'horloge UI), chargement complet automatique jusqu'a <see cref="AutoLoadLimit"/> lignes (compteur et duree exacts, tri local
/// instantane sur toutes les colonnes), selection multiple, pre-ecoute au casque avec indicateur sur la ligne, insertion vers la
/// cible courante (playlist ou heure de log), fiche, editeur de cue, copie du chemin. Sans dependance a un framework d'interface.
/// </summary>
public sealed partial class MediaBrowserViewModel : ObservableObject
{
    public const int PageSize = 200;
    /// <summary>Taille des pages de complement une fois la premiere affichee (le serveur borne a 1 000).</summary>
    public const int BulkPageSize = 1000;
    /// <summary>Temporisation de la recherche au clavier.</summary>
    public static readonly TimeSpan SearchDelay = TimeSpan.FromMilliseconds(200);
    private static readonly HashSet<string> ServerSortKeys = new(StringComparer.OrdinalIgnoreCase) { "artist", "title", "year", "added", "lastplayed", "duration", "album", "kind" };

    private readonly IMediaStore _store;
    private readonly IPflPlayer? _pfl;
    private readonly List<MediaRowViewModel> _all = new();
    private TimeSpan _searchRemaining = TimeSpan.Zero;
    private bool _searchPending;
    /// <summary>Vrai pendant qu'une propriete est posee sans declencher ses effets (application des preferences, effacement de la recherche).</summary>
    private bool _silent;
    private int _queryVersion;
    private Dictionary<int, CategoryDto> _categories = new();
    private int? _newCategoryId;
    private MediaRowViewModel? _pflRow;
    private IReadOnlyList<MediaRowViewModel> _selectedRows = Array.Empty<MediaRowViewModel>();
    private readonly Func<DateTime> _utcNow;
    /// <summary>Cles des dossiers deplies : gardees quand l'arbre est relu ou rebati, et memorisees dans les preferences du poste.</summary>
    private readonly HashSet<string> _expanded = new(StringComparer.Ordinal);
    /// <summary>Vrai pendant la mise a jour de <see cref="VisibleNodes"/> (la liste peut effacer sa selection en retirant un noeud).</summary>
    private bool _syncingTree;

    public MediaBrowserViewModel(IMediaStore store, IUiClock clock, IMediaInsertTarget? target, IPflPlayer? pfl, bool canEdit, IDialogService? dialogs = null, Func<DateTime>? utcNow = null)
    {
        KindChips[0].IsSelected = true; // « Tous » actif au depart
        _store = store;
        _pfl = pfl;
        Target = target;
        CanEdit = canEdit;
        Dialogs = dialogs;
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
        Imports = new MediaImportQueue(store);
        Imports.Completed += OnImportCompleted;
        Imports.Idle += () => _ = RefreshTreeAsync();
        clock.Tick += OnTick;
    }

    public IMediaInsertTarget? Target { get; }
    public bool CanEdit { get; }
    /// <summary>Confirmations (suppression). Posee par la vue quand la racine de composition ne l'a pas fournie ; null = sans confirmation (tests).</summary>
    public IDialogService? Dialogs { get; set; }
    /// <summary>File d'envoi des fichiers du poste (bande IMPORTS sous les resultats).</summary>
    public MediaImportQueue Imports { get; }
    /// <summary>Selecteur de fichiers (multi-selection) fourni par la vue ; null = bouton indisponible.</summary>
    public Func<IReadOnlyList<string>?>? FilePicker { get; set; }
    /// <summary>Selecteur de dossier fourni par la vue ; null = bouton indisponible.</summary>
    public Func<string?>? FolderPicker { get; set; }
    /// <summary>Le magasin recoit des fichiers du poste (serveur relie avec le droit d'ajouter, ou demonstration).</summary>
    public bool CanUpload => _store.CanUpload;
    /// <summary>Pourquoi l'ajout est grise (infobulle) ; vide quand tout est possible.</summary>
    public string UploadDisabledReason => CanUpload ? "" : CanEdit
        ? "Indisponible : ce poste n'est pas relié à un serveur qui reçoit des fichiers (démonstration)"
        : "Votre compte n'a pas le droit d'ajouter des sons sur cette station";
    public string AddFilesTooltip => CanUpload ? $"Ajouter des fichiers audio dans la catégorie sélectionnée ({ShortcutCatalog.Display("Ctrl+Shift+A")}) · le glisser-déposer depuis l'Explorateur marche aussi" : UploadDisabledReason;
    public string AddFolderTooltip => CanUpload ? "Ajouter tous les fichiers audio d'un dossier, sous-dossiers compris, dans la catégorie sélectionnée" : UploadDisabledReason;
    /// <summary>Pourquoi supprimer est grise (infobulle) : un droit a part d'ajouter.</summary>
    public string DeleteDisabledReason => _store.CanDeleteMedia ? "" : CanEdit
        ? "Indisponible : ce poste n'est pas relié à un serveur qui supprime des sons (démonstration)"
        : "Votre compte n'a pas le droit de supprimer des sons sur cette station";
    /// <summary>« Supprimer… » (serveur 1.24 : definitif, fiche et fichier) ou « Mettre hors diffusion… » (serveur plus ancien : seulement l'ancienne corbeille).</summary>
    public string DeleteLabel => _store.DeletesForGood ? "Supprimer…" : "Mettre hors diffusion…";
    public string DeleteTooltip => !_store.CanDeleteMedia ? DeleteDisabledReason
        : !_store.DeletesForGood ? $"Ce serveur ne supprime pas encore : la sélection passe hors diffusion, fichier gardé ({ShortcutCatalog.Display("Delete")}, confirmation) · mettez le serveur à jour pour supprimer"
        : IsDisabledView ? $"Supprimer définitivement la sélection : fiche et fichier ({ShortcutCatalog.Display("Delete")}, confirmation, irréversible)"
        : $"Supprimer la sélection de la médiathèque : fiche et fichier, définitivement ({ShortcutCatalog.Display("Delete")}, confirmation, irréversible)";
    public string RestoreTooltip => _store.CanDeleteMedia ? "Remettre la sélection en diffusion : les fiches redeviennent diffusables" : DeleteDisabledReason;
    public string TargetLabel => Target?.Label ?? "";
    public bool HasTarget => Target is not null;
    public string InsertNextLabel => Target?.NextLabel ?? "";
    public bool HasEndTarget => Target?.SupportsEnd == true;
    /// <summary>Libelles du menu contextuel, ecrits avec la cible (« Insérer en suivant (playlist) », « Insérer en fin (heure 16:00) »).</summary>
    public string InsertNextMenuLabel => Target is null ? "" : Target.SupportsEnd ? $"Insérer en suivant ({Target.Label})" : Target.NextLabel;
    public string InsertEndMenuLabel => Target is { SupportsEnd: true } ? $"Insérer en fin ({Target.Label})" : "";
    /// <summary>
    /// Contexte de la fenetre (sous-titre de l'en-tete, jamais une antiseche) : ou partent les elements choisis — « Insertion vers : playlist »,
    /// « Insertion vers : heure 16:00 », « Placement sur : cart F3 » — ou « Consultation » sans cible.
    /// </summary>
    public string ContextText => Target is null ? "Consultation : aucune insertion depuis cette fenêtre" : Target.SupportsEnd ? $"Insertion vers : {Target.Label}" : $"Placement sur : {Target.Label}";
    /// <summary>Au-dela de ce nombre de resultats, le navigateur s'arrete apres la premiere page et propose « Charger la suite ».</summary>
    public int AutoLoadLimit { get; set; } = 10_000;
    /// <summary>Ecriture dans le presse-papiers (fournie par la vue) ; null = « Copier le chemin » indisponible.</summary>
    public Action<string>? ClipboardWriter { get; set; }

    public ObservableCollection<MediaNodeViewModel> Nodes { get; } = new();
    /// <summary>
    /// L'arbre tel qu'il s'affiche (refonte 2026-10, lot D) : les categories, dossiers et etats propres a l'arbre, sans ce qui fait doublon
    /// ailleurs — les types (la ligne de pastilles « Musique, Jingles… » les filtre) et les etats deja en filtres rapides (récents, fichiers
    /// manquants, hors diffusion). <see cref="Nodes"/> garde tout (selection par cle, compteurs).
    /// Les dossiers de premier niveau directement (sans l'enveloppe « Catégories »), tries par nom, tout
    /// replie au depart ; un dossier se deplie au chevron, a →, au double-clic ; les categories sans rien de diffusable se montrent attenuees,
    /// sauf si l'operateur decoche <see cref="ShowEmptyCategories"/>. Le noeud courant reste toujours visible (ses dossiers parents se deplient pour lui).
    /// </summary>
    public ObservableCollection<MediaNodeViewModel> VisibleNodes { get; } = new();

    /// <summary>Cle de l'enveloppe des categories envoyee par le serveur : jamais affichee, ses enfants passent au premier niveau.</summary>
    public const string CategoriesRootKey = "categories";

    /// <summary>Le noeud fait-il doublon avec les pastilles de type ou les filtres rapides ?</summary>
    public static bool IsDuplicateNode(MediaNodeViewModel n)
        => n.Key == "kinds" || n.Dto.ParentKey == "kinds" || n.Key.StartsWith("kind:", StringComparison.Ordinal) || n.Dto.Filter is "recent" or "missing" or "trash" or "disabled";
    public BulkObservableCollection<MediaRowViewModel> Items { get; } = new();
    public IReadOnlyList<QuickFilter> QuickFilters { get; } = new[]
    {
        new QuickFilter("new", "Nouveautés", "Catégorie Nouveautés de la station", isLocal: false),
        new QuickFilter("recent", "Récemment ajoutés", "Ajoutés depuis 7 jours", isLocal: false),
        new QuickFilter("missing", "Fichier manquant", "Fichiers absents du disque : à réparer, ne se programment pas", isLocal: false),
        new QuickFilter("unanalyzed", "Non analysé", "Sonie non mesurée : pas de gain de lecture, forme d'onde à générer", isLocal: true),
        new QuickFilter("neverplayed", "Jamais diffusé", "Aucun passage à l'antenne", isLocal: true),
        // Plus de corbeille (contrat 1.24) : ce filtre montre les fiches hors diffusion qui restent (anciennes mises a la corbeille, migration), seulement
        // s'il en reste ; on les remet en diffusion ou on les supprime pour de bon.
        new QuickFilter("trash", "Hors diffusion", "Fiches hors diffusion : anciennes mises à la corbeille, ou mises de côté par la migration ; jamais tirées ni diffusées · Remettre en diffusion, ou Supprimer…", isLocal: false),
    };

    [ObservableProperty] private MediaNodeViewModel? _selectedNode;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasSelection), nameof(ShowDetail))] private MediaRowViewModel? _selectedItem;
    /// <summary>Volet de details sous les resultats (fiche resumee de la ligne selectionnee).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowDetail))] private bool _isDetailVisible = true;
    /// <summary>Filtre rapide par type ; null = tous. Se combine avec le noeud de l'arbre (le noeud typé gagne).</summary>
    [ObservableProperty] private ItemKind? _kindFilter;
    /// <summary>Filtre rapide actif du volet gauche (cle) ; null = aucun.</summary>
    [ObservableProperty] private string? _activeQuickFilter;

    public bool HasSelection => SelectedItem is not null;
    public bool ShowDetail => IsDetailVisible && SelectedItem is not null;
    /// <summary>
    /// Une ligne de types, en francais (glossaire, Wording.KindPlural) : Tout, Musique, Jingles, Pubs, Infos, Voice tracks, Tapis, Flux,
    /// Commandes. Les identifiants et virgules sonores se trouvent par leur categorie dans l'arbre (audit 2026-10 : plus de doublon
    /// « IDs » / « ID · Identifiants », plus d'anglais).
    /// </summary>
    public IReadOnlyList<KindChip> KindChips { get; } = new[] { new KindChip("Tout", null) }
        .Concat(new[] { ItemKind.Music, ItemKind.Jingle, ItemKind.Ad, ItemKind.News, ItemKind.Voicetrack, ItemKind.Bed, ItemKind.Stream, ItemKind.Command }
            .Select(k => new KindChip(Wording.KindPlural(k), k))).ToArray();

    [RelayCommand]
    private void SetKind(KindChip chip)
    {
        foreach (var c in KindChips) c.IsSelected = ReferenceEquals(c, chip);
        KindFilter = chip.Kind;
    }

    partial void OnKindFilterChanged(ItemKind? value) => _ = SearchAsync();

    /// <summary>Filtres choisis au-dessus de la liste, ecrits pour l'operateur : « Musique », « Musique, Jamais diffusé » ; vide sans filtre.</summary>
    public string ActiveFilterLabel => string.Join(", ", KindChips.Where(c => c.Kind is not null && c.IsSelected).Select(c => c.Label).Concat(QuickFilters.Where(f => f.IsSelected).Select(f => f.Label)));

    /// <summary>Retire la pastille de type et le filtre rapide : la liste montre a nouveau tout le noeud courant.</summary>
    [RelayCommand]
    private void ClearFilters()
    {
        foreach (var f in QuickFilters) f.IsSelected = false;
        ActiveQuickFilter = null;
        BumpDisabledCount(0);
        foreach (var c in KindChips) c.IsSelected = c.Kind is null;
        if (KindFilter is null) _ = SearchAsync();
        else KindFilter = null; // le changement de pastille relance la recherche
    }

    /// <summary>Un clic sur le filtre actif le retire ; un autre filtre le remplace (un seul a la fois).</summary>
    [RelayCommand]
    private void ToggleQuickFilter(QuickFilter filter)
    {
        string before = ServerSignature();
        bool on = !filter.IsSelected;
        foreach (var f in QuickFilters) f.IsSelected = on && ReferenceEquals(f, filter);
        ActiveQuickFilter = on ? filter.Key : null;
        BumpDisabledCount(0); // quittee a zero, la pastille « Hors diffusion » disparait
        if (ServerSignature() != before) _ = SearchAsync();
        else Project();
    }

    [RelayCommand]
    private void ToggleDetail() => IsDetailVisible = !IsDetailVisible;

    partial void OnIsDetailVisibleChanged(bool value) { if (!_silent) PreferencesChanged?.Invoke(); }

    [ObservableProperty] private string _searchText = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CountText), nameof(HasMore), nameof(IsComplete))] private int _total;
    [ObservableProperty] private string _sortKey = "artist";
    [ObservableProperty] private bool _sortDescending;
    [ObservableProperty] private string _status = "";
    [ObservableProperty] private bool _hasError;
    [ObservableProperty] private bool _isBusy;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PflLabel), nameof(IsPflPlaying))] private string? _pflTitle;
    /// <summary>Compteur, duree cumulee et tri, ecrits dans la barre d'etat ; « chargement… n / total » pendant le complement.</summary>
    [ObservableProperty] private string _summaryText = "";
    [ObservableProperty] private string _totalDurationText = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasMultiSelection))] private int _selectionCount;
    [ObservableProperty] private string _selectionText = "";

    /// <summary>Toutes les lignes de la requete sont chargees : le tri est local et le compteur exact.</summary>
    public bool IsComplete => _all.Count >= Total;
    public bool HasMore => !IsComplete;
    public bool HasMultiSelection => SelectionCount > 1;
    public bool HasLocalFilter => ActiveQuickFilter is { } k && QuickFilters.Any(f => f.Key == k && f.IsLocal);
    /// <summary>La liste montre les fiches hors diffusion : lignes grisees, « Remettre en diffusion » en plus de « Supprimer… », pas d'insertion ni de rangement.</summary>
    public bool IsDisabledView => ActiveQuickFilter == "trash" || SelectedNode?.Dto.Filter is "trash" or "disabled";
    public string CountText
    {
        get
        {
            if (Total == 0) return "aucun élément";
            if (!IsComplete) return $"{_all.Count.ToString("N0", MediaBrowserFormat.Fr)} chargés sur {Total.ToString("N0", MediaBrowserFormat.Fr)}";
            if (Items.Count != _all.Count) return $"{Items.Count.ToString("N0", MediaBrowserFormat.Fr)} sur {Total.ToString("N0", MediaBrowserFormat.Fr)} éléments";
            return $"{Total.ToString("N0", MediaBrowserFormat.Fr)} élément{(Total > 1 ? "s" : "")}";
        }
    }
    public bool IsPflPlaying => PflTitle is not null;
    public string PflLabel => PflTitle is null ? "PFL" : "PFL : " + PflTitle;

    /// <summary>Volume de la pre-ecoute, sur le curseur de l'ecran ; null dans l'ancien client Windows, qui n'en montre pas.</summary>
    public ListenVolumeViewModel? PflVolume { get; init; }
    public string SortLabel => SortKeyLabel(SortKey) + (SortDescending ? " ↓" : " ↑");
    public static string SortKeyLabel(string key) => key switch
    {
        "title" => "titre",
        "year" => "année",
        "added" => "ajout",
        "lastplayed" => "dernier passage",
        "duration" => "durée",
        "album" => "album",
        "kind" => "type",
        "intro" => "intro",
        "category" => "catégorie",
        "playcount" => "passages",
        _ => "artiste",
    };
    public static bool IsServerSortKey(string key) => ServerSortKeys.Contains(key);

    /// <summary>La vue ouvre la fiche (fenetre detachable) sur cet identifiant.</summary>
    public event Action<long>? DetailRequested;
    /// <summary>La vue ouvre l'editeur de cue sur cet identifiant.</summary>
    public event Action<long>? CueEditorRequested;
    /// <summary>Tri ou volet modifies : la vue memorise les preferences du poste.</summary>
    public event Action? PreferencesChanged;
    /// <summary>Une ligne vient d'etre ajoutee et selectionnee : la vue la fait defiler dans la fenetre.</summary>
    public event Action<MediaRowViewModel>? RevealRequested;
    /// <summary>Un noeud cache vient d'etre choisi par programme : ses dossiers se sont deplies, la vue le fait defiler dans l'arbre.</summary>
    public event Action<MediaNodeViewModel>? NodeRevealRequested;

    // ------------------------------------------------------------------ preferences du poste

    /// <summary>Applique les preferences memorisees (tri, volet, dossiers deplies, categories vides) ; re-trie si des lignes sont deja la.</summary>
    public void ApplySettings(MediaBrowserSettings s)
    {
        s.Normalize();
        _silent = true;
        try
        {
            SortKey = s.SortKey;
            SortDescending = s.SortDescending;
            IsDetailVisible = s.DetailVisible;
            _expanded.Clear();
            foreach (var key in s.ExpandedNodes) _expanded.Add(key);
            foreach (var n in Nodes) n.IsExpanded = _expanded.Contains(n.Key);
            if (SelectedNode is { } selected) ExpandAncestors(selected);
            ShowEmptyCategories = !s.HideEmptyCategories;
            SyncVisibleNodes();
        }
        finally { _silent = false; }
        OnPropertyChanged(nameof(SortLabel));
        if (_all.Count > 0) { if (IsComplete || !IsServerSortKey(SortKey)) Project(); else _ = SearchAsync(); }
    }

    public void WriteSettings(MediaBrowserSettings s)
    {
        s.SortKey = SortKey;
        s.SortDescending = SortDescending;
        s.DetailVisible = IsDetailVisible;
        s.ExpandedNodes = _expanded.ToList();
        s.HideEmptyCategories = !ShowEmptyCategories;
    }

    // ------------------------------------------------------------------ chargement

    public async Task InitializeAsync()
    {
        await RunAsync(async () =>
        {
            var tree = await _store.TreeAsync();
            var cats = await SafeCategoriesAsync();
            ApplyCategories(cats);
            ReplaceNodes(tree.Nodes);
            SelectedNode ??= Nodes.FirstOrDefault(n => n.Key == "all") ?? Nodes.FirstOrDefault();
            UpdateQuickFilterCounts(tree.Nodes);
        });
        if (Items.Count == 0) await SearchAsync();
    }

    /// <summary>Categories de la station : couleurs et noms des lignes, categorie Nouveautés, liste de la bande AJOUTS (choix en attente garde).</summary>
    private void ApplyCategories(IReadOnlyList<CategoryDto> cats)
    {
        _categories = cats.ToDictionary(c => c.Id, c => c);
        _newCategoryId = FindNewCategory(cats);
        NotifyCategoryActions();
        // Ordre de l'arbre (parents d'abord, tri naturel) : la liste ecrit le chemin « Bruitages › Foule » de chaque categorie. Sans DeleteBlockers (contrat 1.25, une
        // liste comparee par reference) : une relecture qui ne change rien ne touche pas la bande, ni la categorie choisie.
        var ordered = CategoryOrder.PreOrder(cats).Select(c => c with { DeleteBlockers = null }).ToList();
        if (ordered.SequenceEqual(Imports.Categories)) return;
        var pending = Imports.PendingCategory?.Id;
        Imports.Categories.Clear();
        foreach (var c in ordered) Imports.Categories.Add(c);
        Imports.PendingCategory = ordered.FirstOrDefault(c => c.Id == pending);
    }

    // ------------------------------------------------------------------ rechargement demande par le serveur (contrat 1.14)

    /// <summary>Au-dela de ce nombre de lignes ajoutees, retirees ou changees, la liste est remplacee d'un bloc plutot que ligne a ligne.</summary>
    public const int SilentMergeLimit = 200;
    private bool _reloading, _reloadAgain;

    /// <summary>
    /// La mediatheque a change ailleurs (contrat 1.14 : categorie creee dans l'administration, fichier ajoute par un autre poste, scan) :
    /// categories, arbre et resultats de la requete en cours sont relus sans rien changer a ce que l'operateur a choisi — noeud courant, dossiers
    /// deplies, filtres, recherche, tri, ligne courante — ni au defilement : les noeuds et les lignes inchanges gardent leur instance et les
    /// listes ne bougent que par insertions et retraits (au-dela de <see cref="SilentMergeLimit"/> differences, la liste des resultats est
    /// remplacee d'un bloc, la ligne courante retrouvee et montree). Aucun etat de chargement ; des appels rapproches se regroupent : un appel pendant une
    /// relecture rend celle-ci, qui repasse une fois de plus, et la tache se termine sur des donnees lues apres l'appel (un geste de ce poste s'y voit).
    /// </summary>
    public Task ReloadSilentlyAsync()
    {
        if (_reloading) { _reloadAgain = true; return _reloadRun; }
        return _reloadRun = ReloadLoopAsync();
    }

    private Task _reloadRun = Task.CompletedTask;

    private async Task ReloadLoopAsync()
    {
        _reloading = true;
        try
        {
            do
            {
                _reloadAgain = false;
                MediaTreeDto tree;
                IReadOnlyList<CategoryDto> cats;
                try { tree = await _store.TreeAsync(); cats = await _store.CategoriesAsync(); }
                catch (Exception) { return; } // serveur injoignable : la prochaine synchronisation relira
                ApplyCategories(cats);
                MergeNodes(tree.Nodes);
                UpdateQuickFilterCounts(tree.Nodes);
                await RefreshResultsSilentlyAsync();
            } while (_reloadAgain);
        }
        finally { _reloading = false; }
    }

    /// <summary>Arbre relu : noeuds inchanges gardes (meme instance, compteur a jour), noeuds apparus inseres, disparus retires ; noeud courant garde par cle.</summary>
    private void MergeNodes(IReadOnlyList<MediaTreeNodeDto> nodes)
    {
        var old = new Dictionary<string, MediaNodeViewModel>(StringComparer.Ordinal);
        foreach (var n in Nodes) old.TryAdd(n.Key, n);
        string? keep = SelectedNode?.Key;
        var flat = Flatten(nodes, old);
        foreach (var n in flat) n.IsExpanded = _expanded.Contains(n.Key);
        _silent = true;
        try
        {
            SyncInPlace(Nodes, flat);
            var selected = keep is null ? null : flat.FirstOrDefault(n => n.Key == keep);
            if (selected is not null) ExpandAncestors(selected);
            SyncVisibleNodes(selected);
            selected ??= Nodes.FirstOrDefault(n => n.Key == "all") ?? Nodes.FirstOrDefault();
            if (!ReferenceEquals(SelectedNode, selected)) SelectedNode = selected;
        }
        finally { _silent = false; }
    }

    /// <summary>Resultats de la requete courante relus (autant de lignes qu'avant), lignes inchangees gardees, puis projection sur place.</summary>
    private async Task RefreshResultsSilentlyAsync()
    {
        int version = ++_queryVersion;
        int want = _all.Count;
        var items = new List<MediaItemDto>();
        int total;
        try
        {
            var page = await _store.PageAsync(BuildQuery(0));
            if (version != _queryVersion) return;
            items.AddRange(page.Items);
            total = page.Total;
            while (items.Count < total && (total <= AutoLoadLimit || items.Count < want))
            {
                var more = await _store.PageAsync(BuildQuery(items.Count, BulkPageSize));
                if (version != _queryVersion) return;
                if (more.Items.Count == 0) break;
                total = more.Total;
                items.AddRange(more.Items);
            }
        }
        catch (Exception) { return; }
        var old = new Dictionary<long, MediaRowViewModel>();
        foreach (var r in _all) old.TryAdd(r.Id, r);
        _all.Clear();
        foreach (var d in items) _all.Add(old.TryGetValue(d.Id, out var row) && SameRow(row, d) ? row : ToRow(d));
        Total = total;
        ProjectInPlace();
    }

    /// <summary>La ligne affichee dit-elle encore la meme chose ? (fiche, categorie et sa couleur, vue hors diffusion)</summary>
    private bool SameRow(MediaRowViewModel row, MediaItemDto d)
    {
        // Les categories secondaires (contrat 1.33) se comparent element par element : chaque page en rend une nouvelle liste.
        if (row.Dto with { SecondaryCategoryIds = null } != d with { SecondaryCategoryIds = null } || row.IsDisabled != IsDisabledView) return false;
        if (!(row.Dto.SecondaryCategoryIds ?? Array.Empty<int>()).SequenceEqual(d.SecondaryCategoryIds ?? Array.Empty<int>())) return false;
        var cat = d.CategoryId is { } c ? _categories.GetValueOrDefault(c) : null;
        return row.CategoryName == (cat?.Name ?? "") && row.CategoryColor == cat?.Color;
    }

    /// <summary>Comme <see cref="Project"/>, mais par insertions et retraits : la selection et le defilement de la liste survivent.</summary>
    private void ProjectInPlace()
    {
        IEnumerable<MediaRowViewModel> rows = _all;
        if (HasLocalFilter) rows = rows.Where(LocalPredicate(ActiveQuickFilter!));
        var sorted = rows.OrderBy(r => r, Comparer<MediaRowViewModel>.Create(RowComparison(SortKey, SortDescending))).ToList();
        long? keepId = SelectedItem?.Id;
        var keepRows = _selectedRows.Select(r => r.Id).ToHashSet();
        var shown = new HashSet<MediaRowViewModel>(Items);
        int kept = sorted.Count(shown.Contains);
        bool bulk = (sorted.Count - kept) + (Items.Count - kept) > SilentMergeLimit;
        if (bulk) Items.ReplaceAll(sorted); else SyncInPlace(Items, sorted);
        var current = keepId is { } id ? sorted.FirstOrDefault(r => r.Id == id) : null;
        if (!ReferenceEquals(SelectedItem, current)) SelectedItem = current;
        var multi = sorted.Where(r => keepRows.Contains(r.Id)).ToList();
        _selectedRows = multi.Count > 1 ? multi : current is { } s ? new[] { s } : Array.Empty<MediaRowViewModel>();
        UpdateSelectionText();
        NotifyRowCommands();
        UpdateSummary();
        if (bulk && current is not null) RevealRequested?.Invoke(current);
    }

    /// <summary>Aligne une collection sur la liste voulue avec le minimum de mouvements (instances comparees par reference).</summary>
    private static void SyncInPlace<T>(ObservableCollection<T> target, IReadOnlyList<T> desired) where T : class
    {
        var wanted = new HashSet<T>(desired, ReferenceEqualityComparer.Instance);
        for (int i = target.Count - 1; i >= 0; i--) if (!wanted.Contains(target[i])) target.RemoveAt(i);
        for (int i = 0; i < desired.Count; i++)
        {
            if (i < target.Count && ReferenceEquals(target[i], desired[i])) continue;
            int j = -1;
            for (int k = i + 1; k < target.Count; k++) if (ReferenceEquals(target[k], desired[i])) { j = k; break; }
            if (j >= 0) target.Move(j, i); else target.Insert(i, desired[i]);
        }
        while (target.Count > desired.Count) target.RemoveAt(target.Count - 1);
    }

    /// <summary>Remplace l'arbre en gardant le noeud courant (retrouve par cle) et les dossiers deplies, sans relancer de recherche.</summary>
    private void ReplaceNodes(IReadOnlyList<MediaTreeNodeDto> nodes)
    {
        string? keep = SelectedNode?.Key;
        var flat = Flatten(nodes);
        foreach (var n in flat) n.IsExpanded = _expanded.Contains(n.Key);
        _silent = true;
        try
        {
            Nodes.Clear();
            foreach (var n in flat) Nodes.Add(n);
            var selected = keep is null ? null : flat.FirstOrDefault(n => n.Key == keep);
            if (selected is not null) ExpandAncestors(selected);
            SyncVisibleNodes(selected);
            SelectedNode = selected;
        }
        finally { _silent = false; }
    }

    /// <summary>
    /// Relit l'arbre apres un ajout ou une suppression : compteurs mis a jour sur place, arbre rebati si des noeuds sont apparus ou disparus.
    /// Faux si l'arbre n'a pas pu etre relu (serveur injoignable).
    /// </summary>
    public async Task<bool> RefreshTreeAsync()
    {
        MediaTreeDto tree;
        try { tree = await _store.TreeAsync(); } catch (Exception) { return false; }
        // Ce qui empeche de supprimer une categorie a pu changer avec ce geste (une categorie videe, ou remplie) : la liste se relit avec l'arbre.
        if (CanManageCategories)
        {
            try { ApplyCategories(await _store.CategoriesAsync()); } catch (Exception) { }
        }
        var byKey = Nodes.ToDictionary(n => n.Key, n => n);
        // Memes noeuds au meme endroit : compteurs sur place ; un noeud qui change de parent ou de nom (dossier deplace) rebatit l'arbre.
        if (tree.Nodes.Count == byKey.Count && tree.Nodes.All(n => byKey.TryGetValue(n.Key, out var was) && was.Dto.ParentKey == n.ParentKey && was.Dto.Label == n.Label))
        {
            foreach (var n in tree.Nodes) { byKey[n.Key].Count = n.Count; byKey[n.Key].SecondaryCount = n.SecondaryCount; }
            SyncVisibleNodes(); // une categorie peut devenir vide (masquee) ou ne plus l'etre
        }
        else
            ReplaceNodes(tree.Nodes);
        UpdateQuickFilterCounts(tree.Nodes);
        return true;
    }

    // ------------------------------------------------------------------ arbre : dossiers depliables, categories vides

    /// <summary>
    /// Montrer aussi les categories sans element diffusable (case « Afficher les catégories vides » sous l'arbre), attenuees, pour y deposer des
    /// fichiers. Cochee par defaut depuis le 2026-11-07.
    /// </summary>
    [ObservableProperty] private bool _showEmptyCategories = true;

    partial void OnShowEmptyCategoriesChanged(bool value)
    {
        SyncVisibleNodes();
        if (!_silent) PreferencesChanged?.Invoke();
    }

    /// <summary>Chevron, double-clic : deplie ou replie un dossier.</summary>
    [RelayCommand]
    private void ToggleExpand(MediaNodeViewModel? node)
    {
        if (node is not null) SetExpanded(node, !node.IsExpanded);
    }

    /// <summary>
    /// Deplie ou replie une categorie qui a des sous-categories. Replier le dossier du noeud courant ramene la selection sur le dossier
    /// replie (comme l'Explorateur et mAirList) : la liste montre alors tout le dossier.
    /// </summary>
    public void SetExpanded(MediaNodeViewModel node, bool expanded)
    {
        if (!node.IsCategory || node.Children.Count == 0 || node.IsExpanded == expanded) return;
        if (!expanded && SelectedNode is { } current && current.IsDescendantOf(node)) SelectedNode = node;
        node.IsExpanded = expanded;
        if (expanded) _expanded.Add(node.Key); else _expanded.Remove(node.Key);
        SyncVisibleNodes();
        if (!_silent) PreferencesChanged?.Invoke();
    }

    /// <summary>→ dans l'arbre : deplie le dossier courant, ou passe a son premier enfant s'il l'est deja. Faux = rien a faire ici (la vue passe aux resultats).</summary>
    public bool TreeRight()
    {
        if (SelectedNode is not { IsExpandable: true } node) return false;
        if (!node.IsExpanded) { SetExpanded(node, true); return true; }
        if (node.Children.FirstOrDefault(VisibleNodes.Contains) is not { } first) return false;
        SelectedNode = first;
        return true;
    }

    /// <summary>← dans l'arbre : replie le dossier courant, sinon remonte a la categorie parente. Faux = rien a faire.</summary>
    public bool TreeLeft()
    {
        if (SelectedNode is not { } node) return false;
        if (node.IsExpandable && node.IsExpanded) { SetExpanded(node, false); return true; }
        if (node.IsCategory && node.Parent is { IsCategory: true } parent && VisibleNodes.Contains(parent)) { SelectedNode = parent; return true; }
        return false;
    }

    /// <summary>Deplie les dossiers qui cachent un noeud ; vrai si l'arbre a change.</summary>
    private bool ExpandAncestors(MediaNodeViewModel node)
    {
        bool changed = false;
        for (var p = node.Parent; p is not null; p = p.Parent)
        {
            if (!p.IsCategory || p.IsExpanded) continue;
            p.IsExpanded = true;
            _expanded.Add(p.Key);
            changed = true;
        }
        return changed;
    }

    /// <summary>Un noeud cache (dossier replie, categorie vide) vient d'etre choisi par programme : ses dossiers se deplient et il s'affiche.</summary>
    private void RevealNode(MediaNodeViewModel node)
    {
        bool expanded = ExpandAncestors(node);
        SyncVisibleNodes(node);
        NodeRevealRequested?.Invoke(node);
        if (expanded && !_silent) PreferencesChanged?.Invoke();
    }

    /// <summary>Le noeud fait-il partie de l'arbre affiche, hors repli et hors categories vides ? (enveloppe « Catégories », doublons, groupes vides : non)</summary>
    private static bool IsTreeNode(MediaNodeViewModel n)
    {
        if (n.Level == 0 && n.Key == CategoriesRootKey) return false;
        if (IsDuplicateNode(n)) return false;
        // Un groupe dont tous les enfants font doublon (« États » sur un serveur sans « Hors diffusion ») disparait avec eux.
        return !(n.IsGroup && n.Key != "all" && n.Children.Count > 0 && n.Children.All(IsDuplicateNode));
    }

    private void SyncVisibleNodes() => SyncVisibleNodes(SelectedNode);

    /// <summary>
    /// Recalcule l'arbre affiche (dossiers deplies, categories vides, chevrons) et met <see cref="VisibleNodes"/> a jour par insertions et
    /// retraits : la liste garde sa selection et son defilement. <paramref name="keepVisible"/> (le noeud courant) et ses parents restent
    /// affiches meme vides, pour qu'un dossier vide choisi ou vide par une suppression ne disparaisse pas sous le curseur.
    /// </summary>
    private void SyncVisibleNodes(MediaNodeViewModel? keepVisible)
    {
        var forced = new HashSet<MediaNodeViewModel>();
        for (var n = keepVisible; n is not null; n = n.Parent) forced.Add(n);
        // Vide = rien de diffusable dans le noeud ni dans ses descendants ; les enfants suivent leur parent dans Nodes, on remonte donc a l'envers.
        var empty = new HashSet<MediaNodeViewModel>();
        for (int i = Nodes.Count - 1; i >= 0; i--)
            if (Nodes[i].Count == 0 && Nodes[i].Children.All(empty.Contains)) empty.Add(Nodes[i]);
        // Filtre : ce qui correspond, vide ou pas (on cherche ce nom-la, « aucun dossier » serait faux), avec ses parents pour le situer.
        string filter = TreeFilter.Trim();
        bool filtering = filter.Length > 0;
        var matched = new HashSet<MediaNodeViewModel>();
        var withMatch = new HashSet<MediaNodeViewModel>();
        if (filtering)
            foreach (var n in Nodes)
                if (n.IsMoveTarget && IsTreeNode(n) && CategoryOrder.MatchesFilter(n.SearchKey, filter))
                {
                    matched.Add(n);
                    for (var p = n; p is not null; p = p.Parent) withMatch.Add(p);
                }
        bool Shown(MediaNodeViewModel n) => IsTreeNode(n) && (filtering
            ? withMatch.Contains(n) || forced.Contains(n)
            : !n.IsCategory || ShowEmptyCategories || _rowsDragActive || !empty.Contains(n) || forced.Contains(n));

        var target = new List<MediaNodeViewModel>(Nodes.Count);
        var hidden = new HashSet<MediaNodeViewModel>();
        foreach (var n in Nodes)
        {
            if (n.IsCategory) n.IsExpandable = !filtering && n.Children.Any(Shown);
            bool parentOpen = n.Parent is not { } p || (!hidden.Contains(p) && (filtering || !p.IsCategory || p.IsExpanded));
            if (parentOpen && Shown(n)) target.Add(n); else hidden.Add(n);
            n.IsDimmed = filtering ? !matched.Contains(n) : empty.Contains(n);
        }
        _firstTreeMatch = target.FirstOrDefault(matched.Contains);
        TreeFilterSummary = !filtering ? "" : matched.Count == 0 ? $"Aucun dossier pour « {filter} »" : matched.Count == 1 ? "1 dossier" : $"{matched.Count} dossiers";
        ShowTreeFilter = filtering || Nodes.Count(n => n.IsMoveTarget) >= TreeFilterMinimum;

        bool wasSyncing = _syncingTree;
        _syncingTree = true;
        try
        {
            // Les deux listes suivent l'ordre de Nodes : apres les retraits, il ne reste qu'a inserer ce qui manque a sa place.
            var keep = new HashSet<MediaNodeViewModel>(target);
            for (int i = VisibleNodes.Count - 1; i >= 0; i--)
                if (!keep.Contains(VisibleNodes[i])) VisibleNodes.RemoveAt(i);
            for (int i = 0; i < target.Count; i++)
                if (i >= VisibleNodes.Count || !ReferenceEquals(VisibleNodes[i], target[i])) VisibleNodes.Insert(i, target[i]);
        }
        finally { _syncingTree = wasSyncing; }
        // Compteurs ou sous-categories changes : « Supprimer la catégorie… » suit l'arbre.
        NotifyCategoryActions();
    }

    /// <summary>Categorie « Nouveautés » de la station (code ou nom commencant par NOUVEAUT, sans accents) ; la plus haute dans l'arbre.</summary>
    public static int? FindNewCategory(IReadOnlyList<CategoryDto> cats)
    {
        bool Match(CategoryDto c) => MediaBrowserFormat.Fold(c.Code).StartsWith("NOUVEAUT", StringComparison.Ordinal) || MediaBrowserFormat.Fold(c.Name).StartsWith("NOUVEAUT", StringComparison.Ordinal);
        return (cats.FirstOrDefault(c => c.ParentId is null && Match(c)) ?? cats.FirstOrDefault(Match))?.Id;
    }

    private void UpdateQuickFilterCounts(IReadOnlyList<MediaTreeNodeDto> nodes)
    {
        foreach (var f in QuickFilters)
        {
            switch (f.Key)
            {
                case "new":
                    f.IsAvailable = _newCategoryId is not null;
                    f.Count = _newCategoryId is { } id ? nodes.FirstOrDefault(n => n.CategoryId == id)?.Count : null;
                    break;
                case "recent":
                case "missing":
                    f.Count = nodes.FirstOrDefault(n => n.Filter == f.Key)?.Count;
                    break;
                case "trash":
                    // Le serveur peut nommer ce noeud « trash » ou, plus ancien, « disabled » (hors diffusion) : meme chose, fiche desactivee. Plus de corbeille :
                    // la pastille ne se montre que s'il reste des fiches hors diffusion (ou tant qu'elle est choisie, pour pouvoir la quitter).
                    f.Count = (nodes.FirstOrDefault(n => n.Filter == "trash") ?? nodes.FirstOrDefault(n => n.Filter == "disabled"))?.Count;
                    f.IsAvailable = f.Count > 0 || f.IsSelected;
                    break;
            }
        }
    }

    private void UpdateLocalQuickFilterCounts()
    {
        foreach (var f in QuickFilters.Where(f => f.IsLocal))
            f.Count = IsComplete ? _all.Count(LocalPredicate(f.Key)) : null;
    }

    private async Task<IReadOnlyList<CategoryDto>> SafeCategoriesAsync()
    {
        try { return await _store.CategoriesAsync(); } catch (Exception) { return Array.Empty<CategoryDto>(); }
    }

    /// <summary>
    /// Aplatit l'arbre, parents avant enfants. Les categories de l'enveloppe « Catégories » passent au premier niveau (l'enveloppe reste
    /// dans <see cref="Nodes"/> sans enfants affiches, et ne s'affiche pas) ; les categories soeurs et les dossiers virtuels freres sont tries par
    /// <see cref="CategoryOrder.Natural"/> ; les autres noeuds gardent l'ordre du serveur.
    /// </summary>
    /// <param name="reuse">
    /// Noeuds deja affiches, par cle (rechargement silencieux, contrat 1.14) : un noeud identique (libelle, couleur, filtre, meme parent garde,
    /// meme niveau) est repris tel quel avec son nouveau compteur, pour que l'arbre affiche ne bouge pas ; null = tout est neuf.
    /// </param>
    public static List<MediaNodeViewModel> Flatten(IReadOnlyList<MediaTreeNodeDto> nodes, IReadOnlyDictionary<string, MediaNodeViewModel>? reuse = null)
    {
        var result = new List<MediaNodeViewModel>(nodes.Count);
        var byParent = nodes.GroupBy(n => n.ParentKey ?? "").ToDictionary(g => g.Key, g => g.ToList());
        var seen = new HashSet<string>(StringComparer.Ordinal);
        void Add(string parentKey, int level, MediaNodeViewModel? parent)
        {
            if (!byParent.TryGetValue(parentKey, out var children)) return;
            IEnumerable<MediaTreeNodeDto> ordered = children.All(c => c.CategoryId is not null || c.FolderId is not null)
                ? children.OrderBy(MediaNodeViewModel.NameOf, CategoryOrder.Natural).ThenBy(c => c.Key, StringComparer.Ordinal)
                : children;
            foreach (var c in ordered)
            {
                if (!seen.Add(c.Key)) continue; // boucle de parents : un noeud ne s'ajoute qu'une fois
                MediaNodeViewModel node;
                if (reuse is not null && reuse.TryGetValue(c.Key, out var was) && was.Level == level && ReferenceEquals(was.Parent, parent) && was.Dto with { Count = 0, SecondaryCount = 0 } == c with { Count = 0, SecondaryCount = 0 })
                {
                    // Parents avant enfants : ses enfants y seront rattaches a nouveau, dans le nouvel ordre.
                    node = was;
                    node.Children.Clear();
                    parent?.Children.Add(node);
                    node.Count = c.Count;
                    node.SecondaryCount = c.SecondaryCount;
                }
                else node = new MediaNodeViewModel(c, level, parent);
                result.Add(node);
                if (level == 0 && c.Key == CategoriesRootKey) Add(c.Key, 0, null);
                else Add(c.Key, level + 1, node);
            }
        }
        Add("", 0, null);
        return result;
    }

    /// <summary>Requete serveur : noeud de l'arbre, pastille de type, filtre rapide serveur (recent, missing, categorie Nouveautés), tri si le serveur le connait.</summary>
    public MediaQueryDto BuildQuery(int skip, int take = PageSize)
    {
        var n = SelectedNode?.Dto;
        string? filter = n?.Filter;
        int? category = n?.CategoryId;
        switch (ActiveQuickFilter)
        {
            case "recent": filter = "recent"; break;
            case "missing": filter = "missing"; break;
            case "trash": filter = "trash"; break;
            case "new" when _newCategoryId is { } id: category = id; break;
        }
        // Le type d'un noeud de type filtre la liste ; sur une categorie (un serveur d'avant le correctif l'y pose encore), c'est seulement sa nature par
        // defaut : un dossier montre tout ce qu'il compte, quelle que soit la nature de chaque element, et seule la pastille choisie le filtre.
        var nodeKind = n is { CategoryId: null } ? n.Kind : null;
        return new MediaQueryDto(string.IsNullOrWhiteSpace(SearchText) ? null : SearchText.Trim(), nodeKind ?? KindFilter, category, n?.FolderId, filter,
            IsServerSortKey(SortKey) ? SortKey : "artist", IsServerSortKey(SortKey) && SortDescending, skip, take,
            // Contrat 1.33 : une categorie montre aussi les titres qui y sont en secondaire ; un serveur plus ancien ne le demande pas.
            IncludeSecondary: _store.HasSecondaryCategories && category is not null);
    }

    private string ServerSignature() { var q = BuildQuery(0); return $"{q.Text}|{q.Kind}|{q.CategoryId}|{q.FolderId}|{q.Filter}"; }

    /// <summary>Premiere page tout de suite, puis complement par pages de <see cref="BulkPageSize"/> tant que le total reste sous la limite.</summary>
    public async Task SearchAsync()
    {
        int version = ++_queryVersion;
        _searchPending = false;
        var query = BuildQuery(0);
        await RunAsync(async () =>
        {
            var page = await _store.PageAsync(query);
            if (version != _queryVersion) return; // une recherche plus recente est partie entre-temps
            _all.Clear();
            _all.AddRange(page.Items.Select(ToRow));
            Total = page.Total;
            Project();
            while (_all.Count < Total && Total <= AutoLoadLimit)
            {
                var more = await _store.PageAsync(BuildQuery(_all.Count, BulkPageSize));
                if (version != _queryVersion) return;
                if (more.Items.Count == 0) break; // le serveur a moins de lignes qu'annonce : on s'arrete proprement
                Total = more.Total;
                Append(more.Items.Select(ToRow).ToList());
            }
            if (!IsServerSortKey(SortKey) || HasLocalFilter) Project(); else UpdateSummary();
        });
    }

    private MediaRowViewModel ToRow(MediaItemDto d)
    {
        var cat = d.CategoryId is { } c ? _categories.GetValueOrDefault(c) : null;
        var secondary = d.SecondaryCategoryIds;
        if (secondary is not { Count: > 0 }) return new MediaRowViewModel(d, cat?.Name, cat?.Color, IsDisabledView, _utcNow());
        // Contrat 1.33 : la ligne est-elle dans la categorie affichee par une categorie secondaire seulement ?
        int? shown = TargetCategoryId;
        bool here = shown is { } s && !IsInCategory(d.CategoryId, s) && secondary.Any(x => IsInCategory(x, s));
        return new MediaRowViewModel(d, cat?.Name, cat?.Color, IsDisabledView, _utcNow())
        {
            IsSecondaryHere = here,
            SecondaryNames = secondary.Select(x => _categories.GetValueOrDefault(x)?.Name ?? $"n° {x}").ToList(),
        };
    }

    private bool CanLoadMore() => HasMore && !IsBusy;

    [RelayCommand(CanExecute = nameof(CanLoadMore))]
    private async Task LoadMore()
    {
        var query = BuildQuery(_all.Count, BulkPageSize);
        int version = _queryVersion;
        await RunAsync(async () =>
        {
            var page = await _store.PageAsync(query);
            if (version != _queryVersion) return;
            Total = page.Total;
            Append(page.Items.Select(ToRow).ToList());
            if (!IsServerSortKey(SortKey) || HasLocalFilter) Project(); else UpdateSummary();
        });
    }

    /// <summary>Ajoute des lignes deja triees par le serveur : sans reinitialiser la liste (la selection reste).</summary>
    private void Append(List<MediaRowViewModel> rows)
    {
        _all.AddRange(rows);
        var p = HasLocalFilter ? LocalPredicate(ActiveQuickFilter!) : null;
        foreach (var r in rows) if (p is null || p(r)) Items.Add(r);
        UpdateSummary();
    }

    /// <summary>Filtre local puis tri local : une seule notification pour la liste, selection conservee par identifiant.</summary>
    private void Project()
    {
        IEnumerable<MediaRowViewModel> rows = _all;
        if (HasLocalFilter) rows = rows.Where(LocalPredicate(ActiveQuickFilter!));
        var sorted = rows.OrderBy(r => r, Comparer<MediaRowViewModel>.Create(RowComparison(SortKey, SortDescending))).ToList();
        var keep = SelectedItem?.Id;
        Items.ReplaceAll(sorted);
        // La liste repart de zero : la ligne courante est retrouvee par identifiant, une selection multiple retombe sur elle (comme la vue).
        SelectedItem = keep is { } id ? sorted.FirstOrDefault(r => r.Id == id) : null;
        _selectedRows = SelectedItem is { } s ? new[] { s } : Array.Empty<MediaRowViewModel>();
        UpdateSelectionText();
        NotifyRowCommands();
        UpdateSummary();
    }

    public static Func<MediaRowViewModel, bool> LocalPredicate(string key) => key switch
    {
        "unanalyzed" => r => !r.IsAnalyzed,
        "neverplayed" => r => r.NeverPlayed,
        _ => _ => true,
    };

    /// <summary>Comparaison locale par colonne, artiste puis titre en depart ; culture courante pour les textes.</summary>
    public static Comparison<MediaRowViewModel> RowComparison(string key, bool descending)
    {
        var text = StringComparer.CurrentCulture;
        int ByArtistTitle(MediaRowViewModel a, MediaRowViewModel b) { int c = text.Compare(a.Artist, b.Artist); return c != 0 ? c : text.Compare(a.Title, b.Title); }
        Comparison<MediaRowViewModel> primary = key switch
        {
            "title" => (a, b) => text.Compare(a.Title, b.Title),
            "album" => (a, b) => text.Compare(a.Album, b.Album),
            "duration" => (a, b) => a.Duration.CompareTo(b.Duration),
            "intro" => (a, b) => a.Intro.CompareTo(b.Intro),
            "year" => (a, b) => (a.Year ?? 0).CompareTo(b.Year ?? 0),
            "category" => (a, b) => CategoryOrder.Natural.Compare(a.CategoryName, b.CategoryName),
            "lastplayed" => (a, b) => (a.Dto.LastPlayedAt ?? DateTime.MinValue).CompareTo(b.Dto.LastPlayedAt ?? DateTime.MinValue),
            "playcount" => (a, b) => a.PlayCount.CompareTo(b.PlayCount),
            "added" => (a, b) => a.Dto.AddedAt.CompareTo(b.Dto.AddedAt),
            "kind" => (a, b) => ((int)a.Kind).CompareTo((int)b.Kind),
            _ => ByArtistTitle,
        };
        return (a, b) =>
        {
            int c = primary(a, b);
            if (descending) c = -c;
            return c != 0 ? c : ByArtistTitle(a, b);
        };
    }

    private void UpdateSummary()
    {
        long ms = 0;
        foreach (var r in Items) ms += (long)r.Duration.TotalMilliseconds;
        TotalDurationText = MediaBrowserFormat.Total(TimeSpan.FromMilliseconds(ms));
        OnPropertyChanged(nameof(CountText));
        OnPropertyChanged(nameof(HasMore));
        OnPropertyChanged(nameof(IsComplete));
        SummaryText = IsBusy && !IsComplete && Total <= AutoLoadLimit
            ? $"chargement… {_all.Count.ToString("N0", MediaBrowserFormat.Fr)} / {Total.ToString("N0", MediaBrowserFormat.Fr)}"
            : Total == 0 ? "aucun élément" : $"{CountText} · {TotalDurationText} · tri : {SortLabel}";
        UpdateLocalQuickFilterCounts();
        LoadMoreCommand.NotifyCanExecuteChanged();
    }

    [RelayCommand]
    private Task Refresh() => InitializeThenSearchAsync();

    private async Task InitializeThenSearchAsync() { await InitializeAsync(); await SearchAsync(); }

    /// <summary>Tri par colonne : un second clic sur la meme colonne inverse l'ordre. Local quand tout est charge, sinon relance la requete si le serveur connait la cle.</summary>
    [RelayCommand]
    private Task Sort(string key)
    {
        key = key.ToLowerInvariant();
        if (string.Equals(key, SortKey, StringComparison.Ordinal)) SortDescending = !SortDescending;
        else { SortKey = key; SortDescending = false; }
        OnPropertyChanged(nameof(SortLabel));
        PreferencesChanged?.Invoke();
        if (IsComplete || !IsServerSortKey(key)) { Project(); return Task.CompletedTask; }
        return SearchAsync();
    }

    partial void OnSelectedNodeChanged(MediaNodeViewModel? value)
    {
        OnDisabledViewChanged();
        OnPropertyChanged(nameof(ShowsFolder));
        OnPropertyChanged(nameof(CurrentFolder));
        OnPropertyChanged(nameof(TakeOutOfFolderLabel));
        OnPropertyChanged(nameof(DeleteFolderLabel));
        NotifyRowCommands();
        DeleteFolderCommand.NotifyCanExecuteChanged();
        NotifyFolderMove();
        NotifyCategoryActions();
        // Choisi par programme sous un dossier replie (ou vide masque) : ses dossiers se deplient pour qu'il se voie dans l'arbre.
        if (value is not null && !_syncingTree && !VisibleNodes.Contains(value) && Nodes.Contains(value) && IsTreeNode(value)) RevealNode(value);
        if (value is not null && !_silent) _ = SearchAsync();
    }

    partial void OnActiveQuickFilterChanged(string? value) { OnDisabledViewChanged(); NotifyRowCommands(); }

    private void OnDisabledViewChanged()
    {
        OnPropertyChanged(nameof(IsDisabledView));
        OnPropertyChanged(nameof(DeleteTooltip));
    }

    partial void OnSearchTextChanged(string value) { if (_silent) return; _searchRemaining = SearchDelay; _searchPending = true; }

    /// <summary>Vide la recherche et relance tout de suite (sans attendre la temporisation).</summary>
    [RelayCommand]
    private void ClearSearch()
    {
        if (SearchText.Length == 0) return;
        _silent = true;
        try { SearchText = ""; } finally { _silent = false; }
        _searchPending = false;
        _ = SearchAsync();
    }

    /// <summary>Échap : d'abord la recherche (vraie = consommee), sinon rien (la fenetre se ferme).</summary>
    public bool HandleEscape()
    {
        if (SearchText.Length > 0) { ClearSearch(); return true; }
        if (TreeFilter.Length > 0) { TreeFilter = ""; return true; }
        return false;
    }

    private void OnTick(TimeSpan delta, DateTime now)
    {
        TickMoveNotice(delta);
        if (_searchPending)
        {
            _searchRemaining -= delta;
            if (_searchRemaining <= TimeSpan.Zero) _ = SearchAsync();
        }
        if (IsPflPlaying && _pfl is { IsPlaying: false }) ClearPflIndicator();
    }

    partial void OnSelectedItemChanged(MediaRowViewModel? value)
    {
        if (_selectedRows.Count <= 1) _selectedRows = value is null ? Array.Empty<MediaRowViewModel>() : new[] { value };
        UpdateSelectionText();
        NotifyRowCommands();
    }

    /// <summary>Selection multiple transmise par la vue ; l'ordre de la liste est retabli (l'insertion respecte l'ordre affiche).</summary>
    public void SetSelectedRows(IEnumerable<MediaRowViewModel> rows)
    {
        var set = rows.ToHashSet();
        _selectedRows = set.Count <= 1 ? set.ToList() : Items.Where(set.Contains).ToList();
        UpdateSelectionText();
        NotifyRowCommands();
    }

    public IReadOnlyList<MediaRowViewModel> SelectedRows => _selectedRows;

    /// <summary>Selection a garder quand l'ecran est quitte (poste Avalonia : la vue sortante vide ses selections en se detachant).</summary>
    public MediaSelection KeepSelection() => new(SelectedNode, SelectedItem, _selectedRows.ToList());

    /// <summary>Remet une selection gardee, sans relancer de recherche : seulement ce que la vue a vide et qui existe encore.</summary>
    public void RestoreSelection(MediaSelection kept)
    {
        if (SelectedNode is null && kept.Node is not null && Nodes.Contains(kept.Node))
        {
            _silent = true;
            try { SelectedNode = kept.Node; } finally { _silent = false; }
        }
        if (SelectedItem is null && kept.Item is not null && Items.Contains(kept.Item))
        {
            SelectedItem = kept.Item;
            SetSelectedRows(kept.Rows.Where(Items.Contains));
        }
    }

    private void UpdateSelectionText()
    {
        SelectionCount = _selectedRows.Count;
        SelectionText = _selectedRows.Count > 1 ? $"{_selectedRows.Count} sélectionnés · {MediaBrowserFormat.Total(TimeSpan.FromMilliseconds(_selectedRows.Sum(r => r.Duration.TotalMilliseconds)))}" : "";
    }

    private void NotifyRowCommands()
    {
        InsertNextCommand.NotifyCanExecuteChanged();
        InsertEndCommand.NotifyCanExecuteChanged();
        PflCommand.NotifyCanExecuteChanged();
        OpenDetailCommand.NotifyCanExecuteChanged();
        OpenCueEditorCommand.NotifyCanExecuteChanged();
        CopyPathCommand.NotifyCanExecuteChanged();
        DeleteCommand.NotifyCanExecuteChanged();
        RestoreCommand.NotifyCanExecuteChanged();
        MoveToCommand.NotifyCanExecuteChanged();
        TakeOutOfFolderCommand.NotifyCanExecuteChanged();
        NotifySecondaryCommands();
    }

    // ------------------------------------------------------------------ actions

    /// <summary>Lignes visees par une action : la selection multiple, sinon la ligne courante.</summary>
    private IReadOnlyList<MediaRowViewModel> TargetRows() => _selectedRows.Count > 1 ? _selectedRows : SelectedItem is { } s ? new[] { s } : Array.Empty<MediaRowViewModel>();

    /// <summary>Lignes a inserer : la selection multiple (sans les fichiers manquants ni les fiches hors diffusion), sinon la ligne courante.</summary>
    private List<MediaRowViewModel> InsertableRows() => TargetRows().Where(r => !r.IsMissing && !r.IsDisabled).ToList();

    private bool CanInsert() => InsertableRows().Count > 0 && Target is { CanInsert: true };

    [RelayCommand(CanExecute = nameof(CanInsert))]
    private Task InsertNext() => InsertAsync(atEnd: false);

    private bool CanInsertEnd() => CanInsert() && HasEndTarget;

    [RelayCommand(CanExecute = nameof(CanInsertEnd))]
    private Task InsertEnd() => InsertAsync(atEnd: true);

    /// <summary>« En suivant » empile juste apres la ligne courante : on insere du dernier au premier pour garder l'ordre affiche.</summary>
    private async Task InsertAsync(bool atEnd)
    {
        if (Target is null) return;
        var rows = InsertableRows();
        if (rows.Count == 0) return;
        int skipped = _selectedRows.Count > 1 ? _selectedRows.Count - rows.Count : 0;
        var order = atEnd ? rows : Enumerable.Reverse(rows).ToList();
        try
        {
            string? warning = null, notice = null;
            foreach (var item in order)
            {
                string? refusal = await Target.InsertAsync(item.Id, atEnd);
                if (refusal is not null) { SetStatus(refusal, true); return; }
                warning ??= Target.LastWarning;
                notice ??= Target.LastNotice;
            }
            string text = rows.Count == 1
                ? Target.Confirmation(rows[0].Headline, atEnd)
                : $"{rows.Count} éléments ajoutés {(atEnd ? "en fin" : "en suivant")} ({Target.Label})";
            if (skipped > 0) text += $" · {skipped} fichier{(skipped > 1 ? "s" : "")} manquant{(skipped > 1 ? "s" : "")} ignoré{(skipped > 1 ? "s" : "")}";
            // Recalage par les gardes du direct (ligne qui part, ecran, heure fixe imminente) : ou l'element est alle, et pourquoi.
            if (notice is not null) text += " · " + notice;
            if (warning is not null) text += " · attention : " + warning;
            SetStatus(text, false);
        }
        catch (Exception ex) { SetStatus("Insertion impossible : " + ex.Message, true); }
    }

    private bool CanPfl() => _pfl is { IsAvailable: true } && (SelectedItem is not null || IsPflPlaying);

    /// <summary>Ctrl+P (comme a l'antenne ; Espace ne joue rien dans une liste) : arrete la pre-ecoute en cours, sinon lance celle de la ligne courante.</summary>
    [RelayCommand(CanExecute = nameof(CanPfl))]
    private async Task Pfl()
    {
        if (_pfl is null) return;
        if (IsPflPlaying) { _pfl.Stop(); ClearPflIndicator(); return; }
        if (SelectedItem is { } item) await StartPflAsync(item);
    }

    private bool CanPflRow(MediaRowViewModel? row) => _pfl is { IsAvailable: true } && row is not null;

    /// <summary>Double-clic sur une ligne de l'ancien poste Windows : pre-ecoute de cette ligne (remplace celle en cours) ; un second double-clic sur la meme ligne l'arrete.</summary>
    [RelayCommand(CanExecute = nameof(CanPflRow))]
    private async Task PflRow(MediaRowViewModel? row)
    {
        if (_pfl is null || row is null) return;
        if (IsPflPlaying)
        {
            bool same = ReferenceEquals(_pflRow, row);
            _pfl.Stop();
            ClearPflIndicator();
            if (same) return;
        }
        await StartPflAsync(row);
    }

    private async Task StartPflAsync(MediaRowViewModel item)
    {
        bool ok;
        try { ok = await _pfl!.PlayAsync(item.ToPlaylistItem(item.Id)); }
        catch (Exception ex) { SetStatus("Pré-écoute impossible : " + ex.Message, true); return; }
        if (!ok) { SetStatus($"Pré-écoute impossible : fichier de « {item.Title} » introuvable depuis ce poste", true); return; }
        _pflRow = item;
        item.IsAuditioning = true;
        PflTitle = item.Title;
        SetStatus($"Pré-écoute : {item.Headline} · {ShortcutCatalog.Display("Ctrl+P")} pour arrêter", false);
        PflCommand.NotifyCanExecuteChanged();
    }

    private void ClearPflIndicator()
    {
        if (_pflRow is { } r) r.IsAuditioning = false;
        _pflRow = null;
        PflTitle = null;
        PflCommand.NotifyCanExecuteChanged();
    }

    private bool CanOpenDetail() => SelectedItem is not null;

    [RelayCommand(CanExecute = nameof(CanOpenDetail))]
    private void OpenDetail() { if (SelectedItem is { } item) DetailRequested?.Invoke(item.Id); }

    /// <summary>
    /// Double-clic sur une ligne (poste Avalonia) : la fiche de cette ligne, comme F2. Rien ne s'insere : Entrée et le glisser
    /// restent les gestes d'insertion, Ctrl+P celui de la pre-ecoute.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanOpenRowDetail))]
    private void OpenRowDetail(MediaRowViewModel? row) { if (row is not null) DetailRequested?.Invoke(row.Id); }

    private static bool CanOpenRowDetail(MediaRowViewModel? row) => row is not null;

    private bool CanOpenCueEditor() => SelectedItem is { IsMissing: false };

    [RelayCommand(CanExecute = nameof(CanOpenCueEditor))]
    private void OpenCueEditor() { if (SelectedItem is { } item) CueEditorRequested?.Invoke(item.Id); }

    private bool CanCopyPath() => SelectedItem is not null && ClipboardWriter is not null;

    /// <summary>Ctrl+C : chemin du fichier (les chemins de la selection multiple, un par ligne).</summary>
    [RelayCommand(CanExecute = nameof(CanCopyPath))]
    private void CopyPath()
    {
        if (ClipboardWriter is null) return;
        var rows = _selectedRows.Count > 1 ? _selectedRows : SelectedItem is { } s ? new[] { s } : Array.Empty<MediaRowViewModel>();
        if (rows.Count == 0) return;
        try
        {
            ClipboardWriter(string.Join(Environment.NewLine, rows.Select(r => r.FilePath)));
            SetStatus(rows.Count == 1 ? "Chemin copié : " + rows[0].FilePath : $"{rows.Count} chemins copiés", false);
        }
        catch (Exception ex) { SetStatus("Copie impossible : " + ex.Message, true); }
    }

    /// <summary>Apres modification d'une fiche : la ligne est relue pour refleter le changement.</summary>
    public async Task RefreshItemAsync(long id)
    {
        var detail = await _store.DetailAsync(id);
        if (detail is null) return;
        int i = _all.FindIndex(r => r.Id == id);
        if (i < 0) return;
        var dto = _all[i].Dto with { Title = detail.Title, Artist = detail.Artist, Album = detail.Album, Year = detail.Year, Kind = detail.Kind, CategoryId = detail.CategoryId };
        var row = new MediaRowViewModel(dto, detail.CategoryName, detail.CategoryId is { } c ? _categories.GetValueOrDefault(c)?.Color : null);
        _all[i] = row;
        int j = Items.IndexOf(Items.FirstOrDefault(r => r.Id == id)!);
        if (j >= 0) Items[j] = row;
        SelectedItem = row;
    }

    // ------------------------------------------------------------------ ajout de fichiers (ADR-0035)

    /// <summary>Categorie cible des ajouts : le noeud de categorie selectionne, ou la categorie Nouveautés si ce filtre rapide est actif ; null = a choisir dans la bande.</summary>
    public int? TargetCategoryId => ActiveQuickFilter == "new" && _newCategoryId is { } n ? n : SelectedNode?.Dto.CategoryId;
    public string? TargetCategoryName => TargetCategoryId is { } id ? _categories.GetValueOrDefault(id)?.Name : null;

    private bool CanAddFiles() => CanUpload && FilePicker is not null;

    /// <summary>Ctrl+Maj+A : selecteur multi-fichiers, puis mise en file vers la categorie cible.</summary>
    [RelayCommand(CanExecute = nameof(CanAddFiles))]
    private void AddFiles()
    {
        var picked = FilePicker?.Invoke();
        if (picked is { Count: > 0 }) EnqueueFiles(picked);
    }

    private bool CanAddFolder() => CanUpload && FolderPicker is not null;

    /// <summary>Selecteur de dossier : tous les fichiers audio du dossier et de ses sous-dossiers.</summary>
    [RelayCommand(CanExecute = nameof(CanAddFolder))]
    private void AddFolder()
    {
        var folder = FolderPicker?.Invoke();
        if (!string.IsNullOrEmpty(folder)) EnqueueFiles(new[] { folder });
    }

    /// <summary>
    /// Met des chemins (fichiers ou dossiers) en file d'import. node = noeud de l'arbre recevant le depot (sa categorie, ou a choisir pour un
    /// type / filtre) ; null = la cible courante. Retourne le nombre de fichiers audio retenus.
    /// </summary>
    public int EnqueueFiles(IEnumerable<string> paths, MediaNodeViewModel? node = null)
    {
        if (!CanUpload) { SetStatus(UploadDisabledReason, true); return 0; }
        int? category = node is not null ? node.Dto.CategoryId : TargetCategoryId;
        string? name = category is { } id ? _categories.GetValueOrDefault(id)?.Name ?? node?.Label : null;
        int added = Imports.Enqueue(paths, category, name);
        if (added == 0) { SetStatus("Aucun fichier audio à ajouter (formats : " + string.Join(", ", MediaImportQueue.AudioExtensions.Select(e => e.TrimStart('.'))) + ")", true); return 0; }
        string count = added == 1 ? "1 fichier" : $"{added} fichiers";
        SetStatus(category is null
            ? $"{count} à ajouter : choisissez la catégorie dans la bande « Ajouts », puis « Démarrer les envois »"
            : Imports.KeepFileTags ? $"{count} à ajouter dans {name}" : $"{count} à ajouter dans {name} : « Démarrer les envois » dans la bande « Ajouts »", false);
        return added;
    }

    /// <summary>Un envoi a abouti : la ligne entre dans la liste si elle repond au filtre courant (tri respecte) et devient la ligne courante.</summary>
    private void OnImportCompleted(MediaImportItem import, MediaUploadResultDto result)
    {
        var d = result.Item;
        string headline = TimeText.ItemLabel(d.Artist, d.Title);
        var existing = _all.FirstOrDefault(r => r.Id == d.Id);
        if (existing is null && Matches(d))
        {
            var cat = d.CategoryId is { } c ? _categories.GetValueOrDefault(c) : null;
            existing = new MediaRowViewModel(MediaRowViewModel.ToItem(d), d.CategoryName ?? cat?.Name, cat?.Color, IsDisabledView);
            _all.Add(existing);
            Total++;
            var keep = SelectedItem;
            Project();
            SelectedItem = keep is { } k ? Items.FirstOrDefault(r => r.Id == k.Id) : null;
        }
        if (existing is not null && (HasLocalFilter ? LocalPredicate(ActiveQuickFilter!)(existing) : true))
        {
            SelectedItem = existing;
            _selectedRows = new[] { existing };
            UpdateSelectionText();
            NotifyRowCommands();
            RevealRequested?.Invoke(existing);
        }
        string where = d.CategoryName ?? (d.CategoryId is { } cc ? _categories.GetValueOrDefault(cc)?.Name : null) ?? "la médiathèque";
        string text = result.Created ? $"« {headline} » ajouté dans {where}" : $"« {headline} » était déjà dans {where} : rien n'a été créé";
        if (existing is null) text += " (hors du filtre affiché)";
        if (result.Warning is { } w) text += " · attention : " + w;
        SetStatus(text, false);
    }

    /// <summary>La categorie <paramref name="categoryId"/> est-elle <paramref name="root"/> ou l'une de ses sous-categories ? (un dossier montre aussi ses sous-dossiers)</summary>
    private bool IsInCategory(int? categoryId, int root)
    {
        for (int guard = 0; categoryId is { } id && guard < 32; guard++)
        {
            if (id == root) return true;
            categoryId = _categories.GetValueOrDefault(id)?.ParentId;
        }
        return false;
    }

    /// <summary>La fiche repond-elle a la requete courante ? Approximation locale (categorie et ses sous-categories, texte, type, filtre) ; un dossier virtuel n'est pas connu du poste.</summary>
    public bool Matches(MediaDetailDto d)
    {
        var q = BuildQuery(0);
        if (q.FolderId is not null) return false;
        var now = _utcNow();
        bool filterOk = q.Filter switch
        {
            "missing" => d.IsMissing,
            "trash" or "disabled" => !d.IsEnabled,
            "expired" => d.EndDate is { } e && e < now,
            "recent" => d.AddedAt >= now.AddDays(-7),
            "all" => true,
            _ => d.IsEnabled && !d.IsMissing,
        };
        if (!filterOk) return false;
        if (q.Kind is { } k && d.Kind != k) return false;
        if (q.CategoryId is { } c && !IsInCategory(d.CategoryId, c)) return false;
        if (!string.IsNullOrWhiteSpace(q.Text))
        {
            string hay = d.Artist + " " + d.Title + " " + d.Album;
            if (!q.Text.Split(' ', StringSplitOptions.RemoveEmptyEntries).All(t => hay.Contains(t, StringComparison.OrdinalIgnoreCase))) return false;
        }
        return true;
    }

    // ------------------------------------------------------------------ suppression definitive (contrat 1.24, complement ADR-0035 du 2026-11-07) et fiches hors diffusion

    /// <summary>Supprimer : avec le droit, sur une selection ; dans la vue hors diffusion, seulement face a un serveur qui supprime pour de bon (sinon il n'y a rien a faire).</summary>
    private bool CanDelete() => _store.CanDeleteMedia && TargetRows().Count > 0 && (_store.DeletesForGood || !IsDisabledView);

    /// <summary>
    /// Suppr : plus de corbeille. Le serveur dit d'abord ce qui se passera (apercu sans ecriture : refus nommes, heures a venir touchees), le poste le demande avec
    /// la question du serveur, en rouge (rien ne pourra etre annule), puis la meme demande confirmee supprime fiches et fichiers en un seul appel. Face a un
    /// serveur de moins de 1.24, qui n'a que l'ancienne corbeille : la selection passe hors diffusion, fichier garde, et la question le dit.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanDelete))]
    private async Task Delete()
    {
        var rows = TargetRows().ToList();
        if (rows.Count == 0) return;
        if (!_store.DeletesForGood) { await DisableOnOlderServerAsync(rows); return; }
        _lastMove = null;
        MoveNotice = "";
        MediaDeleteResultDto preview;
        try { preview = await _store.DeleteAsync(new MediaDeleteRequest(rows.Select(r => r.Id).ToList())); }
        catch (Exception ex) { SetStatus("Suppression impossible : " + ex.Message, true); return; }
        if (preview.Deletable == 0)
        {
            // Rien de supprimable : les refus disent pourquoi (a l'antenne, dans la playlist, creneau d'horloge, campagne…).
            SetStatus(preview.Refused.Count == 0 ? "Rien à supprimer : ces éléments n'existent plus" : MediaDeleteRules.Summary(preview), true);
            return;
        }
        if (Dialogs is { } dlg && !await dlg.ConfirmAsync(preview.ConfirmQuestion ?? MediaDeleteRules.Question(preview.Deletable, null),
                preview.ConfirmDetail ?? MediaDeleteRules.Detail(preview.Deletable, preview.FutureLines, preview.Refused, 0),
                "Supprimer définitivement", ConfirmSeverity.Destructive, "Annuler")) return;
        MediaDeleteResultDto done;
        try { done = await _store.DeleteAsync(new MediaDeleteRequest(rows.Select(r => r.Id).Where(id => preview.Refused.All(x => x.Id != id)).ToList(), Confirmed: true)); }
        catch (Exception ex) { SetStatus("Suppression impossible : " + ex.Message, true); await SearchAsync(); return; }
        var deleted = done.Deleted.Select(d => d.Id).ToList();
        RemoveRows(deleted);
        if (IsDisabledView) BumpDisabledCount(-deleted.Count);
        var summary = done with { Refused = preview.Refused.Concat(done.Refused).ToList() };
        SetStatus(MediaDeleteRules.Summary(summary), deleted.Count == 0 || summary.Refused.Count > 0);
        await RefreshTreeAsync();
    }

    /// <summary>Serveur de moins de 1.24 : l'ancienne corbeille seulement, reversible ; la question dit ce qui se passe vraiment (fiche hors diffusion, fichier garde).</summary>
    private async Task DisableOnOlderServerAsync(IReadOnlyList<MediaRowViewModel> rows)
    {
        string what = rows.Count == 1 ? $"« {rows[0].Headline} »" : $"ces {rows.Count} éléments";
        if (Dialogs is { } dlg && !await dlg.ConfirmAsync($"Mettre {what} hors diffusion ?",
                "Ce serveur ne supprime pas encore (contrat 1.24 requis) : la fiche sort des tirages et de l'antenne, son fichier est gardé. Le filtre « Hors diffusion » la remet en diffusion ; mettez le serveur à jour pour supprimer.",
                "Mettre hors diffusion", ConfirmSeverity.Normal, "Annuler")) return;
        var done = new List<long>();
        int failed = 0;
        try { foreach (var r in rows) if (await _store.DisableAsync(r.Id)) done.Add(r.Id); else failed++; }
        catch (Exception ex) { SetStatus("Mise hors diffusion impossible : " + ex.Message, true); RemoveRows(done); return; }
        RemoveRows(done);
        string text = done.Count == 1 ? $"« {rows.First(r => r.Id == done[0]).Headline} » mis hors diffusion (fichier gardé)" : $"{done.Count} éléments mis hors diffusion (fichiers gardés)";
        if (failed > 0) text += $" · {failed} déjà hors diffusion ou introuvable{(failed > 1 ? "s" : "")}";
        SetStatus(text, done.Count == 0);
        BumpDisabledCount(done.Count);
        await RefreshTreeAsync();
    }

    private bool CanRestore() => _store.CanDeleteMedia && IsDisabledView && TargetRows().Count > 0;

    /// <summary>Dans la vue hors diffusion : la selection redevient diffusable.</summary>
    [RelayCommand(CanExecute = nameof(CanRestore))]
    private async Task Restore()
    {
        var rows = TargetRows().ToList();
        if (rows.Count == 0) return;
        var restored = new List<long>();
        try
        {
            foreach (var r in rows) if (await _store.RestoreAsync(r.Id)) restored.Add(r.Id);
        }
        catch (Exception ex) { SetStatus("Remise en diffusion impossible : " + ex.Message, true); RemoveRows(restored); return; }
        RemoveRows(restored);
        SetStatus(restored.Count == 1 ? $"« {rows.First(r => r.Id == restored[0]).Headline} » remis en diffusion" : $"{restored.Count} éléments remis en diffusion", restored.Count == 0);
        BumpDisabledCount(-restored.Count);
        await RefreshTreeAsync();
    }

    /// <summary>La fiche (fenetre de detail) a supprime l'element : sa ligne quitte la liste.</summary>
    public async Task OnItemDeletedElsewhereAsync(long id)
    {
        if (_all.Any(r => r.Id == id))
        {
            if (IsDisabledView) BumpDisabledCount(-1);
            RemoveRows(new[] { id });
        }
        await RefreshTreeAsync();
    }

    /// <summary>La fiche a remis l'element en diffusion, ou l'a mis hors diffusion (serveur ancien) : la ligne sort de la vue si elle n'y a plus sa place, sinon elle est relue.</summary>
    public async Task OnItemEnabledElsewhereAsync(long id, bool enabled)
    {
        if (_all.All(r => r.Id != id)) { await RefreshTreeAsync(); return; }
        bool all = SelectedNode?.Dto.Filter == "all";
        if (all) await RefreshItemAsync(id);
        else if (enabled == IsDisabledView) RemoveRows(new[] { id });
        BumpDisabledCount(enabled ? -1 : 1);
        await RefreshTreeAsync();
    }

    /// <summary>Retire des lignes de la liste (suppression, remise en diffusion) et garde une ligne courante voisine pour enchainer au clavier.</summary>
    private void RemoveRows(IReadOnlyList<long> ids)
    {
        if (ids.Count == 0) return;
        var set = ids.ToHashSet();
        int first = -1;
        for (int i = 0; i < Items.Count; i++) if (set.Contains(Items[i].Id)) { first = i; break; }
        _all.RemoveAll(r => set.Contains(r.Id));
        foreach (var r in Items.Where(r => set.Contains(r.Id)).ToList()) Items.Remove(r);
        Total = Math.Max(0, Total - ids.Count);
        SelectedItem = Items.Count == 0 ? null : Items[Math.Clamp(first < 0 ? 0 : first, 0, Items.Count - 1)];
        _selectedRows = SelectedItem is { } s ? new[] { s } : Array.Empty<MediaRowViewModel>();
        UpdateSelectionText();
        NotifyRowCommands();
        UpdateSummary();
    }

    /// <summary>Compteur du filtre « Hors diffusion », tenu a jour avant que l'arbre ne soit relu ; la pastille disparait a zero (sauf si elle est choisie).</summary>
    private void BumpDisabledCount(int delta)
    {
        var f = QuickFilters.First(q => q.Key == "trash");
        if (f.Count is { } c) f.Count = Math.Max(0, c + delta);
        f.IsAvailable = f.Count > 0 || f.IsSelected;
    }

    private void SetStatus(string text, bool error) { Status = text; HasError = error; }

    /// <summary>
    /// La derniere lecture (arbre, page de resultats) a echoue : la liste le dit en grand (« La médiathèque ne répond pas », Réessayer). Un geste refuse (suppression,
    /// deplacement, categorie…) ne leve que <see cref="HasError"/> : sa phrase s'ecrit dans la barre d'etat, la liste reste lisible.
    /// </summary>
    [ObservableProperty] private bool _loadFailed;

    private async Task RunAsync(Func<Task> action)
    {
        IsBusy = true;
        LoadMoreCommand.NotifyCanExecuteChanged();
        try { await action(); LoadFailed = false; if (HasError) SetStatus("", false); }
        catch (Exception ex) { SetStatus("Médiathèque : " + ex.Message, true); LoadFailed = true; }
        finally { IsBusy = false; LoadMoreCommand.NotifyCanExecuteChanged(); if (SummaryText.StartsWith("chargement", StringComparison.Ordinal)) UpdateSummary(); }
    }
}

/// <summary>Cible « playlist d'antenne » : par le controleur d'antenne quand le poste est relie, sinon insertion locale (demonstration).</summary>
/// <summary>Selection gardee de la mediatheque : categorie, ligne courante et lignes choisies (dans l'ordre affiche).</summary>
public readonly record struct MediaSelection(MediaNodeViewModel? Node, MediaRowViewModel? Item, IReadOnlyList<MediaRowViewModel> Rows);

public sealed class PlaylistInsertTarget : IMediaInsertTarget
{
    private readonly MainViewModel _main;
    private readonly IMediaStore _store;
    private readonly Func<DateTime> _now;

    public PlaylistInsertTarget(MainViewModel main, IMediaStore store, Func<DateTime>? now = null) { _main = main; _store = store; _now = now ?? (() => DateTime.Now); }

    public string Label => "playlist";
    public bool CanInsert => true;
    /// <summary>Hors masque de diffusion 168 h ou hors periode a l'instant de l'insertion (ADR-0028) : averti, jamais refuse.</summary>
    public string? LastWarning { get; private set; }
    /// <summary>Recalage de la derniere insertion par les gardes du direct (tenant de l'antenne ou demonstration) ; null si elle est allee ou demande.</summary>
    public string? LastNotice { get; private set; }

    private async Task<string?> WarningAsync(long mediaItemId, CancellationToken ct)
    {
        try
        {
            var d = await _store.DetailAsync(mediaItemId, ct);
            if (d is null) return null;
            var local = _now();
            if (d.StartDate is { } s && local.Date < s.ToLocalTime().Date) return $"hors période de validité (à partir du {s.ToLocalTime():dd/MM/yyyy})";
            if (d.EndDate is { } e && local.Date > e.ToLocalTime().Date) return $"hors période de validité (jusqu'au {e.ToLocalTime():dd/MM/yyyy})";
            var mask = d.WeekMask ?? WeekMasks.FromLegacy(d.DaypartHoursMask, d.DaypartDaysMask);
            return WeekMasks.IsAllowed(mask, local.DayOfWeek, local.Hour) ? null : $"hors masque de diffusion ({local:ddd HH}h, {WeekMasks.Count(mask)}/168 heures autorisées)";
        }
        catch (Exception) { return null; }
    }

    public async Task<string?> InsertAsync(long mediaItemId, bool atEnd, CancellationToken ct = default)
    {
        LastWarning = await WarningAsync(mediaItemId, ct);
        LastNotice = null;
        if (_main.Air is { } air)
        {
            if (await air.InsertAsync(mediaItemId, atEnd) is { } refusal) return refusal;
            // Recalee par les gardes du direct : le bandeau de l'antenne le dit aussi (la demonstration l'ecrit elle-meme).
            if ((LastNotice = air.LastNotice) is { } moved) _main.LastInfo = "Élément ajouté, " + moved;
            return null;
        }
        var row = await RowAsync(mediaItemId, ct);
        if (row is null) return "élément introuvable";
        _main.InsertLocal(row.ToPlaylistItem(_main.NextLocalId()), atEnd);
        LastNotice = _main.LastInsertNotice;
        return null;
    }

    /// <summary>Glisser-deposer : a l'index demande (borne a la zone en attente par le moteur ou par la playlist locale).</summary>
    public async Task<string?> InsertAtAsync(long mediaItemId, int index, CancellationToken ct = default)
    {
        LastWarning = await WarningAsync(mediaItemId, ct);
        if (_main.Air is { } air) return await air.InsertAtAsync(mediaItemId, index);
        var row = await RowAsync(mediaItemId, ct);
        if (row is null) return "élément introuvable";
        _main.InsertLocalAt(row.ToPlaylistItem(_main.NextLocalId()), index);
        return null;
    }

    private async Task<MediaRowViewModel?> RowAsync(long mediaItemId, CancellationToken ct)
    {
        var detail = await _store.DetailAsync(mediaItemId, ct);
        if (detail is null) return null;
        return new MediaRowViewModel(MediaRowViewModel.ToItem(detail), detail.CategoryName);
    }
}
