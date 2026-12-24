using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Media;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>
/// Programmation › SÉQUENCES. Code-behind visuel seulement : une categorie choisie a la fois sur l'ensemble des blocs (le clavier de
/// l'ecran agit sur elle : Ctrl+↑/↓, Suppr, Inser) ; glisser une categorie du volet (ou une case d'un bloc, par sa poignee) dans un bloc, a la
/// place du trait de depot, ou sur « Ajouter un bloc » ; la fenetre d'ajout prend le clavier a son ouverture et le rend a la
/// categorie ajoutee. Toute decision est dans SequenceEditorViewModel (InsertCategory, AddBlockWith, MoveSlotTo).
/// </summary>
public partial class SequencesPage : UserControl
{
    private bool _syncing;
    private SequenceEditorViewModel? _vm;

    public SequencesPage()
    {
        InitializeComponent();
        BlockList.AddHandler(SelectingItemsControl.SelectionChangedEvent, OnSlotSelectionChanged, RoutingStrategies.Bubble);
        // Le glisser part du volet (une categorie) ou de la poignee d'une case de bloc ; la page suit le pointeur jusqu'au lacher.
        AddHandler(PointerPressedEvent, OnPressed, RoutingStrategies.Tunnel, handledEventsToo: true);
        AddHandler(PointerMovedEvent, OnMoved, RoutingStrategies.Tunnel, handledEventsToo: true);
        AddHandler(PointerReleasedEvent, OnReleased, RoutingStrategies.Tunnel, handledEventsToo: true);
        AddHandler(KeyDownEvent, OnKeyDownTunnel, RoutingStrategies.Tunnel);
        PointerCaptureLost += (_, _) => { if (_dragging) ResetDrag(); };
        AddScrim.PointerPressed += (_, e) => { _vm?.CloseAddCommand.Execute(null); e.Handled = true; };
        // Le clavier dans le volet ou la fenetre d'ajout : Suppr, Inser et Ctrl+↑/↓ ne visent pas la categorie choisie d'un bloc.
        CategoryPanelHost.GotFocus += (_, _) => SetPickerFocus(true);
        CategoryPanelHost.LostFocus += (_, _) => SetPickerFocus(IsPickerFocused());
        AddOverlay.GotFocus += (_, _) => SetPickerFocus(true);
        AddOverlay.LostFocus += (_, _) => SetPickerFocus(IsPickerFocused());
        // Retour dans un bloc : la categorie choisie de ce bloc redevient la cible du clavier.
        BlockList.GotFocus += OnBlocksGotFocus;
    }

    private ProgrammingScreenViewModel? Screen => this.FindAncestorOfType<ProgrammingScreenView>()?.DataContext as ProgrammingScreenViewModel;

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) { _vm.SlotAdded -= OnSlotAdded; _vm.AddPicker.PropertyChanged -= OnAddPickerChanged; }
        _vm = DataContext as SequenceEditorViewModel;
        if (_vm is not null) { _vm.SlotAdded += OnSlotAdded; _vm.AddPicker.PropertyChanged += OnAddPickerChanged; }
    }

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        // Sur un ecran etroit, la liste des sequences et le volet se resserrent : deux blocs au moins restent visibles.
        bool compact = e.NewSize.Width < 1300;
        Body.ColumnDefinitions[0].Width = new GridLength(compact ? 190 : 240);
        Body.ColumnDefinitions[2].Width = new GridLength(compact ? 260 : 300);
    }

    private void SetPickerFocus(bool inside)
    {
        if (Screen is { } screen) screen.SequencePickerHasFocus = inside;
    }

    private bool IsPickerFocused()
    {
        var focused = TopLevel.GetTopLevel(this)?.FocusManager?.GetFocusedElement() as Visual;
        return focused is not null && (CategoryPanelHost.IsVisualAncestorOf(focused) || AddOverlay.IsVisualAncestorOf(focused));
    }

    private void OnSlotSelectionChanged(object? sender, SelectionChangedEventArgs e)
    {
        if (_syncing || e.Source is not ListBox list || !list.Classes.Contains("blockslots") || e.AddedItems.Count == 0 || e.AddedItems[0] is not SequenceSlotViewModel slot) return;
        _syncing = true;
        try
        {
            // Une seule categorie choisie : les autres blocs perdent leur selection.
            foreach (var other in BlockList.GetVisualDescendants().OfType<ListBox>()) if (!ReferenceEquals(other, list)) other.SelectedItem = null;
        }
        finally { _syncing = false; }
        if (Screen is { } screen) screen.SelectedSequenceSlot = slot;
    }

    private void OnBlocksGotFocus(object? sender, GotFocusEventArgs e)
    {
        if ((e.Source as Visual)?.FindAncestorOfType<ListBox>(includeSelf: true) is { } list && list.Classes.Contains("blockslots") && list.SelectedItem is SequenceSlotViewModel slot && Screen is { } screen)
            screen.SelectedSequenceSlot = slot;
    }

    /// <summary>Une categorie vient d'etre ajoutee : elle devient la categorie choisie, et le clavier va sur elle (Ctrl+↑/↓, Suppr, Inser).</summary>
    private void OnSlotAdded(SequenceSlotViewModel slot)
    {
        Dispatcher.UIThread.Post(() =>
        {
            if (SlotList(slot.Block) is not { } list) return;
            list.SelectedItem = slot;
            list.ScrollIntoView(slot);
            if (Screen is { } screen) screen.SelectedSequenceSlot = slot;
            // Depuis le volet, le clavier y reste (on enchaine les ajouts) ; depuis la fenetre d'ajout, il revient au bloc.
            if (!CategoryPanelHost.IsKeyboardFocusWithin && list.ContainerFromItem(slot) is { } c) c.Focus(NavigationMethod.Tab);
        }, DispatcherPriority.Loaded);
    }

    private void OnAddPickerChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName != nameof(CategoryTreePickerViewModel.IsOpen) || _vm is null) return;
        // Fermee : le clavier revient la ou il etait (le selecteur le rend) ; les touches de l'ecran visent de nouveau la categorie choisie.
        if (!_vm.AddPicker.IsOpen) SetPickerFocus(false);
    }

    private void OnKeyDownTunnel(object? sender, KeyEventArgs e)
    {
        if (e.Key == Key.Escape && _dragging) { ResetDrag(); e.Handled = true; }
    }

    // ------------------------------------------------------------------ glisser-deposer

    public const double DragThreshold = 6;
    private object? _dragItem;
    private Point _press;
    private bool _dragging;
    private ListBoxItem? _dragContainer;
    private (Control Host, SequenceBlockViewModel? Block, int Index)? _target;

    /// <summary>Un glisser est en cours (le seuil est passe).</summary>
    public bool IsDragging => _dragging;

    private ListBox? SlotList(SequenceBlockViewModel block)
        => BlockList.GetVisualDescendants().OfType<ListBox>().FirstOrDefault(l => l.Classes.Contains("blockslots") && ReferenceEquals(l.DataContext, block));

    private IEnumerable<Border> BlockCards() => BlockList.GetVisualDescendants().OfType<Border>().Where(b => b.Classes.Contains("block") && b.DataContext is SequenceBlockViewModel);

    private void OnPressed(object? sender, PointerPressedEventArgs e)
    {
        ResetDrag();
        if (_vm is null || !_vm.IsEditable || !e.GetCurrentPoint(this).Properties.IsLeftButtonPressed || e.KeyModifiers != KeyModifiers.None) return;
        if (e.Source is not Visual source || source.FindAncestorOfType<Button>(includeSelf: true) is not null) return;
        var container = source.FindAncestorOfType<ListBoxItem>(includeSelf: true);
        if (container is null) return;
        if (CategoryPanel.TreeList.IsVisualAncestorOf(container) && container.DataContext is CategoryTreeRow { IsPickable: true } row)
            _dragItem = row.Category;
        else if (container.DataContext is SequenceSlotViewModel slot && IsGrip(source))
            _dragItem = slot;
        else return;
        _dragContainer = container;
        _press = e.GetPosition(this);
    }

    private static bool IsGrip(Visual source)
    {
        for (Visual? v = source; v is not null and not ListBoxItem; v = v.GetVisualParent())
            if (v is Border b && b.Classes.Contains("grip")) return true;
        return false;
    }

    private void OnMoved(object? sender, PointerEventArgs e)
    {
        if (_dragItem is null) return;
        if (!e.GetCurrentPoint(this).Properties.IsLeftButtonPressed) { ResetDrag(); return; }
        var p = e.GetPosition(this);
        if (!_dragging)
        {
            if (Math.Abs(p.X - _press.X) < DragThreshold && Math.Abs(p.Y - _press.Y) < DragThreshold) return;
            _dragging = true;
            e.Pointer.Capture(this);
            _dragContainer?.Classes.Add("dragsource");
            ShowGhost();
        }
        e.Handled = true;
        MoveGhost(p);
        ShowTarget(TargetAt(p));
    }

    private void OnReleased(object? sender, PointerReleasedEventArgs e)
    {
        if (_dragItem is null) return;
        var item = _dragItem;
        var target = _dragging ? TargetAt(e.GetPosition(this)) : null;
        if (_dragging)
        {
            e.Handled = true;
            e.Pointer.Capture(null);
        }
        ResetDrag();
        if (target is { } t) Drop(item, t.Block, t.Index);
    }

    /// <summary>Le depot : une categorie du volet s'insere a la place du trait ; une case d'un bloc s'y deplace ; sur « Ajouter un bloc », un bloc de plus commence par elle.</summary>
    private void Drop(object item, SequenceBlockViewModel? block, int index)
    {
        if (_vm is null) return;
        SequenceSlotViewModel? placed = null;
        switch (item)
        {
            case CategoryDto category:
                placed = block is null ? _vm.AddBlockWith(category) : _vm.InsertCategory(block, index, category);
                break;
            case SequenceSlotViewModel slot when block is null:
                _vm.AddBlockCommand.Execute(null);
                placed = _vm.MoveSlotTo(slot, _vm.Blocks[^1], 0);
                break;
            case SequenceSlotViewModel slot:
                placed = _vm.MoveSlotTo(slot, block, index);
                break;
        }
        if (placed is not null) OnSlotAdded(placed);
    }

    /// <summary>
    /// La place visee sous le pointeur : un bloc et le rang ou la categorie tomberait (moitie haute d'une case = avant elle, moitie basse = apres ;
    /// sous la derniere = en fin de bloc ; bloc vide = en tete), ou « Ajouter un bloc » (bloc null). Null : rien ici.
    /// </summary>
    internal (Control Host, SequenceBlockViewModel? Block, int Index)? TargetAt(Point p)
    {
        if (_vm is null) return null;
        foreach (var card in BlockCards())
        {
            if (card.TranslatePoint(default, this) is not { } origin || !new Rect(origin, card.Bounds.Size).Contains(p)) continue;
            var block = (SequenceBlockViewModel)card.DataContext!;
            var list = SlotList(block);
            int index = block.Slots.Count;
            if (list is not null)
                for (int i = 0; i < block.Slots.Count; i++)
                {
                    if (list.ContainerFromIndex(i) is not { } c || c.TranslatePoint(default, this) is not { } top) continue;
                    if (p.Y < top.Y + c.Bounds.Height / 2) { index = i; break; }
                }
            return (card, block, index);
        }
        if (AddBlockButton.IsEffectivelyVisible && AddBlockButton.TranslatePoint(default, this) is { } at && new Rect(at, AddBlockButton.Bounds.Size).Contains(p))
            return (AddBlockButton, null, 0);
        return null;
    }

    /// <summary>Ce que le trait montre en ce moment (tests, captures) : le bloc vise (null : « Ajouter un bloc ») et le rang.</summary>
    internal (SequenceBlockViewModel? Block, int Index)? ShownTarget => _target is { } t ? (t.Block, t.Index) : null;

    private void ShowTarget((Control Host, SequenceBlockViewModel? Block, int Index)? target)
    {
        if (_target is { } old && (target is null || !ReferenceEquals(old.Host, target.Value.Host))) old.Host.Classes.Remove("droptarget");
        _target = target;
        if (target is not { } t) { DropLine.IsVisible = false; return; }
        t.Host.Classes.Add("droptarget");
        if (t.Block is null) { DropLine.IsVisible = false; return; }
        // Le trait : entre deux cases, au-dessus de la premiere, ou sous la derniere (en tete d'un bloc vide).
        var list = SlotList(t.Block);
        double y;
        if (list is not null && t.Index < t.Block.Slots.Count && list.ContainerFromIndex(t.Index) is { } next && next.TranslatePoint(default, this) is { } top)
            y = top.Y - 2;
        else if (list is not null && t.Block.Slots.Count > 0 && list.ContainerFromIndex(t.Block.Slots.Count - 1) is { } last && last.TranslatePoint(default, this) is { } lastTop)
            y = lastTop.Y + last.Bounds.Height;
        else if (list?.TranslatePoint(default, this) is { } listTop)
            y = listTop.Y + 2;
        else return;
        var card = t.Host.TranslatePoint(default, this) ?? default;
        Canvas.SetLeft(DropLine, card.X + 10);
        Canvas.SetTop(DropLine, y - 1);
        DropLine.Width = Math.Max(0, t.Host.Bounds.Width - 20);
        DropLine.IsVisible = true;
    }

    private void ShowGhost()
    {
        (string text, string? color) = _dragItem switch
        {
            CategoryDto c => ($"{c.Code} · {c.Name}", c.Color),
            SequenceSlotViewModel s => ($"{s.Label} · {s.Name}", s.Color),
            _ => ("", null),
        };
        DragGhostText.Text = text;
        DragGhostDot.Background = Controls.DesignConverters.HexBrush.Convert(color, typeof(IBrush), null, System.Globalization.CultureInfo.InvariantCulture) as IBrush;
        DragGhost.IsVisible = true;
    }

    private void MoveGhost(Point p)
    {
        Canvas.SetLeft(DragGhost, p.X + 14);
        Canvas.SetTop(DragGhost, p.Y + 10);
    }

    private void ResetDrag()
    {
        if (_target is { } t) t.Host.Classes.Remove("droptarget");
        _target = null;
        _dragContainer?.Classes.Remove("dragsource");
        _dragContainer = null;
        DropLine.IsVisible = false;
        DragGhost.IsVisible = false;
        _dragItem = null;
        _dragging = false;
    }
}
