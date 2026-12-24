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
/// Ranger les stations de la barre de titre a la souris (2026-11-07) : on attrape une station, on la glisse de cote, un trait vertical montre ou elle tombera, on
/// lache. Pendant horizontal de <see cref="ListRowDrag"/>, pour une piste de boutons : un clic reste un clic (le pointeur n'est capture qu'apres le meme seuil de 6 px),
/// et un glisser ne clique jamais (la capture passe a la piste, le bouton perd son appui). Echap annule. Aucune regle ici : la vue dit ce qui peut tomber ou et ce que
/// fait le depot ; le view model decide et enregistre.
/// </summary>
internal sealed class StationStripDrag
{
    /// <summary>Au-dela de cette distance verticale de la piste, plus de cible : lacher ne range rien.</summary>
    private const double VerticalReach = 40;

    private readonly ItemsControl _strip;
    private readonly Func<object, object, bool, bool> _canDrop;
    private readonly Action<object, object, bool> _drop;
    private object? _item;
    private Control? _source;
    private Point _press;
    private bool _dragging;
    private (Control Container, bool After)? _mark;
    private Cursor? _cursor;

    /// <param name="strip">La piste des stations.</param>
    /// <param name="canDrop">La station (DataContext) peut-elle tomber avant (faux) ou apres (vrai) la station visee ?</param>
    /// <param name="drop">Depot accepte : station, station visee, apres.</param>
    public StationStripDrag(ItemsControl strip, Func<object, object, bool, bool> canDrop, Action<object, object, bool> drop)
    {
        _strip = strip;
        _canDrop = canDrop;
        _drop = drop;
        strip.AddHandler(InputElement.PointerPressedEvent, OnPressed, RoutingStrategies.Tunnel, handledEventsToo: true);
        strip.AddHandler(InputElement.PointerMovedEvent, OnMoved, RoutingStrategies.Tunnel, handledEventsToo: true);
        strip.AddHandler(InputElement.PointerReleasedEvent, OnReleased, RoutingStrategies.Tunnel, handledEventsToo: true);
        strip.AddHandler(InputElement.KeyDownEvent, OnKeyDown, RoutingStrategies.Tunnel);
        strip.PointerCaptureLost += (_, _) => { if (_dragging) Reset(); };
    }

    /// <summary>Un glisser est en cours (le seuil est passe).</summary>
    public bool IsDragging => _dragging;

    private IEnumerable<Control> Containers() => _strip.GetRealizedContainers().Where(c => c.IsVisible);

    private Control? ContainerOf(object? source)
        => source is Visual v ? Containers().FirstOrDefault(c => ReferenceEquals(c, v) || c.IsVisualAncestorOf(v)) : null;

    private void OnPressed(object? sender, PointerPressedEventArgs e)
    {
        Reset();
        if (!e.GetCurrentPoint(_strip).Properties.IsLeftButtonPressed || e.KeyModifiers != KeyModifiers.None) return;
        if (ContainerOf(e.Source) is not { DataContext: { } item } container) return;
        _item = item;
        _source = container;
        _press = e.GetPosition(_strip);
    }

    private void OnMoved(object? sender, PointerEventArgs e)
    {
        if (_item is null) return;
        if (!e.GetCurrentPoint(_strip).Properties.IsLeftButtonPressed) { Reset(); return; }
        var p = e.GetPosition(_strip);
        if (!_dragging)
        {
            if (Math.Abs(p.X - _press.X) < ListRowDrag.Threshold && Math.Abs(p.Y - _press.Y) < ListRowDrag.Threshold) return;
            _dragging = true;
            // La piste prend le pointeur : le bouton presse perd son appui, il ne cliquera pas au lacher.
            e.Pointer.Capture(_strip);
            _cursor = _strip.Cursor;
            _strip.Cursor = new Cursor(StandardCursorType.DragMove);
            SetDragging(true);
        }
        e.Handled = true;
        ShowMark(TargetAt(p));
    }

    private void OnReleased(object? sender, PointerReleasedEventArgs e)
    {
        if (_item is null) return;
        var item = _item;
        var target = _dragging ? TargetAt(e.GetPosition(_strip)) : null;
        if (_dragging)
        {
            e.Handled = true;
            e.Pointer.Capture(null);
        }
        Reset();
        if (target is { } t) _drop(item, t.Item, t.After);
    }

    private void OnKeyDown(object? sender, KeyEventArgs e)
    {
        if (!_dragging || e.Key != Key.Escape) return;
        e.Handled = true;
        Reset();
    }

    /// <summary>Station visee sous le pointeur : moitie gauche = avant, moitie droite = apres ; avant la premiere ou apres la derniere au-dela des bords. Null si refuse.</summary>
    private (Control Container, object Item, bool After)? TargetAt(Point p)
    {
        if (_item is null) return null;
        if (p.Y < -VerticalReach || p.Y > _strip.Bounds.Height + VerticalReach) return null;
        var spans = Containers().Select(c => (Container: c, Left: c.TranslatePoint(default, _strip)?.X ?? double.NaN)).Where(s => !double.IsNaN(s.Left)).OrderBy(s => s.Left).ToList();
        if (spans.Count == 0) return null;
        (Control Container, double Left) hit = spans[0];
        bool after = false;
        if (p.X >= spans[^1].Left + spans[^1].Container.Bounds.Width) { hit = spans[^1]; after = true; }
        else
        {
            foreach (var s in spans)
            {
                if (p.X < s.Left) break;
                hit = s;
            }
            after = p.X > hit.Left + hit.Container.Bounds.Width / 2;
        }
        if (hit.Container.DataContext is not { } target || ReferenceEquals(target, _item) || !_canDrop(_item, target, after)) return null;
        return (hit.Container, target, after);
    }

    private void SetDragging(bool on)
    {
        if (_source?.FindDescendantOfType<Button>(includeSelf: true) is { } button) button.Classes.Set("dragging", on);
    }

    private void ShowMark((Control Container, object Item, bool After)? target)
    {
        if (target is { } t && _mark is { } m && ReferenceEquals(m.Container, t.Container) && m.After == t.After) return;
        ClearMark();
        if (target is not { } tt) return;
        var brush = _strip.TryFindResource("Brush.Cue", _strip.ActualThemeVariant, out var res) && res is IBrush b ? b : Brushes.DodgerBlue;
        // Le trait se pose dans l'intervalle entre deux stations, sans les decaler.
        var line = new Border
        {
            Width = 2,
            CornerRadius = new CornerRadius(1),
            Background = brush,
            HorizontalAlignment = tt.After ? HorizontalAlignment.Right : HorizontalAlignment.Left,
            Margin = tt.After ? new Thickness(0, -2, -2, -2) : new Thickness(-2, -2, 0, -2),
            IsHitTestVisible = false,
        };
        AdornerLayer.SetIsClipEnabled(line, false);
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

    /// <summary>Repere en cours : la station visee et le cote (tests).</summary>
    internal (object Item, bool After)? Mark => _mark is { } m && m.Container.DataContext is { } item ? (item, m.After) : null;

    private void Reset()
    {
        ClearMark();
        SetDragging(false);
        if (_dragging) _strip.Cursor = _cursor;
        _cursor = null;
        _item = null;
        _source = null;
        _dragging = false;
    }
}
