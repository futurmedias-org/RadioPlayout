using Radio.Contracts;
using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.ComponentModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Abstractions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Library;

/// <summary>Volet de droite de la mediatheque : le resume de la ligne choisie, ou la playlist a venir (cible du glisser-deposer).</summary>
public enum LibrarySidePane { Detail, Playlist }

/// <summary>
/// Ecran Médiathèque du nouveau poste (lot 2). Compose le navigateur (<see cref="MediaBrowserViewModel"/> :
/// arbre, filtres rapides, pastilles de type, recherche temporisee, tri, suppression, bande IMPORTS, pre-ecoute) et ajoute ce que l'ecran
/// unique demande : la fiche complete dans un volet (<see cref="Sheet"/>), le volet « À venir » de la playlist d'antenne pour deposer a une
/// position precise (glisser-deposer, ou boutons « En suivant » / « En fin »), l'ajout de fichiers par le selecteur du systeme, et le
/// clavier de la mediatheque (catalogue, portee MediaLibrary). Les preferences (tri, dossiers deplies, colonnes) sont celles du poste.
/// </summary>
public sealed partial class MediaLibraryScreenViewModel : ScreenViewModel, IScreenKeyHandler
{
    /// <summary>Formats proposes par le selecteur de fichiers.</summary>
    public static readonly IReadOnlyList<string> AudioPatterns = MediaImportQueue.AudioExtensions.Select(e => "*" + e).ToArray();

    private readonly StationSession _session;
    private readonly IDialogService _dialogs;
    private readonly IFilePickerService? _files;
    private Task? _init;
    private long _lastSecond = -1;

    public MediaLibraryScreenViewModel(StationSession session, IUiClock clock, IDialogService dialogs, MediaBrowserSettings settings,
        IFilePickerService? files = null, IClipboardService? clipboard = null)
        : base("mediatheque", "Médiathèque", "Icon.library-big")
    {
        _session = session;
        _dialogs = dialogs;
        _files = files;
        Settings = settings;
        Browser = new MediaBrowserViewModel(session.Media, clock, new PlaylistInsertTarget(session.Main, session.Media), session.MediaPfl, session.CanEditMedia, dialogs)
        {
            PflVolume = session.Listening?.Pfl,
            CanClassify = session.Can(Perm.MediathequeClasser),
        };
        if (clipboard is not null) Browser.ClipboardWriter = text => _ = clipboard.SetTextAsync(text);
        Browser.PreferencesChanged += SavePreferences;
        Browser.DetailRequested += id => _ = OpenSheetAsync(id);
        Browser.CueEditorRequested += id => CueEditorRequested?.Invoke(id);
        Browser.PropertyChanged += OnBrowserChanged;
        Browser.MoveToRequested += OpenMovePicker;
        Browser.AlsoAddToRequested += OpenAlsoPicker;
        Browser.Imports.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(MediaImportQueue.IsVisible)) OnPropertyChanged(nameof(HasImports)); };
        session.Main.Playlist.CollectionChanged += OnPlaylistChanged;
        session.Sync.Changed += OnSync;
        clock.Tick += OnTick;
        RefreshUpcoming();
    }

    public MediaBrowserViewModel Browser { get; }
    public MediaBrowserSettings Settings { get; }
    public MainViewModel Air => _session.Main;
    public bool CanEdit => _session.CanEditMedia;
    public override bool AntennaKeysActive => false;

    /// <summary>Ouvrir l'editeur de cue sur ce media (la coquille l'ouvre avec le magasin indexe par media).</summary>
    public event Action<long>? CueEditorRequested;
    /// <summary>La vue donne le focus a la recherche (Ctrl+F).</summary>
    public event Action? FocusSearchRequested;
    /// <summary>La vue donne le focus a la liste des resultats (Entrée ou ↓ dans la recherche).</summary>
    public event Action? FocusResultsRequested;

    // ------------------------------------------------------------------ chargement

    /// <summary>Premiere visite : preferences du poste, arbre et premiere page.</summary>
    public Task EnsureLoadedAsync()
    {
        if (_init is not null) return _init;
        Browser.ApplySettings(Settings);
        return _init = Browser.InitializeAsync();
    }

    private MediaSelection? _kept;

    public override void OnActivated()
    {
        // Retour sur l'ecran (d'un editeur, de l'antenne) : la ligne et la categorie choisies sont la ou on les a laissees.
        if (_kept is { } kept) { _kept = null; Browser.RestoreSelection(kept); }
        _ = EnsureLoadedAsync();
        // Change ailleurs pendant que l'ecran etait ferme (contrat 1.14) : relu maintenant, sans perdre ce qui etait choisi.
        if (_staleLibrary) { _staleLibrary = false; _ = Browser.ReloadSilentlyAsync(); }
        if (_staleSheet) { _staleSheet = false; if (Sheet is { } sheet) _ = sheet.OnExternalChangeAsync(); }
    }

    public override void OnDeactivated()
    {
        _kept = Browser.KeepSelection();
        // La pre-ecoute de la mediatheque ne continue pas derriere un autre ecran.
        if (Browser.IsPflPlaying && Browser.PflCommand.CanExecute(null)) Browser.PflCommand.Execute(null);
    }

    private bool _staleLibrary, _staleSheet;

    /// <summary>
    /// Categories ou mediatheque changees ailleurs (contrat 1.14) : ecran affiche, l'arbre, les categories et la recherche en cours se relisent
    /// en silence (noeud, filtres, ligne courante et defilement gardes) et la fiche ouverte aussi, sauf si elle a des champs non enregistres
    /// (bandeau). Ecran ferme : rien n'est lu maintenant, il le sera a la prochaine ouverture ; jamais ouvert : la premiere visite lira tout.
    /// </summary>
    private void OnSync(IReadOnlySet<string> domains)
    {
        if (!domains.Overlaps(StationSync.Library)) return;
        if (Sheet is { } sheet) { if (IsActive) _ = sheet.OnExternalChangeAsync(); else _staleSheet = true; }
        if (_init is null) return;
        if (IsActive) _ = Browser.ReloadSilentlyAsync(); else _staleLibrary = true;
    }

    private void SavePreferences()
    {
        Browser.WriteSettings(Settings);
        Settings.Save();
    }

    /// <summary>Disposition des colonnes posee par la vue (ordre et largeurs), memorisee avec le reste.</summary>
    public void SaveColumns(IEnumerable<MediaColumnLayout> columns)
    {
        Settings.Columns = columns.Where(c => c.Key.Length > 0).ToList();
        SavePreferences();
    }

    // ------------------------------------------------------------------ resume de la ligne choisie

    public bool HasSelection => Browser.SelectedItem is not null;
    public MediaRowViewModel? Selected => Browser.SelectedItem;
    /// <summary>Etat ecrit de la ligne choisie (jamais la couleur seule) : « FICHIER MANQUANT », « NON ANALYSÉ », « HORS DIFFUSION » ou vide.</summary>
    public string SelectedStateText => Browser.SelectedItem switch
    {
        null => "",
        { IsDisabled: true } => "HORS DIFFUSION",
        { IsMissing: true } => "FICHIER MANQUANT",
        { IsExpired: true } => "PÉRIMÉ",
        { IsUpcoming: true } => "À VENIR",
        { IsAnalyzed: false } => "NON ANALYSÉ",
        _ => "",
    };
    public bool HasSelectedState => SelectedStateText.Length > 0;
    public string SelectedStateTone => Browser.SelectedItem switch { { IsDisabled: true } => "neutral", { IsMissing: true } => "error", { IsUpcoming: true } => "info", _ => "warning" };
    /// <summary>« Ce que la liste ne dit pas » : la raison de l'etat, ou l'invitation a choisir une ligne.</summary>
    public string EmptyDetailText => $"Choisissez une ligne pour voir sa fiche résumée. Double-clic ou {ShortcutCatalog.Display("F2")} : fiche complète ; {ShortcutCatalog.Display("Ctrl+P")} : pré-écoute ; {ShortcutCatalog.Display("Return")} : en suivant ; {ShortcutCatalog.Display("Shift+Return")} : en fin.";

    private void OnBrowserChanged(object? sender, PropertyChangedEventArgs e)
    {
        switch (e.PropertyName)
        {
            case nameof(MediaBrowserViewModel.SelectedItem):
                OnPropertyChanged(nameof(HasSelection));
                OnPropertyChanged(nameof(Selected));
                OnPropertyChanged(nameof(SelectedStateText));
                OnPropertyChanged(nameof(HasSelectedState));
                OnPropertyChanged(nameof(SelectedStateTone));
                break;
            case nameof(MediaBrowserViewModel.Total):
            case nameof(MediaBrowserViewModel.IsBusy):
            case nameof(MediaBrowserViewModel.HasError):
            case nameof(MediaBrowserViewModel.LoadFailed):
            case nameof(MediaBrowserViewModel.SummaryText): // ecrit apres chaque projection, filtres locaux compris (ni Total ni IsBusy ne bougent)
                OnPropertyChanged(nameof(ShowEmpty));
                OnPropertyChanged(nameof(ShowLoading));
                OnPropertyChanged(nameof(IsEmptiedByFilter));
                OnPropertyChanged(nameof(EmptyTitle));
                OnPropertyChanged(nameof(EmptyMessage));
                break;
            case nameof(MediaBrowserViewModel.SearchText):
                OnPropertyChanged(nameof(EmptyTitle));
                OnPropertyChanged(nameof(EmptyMessage));
                OnPropertyChanged(nameof(HasSearch));
                break;
            case nameof(MediaBrowserViewModel.SelectedNode):
                MoveFolderToCommand.NotifyCanExecuteChanged();
                break;
        }
    }

    // ------------------------------------------------------------------ etats de la liste

    public bool HasSearch => Browser.SearchText.Length > 0;
    /// <summary>Premier chargement : squelette a la place de la liste.</summary>
    public bool ShowLoading => Browser.IsBusy && Browser.Items.Count == 0 && !Browser.LoadFailed;
    /// <summary>Rien a montrer (et ce n'est ni un chargement ni une panne de lecture : un geste refuse n'empeche pas de dire que la liste est vide) : etat vide utile.</summary>
    public bool ShowEmpty => !Browser.IsBusy && Browser.Items.Count == 0 && !Browser.LoadFailed;
    /// <summary>Le noeud courant a des elements, mais la pastille de type ou le filtre rapide les ecarte tous : la liste vide le dit au lieu de pretendre que le dossier est vide.</summary>
    public bool IsEmptiedByFilter => !Browser.IsDisabledView && !HasSearch && Browser.ActiveFilterLabel.Length > 0 && Browser.SelectedNode is { Count: > 0 };
    public string EmptyTitle => Browser.IsDisabledView ? "Plus aucune fiche hors diffusion" : HasSearch ? $"Rien pour « {Browser.SearchText.Trim()} »" : IsEmptiedByFilter ? "Rien avec ce filtre" : "Aucun élément ici";
    public string EmptyMessage => Browser.IsDisabledView ? "Les fiches hors diffusion (anciennes mises à la corbeille, migration) apparaissent ici. Supprimer, c'est désormais définitif : il n'y a plus de corbeille."
        : HasSearch ? $"Vérifiez l'orthographe, retirez un filtre ou cherchez dans « Tout » ({ShortcutCatalog.Display("Escape")} efface la recherche)."
        : IsEmptiedByFilter ? $"« {Browser.SelectedNode!.DisplayLabel} » compte {Browser.SelectedNode.CountText} élément{(Browser.SelectedNode.Count > 1 ? "s" : "")}, mais aucun avec le filtre « {Browser.ActiveFilterLabel} »."
        : "Cette catégorie ne contient rien de diffusable. Glissez des fichiers depuis l'Explorateur pour les y ajouter.";
    public bool HasImports => Browser.Imports.IsVisible;

    // ------------------------------------------------------------------ volet de droite

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsDetailPane), nameof(IsPlaylistPane), nameof(ShowPlaylistPane), nameof(ShowDetailPane))]
    private LibrarySidePane _sidePane = LibrarySidePane.Detail;
    /// <summary>Un glisser de lignes est en cours : le volet montre la playlist a venir (cibles de depot) quel que soit l'onglet choisi.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowPlaylistPane), nameof(ShowDetailPane))][NotifyPropertyChangedFor(nameof(ShowsDropHint))] private bool _isDraggingRows;
    /// <summary>La phrase du bas de l'arbre remplace les cases pendant un glisser de lignes ou de dossier.</summary>
    public bool ShowsDropHint => IsDraggingRows || IsDraggingFolder;
    /// <summary>Des fichiers du systeme survolent l'ecran : l'invitation a deposer s'affiche avec la categorie cible.</summary>
    [ObservableProperty] private bool _isDraggingFiles;

    public bool IsDetailPane => SidePane == LibrarySidePane.Detail;
    public bool IsPlaylistPane => SidePane == LibrarySidePane.Playlist;
    public bool ShowPlaylistPane => IsDraggingRows || SidePane == LibrarySidePane.Playlist;
    public bool ShowDetailPane => !ShowPlaylistPane;

    [RelayCommand] private void ShowDetail() => SidePane = LibrarySidePane.Detail;
    [RelayCommand] private void ShowPlaylist() => SidePane = LibrarySidePane.Playlist;

    /// <summary>Ou partiront des fichiers deposes ici : « dans Nouveautés », ou la categorie a choisir dans la bande AJOUTS.</summary>
    public string FileDropText => !Browser.CanUpload ? Browser.UploadDisabledReason
        : Browser.TargetCategoryName is { } name ? $"Déposer pour ajouter dans « {name} »" : "Déposer : la catégorie se choisit ensuite dans la bande AJOUTS";

    partial void OnIsDraggingFilesChanged(bool value) => OnPropertyChanged(nameof(FileDropText));

    /// <summary>La ligne a l'antenne puis les lignes en attente : ou deposer (avant une ligne, ou a la fin).</summary>
    public ObservableCollection<PlaylistItemViewModel> Upcoming { get; } = new();
    public string UpcomingSummary => Air.QueuedCount switch { 0 => "rien à venir", 1 => "1 à venir", var n => $"{n} à venir" } + (Air.PlaylistEndText is { Length: > 0 } end ? $" · fin {end}" : "");

    private void OnPlaylistChanged(object? sender, NotifyCollectionChangedEventArgs e) => RefreshUpcoming();

    private void OnTick(TimeSpan delta, DateTime now)
    {
        long second = now.Ticks / TimeSpan.TicksPerSecond;
        if (second == _lastSecond) return;
        _lastSecond = second;
        if (IsActive && ShowPlaylistPane) RefreshUpcoming();
    }

    /// <summary>Recopie les lignes visibles du volet (a l'antenne + en attente) ; garde l'ordre de la playlist.</summary>
    public void RefreshUpcoming()
    {
        var rows = Air.Playlist.Where(p => p.Status is ItemStatus.Playing or ItemStatus.Queued or ItemStatus.Missing).ToList();
        if (!rows.SequenceEqual(Upcoming))
        {
            Upcoming.Clear();
            foreach (var r in rows) Upcoming.Add(r);
        }
        OnPropertyChanged(nameof(UpcomingSummary));
    }

    /// <summary>Index de depot dans la playlist : avant <paramref name="before"/>, ou a la fin quand il est null ; -1 si la position est refusee (deja jouee).</summary>
    public int DropIndexBefore(PlaylistItemViewModel? before)
    {
        int index = before is null ? Air.Playlist.Count : Air.Playlist.IndexOf(before);
        return index < 0 ? -1 : Air.DropIndexForMedia(index);
    }

    /// <summary>
    /// Depot des lignes de la mediatheque dans la playlist a une position precise (dans l'ordre affiche) ; les fichiers manquants et les
    /// fiches hors diffusion ne se programment pas. Retourne le nombre de lignes inserees.
    /// </summary>
    public async Task<int> DropAtAsync(IReadOnlyList<MediaRowViewModel> rows, PlaylistItemViewModel? before)
    {
        var playable = rows.Where(r => !r.IsMissing && !r.IsDisabled).ToList();
        int index = DropIndexBefore(before);
        if (index < 0) { Air.LastInfo = "Dépôt impossible : on ne programme pas avant ce qui est déjà à l'antenne"; return 0; }
        if (playable.Count == 0) { Air.LastInfo = rows.Count > 0 ? "Dépôt impossible : fichier manquant ou fiche hors diffusion" : ""; return 0; }
        // Dans l'ordre : chacun juste apres la ligne que le precedent a posee (un recalage ne renverse pas l'ordre).
        int inserted = await Air.DropMediaRangeAsync(playable.Select(r => r.Id).ToList(), index);
        RefreshUpcoming();
        return inserted;
    }

    /// <summary>Depot sur « En suivant » / « En fin » : la selection part comme avec Entrée / Maj+Entrée.</summary>
    public async Task DropOnZoneAsync(IReadOnlyList<MediaRowViewModel> rows, bool atEnd)
    {
        if (rows.Count > 0 && !rows.SequenceEqual(Browser.SelectedRows)) Browser.SetSelectedRows(rows);
        var cmd = atEnd ? Browser.InsertEndCommand : Browser.InsertNextCommand;
        if (cmd.CanExecute(null)) await cmd.ExecuteAsync(null);
        RefreshUpcoming();
    }

    /// <summary>Lignes deplacables (le glisser part de la selection ; une ligne hors selection part seule).</summary>
    public IReadOnlyList<MediaRowViewModel> DragRows(MediaRowViewModel pressed)
        => Browser.SelectedRows.Contains(pressed) && Browser.SelectedRows.Count > 1 ? Browser.SelectedRows : new[] { pressed };

    // ------------------------------------------------------------------ ranger : deposer sur l'arbre, « Déplacer vers… », dossiers (contrat 1.19)

    /// <summary>Ecrit au bas de l'arbre pendant un glisser : ce que le depot ferait ici, ou pourquoi il n'est pas possible.</summary>
    [ObservableProperty] private string _dropHint = "";

    /// <summary>Un glisser de lignes commence : le volet de droite montre la playlist, l'arbre montre aussi ses categories vides.</summary>
    partial void OnIsDraggingRowsChanged(bool value)
    {
        Browser.SetRowsDragActive(value);
        DropHint = value ? DefaultDropHint : "";
    }

    public string DefaultDropHint => Browser.CanMove
        ? "Sur une catégorie : elle remplace la précédente" + (Browser.CanAlsoAdd ? $" ({AlsoModifierText} enfoncé : elle s'ajoute)" : "") + ". Sur un dossier : il s'ajoute. Le fichier ne bouge pas. Pour un cart : passez par Cartoucheur sur le rail."
        : Browser.MoveDisabledReason + " ; le dépôt dans la playlist reste possible, et sur un cart en passant par Cartoucheur sur le rail.";

    /// <summary>Survol de l'arbre pendant un glisser : vrai si le depot est possible ; un dossier replie se deplie apres un instant.</summary>
    /// <param name="also">Touche de modification enfoncee (Ctrl, Option sur Mac) : la categorie s'ajoute a celles du titre au lieu de remplacer (contrat 1.33).</param>
    public bool PreviewDropOnNode(IReadOnlyList<MediaRowViewModel> rows, MediaNodeViewModel? node, DateTime utcNow, bool also = false)
    {
        Browser.DropHover(node, utcNow);
        var target = node is null ? null : MediaBrowserViewModel.TargetOf(node);
        if (target is null) { DropHint = DefaultDropHint; return false; }
        if (also && !target.IsFolder)
        {
            string? notAlso = Browser.AlsoAddRefusal(rows, target);
            DropHint = notAlso ?? Browser.AlsoAddPreview(rows, target);
            return notAlso is null;
        }
        string? refusal = Browser.MoveRefusal(rows, target);
        DropHint = refusal ?? Browser.MovePreview(rows, target);
        return refusal is null;
    }

    /// <summary>Lignes deposees sur un noeud de l'arbre.</summary>
    public Task<bool> DropOnNodeAsync(IReadOnlyList<MediaRowViewModel> rows, MediaNodeViewModel node, bool also = false)
        => MediaBrowserViewModel.TargetOf(node) is not { } target ? Task.FromResult(false)
            : also && !target.IsFolder ? Browser.AlsoAddRowsAsync(rows, target) // sans categories secondaires (serveur ancien, droit) : refus ecrit, jamais un deplacement a la place
            : Browser.MoveRowsAsync(rows, target);

    // ------------------------------------------------------------------ deplacer un dossier (contrat 1.36)

    /// <summary>Survol de l'arbre en glissant un dossier : vrai si le depot est possible ; la phrase dit ce qu'il ferait, ou pourquoi non.</summary>
    public bool PreviewFolderDrop(int folderId, MediaNodeViewModel? node)
    {
        if (Browser.Nodes.FirstOrDefault(n => n.Dto.FolderId == folderId) is not { } folder) { DropHint = ""; return false; }
        string? refusal = Browser.FolderMoveRefusal(folder, node);
        DropHint = refusal ?? Browser.FolderMovePreview(folder, node!);
        return refusal is null;
    }

    /// <summary>Dossier depose sur un noeud de l'arbre : un dossier (il y entre) ou « Dossiers » (a la racine).</summary>
    public Task<bool> DropFolderOnNodeAsync(int folderId, MediaNodeViewModel node)
        => Browser.Nodes.FirstOrDefault(n => n.Dto.FolderId == folderId) is { } folder ? Browser.MoveFolderAsync(folder, node) : Task.FromResult(false);

    /// <summary>Un dossier de l'arbre est en train d'etre glisse : la phrase du bas de l'arbre le suit.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowsDropHint))] private bool _isDraggingFolder;

    partial void OnIsDraggingFolderChanged(bool value) => DropHint = value ? "Sur un autre dossier : il y entre, avec ses sous-dossiers et ses éléments. Sur « Dossiers » : à la racine." : "";

    private bool CanMoveFolderTo() => Browser.CanMoveFolders && Browser.CurrentFolderNode is not null;

    /// <summary>« Déplacer le dossier vers… » (clic droit sur un dossier) : la meme fenetre que « Déplacer vers… », dossiers seulement, et la racine.</summary>
    [RelayCommand(CanExecute = nameof(CanMoveFolderTo))]
    private void MoveFolderTo()
    {
        if (Browser.CurrentFolderNode is not { } folder) return;
        MovePicker = new MoveTargetPickerViewModel(Browser, Array.Empty<MediaRowViewModel>(), () => MovePicker = null, folder: folder);
        FocusMovePickerRequested?.Invoke();
    }

    /// <summary>La touche qui fait « ajouter aussi » pendant un glisser, nommee comme sur le clavier du poste.</summary>
    public static string AlsoModifierText => OperatingSystem.IsMacOS() ? "Option" : "Ctrl";

    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsMovePickerOpen))] private MoveTargetPickerViewModel? _movePicker;
    public bool IsMovePickerOpen => MovePicker is not null;
    /// <summary>La vue donne le focus au champ de filtre de « Déplacer vers… ».</summary>
    public event Action? FocusMovePickerRequested;
    /// <summary>La vue donne le focus a la liste de l'arbre (↓ depuis son filtre).</summary>
    public event Action? FocusTreeRequested;
    /// <summary>La vue donne le focus au nom du nouveau dossier.</summary>
    public event Action? FocusFolderNameRequested;

    private void OpenMovePicker()
    {
        var rows = Browser.MoveRows.ToList();
        if (rows.Count == 0) return;
        MovePicker = new MoveTargetPickerViewModel(Browser, rows, () => MovePicker = null);
        FocusMovePickerRequested?.Invoke();
    }

    /// <summary>« Ajouter aussi à… » (contrat 1.33) : meme fenetre que « Déplacer vers… », categories seulement.</summary>
    private void OpenAlsoPicker()
    {
        var rows = Browser.MoveRows.ToList();
        if (rows.Count == 0) return;
        MovePicker = new MoveTargetPickerViewModel(Browser, rows, () => MovePicker = null, also: true);
        FocusMovePickerRequested?.Invoke();
    }

    [ObservableProperty] private bool _isFolderPromptOpen;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(CreateFolderCommand))] private string _folderName = "";
    /// <summary>Dossier ou le nouveau dossier se cree : le dossier choisi dans l'arbre a l'ouverture de la fenetre ; null = a la racine.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(FolderPromptTitle))] private MediaMoveTarget? _folderParent;
    /// <summary>Titre de la fenetre : il dit ou le dossier se cree.</summary>
    public string FolderPromptTitle => FolderParent is { } parent ? $"Nouveau dossier dans « {parent.Name} »" : "Nouveau dossier";

    private bool CanNewFolder() => Browser.CanMove;

    /// <summary>« Nouveau dossier… » : le nom se saisit dans la fenetre ; le dossier se cree dans le dossier choisi de l'arbre, a la racine sinon.</summary>
    [RelayCommand(CanExecute = nameof(CanNewFolder))]
    private void NewFolder()
    {
        FolderName = "";
        FolderParent = Browser.CurrentFolder;
        IsFolderPromptOpen = true;
        FocusFolderNameRequested?.Invoke();
    }

    private bool CanCreateFolder() => FolderName.Trim().Length > 0;

    [RelayCommand(CanExecute = nameof(CanCreateFolder))]
    private async Task CreateFolder()
    {
        var created = await Browser.CreateFolderAsync(FolderName, FolderParent);
        if (created is null) return; // le refus est ecrit (nom deja pris) ; la saisie reste ouverte
        IsFolderPromptOpen = false;
        MovePicker?.Reload(created);
    }

    [RelayCommand]
    private void CancelFolderPrompt() => IsFolderPromptOpen = false;

    // ------------------------------------------------------------------ gerer les categories : « Nouvelle catégorie… »

    /// <summary>La vue donne le focus au code de la nouvelle categorie.</summary>
    public event Action? FocusCategoryCodeRequested;

    [ObservableProperty] private bool _isCategoryPromptOpen;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(CreateCategoryCommand))] private string _categoryCode = "";
    [ObservableProperty] private string _categoryName = "";
    [ObservableProperty] private ItemKind _categoryKind = ItemKind.Music;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CategoryColorPreview), nameof(HasCategoryColorPreview))] private string _categoryColor = "";
    /// <summary>Le refus du serveur, tel qu'il l'ecrit (code deja pris, couleur mal ecrite…) ; la saisie reste ouverte pour corriger.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasCategoryPromptError))] private string _categoryPromptError = "";
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(CreateCategoryCommand))] private bool _isCreatingCategory;

    public bool HasCategoryPromptError => CategoryPromptError.Length > 0;
    public IReadOnlyList<ItemKind> CategoryKinds => CategoryRules.Kinds;
    public IReadOnlyList<string> CategorySwatches => CategoryRules.Swatches;
    /// <summary>La couleur saisie, quand elle est bien ecrite (« #RRGGBB ») : la pastille de l'arbre telle qu'elle sera.</summary>
    public string? CategoryColorPreview => CategoryRules.IsColor(CategoryColor) ? CategoryColor.Trim() : null;
    public bool HasCategoryColorPreview => CategoryColorPreview is not null;

    /// <summary>Visible seulement avec le droit de classer (mediatheque.classer) sur la station.</summary>
    public bool CanManageCategories => Browser.CanManageCategories;

    private bool CanNewCategory() => Browser.CanManageCategories;

    /// <summary>« Nouvelle catégorie… » (clic droit sur l'arbre, « Plus d'actions ») : code, nom, nature et couleur se saisissent dans la fenetre.</summary>
    [RelayCommand(CanExecute = nameof(CanNewCategory))]
    private void NewCategory()
    {
        CategoryCode = "";
        CategoryName = "";
        CategoryKind = Browser.SelectedCategory?.Kind ?? ItemKind.Music;
        CategoryColor = "";
        CategoryPromptError = "";
        IsCategoryPromptOpen = true;
        FocusCategoryCodeRequested?.Invoke();
    }

    private bool CanCreateCategory() => CategoryCode.Trim().Length > 0 && !IsCreatingCategory;

    [RelayCommand(CanExecute = nameof(CanCreateCategory))]
    private async Task CreateCategory()
    {
        IsCreatingCategory = true;
        try
        {
            var request = new CategoryCreateRequest(CategoryCode.Trim(), string.IsNullOrWhiteSpace(CategoryName) ? null : CategoryName.Trim(), CategoryKind,
                string.IsNullOrWhiteSpace(CategoryColor) ? null : CategoryColor.Trim());
            var (created, refusal) = await Browser.CreateCategoryAsync(request);
            if (created is null) { CategoryPromptError = "Catégorie non créée : " + refusal; return; }
            CategoryPromptError = "";
            IsCategoryPromptOpen = false;
        }
        finally { IsCreatingCategory = false; }
    }

    // Le refus ecrit parlait de la saisie d'avant : il s'efface des qu'on la corrige.
    partial void OnCategoryCodeChanged(string value) => CategoryPromptError = "";
    partial void OnCategoryNameChanged(string value) => CategoryPromptError = "";
    partial void OnCategoryKindChanged(ItemKind value) => CategoryPromptError = "";
    partial void OnCategoryColorChanged(string value) => CategoryPromptError = "";

    [RelayCommand]
    private void CancelCategoryPrompt() => IsCategoryPromptOpen = false;

    /// <summary>Une pastille de la palette : sa couleur va dans le champ ; la meme une seconde fois, ou « Aucune », la retire.</summary>
    [RelayCommand]
    private void PickCategoryColor(string? color) => CategoryColor = color is null || string.Equals(CategoryColor.Trim(), color, StringComparison.OrdinalIgnoreCase) ? "" : color;

    // ------------------------------------------------------------------ ajout de fichiers

    public bool CanPickFiles => Browser.CanUpload && _files is not null;

    private bool CanAddFiles() => CanPickFiles;

    /// <summary>Ctrl+Maj+A : selecteur multi-fichiers du systeme, puis mise en file vers la categorie choisie.</summary>
    [RelayCommand(CanExecute = nameof(CanAddFiles))]
    private async Task AddFiles()
    {
        if (_files is null) return;
        var picked = await _files.PickFilesAsync("Ajouter des fichiers à la médiathèque", AudioPatterns);
        if (picked is { Count: > 0 }) Browser.EnqueueFiles(picked);
    }

    [RelayCommand(CanExecute = nameof(CanAddFiles))]
    private async Task AddFolder()
    {
        if (_files is null) return;
        var folder = await _files.PickFolderAsync("Ajouter un dossier à la médiathèque (sous-dossiers compris)");
        if (!string.IsNullOrEmpty(folder)) Browser.EnqueueFiles(new[] { folder });
    }

    /// <summary>Fichiers ou dossiers deposes depuis le systeme, sur la liste (categorie courante) ou sur un noeud de l'arbre.</summary>
    public int DropFiles(IEnumerable<string> paths, MediaNodeViewModel? node = null)
    {
        IsDraggingFiles = false;
        return Browser.EnqueueFiles(paths, node);
    }

    // ------------------------------------------------------------------ fiche complete

    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsSheetOpen))] private MediaDetailViewModel? _sheet;
    public bool IsSheetOpen => Sheet is not null;

    /// <summary>F2, double-clic sur une ligne, « Ouvrir la fiche », volet Médiathèque du LOG : la fiche complete s'ouvre dans le volet ; une autre fiche ouverte se ferme d'abord.</summary>
    public async Task OpenSheetAsync(long id)
    {
        if (Sheet is { } open)
        {
            if (open.MediaItemId == id) return;
            if (!await CloseSheetAsync()) return;
        }
        var vm = new MediaDetailViewModel(_session.Media, id, CanEdit) { Dialogs = _dialogs };
        vm.Saved += async mediaId => await Browser.RefreshItemAsync(mediaId);
        vm.EnabledChanged += async (mediaId, enabled) => await Browser.OnItemEnabledElsewhereAsync(mediaId, enabled);
        vm.Deleted += async mediaId => { if (ReferenceEquals(Sheet, vm)) Sheet = null; await Browser.OnItemDeletedElsewhereAsync(mediaId); };
        vm.CueEditorRequested += mediaId => CueEditorRequested?.Invoke(mediaId);
        vm.SecondaryCategoriesChanged += async mediaId => await Browser.OnSecondaryChangedInSheetAsync(mediaId);
        Sheet = vm;
        await vm.LoadAsync();
    }

    /// <summary>Échap / Fermer : confirmation (regle T7) si des champs ne sont pas enregistres. Vrai si la fiche est fermee.</summary>
    [RelayCommand]
    public async Task<bool> CloseSheetAsync()
    {
        if (Sheet is not { } s) return true;
        // Cases cochees en attente d'envoi : elles partiraient apres la fermeture, et leur refus ne serait vu par personne.
        // Case deja partie : le serveur l'appliquera peut-etre, mais un refus ou une reponse perdue ne s'afficherait plus.
        if ((s.HasPendingChecks || s.SendingCheck is not null) && !await _dialogs.ConfirmAsync($"Fermer la fiche de {TimeText.ItemQuoted(s.Artist, s.Title)} ?",
                ClosingChecksDetail(s), s.HasPendingChecks ? "Fermer sans les envoyer" : "Fermer quand même", ConfirmSeverity.Destructive, "Continuer l'édition"))
            return false;
        if (s.IsDirty && !await _dialogs.ConfirmAsync($"Fermer la fiche de {TimeText.ItemQuoted(s.Artist, s.Title)} sans enregistrer ?",
                $"Les champs modifiés depuis le dernier enregistrement seront perdus. {ShortcutCatalog.Display("Ctrl+S")} enregistre la fiche.", "Fermer sans enregistrer", ConfirmSeverity.Destructive, "Continuer l'édition"))
            return false;
        s.DropPendingChecks(); // rien ne part apres la fermeture
        Sheet = null;
        return true;
    }

    /// <summary>Ce que la confirmation de fermeture dit des cases : en cours d'envoi, en attente.</summary>
    public static string ClosingChecksDetail(MediaDetailViewModel s)
    {
        string sending = s.SendingCheck is { } n ? $"La case « {n} » est en cours d'envoi : sa réponse, ou un refus du serveur, ne s'affichera plus. " : "";
        string waiting = s.HasPendingChecks ? $"Des cases attendent encore d'être envoyées ({s.PendingChecksText}) : elles ne le seront pas." : "";
        return (sending + waiting).Trim();
    }

    [RelayCommand] private Task OpenSelectedSheet() => Browser.SelectedItem is { } row ? OpenSheetAsync(row.Id) : Task.CompletedTask;

    /// <summary>Onglet de la fiche (Identité, Antenne, Diffusion, Fichier, Historique).</summary>
    [RelayCommand] private void SelectSheetSection(MediaDetailSection section) { if (Sheet is { } s) s.SelectedSection = section; }

    // ------------------------------------------------------------------ clavier (catalogue, portee Médiathèque)

    public bool HandleKey(KeyChord chord, bool inTextInput)
    {
        bool plain = chord.Modifiers == KeyModifiers.None;
        bool ctrl = chord.Modifiers == KeyModifiers.Control;
        string key = ShortcutMap.Normalize(chord.Key);

        if (IsCategoryPromptOpen)
        {
            // « Nouvelle catégorie » : Entrée cree, Échap ferme ; les touches des lignes ne partent pas derriere la fenetre.
            if (key == "Escape" && plain) { IsCategoryPromptOpen = false; return true; }
            if (key == "Return" && plain) { if (CreateCategoryCommand.CanExecute(null)) _ = CreateCategoryCommand.ExecuteAsync(null); return true; }
            return key is "Delete" or "F2" or "F5" or "F6" && !inTextInput;
        }
        if (IsFolderPromptOpen)
        {
            if (key == "Escape" && plain) { IsFolderPromptOpen = false; return true; }
            if (key == "Return" && plain) { if (CreateFolderCommand.CanExecute(null)) _ = CreateFolderCommand.ExecuteAsync(null); return true; }
            return false;
        }
        if (MovePicker is { } picker)
        {
            // « Déplacer vers… » : la frappe reste au champ de filtre, les fleches et Entrée vont a la liste, les autres touches de l'ecran ne partent pas.
            switch (key)
            {
                case "Escape" when plain: picker.CancelCommand.Execute(null); return true;
                case "Return" when plain: if (picker.ConfirmCommand.CanExecute(null)) _ = picker.ConfirmCommand.ExecuteAsync(null); return true;
                case "Up" when plain: picker.MoveSelection(-1); return true;
                case "Down" when plain: picker.MoveSelection(1); return true;
            }
            return key is "F2" or "F5" or "F6" or "Delete" or "Space" && !inTextInput;
        }
        if (FocusInTreeFilter && inTextInput)
        {
            // Filtre de l'arbre : Entrée choisit le premier dossier trouve et passe aux resultats, ↓ descend dans l'arbre, Échap efface.
            switch (key)
            {
                case "Escape" when plain:
                    if (Browser.TreeFilter.Length > 0) Browser.TreeFilter = ""; else FocusResults();
                    return true;
                case "Return" when plain:
                    Browser.SelectFirstTreeMatch();
                    return FocusResults();
                case "Down" when plain:
                    Browser.SelectFirstTreeMatch();
                    FocusTreeRequested?.Invoke();
                    return true;
            }
            return false;
        }
        if (Sheet is { } sheet)
        {
            // Fiche ouverte : ses touches seulement (Ctrl+S enregistre, Échap ferme) ; le reste va aux champs.
            if (sheet.IsSecondaryFieldFocused && plain)
            {
                // Champ « + Ajouter une catégorie » : Entrée ajoute la proposition choisie, ↑ ↓ en changent, Échap efface la frappe.
                switch (key)
                {
                    case "Return": if (sheet.AddSecondaryCommand.CanExecute(null)) _ = sheet.AddSecondaryCommand.ExecuteAsync(null); return true;
                    case "Up": sheet.MoveSuggestion(-1); return true;
                    case "Down": sheet.MoveSuggestion(1); return true;
                    case "Escape" when sheet.NewSecondaryText.Length > 0: sheet.NewSecondaryText = ""; return true;
                }
            }
            if (key == "Escape" && plain) { _ = CloseSheetAsync(); return true; }
            if (key == "S" && ctrl) { if (sheet.SaveCommand.CanExecute(null)) _ = sheet.SaveCommand.ExecuteAsync(null); return true; }
            return key is "Return" or "Delete" or "Space" or "F2" or "F5" && !inTextInput;
        }

        bool Run(System.Windows.Input.ICommand c) { if (c.CanExecute(null)) c.Execute(null); return true; }
        if (FocusInTree && !inTextInput)
        {
            // Dans l'arbre : Entrée passe aux resultats ; les touches des lignes ne s'appliquent pas a une categorie.
            if (key == "Return" && plain) return FocusResults();
            if (key is "Delete" or "Space" && plain) return true;
        }
        switch (key)
        {
            case "F" when ctrl: FocusSearchRequested?.Invoke(); return true;
            case "F5" when plain: return Run(Browser.RefreshCommand);
            case "A" when chord.Modifiers == (KeyModifiers.Control | KeyModifiers.Shift): return Run(AddFilesCommand);
            case "Escape" when plain:
                if (Browser.HandleEscape()) return true;
                return inTextInput && FocusResults();
            case "Return" when plain && inTextInput: return FocusResults();
            case "Down" when plain && inTextInput: return FocusResults();
        }
        if (inTextInput) return false;
        switch (key)
        {
            case "Return" when plain: return Run(Browser.InsertNextCommand);
            case "Return" when chord.Modifiers == KeyModifiers.Shift: return Run(Browser.InsertEndCommand);
            case "P" when ctrl: return Run(Browser.PflCommand);
            case "F2" when plain: return Run(Browser.OpenDetailCommand);
            case "E" when ctrl: return Run(Browser.OpenCueEditorCommand);
            case "C" when ctrl: return Run(Browser.CopyPathCommand);
            case "Z" when ctrl: return Run(Browser.UndoLastCommand);
            case "F6" when plain: return Run(Browser.MoveToCommand);
            case "Delete" when plain: return Run(Browser.DeleteCommand);
            // Espace ne joue rien dans une liste (regle T6) : la touche est prise pour ne pas partir a l'antenne par megarde.
            case "Space" when plain: return true;
        }
        return false;
    }

    private bool FocusResults() { FocusResultsRequested?.Invoke(); return true; }

    /// <summary>Le focus clavier est dans l'arbre des categories (pose par la vue) : Entrée y passe aux resultats au lieu d'inserer.</summary>
    public bool FocusInTree { get; set; }
    /// <summary>Le focus clavier est dans le filtre de l'arbre (pose par la vue) : ses touches ne sont pas celles de la recherche.</summary>
    public bool FocusInTreeFilter { get; set; }
}
