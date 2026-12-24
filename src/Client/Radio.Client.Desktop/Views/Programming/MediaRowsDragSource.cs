using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.VisualTree;
using Radio.Client.Desktop.Views.Library;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>
/// Glisser des lignes de mediatheque depuis une liste (fenetre « Ajouter des éléments » du LOG, volet Médiathèque) : au-dela de
/// 6 px, un vrai glisser-deposer part avec les identifiants dans l'ordre de la liste (format <see cref="MediaLibraryScreenView.MediaRowsFormat"/>,
/// celui de l'ecran Médiathèque : la playlist et le cartoucheur l'acceptent aussi). Une ligne deja choisie parmi plusieurs garde la selection au
/// clic (elle n'est reduite a cette ligne qu'au relacher sans glisser) : toutes partent ensemble. Rien ne part d'un bouton ni d'un clic avec
/// Ctrl / Maj (selection). Aucune regle ici : la liste dit quels elements partent.
/// </summary>
internal sealed class MediaRowsDragSource
{
    public const double Threshold = 6;

    private readonly ListBox _list;
    private readonly Func<object, IReadOnlyList<long>> _ids;
    private object? _pressed;
    private Point _pressPoint;
    private object? _collapseOnRelease;
    private bool _dragging;

    /// <param name="list">La liste source.</param>
    /// <param name="ids">Identifiants a emporter quand le glisser part de cette ligne (DataContext), dans l'ordre ; vide : rien ne part.</param>
    public MediaRowsDragSource(ListBox list, Func<object, IReadOnlyList<long>> ids)
    {
        _list = list;
        _ids = ids;
        list.AddHandler(InputElement.PointerPressedEvent, OnPressed, RoutingStrategies.Tunnel, handledEventsToo: true);
        list.AddHandler(InputElement.PointerMovedEvent, OnMoved, RoutingStrategies.Tunnel, handledEventsToo: true);
        list.AddHandler(InputElement.PointerReleasedEvent, OnReleased, RoutingStrategies.Tunnel, handledEventsToo: true);
    }

#pragma warning disable CS0618 // DataObject : API de glisser-deposer d'Avalonia 11 (IDataTransfer n'arrive qu'en 12)
    /// <summary>Donnees du dernier glisser parti (tests : la plateforme headless n'a pas de glisser-deposer systeme).</summary>
    public IDataObject? LastData { get; private set; }

    /// <summary>Un glisser est en cours.</summary>
    public bool IsDragging => _dragging;

    private void OnPressed(object? sender, PointerPressedEventArgs e)
    {
        _pressed = null;
        _collapseOnRelease = null;
        if (!e.GetCurrentPoint(_list).Properties.IsLeftButtonPressed || (e.KeyModifiers & (KeyModifiers.Control | KeyModifiers.Shift | KeyModifiers.Meta)) != 0) return;
        if ((e.Source as Visual)?.FindAncestorOfType<Button>(includeSelf: true) is { } button && _list.IsVisualAncestorOf(button)) return;
        if ((e.Source as Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true) is not { DataContext: { } item }) return;
        _pressed = item;
        _pressPoint = e.GetPosition(_list);
        // Clic sur une ligne d'une selection multiple : la selection reste pour le glisser ; reduite a la ligne au relacher sans glisser.
        if (_list.SelectedItems is { Count: > 1 } selected && selected.Contains(item))
        {
            _collapseOnRelease = item;
            e.Handled = true;
        }
    }

    private void OnReleased(object? sender, PointerReleasedEventArgs e)
    {
        _pressed = null;
        if (_collapseOnRelease is not { } row || _dragging) { _collapseOnRelease = null; return; }
        _collapseOnRelease = null;
        _list.SelectedItems?.Clear();
        _list.SelectedItem = row;
    }

    private async void OnMoved(object? sender, PointerEventArgs e)
    {
        if (_pressed is not { } row || _dragging || !e.GetCurrentPoint(_list).Properties.IsLeftButtonPressed) return;
        var p = e.GetPosition(_list);
        if (Math.Abs(p.X - _pressPoint.X) < Threshold && Math.Abs(p.Y - _pressPoint.Y) < Threshold) return;
        _pressed = null;
        _collapseOnRelease = null;
        var ids = _ids(row);
        if (ids.Count == 0) return;
        var data = new DataObject();
        data.Set(MediaLibraryScreenView.MediaRowsFormat, string.Join(",", ids));
        LastData = data;
        _dragging = true;
        try { await DragDrop.DoDragDrop(e, data, DragDropEffects.Copy); }
        catch (Exception) { /* plateforme sans glisser-deposer (tests) */ }
        finally { _dragging = false; }
    }
#pragma warning restore CS0618
}
