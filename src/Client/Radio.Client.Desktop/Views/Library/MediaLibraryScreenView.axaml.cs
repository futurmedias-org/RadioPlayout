using System.ComponentModel;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Data.Converters;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Platform.Storage;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Library;

/// <summary>
/// Ecran Médiathèque. Code-behind visuel seulement : grille (tri par en-tete avec fleche, classes d'etat des lignes, ordre et largeurs des
/// colonnes memorises, colonnes secondaires retirees quand la largeur manque), double-clic = fiche de la ligne, focus (Ctrl+F, ↓ et Entrée depuis la
/// recherche, ↑ sur la premiere ligne), arbre au clavier (← →), glisser des lignes vers la playlist a venir, depot de fichiers du systeme (sur
/// la liste ou une categorie). Toute decision est dans MediaLibraryScreenViewModel.
/// </summary>
public partial class MediaLibraryScreenView : UserControl
{
    /// <summary>Format du glisser-deposer des lignes de la mediatheque (identifiants separes par des virgules).</summary>
    public const string MediaRowsFormat = "application/x-radio-media-rows";
    /// <summary>Les memes lignes, pour les ranger sur l'arbre : fichiers manquants compris (ils se classent, ils ne se programment pas).</summary>
    public const string MoveRowsFormat = "application/x-radio-media-move-rows";
    /// <summary>Un dossier virtuel glisse dans l'arbre (son identifiant) : il se depose sur un autre dossier, ou sur « Dossiers » (contrat 1.36).</summary>
    public const string FolderFormat = "application/x-radio-media-folder";
    public const double CompactWidth = 1400;
    /// <summary>
    /// Ordre dans lequel les colonnes secondaires se retirent quand la grille manque de largeur (elles reviennent dans l'ordre inverse) : l'intro, utile a l'antenne, reste la derniere.
    /// « Ajouté » ne part plus la premiere : elle se retirait sur tous les ecrans courants, et le tri par date d'ajout, qui se fait par
    /// son en-tete, devenait introuvable. Elle part apres album, passages, annee et dernier passage, avant la categorie (qui porte la marque AUSSI ICI) ;
    /// plus etroite (92 px, la date entiere y tient), elle se voit avec la categorie des 1600 px de fenetre.
    /// </summary>
    public static readonly IReadOnlyList<string> DropOrder = new[] { "album", "playcount", "year", "lastplayed", "added", "category", "intro" };

    /// <summary>
    /// Largeur par defaut de « Ajouté » avant la colonne se retirait des l'ouverture, les postes ont donc memorise cette largeur sans
    /// l'avoir choisie. Lue dans une disposition memorisee, elle cede la place a la largeur de la vue.
    /// </summary>
    public const double LegacyAddedWidth = 104;

    private MediaLibraryScreenViewModel? _vm;
    private readonly Dictionary<DataGridColumn, string> _headers = new();
    private MediaRowViewModel? _pressed;
    private MediaRowViewModel? _collapseOnRelease;
    private Point _pressPoint;
    private string? _draggedIds;
    private IReadOnlyList<MediaRowViewModel> _draggedRows = Array.Empty<MediaRowViewModel>();
    /// <summary>Hauteur des bords de l'arbre qui font defiler pendant un glisser, et pas de defilement a chaque survol.</summary>
    private const double DragScrollEdge = 28, DragScrollStep = 14;
    private bool _layoutApplied;
    /// <summary>
    /// Part etoilee de reference de chaque colonne etoilee (artiste, titre) : celle de la vue, ou de la disposition memorisee. Remise a chaque
    /// ajustement : la grille ne recalcule pas d'elle-meme la repartition quand des colonnes partent ou reviennent.
    /// </summary>
    private readonly Dictionary<DataGridColumn, double> _starShares = new();
    /// <summary>Largeurs rendues des colonnes etoilees a l'appui sur un en-tete : au relachement, une difference dit que l'operateur a redimensionne.</summary>
    private Dictionary<DataGridColumn, double>? _starWidthsAtHeaderPress;
    /// <summary>Colonnes etoilees reglees a la main pendant la session : leur largeur compte pour decider ce qui tient (des colonnes secondaires partent avant).</summary>
    private readonly HashSet<DataGridColumn> _manualStars = new();

    private MediaNodeViewModel? _pressedFolder;
    private Point _folderPressPoint;

    public MediaLibraryScreenView()
    {
        InitializeComponent();
        foreach (var col in Grid.Columns) if (col.Header is string h) _headers[col] = h;
        foreach (var col in Grid.Columns.Where(c => c.Width.IsStar)) _starShares[col] = col.Width.Value;
        Grid.Sorting += OnSorting;
        Grid.LoadingRow += (_, e) => MarkRow(e.Row);
        Grid.SelectionChanged += (_, _) => _vm?.Browser.SetSelectedRows(Grid.SelectedItems.OfType<MediaRowViewModel>());
        Grid.DoubleTapped += OnGridDoubleTapped;
        Grid.ColumnReordered += (_, _) => SaveColumns();
        Grid.AddHandler(PointerPressedEvent, OnGridPointerPressed, RoutingStrategies.Tunnel, handledEventsToo: true);
        Grid.AddHandler(PointerMovedEvent, OnGridPointerMoved, RoutingStrategies.Tunnel, handledEventsToo: true);
        Grid.AddHandler(PointerReleasedEvent, OnGridPointerReleased, RoutingStrategies.Tunnel, handledEventsToo: true);
        Grid.AddHandler(KeyDownEvent, OnGridKeyDown, RoutingStrategies.Tunnel);
        Grid.SizeChanged += (_, _) => FitColumns();
        Tree.AddHandler(KeyDownEvent, OnTreeKeyDown, RoutingStrategies.Tunnel);
        Tree.AddHandler(PointerPressedEvent, OnTreePointerPressed, RoutingStrategies.Tunnel, handledEventsToo: true);
        Tree.AddHandler(PointerMovedEvent, OnTreePointerMoved, RoutingStrategies.Tunnel, handledEventsToo: true);
        Tree.AddHandler(PointerReleasedEvent, (_, _) => _pressedFolder = null, RoutingStrategies.Tunnel, handledEventsToo: true);
        Tree.DoubleTapped += OnTreeDoubleTapped;
        Tree.GotFocus += (_, _) => { if (_vm is not null) _vm.FocusInTree = true; };
        Tree.LostFocus += (_, _) => { if (_vm is not null) _vm.FocusInTree = false; };
        TreeFilterBox.GotFocus += (_, _) => { if (_vm is not null) _vm.FocusInTreeFilter = true; };
        TreeFilterBox.LostFocus += (_, _) => { if (_vm is not null) _vm.FocusInTreeFilter = false; };
        MovePickerView.NewFolderRequested += () => { if (_vm?.NewFolderCommand.CanExecute(null) == true) _vm.NewFolderCommand.Execute(null); };
        Views.Library.CategoryChoices.WritePaths(ImportCategoryBox);
        AddHandler(DragDrop.DragOverEvent, OnDragOver);
        AddHandler(DragDrop.DragLeaveEvent, OnDragLeave);
        AddHandler(DragDrop.DropEvent, OnDrop);
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null)
        {
            _vm.FocusSearchRequested -= FocusSearch;
            _vm.FocusResultsRequested -= FocusResults;
            _vm.FocusMovePickerRequested -= FocusMovePicker;
            _vm.FocusTreeRequested -= FocusTree;
            _vm.FocusFolderNameRequested -= FocusFolderName;
            _vm.FocusCategoryCodeRequested -= FocusCategoryCode;
            _vm.PropertyChanged -= OnScreenChanged;
            _vm.Browser.RevealRequested -= Reveal;
            _vm.Browser.PropertyChanged -= OnBrowserChanged;
        }
        _vm = DataContext as MediaLibraryScreenViewModel;
        if (_vm is null) return;
        _vm.FocusSearchRequested += FocusSearch;
        _vm.FocusResultsRequested += FocusResults;
        _vm.FocusMovePickerRequested += FocusMovePicker;
        _vm.FocusTreeRequested += FocusTree;
        _vm.FocusFolderNameRequested += FocusFolderName;
        _vm.FocusCategoryCodeRequested += FocusCategoryCode;
        _vm.PropertyChanged += OnScreenChanged;
        _vm.Browser.RevealRequested += Reveal;
        _vm.Browser.PropertyChanged += OnBrowserChanged;
        _layoutApplied = false;
        ApplyColumnLayout();
        UpdateSortGlyphs();
        _ = _vm.EnsureLoadedAsync();
    }

    protected override void OnDetachedFromVisualTree(VisualTreeAttachmentEventArgs e)
    {
        SaveColumns();
        base.OnDetachedFromVisualTree(e);
    }

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        bool compact = e.NewSize.Width < CompactWidth;
        Classes.Set("compact", compact);
        Body.ColumnDefinitions[0].Width = new GridLength(compact ? 204 : 264); // les noms de famille d'une station migree sont longs : ils se lisent sans infobulle
        Body.ColumnDefinitions[2].Width = new GridLength(compact ? 268 : 316);
    }

    private void OnBrowserChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(MediaBrowserViewModel.SortKey) or nameof(MediaBrowserViewModel.SortDescending) or nameof(MediaBrowserViewModel.SortLabel)) UpdateSortGlyphs();
    }

    // ------------------------------------------------------------------ grille

    private static string KeyOf(DataGridColumn c) => c.Tag as string ?? "";

    private void OnSorting(object? sender, DataGridColumnEventArgs e)
    {
        // Le tri est celui du ViewModel (local quand tout est charge, sinon par le serveur) : la grille ne trie jamais elle-meme.
        e.Handled = true;
        if (_vm is null || KeyOf(e.Column) is not { Length: > 0 } key || key == "state") return;
        if (_vm.Browser.SortCommand.CanExecute(key)) _vm.Browser.SortCommand.Execute(key);
        UpdateSortGlyphs();
    }

    /// <summary>Fleche ▲ / ▼ ecrite sur l'en-tete de la colonne de tri.</summary>
    private void UpdateSortGlyphs()
    {
        if (_vm is null) return;
        foreach (var (col, label) in _headers)
            col.Header = string.Equals(KeyOf(col), _vm.Browser.SortKey, StringComparison.OrdinalIgnoreCase) ? label + (_vm.Browser.SortDescending ? "  ▼" : "  ▲") : label;
    }

    private static void MarkRow(DataGridRow row)
    {
        var r = row.DataContext as MediaRowViewModel;
        row.Classes.Set("missing", r?.IsMissing == true);
        row.Classes.Set("disabled", r?.IsDisabled == true);
        row.Classes.Set("unanalyzed", r is { IsAnalyzed: false });
    }

    private static MediaRowViewModel? RowAt(object? source)
        => (source as Visual)?.FindAncestorOfType<DataGridRow>(includeSelf: true)?.DataContext as MediaRowViewModel;

    private void OnGridDoubleTapped(object? sender, TappedEventArgs e)
    {
        // La fiche de la ligne double-cliquee, comme F2 ; rien ne part dans la playlist (Entrée, glisser), ni au casque (Ctrl+P).
        if (_vm is null || RowAt(e.Source) is not { } row) return;
        _pressed = null;
        _collapseOnRelease = null;
        if (_vm.Browser.OpenRowDetailCommand.CanExecute(row)) _vm.Browser.OpenRowDetailCommand.Execute(row);
        e.Handled = true;
    }

    private void OnGridPointerPressed(object? sender, PointerPressedEventArgs e)
    {
        _starWidthsAtHeaderPress = (e.Source as Visual)?.FindAncestorOfType<DataGridColumnHeader>(includeSelf: true) is not null
            ? _starShares.Keys.ToDictionary(c => c, c => c.ActualWidth) : null;
        var point = e.GetCurrentPoint(Grid);
        var row = RowAt(e.Source);
        if (point.Properties.IsRightButtonPressed && row is not null && !Grid.SelectedItems.Contains(row))
        {
            // Clic droit : la ligne sous le curseur devient la selection avant le menu.
            Grid.SelectedItems.Clear();
            Grid.SelectedItem = row;
            return;
        }
        if (!point.Properties.IsLeftButtonPressed) return;
        // Second appui d'un double-clic : il ouvre la fiche, il ne lance pas de glisser, meme si la souris bouge avant le relachement.
        if (e.ClickCount > 1) { _pressed = null; _collapseOnRelease = null; return; }
        _pressed = row;
        _pressPoint = point.Position;
        // Appui sans touche sur une ligne d'une selection multiple : la grille la reduirait tout de suite a cette ligne et le glisser ne partirait qu'avec
        // elle. Comme dans l'Explorateur, la reduction attend le relachement ; si le geste devient un glisser, toute la selection part.
        if (row is not null && e.KeyModifiers == KeyModifiers.None && Grid.SelectedItems.Count > 1 && Grid.SelectedItems.Contains(row))
        {
            _collapseOnRelease = row;
            Grid.Focus(NavigationMethod.Pointer);
            e.Handled = true;
        }
    }

    private void OnGridPointerReleased(object? sender, PointerReleasedEventArgs e)
    {
        if (_starWidthsAtHeaderPress is { } before)
        {
            _starWidthsAtHeaderPress = null;
            Dispatcher.UIThread.Post(() => KeepManualStarWidths(before), DispatcherPriority.Background);
        }
        _pressed = null;
        if (_collapseOnRelease is not { } row) return;
        _collapseOnRelease = null;
        Grid.SelectedItems.Clear();
        Grid.SelectedItem = row;
    }

    private async void OnGridPointerMoved(object? sender, PointerEventArgs e)
    {
        if (_vm is null || _pressed is not { } row || !e.GetCurrentPoint(Grid).Properties.IsLeftButtonPressed) return;
        var p = e.GetPosition(Grid);
        if (Math.Abs(p.X - _pressPoint.X) < 6 && Math.Abs(p.Y - _pressPoint.Y) < 6) return;
        _pressed = null;
        _collapseOnRelease = null;
        var rows = _vm.DragRows(row);
        // Un fichier manquant se range mais ne se programme pas : ni la playlist ni l'antenne ne le recoivent. Une fiche hors diffusion ne fait ni l'un ni l'autre.
        var playable = rows.Where(r => !r.IsMissing && !r.IsDisabled).ToList();
        var movable = _vm.Browser.CanMove ? rows.Where(r => !r.IsDisabled).ToList() : new List<MediaRowViewModel>();
        if (playable.Count == 0 && movable.Count == 0) return;
#pragma warning disable CS0618 // DataObject : API de glisser-deposer d'Avalonia 11 (IDataTransfer n'arrive qu'en 12)
        var data = new DataObject();
        if (playable.Count > 0) data.Set(MediaRowsFormat, string.Join(",", playable.Select(r => r.Id)));
        if (movable.Count > 0) data.Set(MoveRowsFormat, string.Join(",", movable.Select(r => r.Id)));
        _vm.IsDraggingRows = true;
        Classes.Set("dragging", true);
        try { await DragDrop.DoDragDrop(e, data, DragDropEffects.Copy | DragDropEffects.Move); }
#pragma warning restore CS0618
        catch (Exception) { /* plateforme sans glisser-deposer (tests) */ }
        finally
        {
            _vm.IsDraggingRows = false;
            Classes.Set("dragging", false);
            ClearDropMarks();
        }
    }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        // Arrivee sur l'ecran (Ctrl+M, rail, retour d'un editeur) : le clavier est utilisable tout de suite. Retour sur une ligne
        // deja choisie : focus sur elle ; sinon la frappe va a la recherche (↓ ou Entrée passent aux resultats).
        Dispatcher.UIThread.Post(() =>
        {
            if (_vm is null || _vm.IsSheetOpen || !IsEffectivelyVisible) return;
            var rows = _vm.Browser.SelectedRows.ToList();
            if (rows.Count > 1) foreach (var row in rows) if (!Grid.SelectedItems.Contains(row)) Grid.SelectedItems.Add(row);
            if (_vm.Browser.SelectedItem is not null) FocusResults(); else FocusSearch();
        }, DispatcherPriority.Loaded);
    }

    private void OnGridKeyDown(object? sender, KeyEventArgs e)
    {
        // ↑ sur la premiere ligne : retour a la recherche.
        if (e.Key == Key.Up && e.KeyModifiers == KeyModifiers.None && Grid.SelectedIndex <= 0 && Grid.SelectedItems.Count <= 1) { FocusSearch(); e.Handled = true; }
    }

    private void Reveal(MediaRowViewModel row)
    {
        try { Grid.ScrollIntoView(row, null); } catch (Exception) { /* grille en cours de regeneration */ }
    }

    private void FocusSearch()
    {
        SearchBox.Focus();
        SearchBox.SelectAll();
    }

    private void FocusResults()
    {
        if (_vm is null) return;
        if (Grid.SelectedItem is null && _vm.Browser.Items.Count > 0) Grid.SelectedIndex = 0;
        if (Grid.SelectedItem is { } item) Reveal((MediaRowViewModel)item);
        Grid.Focus(NavigationMethod.Tab);
    }

    // ------------------------------------------------------------------ colonnes : ordre et largeurs memorises, retrait selon la largeur

    private void ApplyColumnLayout()
    {
        if (_layoutApplied || _vm is null) return;
        _layoutApplied = true;
        var byKey = Grid.Columns.ToDictionary(KeyOf, c => c);
        int index = 0;
        foreach (var saved in _vm.Settings.Columns)
        {
            if (!byKey.TryGetValue(saved.Key, out var col)) continue;
            col.DisplayIndex = Math.Min(index++, Grid.Columns.Count - 1);
            // L'ancienne largeur par defaut de « Ajouté » (colonne retiree des l'ouverture, jamais reglee) laisse la place a la nouvelle.
            if (saved.Key == "added" && saved.Width == LegacyAddedWidth) continue;
            double width = Math.Max(saved.Width, MediaBrowserSettings.MinColumnWidth);
            if (col.Width.IsStar) col.Width = new DataGridLength(_starShares[col] = Math.Max(0.2, width / 100), DataGridLengthUnitType.Star);
            else col.Width = new DataGridLength(width);
        }
    }

    private void SaveColumns()
    {
        if (_vm is null || !_layoutApplied) return;
        _vm.SaveColumns(Grid.Columns.OrderBy(c => c.DisplayIndex).Select(c => new MediaColumnLayout { Key = KeyOf(c), Width = SavedWidth(c) }));
    }

    /// <summary>
    /// Largeur a memoriser : la largeur rendue d'une colonne visible ; pour une colonne retiree faute de place, sa largeur reglee (la largeur
    /// rendue d'une colonne masquee est sans objet : la memoriser rendait la colonne illisible au retour, et dans l'ancien poste Windows qui lit le meme fichier).
    /// </summary>
    private static double SavedWidth(DataGridColumn c)
    {
        double width = !c.IsVisible ? (c.Width.IsAbsolute ? c.Width.Value : 100) : c.ActualWidth > 0 ? c.ActualWidth : 100;
        return Math.Clamp(width, MediaBrowserSettings.MinColumnWidth, 2000);
    }

    /// <summary>
    /// Retire les colonnes secondaires (dans l'ordre de <see cref="DropOrder"/>) tant que les colonnes restantes ne tiennent pas, au moins
    /// <paramref name="minDrop"/> d'entre elles. La grille ne ramene pas toujours ses colonnes etoilees a leur minimum : quand elles gardent leur
    /// part, c'est la derniere colonne fixe qui est ecrasee (« Ajouté » a 20 px). Apres la mise en page, <see cref="DropSqueezed"/> retire
    /// alors une colonne de plus.
    /// </summary>
    private void FitColumns() => FitColumns(0);

    private void FitColumns(int minDrop)
    {
        double available = Grid.Bounds.Width - 44; // barre de defilement, marges des en-tetes
        if (available <= 0) return;
        double Need(int drop)
        {
            var dropped = DropOrder.Take(drop).ToHashSet();
            return Grid.Columns.Where(c => !dropped.Contains(KeyOf(c))).Sum(c => !c.Width.IsStar ? c.Width.Value
                : _manualStars.Contains(c) ? Math.Max(c.MinWidth, _starShares.GetValueOrDefault(c)) : c.MinWidth);
        }
        int n = Math.Min(minDrop, DropOrder.Count);
        while (n < DropOrder.Count && Need(n) > available) n++;
        _dropped = n;
        var hide = DropOrder.Take(n).ToHashSet();
        foreach (var col in Grid.Columns) col.IsVisible = !hide.Contains(KeyOf(col));
        // Les colonnes etoilees se repartissent a nouveau la largeur depuis leurs parts de reference, a chaque passage : sinon elles gardent la
        // repartition d'une largeur precedente, ecrasent la colonne qui revient, et un aller-retour de la fenetre ne ramene pas les memes colonnes.
        double space = Grid.Bounds.Width - Grid.Columns.Where(c => c.IsVisible && !c.Width.IsStar).Sum(c => c.Width.Value);
        foreach (var (col, share) in StarTargets(_starShares.Select(kv => (kv.Key, kv.Value, kv.Key.MinWidth)).ToList(), space))
            col.Width = new DataGridLength(share, DataGridLengthUnitType.Star);
        Dispatcher.UIThread.Post(DropSqueezed, DispatcherPriority.Background);
    }

    /// <summary>
    /// Parts etoilees a donner a la grille pour que chaque colonne etoilee recoive sa part de <paramref name="space"/> sans descendre sous son
    /// minimum : une colonne qui tomberait sous son minimum y est fixee et les autres se partagent le reste. La grille ne fait pas ce partage :
    /// avec une part tres inegale (titre elargi a la main), elle ecrasait une colonne fixe (l'intro a 20 px). Les parts rendues sont des pixels.
    /// </summary>
    public static IReadOnlyList<(DataGridColumn Column, double Share)> StarTargets(IReadOnlyList<(DataGridColumn Column, double Share, double Min)> stars, double space)
    {
        var pinned = new HashSet<DataGridColumn>();
        while (true)
        {
            double rest = space - stars.Where(s => pinned.Contains(s.Column)).Sum(s => s.Min);
            double total = stars.Where(s => !pinned.Contains(s.Column)).Sum(s => s.Share);
            var under = stars.Where(s => !pinned.Contains(s.Column) && (total <= 0 || rest * s.Share / total < s.Min)).ToList();
            if (under.Count == 0 || pinned.Count + under.Count == stars.Count && rest <= 0)
                return stars.Select(s => (s.Column, pinned.Contains(s.Column) || under.Contains(s) ? s.Min : Math.Max(s.Min, rest * s.Share / total))).ToList();
            foreach (var s in under) pinned.Add(s.Column);
            if (pinned.Count == stars.Count) return stars.Select(s => (s.Column, s.Min)).ToList();
        }
    }

    /// <summary>
    /// L'operateur a redimensionne une colonne etoilee (poignee de l'en-tete) : la repartition rendue devient la reference, pour que le prochain
    /// ajustement (fenetre qui change de largeur) la garde au lieu de revenir aux parts de depart. Rien ne change si aucune largeur n'a bouge.
    /// </summary>
    private void KeepManualStarWidths(IReadOnlyDictionary<DataGridColumn, double> before)
    {
        var moved = _starShares.Keys.Where(c => c.IsVisible && Math.Abs(c.ActualWidth - before.GetValueOrDefault(c)) > 2).ToList();
        if (moved.Count == 0) return;
        foreach (var c in _starShares.Keys.Where(c => c.IsVisible && c.ActualWidth > 0).ToList()) _starShares[c] = c.ActualWidth;
        _manualStars.UnionWith(moved);
    }

    /// <summary>Nombre de colonnes de <see cref="DropOrder"/> retirees par le dernier ajustement.</summary>
    private int _dropped;

    /// <summary>Une colonne fixe visible rendue nettement plus etroite que sa largeur reglee : on retire la colonne secondaire suivante.</summary>
    private void DropSqueezed()
    {
        // L'intro, utile a l'antenne, ne part jamais pour une colonne ecrasee : seulement quand la largeur manque vraiment (FitColumns).
        if (_dropped >= DropOrder.Count || DropOrder[_dropped] == "intro") return;
        bool squeezed = Grid.Columns.Any(c => c.IsVisible && !c.Width.IsStar && c.ActualWidth > 0 && c.ActualWidth < c.Width.Value - 2);
        if (squeezed) FitColumns(_dropped + 1);
    }

    // ------------------------------------------------------------------ arbre

    private void OnTreeKeyDown(object? sender, KeyEventArgs e)
    {
        if (_vm is null || e.KeyModifiers != KeyModifiers.None) return;
        switch (e.Key)
        {
            case Key.Right:
                if (!_vm.Browser.TreeRight()) FocusResults();
                e.Handled = true;
                break;
            case Key.Left:
                _vm.Browser.TreeLeft();
                e.Handled = true;
                break;
        }
    }

    // ------------------------------------------------------------------ glisser un dossier dans l'arbre (contrat 1.36)

    private void OnTreePointerPressed(object? sender, PointerPressedEventArgs e)
    {
        _pressedFolder = null;
        var point = e.GetCurrentPoint(Tree);
        if (_vm is null || !point.Properties.IsLeftButtonPressed || e.ClickCount > 1 || !_vm.Browser.CanMoveFolders) return;
        if ((e.Source as Visual)?.FindAncestorOfType<Button>() is not null) return; // chevron
        if ((e.Source as Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext is not MediaNodeViewModel { IsFolder: true } node) return;
        _pressedFolder = node;
        _folderPressPoint = point.Position;
    }

    private async void OnTreePointerMoved(object? sender, PointerEventArgs e)
    {
        if (_vm is null || _pressedFolder is not { } folder || !e.GetCurrentPoint(Tree).Properties.IsLeftButtonPressed) return;
        var p = e.GetPosition(Tree);
        if (Math.Abs(p.X - _folderPressPoint.X) < 6 && Math.Abs(p.Y - _folderPressPoint.Y) < 6) return;
        _pressedFolder = null;
#pragma warning disable CS0618 // DataObject : API de glisser-deposer d'Avalonia 11
        var data = new DataObject();
        data.Set(FolderFormat, folder.Dto.FolderId!.Value.ToString(System.Globalization.CultureInfo.InvariantCulture));
        _vm.IsDraggingFolder = true;
        try { await DragDrop.DoDragDrop(e, data, DragDropEffects.Move); }
#pragma warning restore CS0618
        catch (Exception) { /* plateforme sans glisser-deposer (tests) */ }
        finally
        {
            _vm.IsDraggingFolder = false;
            ClearDropMarks();
        }
    }

#pragma warning disable CS0618 // IDataObject : API de glisser-deposer d'Avalonia 11
    private static int? DraggedFolder(DragEventArgs e)
        => e.Data.Contains(FolderFormat) && e.Data.Get(FolderFormat) is string s && int.TryParse(s, System.Globalization.NumberStyles.Integer, System.Globalization.CultureInfo.InvariantCulture, out int id) ? id : null;
#pragma warning restore CS0618

    private void OnTreeDoubleTapped(object? sender, TappedEventArgs e)
    {
        if (_vm is null || (e.Source as Visual)?.FindAncestorOfType<Button>() is not null) return;
        if ((e.Source as Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext is MediaNodeViewModel { IsExpandable: true } node)
        {
            _vm.Browser.SetExpanded(node, !node.IsExpanded);
            e.Handled = true;
        }
    }

    // ------------------------------------------------------------------ glisser-deposer : lignes vers la playlist, fichiers du systeme

#pragma warning disable CS0618 // IDataObject : API de glisser-deposer d'Avalonia 11
    private static bool HasRows(DragEventArgs e) => e.Data.Contains(MediaRowsFormat) || e.Data.Contains(MoveRowsFormat);
    private static bool HasFiles(DragEventArgs e) => e.Data.Contains(DataFormats.Files);

    /// <summary>Ctrl (Option sur Mac) pendant le glisser sur une categorie : elle s'ajoute a celles du titre au lieu de remplacer (contrat 1.33).</summary>
    private static bool AlsoModifier(DragEventArgs e) => (e.KeyModifiers & (KeyModifiers.Control | KeyModifiers.Alt)) != 0;

    private IReadOnlyList<MediaRowViewModel> DroppedRows(DragEventArgs e)
    {
        if (_vm is null || (e.Data.Get(MoveRowsFormat) ?? e.Data.Get(MediaRowsFormat)) is not string ids) return Array.Empty<MediaRowViewModel>();
        // Le survol repasse ici plusieurs fois par seconde : les lignes d'un meme glisser ne se recherchent qu'une fois.
        if (ids == _draggedIds) return _draggedRows;
        var set = ids.Split(',', StringSplitOptions.RemoveEmptyEntries).Select(s => long.TryParse(s, out var id) ? id : -1).ToHashSet();
        _draggedIds = ids;
        return _draggedRows = _vm.Browser.Items.Where(r => set.Contains(r.Id)).ToList();
    }

    private static IReadOnlyList<string> DroppedFiles(DragEventArgs e)
        => e.Data.GetFiles()?.Select(f => f.TryGetLocalPath()).OfType<string>().ToList() ?? new List<string>();
#pragma warning restore CS0618

    private void OnDragOver(object? sender, DragEventArgs e)
    {
        if (_vm is null) return;
        ClearDropMarks();
        if (DraggedFolder(e) is { } folderId)
        {
            var src = e.Source as Visual;
            var item = IsInside(src, Tree) ? src?.FindAncestorOfType<ListBoxItem>(includeSelf: true) : null;
            if (item is not null) ScrollTreeNearEdges(e);
            bool can = _vm.PreviewFolderDrop(folderId, item?.DataContext as MediaNodeViewModel);
            e.DragEffects = can ? DragDropEffects.Move : DragDropEffects.None;
            if (can) item?.Classes.Add("dropover");
        }
        else if (HasRows(e))
        {
            var src = e.Source as Visual;
            if (IsInside(src, Tree))
            {
                // Sur l'arbre : ranger. Le survol d'un dossier replie le deplie, les bords font defiler, la phrase dit ce que le depot ferait.
                ScrollTreeNearEdges(e);
                var item = src?.FindAncestorOfType<ListBoxItem>(includeSelf: true);
                bool can = _vm.PreviewDropOnNode(DroppedRows(e), item?.DataContext as MediaNodeViewModel, DateTime.UtcNow, AlsoModifier(e));
                e.DragEffects = !can ? DragDropEffects.None : AlsoModifier(e) && _vm.Browser.CanAlsoAdd ? DragDropEffects.Copy : DragDropEffects.Move;
                if (can) item?.Classes.Add("dropover");
            }
            else
            {
                bool onPane = src?.FindAncestorOfType<Grid>(includeSelf: true) is not null && IsInside(src, PlaylistPane);
                e.DragEffects = onPane ? DragDropEffects.Copy : DragDropEffects.None;
                if (onPane) MarkDropTarget(src);
                _vm.DropHint = _vm.DefaultDropHint;
            }
        }
        else if (HasFiles(e))
        {
            _vm.IsDraggingFiles = true;
            e.DragEffects = _vm.Browser.CanUpload ? DragDropEffects.Copy : DragDropEffects.None;
            if ((e.Source as Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true) is { DataContext: MediaNodeViewModel } item && IsInside(item, Tree)) item.Classes.Add("dropover");
        }
        e.Handled = true;
    }

    private void OnDragLeave(object? sender, DragEventArgs e)
    {
        ClearDropMarks();
        if (_vm is not null && !IsInside(e.Source as Visual, this)) _vm.IsDraggingFiles = false;
    }

    private async void OnDrop(object? sender, DragEventArgs e)
    {
        if (_vm is null) return;
        var src = e.Source as Visual;
        ClearDropMarks();
        if (DraggedFolder(e) is { } folderId)
        {
            if (IsInside(src, Tree) && src?.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext is MediaNodeViewModel node) await _vm.DropFolderOnNodeAsync(folderId, node);
        }
        else if (HasRows(e))
        {
            var rows = DroppedRows(e);
            _draggedIds = null;
            if (IsInside(src, Tree))
            {
                if (src?.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext is MediaNodeViewModel node) await _vm.DropOnNodeAsync(rows, node, AlsoModifier(e));
            }
            else if (src?.FindAncestorOfType<Border>(includeSelf: true) is { Tag: "next" or "end" } zone) await _vm.DropOnZoneAsync(rows, (string)zone.Tag! == "end");
            else if (IsInside(src, PlaylistPane)) await _vm.DropAtAsync(rows, src?.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext as PlaylistItemViewModel);
        }
        else if (HasFiles(e))
        {
            var node = IsInside(src, Tree) ? src?.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext as MediaNodeViewModel : null;
            _vm.DropFiles(DroppedFiles(e), node);
        }
        _vm.IsDraggingFiles = false;
        e.Handled = true;
    }

    /// <summary>Pendant un glisser, les bords de l'arbre le font defiler : la plupart des dossiers d'une longue liste sont hors de l'ecran.</summary>
    private void ScrollTreeNearEdges(DragEventArgs e)
    {
        if (Tree.GetVisualDescendants().OfType<ScrollViewer>().FirstOrDefault() is not { } scroll) return;
        double y = e.GetPosition(Tree).Y;
        double step = y < DragScrollEdge ? -DragScrollStep : y > Tree.Bounds.Height - DragScrollEdge ? DragScrollStep : 0;
        if (step != 0) scroll.Offset = scroll.Offset.WithY(Math.Clamp(scroll.Offset.Y + step, 0, Math.Max(0, scroll.Extent.Height - scroll.Viewport.Height)));
    }

    private static bool IsInside(Visual? v, Visual container)
    {
        for (var p = v; p is not null; p = p.GetVisualParent()) if (ReferenceEquals(p, container)) return true;
        return false;
    }

    private void MarkDropTarget(Visual? src)
    {
        if (src?.FindAncestorOfType<Border>(includeSelf: true) is { Tag: "next" or "end" } zone) { zone.Classes.Add("dropover"); return; }
        if (src?.FindAncestorOfType<ListBoxItem>(includeSelf: true) is { } item && item.FindDescendantOfType<Grid>() is { } row) row.Classes.Add("dropbefore");
    }

    private void ClearDropMarks()
    {
        DropNext.Classes.Remove("dropover");
        DropEnd.Classes.Remove("dropover");
        foreach (var g in UpcomingList.GetVisualDescendants().OfType<Grid>()) g.Classes.Remove("dropbefore");
        foreach (var i in Tree.GetVisualDescendants().OfType<ListBoxItem>()) i.Classes.Remove("dropover");
    }

    /// <summary>Clic sur « En suivant » / « En fin » sans glisser : la selection part comme avec Entrée / Maj+Entrée.</summary>
    private async void OnZonePressed(object? sender, PointerPressedEventArgs e)
    {
        if (_vm is null || sender is not Border { Tag: string tag }) return;
        await _vm.DropOnZoneAsync(_vm.Browser.SelectedRows, tag == "end");
    }

    private void OnSheetScrimPressed(object? sender, PointerPressedEventArgs e) => _ = _vm?.CloseSheetAsync();

    private void OnMoveScrimPressed(object? sender, PointerPressedEventArgs e) => _vm?.MovePicker?.CancelCommand.Execute(null);

    /// <summary>« Déplacer vers… » ou le nom d'un dossier refermes : le clavier revient ou il etait, pour enchainer sur la ligne suivante.</summary>
    private void OnScreenChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (_vm is null) return;
        if (e.PropertyName == nameof(MediaLibraryScreenViewModel.MovePicker) && _vm.MovePicker is null && !_vm.IsFolderPromptOpen) Dispatcher.UIThread.Post(FocusResults, DispatcherPriority.Loaded);
        if (e.PropertyName == nameof(MediaLibraryScreenViewModel.IsFolderPromptOpen) && !_vm.IsFolderPromptOpen)
            Dispatcher.UIThread.Post(() => { if (_vm?.IsMovePickerOpen == true) FocusMovePicker(); else FocusResults(); }, DispatcherPriority.Loaded);
        // « Nouvelle catégorie » refermee : le clavier revient a l'arbre, sur la categorie creee (ou celle qui etait choisie).
        if (e.PropertyName == nameof(MediaLibraryScreenViewModel.IsCategoryPromptOpen) && !_vm.IsCategoryPromptOpen) Dispatcher.UIThread.Post(FocusTree, DispatcherPriority.Loaded);
    }

    private void FocusMovePicker() => Dispatcher.UIThread.Post(() => MovePickerView.FocusFilter(), DispatcherPriority.Loaded);

    private void FocusFolderName() => Dispatcher.UIThread.Post(() => FolderNameBox.Focus(), DispatcherPriority.Loaded);

    private void FocusCategoryCode() => Dispatcher.UIThread.Post(() => CategoryCodeBox.Focus(), DispatcherPriority.Loaded);

    private void FocusTree()
    {
        if (Tree.SelectedItem is { } node) Tree.ScrollIntoView(node);
        (Tree.ContainerFromItem(Tree.SelectedItem ?? new object()) as Control ?? Tree).Focus(NavigationMethod.Tab);
    }
}

/// <summary>Convertisseurs propres a la mediatheque.</summary>
public static class LibraryConverters
{
    /// <summary>Vue hors diffusion → icone archive, sinon loupe (etat vide).</summary>
    public static readonly IValueConverter EmptyIcon = new FuncValueConverter<bool, string>(disabled => disabled ? "Icon.archive" : "Icon.search");
}
