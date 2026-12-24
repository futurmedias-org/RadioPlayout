using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.VisualTree;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>
/// Programmation › GRILLE. Code-behind visuel seulement : souris sur les cases (clic = la case seule, Ctrl+clic = l'ajouter ou la retirer,
/// Maj+clic = le rectangle depuis l'ancre, glisser = le rectangle ; en mode pinceau, clic et glisser posent l'horloge), clic droit = la case
/// de contexte avant le menu, volet de droite plus etroit sous 1300 px. Le clavier passe par ProgrammingScreenViewModel (catalogue).
/// </summary>
public partial class GridPage : UserControl
{
    private GridPageViewModel? _vm;
    private bool _dragging;
    private GridCellViewModel? _last;

    public GridPage()
    {
        InitializeComponent();
        GridHost.AddHandler(PointerPressedEvent, OnCellPressed, RoutingStrategies.Tunnel);
        GridHost.AddHandler(PointerMovedEvent, OnCellMoved, RoutingStrategies.Tunnel);
        GridHost.AddHandler(PointerReleasedEvent, (_, _) => { _dragging = false; _last = null; }, RoutingStrategies.Tunnel, handledEventsToo: true);
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        _vm = DataContext as GridPageViewModel;
    }

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        bool compact = e.NewSize.Width < 1300;
        Classes.Set("compact", compact);
        Body.ColumnDefinitions[1].Width = new GridLength(compact ? 290 : 330);
    }

    /// <summary>Donne le clavier a la grille (fleches, Entrée, Suppr…).</summary>
    public void FocusGrid() { if (GridHost.IsEffectivelyVisible) GridHost.Focus(NavigationMethod.Tab); }

    private GridCellViewModel? CellAt(Point position)
        => (GridHost.InputHitTest(position) as Visual)?.FindAncestorOfType<Border>(includeSelf: true) is { } b ? FindCell(b) : null;

    private static GridCellViewModel? FindCell(Visual? v)
    {
        for (var p = v; p is not null; p = p.GetVisualParent()) if (p is StyledElement { DataContext: GridCellViewModel cell }) return cell;
        return null;
    }

    private void OnCellPressed(object? sender, PointerPressedEventArgs e)
    {
        if (_vm is null) return;
        var cell = FindCell(e.Source as Visual);
        if (cell is null) return;
        var grid = _vm.Grid;
        var point = e.GetCurrentPoint(GridHost);
        GridHost.Focus(NavigationMethod.Pointer);
        if (point.Properties.IsRightButtonPressed) { grid.OpenContext(cell); return; }
        if (!point.Properties.IsLeftButtonPressed) return;
        var mods = e.KeyModifiers;
        if (grid.IsPaintMode) grid.PaintCommand.Execute(cell);
        else if (mods.HasFlag(KeyModifiers.Shift)) grid.SelectRange(cell, add: IsCommand(mods));
        else if (IsCommand(mods)) grid.ToggleCellCommand.Execute(cell);
        else grid.SelectOnlyCommand.Execute(cell);
        _dragging = true;
        _last = cell;
        e.Handled = true;
    }

    private void OnCellMoved(object? sender, PointerEventArgs e)
    {
        if (!_dragging || _vm is null || !e.GetCurrentPoint(GridHost).Properties.IsLeftButtonPressed) return;
        var cell = CellAt(e.GetPosition(GridHost));
        if (cell is null || ReferenceEquals(cell, _last)) return;
        _last = cell;
        // Glisser : le pinceau pose sur chaque case survolee ; sinon le rectangle depuis l'ancre.
        if (_vm.Grid.IsPaintMode) _vm.Grid.PaintCommand.Execute(cell);
        else _vm.Grid.SelectRange(cell, add: IsCommand(e.KeyModifiers));
    }

    /// <summary>Modificateur de commande du clic (« Ctrl+clic », « ⌘-clic » sous macOS, ou ⌘ fait office de Ctrl comme au clavier : KeyRouter).</summary>
    private static bool IsCommand(KeyModifiers mods) => mods.HasFlag(KeyModifiers.Control) || (Platform.PlatformChrome.IsMacOS && mods.HasFlag(KeyModifiers.Meta));
}
