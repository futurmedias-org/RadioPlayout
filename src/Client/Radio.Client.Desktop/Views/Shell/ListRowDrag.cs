using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.VisualTree;

namespace Radio.Client.Desktop.Views.Shell;

/// <summary>
/// Reordonner une liste a la souris (2026-11-07) : on attrape une ligne, on la glisse, un trait montre ou elle tombera, on lache.
/// Le pointeur n'est capture qu'apres un seuil de 6 px : un clic reste un clic et le double-clic garde son sens. Rien ne part d'un bouton
/// de la ligne ni d'un clic avec Ctrl / Maj (selection) ; une vue qui donne une poignee (creneaux d'horloge) ne laisse partir la ligne que
/// de sa poignee. La liste defile quand on approche de son bord ; Echap annule. Aucune regle ici :
/// la vue dit quelles lignes partent, ou elles peuvent tomber et ce que fait le depot ; le view model decide.
/// Le trait est un ornement (couche d'ornements), sans decaler les lignes ; la ligne visee porte aussi la classe dropbefore ou dropafter.
/// </summary>
internal sealed class ListRowDrag
{
    public const double Threshold = 6;
    private const double EdgeZone = 28, EdgeStep = 16;

    private readonly ListBox _list;
    private readonly Func<object, bool> _canDrag;
    private readonly Func<object, object, bool, bool> _canDrop;
    private readonly Action<object, object, bool> _drop;
    private readonly Func<Visual, bool>? _grip;
    private readonly Func<object, string?>? _dragRefusal;
    private readonly Func<object, object, bool, string?>? _dropRefusal;
    private readonly Action<string>? _refused;
    private readonly Func<object, object, bool, (object Item, bool After)?>? _markAt;
    private object? _item;
    private Point _press;
    private bool _dragging;
    private (ListBoxItem Container, bool After)? _mark;
    private Cursor? _cursor;
    /// <summary>Ligne attrapee qui ne peut pas partir, et pourquoi : dit une fois, au-dela du seuil.</summary>
    private string? _blocked;
    /// <summary>Depot vise refuse et sa raison : ecrite sur la ligne visee pendant le glisser, dite au lacher.</summary>
    private (ListBoxItem Container, string Reason)? _refusal;

    /// <param name="list">La liste a reordonner.</param>
    /// <param name="canDrag">La ligne (son DataContext) peut-elle partir ?</param>
    /// <param name="canDrop">La ligne peut-elle tomber avant (faux) ou apres (vrai) la ligne visee ?</param>
    /// <param name="drop">Depot accepte : ligne, ligne visee, apres.</param>
    /// <param name="grip">Poignee : si elle est donnee, la ligne ne part que d'un element qu'elle reconnait (sous le pointeur) ; sinon de toute la ligne.</param>
    /// <param name="dragRefusal">Pourquoi une ligne ne part pas (null : rien a dire) ; dit par <paramref name="refused"/> quand on essaie de la glisser.</param>
    /// <param name="dropRefusal">Pourquoi un depot est refuse ; ecrit sur la ligne visee pendant le glisser, et dit par <paramref name="refused"/> au lacher.</param>
    /// <param name="refused">Ou dire un refus (bandeau du poste).</param>
    /// <param name="markAt">Ou poser le trait pour un depot accepte (ligne et bord), si ce n'est pas la ligne visee : le bord d'un groupe (un ecran pub du LOG).</param>
    public ListRowDrag(ListBox list, Func<object, bool> canDrag, Func<object, object, bool, bool> canDrop, Action<object, object, bool> drop, Func<Visual, bool>? grip = null,
        Func<object, string?>? dragRefusal = null, Func<object, object, bool, string?>? dropRefusal = null, Action<string>? refused = null,
        Func<object, object, bool, (object Item, bool After)?>? markAt = null)
    {
        _list = list;
        _canDrag = canDrag;
        _canDrop = canDrop;
        _drop = drop;
        _grip = grip;
        _dragRefusal = dragRefusal;
        _dropRefusal = dropRefusal;
        _refused = refused;
        _markAt = markAt;
        list.AddHandler(InputElement.PointerPressedEvent, OnPressed, RoutingStrategies.Tunnel, handledEventsToo: true);
        list.AddHandler(InputElement.PointerMovedEvent, OnMoved, RoutingStrategies.Tunnel, handledEventsToo: true);
        list.AddHandler(InputElement.PointerReleasedEvent, OnReleased, RoutingStrategies.Tunnel, handledEventsToo: true);
        list.AddHandler(InputElement.KeyDownEvent, OnKeyDown, RoutingStrategies.Tunnel);
        list.PointerCaptureLost += (_, _) => { if (_dragging) Reset(); };
    }

    /// <summary>Un glisser est en cours (le seuil est passe).</summary>
    public bool IsDragging => _dragging;

    private static ListBoxItem? ContainerOf(object? source) => (source as Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true);

    private void OnPressed(object? sender, PointerPressedEventArgs e)
    {
        Reset();
        if (!e.GetCurrentPoint(_list).Properties.IsLeftButtonPressed || (e.KeyModifiers & (KeyModifiers.Control | KeyModifiers.Shift | KeyModifiers.Meta)) != 0) return;
        if ((e.Source as Visual)?.FindAncestorOfType<Button>(includeSelf: true) is { } button && _list.IsVisualAncestorOf(button)) return;
        if (_grip is not null && (e.Source is not Visual source || !_grip(source))) return;
        if (ContainerOf(e.Source)?.DataContext is not { } item) return;
        if (!_canDrag(item))
        {
            // La ligne ne part pas : si l'on essaie quand meme de la glisser, la raison est dite (une fois).
            if (_dragRefusal?.Invoke(item) is { } why) { _blocked = why; _press = e.GetPosition(_list); }
            return;
        }
        _item = item;
        _press = e.GetPosition(_list);
    }

    private void OnMoved(object? sender, PointerEventArgs e)
    {
        if (_blocked is { } why)
        {
            if (!e.GetCurrentPoint(_list).Properties.IsLeftButtonPressed) { _blocked = null; return; }
            var q = e.GetPosition(_list);
            if (Math.Abs(q.Y - _press.Y) < Threshold && Math.Abs(q.X - _press.X) < Threshold) return;
            _blocked = null;
            _refused?.Invoke(why);
            return;
        }
        if (_item is null) return;
        if (!e.GetCurrentPoint(_list).Properties.IsLeftButtonPressed) { Reset(); return; }
        var p = e.GetPosition(_list);
        if (!_dragging)
        {
            if (Math.Abs(p.Y - _press.Y) < Threshold && Math.Abs(p.X - _press.X) < Threshold) return;
            _dragging = true;
            e.Pointer.Capture(_list);
            _cursor = _list.Cursor;
            _list.Cursor = new Cursor(StandardCursorType.DragMove);
        }
        e.Handled = true;
        AutoScroll(p);
        ShowMark(Marked(TargetAt(p)));
    }

    private void OnReleased(object? sender, PointerReleasedEventArgs e)
    {
        if (_item is null) return;
        var item = _item;
        var target = _dragging ? TargetAt(e.GetPosition(_list)) : null;
        string? refusal = target is null ? _refusal?.Reason : null;
        if (_dragging)
        {
            e.Handled = true;
            e.Pointer.Capture(null);
        }
        Reset();
        if (target is { } t) _drop(item, t.Item, t.After);
        else if (refusal is not null) _refused?.Invoke(refusal);
    }

    /// <summary>La raison du depot refuse ecrite sur la ligne visee pendant le glisser (tests, captures) ; null sinon.</summary>
    public string? ShownRefusal => _refusal?.Reason;

    private void OnKeyDown(object? sender, KeyEventArgs e)
    {
        if (!_dragging || e.Key != Key.Escape) return;
        e.Handled = true;
        Reset();
    }

    /// <summary>Ligne visee sous le pointeur, moitie haute = avant, moitie basse = apres ; sous la derniere ligne = apres elle. Null si refuse.</summary>
    private (ListBoxItem Container, object Item, bool After)? TargetAt(Point p)
    {
        if (_item is null) return null;
        var container = ContainerOf(_list.InputHitTest(p));
        bool after;
        if (container is null)
        {
            if (_list.ItemCount == 0 || _list.ContainerFromIndex(_list.ItemCount - 1) is not ListBoxItem last || last.TranslatePoint(default, _list) is not { } lastTop
                || p.Y < lastTop.Y + last.Bounds.Height) return null;
            container = last;
            after = true;
        }
        else
        {
            var top = container.TranslatePoint(default, _list) ?? default;
            after = p.Y > top.Y + container.Bounds.Height / 2;
        }
        if (container.DataContext is not { } target || ReferenceEquals(target, _item)) { ShowRefusal(null, null); return null; }
        if (!_canDrop(_item, target, after))
        {
            ShowRefusal(container, _dropRefusal?.Invoke(_item, target, after));
            return null;
        }
        ShowRefusal(null, null);
        return (container, target, after);
    }

    /// <summary>
    /// Depot refuse avec une raison : une etiquette ecrite (icone et phrase, jamais une couleur seule) sur la ligne visee, en ornement ; rien sans
    /// raison (position inchangee).
    /// </summary>
    private void ShowRefusal(ListBoxItem? container, string? reason)
    {
        if (_refusal is { } r && (container is null || reason is null || !ReferenceEquals(r.Container, container) || r.Reason != reason))
        {
            AdornerLayer.SetAdorner(r.Container, null);
            r.Container.Classes.Remove("dropno");
            _refusal = null;
        }
        if (container is null || reason is null || _refusal is not null) return;
        ClearMark();
        var warning = _list.TryFindResource("Brush.Warning", _list.ActualThemeVariant, out var w) && w is IBrush wb ? wb : Brushes.Orange;
        var surface = _list.TryFindResource("Brush.Layer4", _list.ActualThemeVariant, out var s) && s is IBrush sb ? sb : Brushes.Black;
        var text = _list.TryFindResource("Brush.Text.Primary", _list.ActualThemeVariant, out var t) && t is IBrush tb ? tb : Brushes.White;
        var label = new Border
        {
            Background = surface,
            BorderBrush = warning,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(4),
            Padding = new Thickness(8, 2),
            Margin = new Thickness(40, 0, 8, 0),
            HorizontalAlignment = HorizontalAlignment.Right,
            VerticalAlignment = VerticalAlignment.Center,
            IsHitTestVisible = false,
            Child = new TextBlock
            {
                Text = "Dépôt refusé : " + reason,
                Foreground = text,
                FontSize = 11,
                TextTrimming = TextTrimming.CharacterEllipsis,
            },
        };
        AdornerLayer.SetAdorner(container, label);
        container.Classes.Add("dropno");
        _refusal = (container, reason);
    }

    /// <summary>Trait d'un depot accepte, deplace au bord donne par <c>markAt</c> (sa ligne, si elle est affichee) ; sinon sur la ligne visee.</summary>
    private (ListBoxItem Container, object Item, bool After)? Marked((ListBoxItem Container, object Item, bool After)? target)
    {
        if (target is not { } t || _item is null || _markAt?.Invoke(_item, t.Item, t.After) is not { } edge) return target;
        return _list.ContainerFromItem(edge.Item) is ListBoxItem c ? (c, t.Item, edge.After) : target;
    }

    /// <summary>Ligne qui porte le trait de depot et son bord (tests, captures) ; null sans trait.</summary>
    public (object? Item, bool After)? ShownMark => _mark is { } m ? (m.Container.DataContext, m.After) : null;

    private void ShowMark((ListBoxItem Container, object Item, bool After)? target)
    {
        if (target is { } t && _mark is { } m && ReferenceEquals(m.Container, t.Container) && m.After == t.After) return;
        ClearMark();
        if (target is not { } tt) return;
        var brush = _list.TryFindResource("Brush.Cue", _list.ActualThemeVariant, out var res) && res is IBrush b ? b : Brushes.DodgerBlue;
        var line = new Border
        {
            Height = 2,
            Background = brush,
            VerticalAlignment = tt.After ? VerticalAlignment.Bottom : VerticalAlignment.Top,
            Margin = new Thickness(6, 0),
            IsHitTestVisible = false,
        };
        AdornerLayer.SetAdorner(tt.Container, line);
        tt.Container.Classes.Add(tt.After ? "dropafter" : "dropbefore");
        _mark = (tt.Container, tt.After);
    }

    private void ClearMark()
    {
        if (_mark is not { } m) return;
        AdornerLayer.SetAdorner(m.Container, null);
        m.Container.Classes.Remove("dropbefore");
        m.Container.Classes.Remove("dropafter");
        _mark = null;
    }

    private void AutoScroll(Point p)
    {
        if (_list.FindDescendantOfType<ScrollViewer>() is not { } sv) return;
        double height = _list.Bounds.Height, max = sv.ScrollBarMaximum.Y;
        if (p.Y < EdgeZone && sv.Offset.Y > 0) sv.Offset = sv.Offset.WithY(Math.Max(0, sv.Offset.Y - EdgeStep));
        else if (p.Y > height - EdgeZone && sv.Offset.Y < max) sv.Offset = sv.Offset.WithY(Math.Min(max, sv.Offset.Y + EdgeStep));
    }

    private void Reset()
    {
        ClearMark();
        ShowRefusal(null, null);
        _blocked = null;
        if (_dragging) _list.Cursor = _cursor;
        _cursor = null;
        _item = null;
        _dragging = false;
    }
}
