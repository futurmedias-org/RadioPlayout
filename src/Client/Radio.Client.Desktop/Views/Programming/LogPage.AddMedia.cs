using System.ComponentModel;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Desktop.Views.Library;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>
/// Composer une heure depuis la mediatheque, code visuel seulement : la fenetre « Ajouter des éléments » a la place du volet de
/// droite (colonne elargie), le volet Médiathèque en selection multiple et source de glisser, la liste du jour cible de depot (trait a la place
/// visee, ou etiquette du refus sur la ligne visee). Les regles sont dans LogPageViewModel.DropPlace / DropRefusal et LogEditorViewModel.
/// </summary>
public partial class LogPage
{
    private const double EdgeZone = 28, EdgeStep = 16;
    private (ListBoxItem Container, bool After)? _dropMark;
    private (ListBoxItem Container, string Reason)? _dropRefusal;

    /// <summary>Glisser des lignes du volet Médiathèque vers l'heure.</summary>
    internal MediaRowsDragSource MediaDrag { get; private set; } = null!;

    /// <summary>Raison du depot refuse ecrite sur la ligne visee pendant le survol (tests, captures) ; null sinon.</summary>
    internal string? ShownDropRefusal => _dropRefusal?.Reason;

    private void InitAddMedia()
    {
        DragDrop.SetAllowDrop(DayList, true);
        DayList.AddHandler(DragDrop.DragEnterEvent, OnMediaDragOver);
        DayList.AddHandler(DragDrop.DragOverEvent, OnMediaDragOver);
        DayList.AddHandler(DragDrop.DragLeaveEvent, (_, _) => ClearDropMarks());
        DayList.AddHandler(DragDrop.DropEvent, OnMediaDrop);
        MediaList.SelectionChanged += (_, _) =>
        {
            if (_vm?.Media is { } media && MediaList.SelectedItems is { } items) media.SetSelectedRows(items.OfType<MediaRowViewModel>());
        };
        MediaDrag = new MediaRowsDragSource(MediaList, item =>
        {
            if (_vm?.Media is not { } media || item is not MediaRowViewModel pressed) return Array.Empty<long>();
            var rows = media.SelectedRows.Count > 1 && media.SelectedRows.Contains(pressed) ? media.SelectedRows : new[] { pressed };
            return rows.Where(r => !r.IsMissing && !r.IsDisabled).Select(r => r.Id).ToList();
        });
        AddPickerView.GotFocus += (_, _) => { if (_vm is not null) _vm.FocusInPicker = true; };
        AddPickerView.LostFocus += (_, _) => { if (_vm is not null) _vm.FocusInPicker = false; };
    }

    private void AttachAddMedia(LogPageViewModel vm)
    {
        vm.FocusPickerSearchRequested += AddPickerView.FocusSearch;
        vm.FocusDayListRequested += FocusDayListLater;
        vm.PropertyChanged += OnAddMediaChanged;
    }

    private void DetachAddMedia(LogPageViewModel vm)
    {
        vm.FocusPickerSearchRequested -= AddPickerView.FocusSearch;
        vm.FocusDayListRequested -= FocusDayListLater;
        vm.PropertyChanged -= OnAddMediaChanged;
    }

    private void FocusDayListLater() => Dispatcher.UIThread.Post(FocusList, DispatcherPriority.Loaded);

    private void OnAddMediaChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(LogPageViewModel.IsAddPickerOpen)) ApplySideWidth();
    }

    /// <summary>Largeur du volet de droite : plus large quand la fenetre d'ajout l'occupe (recherche, natures, rangement, resultats lisibles).</summary>
    private double SideWidth(bool compact) => _vm?.IsAddPickerOpen == true ? (compact ? 340 : 420) : (compact ? 280 : 340);

    private void ApplySideWidth() => Body.ColumnDefinitions[2].Width = new GridLength(SideWidth(Classes.Contains("compact")));

#pragma warning disable CS0618 // IDataObject : API de glisser-deposer d'Avalonia 11
    private static IReadOnlyList<long> MediaIds(DragEventArgs e)
        => e.Data.Get(MediaLibraryScreenView.MediaRowsFormat) is string ids
            ? ids.Split(',', StringSplitOptions.RemoveEmptyEntries).Select(s => long.TryParse(s, out var v) ? v : -1).Where(v => v > 0).ToList()
            : Array.Empty<long>();

    private void OnMediaDragOver(object? sender, DragEventArgs e)
    {
        if (_vm is null || !e.Data.Contains(MediaLibraryScreenView.MediaRowsFormat)) return;
        e.Handled = true;
        var p = e.GetPosition(DayList);
        AutoScroll(p);
        var (container, row, after) = DropTargetAt(p);
        string? refusal = _vm.DropRefusal(row, after);
        e.DragEffects = refusal is null ? DragDropEffects.Copy : DragDropEffects.None;
        if (container is null) { ClearDropMarks(); return; }
        if (refusal is null) ShowDropMark(container, after);
        else ShowDropRefusal(container, refusal);
    }

    private async void OnMediaDrop(object? sender, DragEventArgs e)
    {
        if (_vm is null || !e.Data.Contains(MediaLibraryScreenView.MediaRowsFormat)) return;
        e.Handled = true;
        var (_, row, after) = DropTargetAt(e.GetPosition(DayList));
        ClearDropMarks();
        var ids = MediaIds(e);
        if (ids.Count == 0) return;
        await _vm.DropMediaAsync(ids, row, after);
    }
#pragma warning restore CS0618

    /// <summary>Rangee visee sous le pointeur, moitie haute = avant, moitie basse = apres ; sous la derniere rangee = apres elle.</summary>
    private (ListBoxItem? Container, LogRow? Row, bool After) DropTargetAt(Point p)
    {
        var container = (DayList.InputHitTest(p) as Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true);
        if (container is null)
        {
            if (DayList.ItemCount == 0 || DayList.ContainerFromIndex(DayList.ItemCount - 1) is not ListBoxItem last || last.TranslatePoint(default, DayList) is not { } lastTop
                || p.Y < lastTop.Y + last.Bounds.Height) return (null, null, false);
            return (last, last.DataContext as LogRow, true);
        }
        var top = container.TranslatePoint(default, DayList) ?? default;
        return (container, container.DataContext as LogRow, p.Y > top.Y + container.Bounds.Height / 2);
    }

    private void ShowDropMark(ListBoxItem container, bool after)
    {
        ClearDropRefusal();
        if (_dropMark is { } m && ReferenceEquals(m.Container, container) && m.After == after) return;
        ClearDropMark();
        var brush = this.TryFindResource("Brush.Cue", ActualThemeVariant, out var res) && res is IBrush b ? b : Brushes.DodgerBlue;
        AdornerLayer.SetAdorner(container, new Border
        {
            Height = 2,
            Background = brush,
            VerticalAlignment = after ? VerticalAlignment.Bottom : VerticalAlignment.Top,
            Margin = new Thickness(6, 0),
            IsHitTestVisible = false,
        });
        container.Classes.Add(after ? "dropafter" : "dropbefore");
        _dropMark = (container, after);
    }

    /// <summary>Depot refuse : une etiquette ecrite (phrase, jamais une couleur seule) sur la ligne visee.</summary>
    private void ShowDropRefusal(ListBoxItem container, string reason)
    {
        ClearDropMark();
        if (_dropRefusal is { } r && ReferenceEquals(r.Container, container) && r.Reason == reason) return;
        ClearDropRefusal();
        var warning = this.TryFindResource("Brush.Warning", ActualThemeVariant, out var w) && w is IBrush wb ? wb : Brushes.Orange;
        var surface = this.TryFindResource("Brush.Layer4", ActualThemeVariant, out var s) && s is IBrush sb ? sb : Brushes.Black;
        var text = this.TryFindResource("Brush.Text.Primary", ActualThemeVariant, out var t) && t is IBrush tb ? tb : Brushes.White;
        AdornerLayer.SetAdorner(container, new Border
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
            Child = new TextBlock { Text = "Dépôt refusé : " + reason, Foreground = text, FontSize = 11, TextTrimming = TextTrimming.CharacterEllipsis },
        });
        container.Classes.Add("dropno");
        _dropRefusal = (container, reason);
    }

    private void ClearDropMark()
    {
        if (_dropMark is not { } m) return;
        AdornerLayer.SetAdorner(m.Container, null);
        m.Container.Classes.Remove("dropbefore");
        m.Container.Classes.Remove("dropafter");
        _dropMark = null;
    }

    private void ClearDropRefusal()
    {
        if (_dropRefusal is not { } r) return;
        AdornerLayer.SetAdorner(r.Container, null);
        r.Container.Classes.Remove("dropno");
        _dropRefusal = null;
    }

    private void ClearDropMarks()
    {
        ClearDropMark();
        ClearDropRefusal();
    }

    private void AutoScroll(Point p)
    {
        if (DayList.FindDescendantOfType<ScrollViewer>() is not { } sv) return;
        double height = DayList.Bounds.Height, max = sv.ScrollBarMaximum.Y;
        if (p.Y < EdgeZone && sv.Offset.Y > 0) sv.Offset = sv.Offset.WithY(Math.Max(0, sv.Offset.Y - EdgeStep));
        else if (p.Y > height - EdgeZone && sv.Offset.Y < max) sv.Offset = sv.Offset.WithY(Math.Min(max, sv.Offset.Y + EdgeStep));
    }
}
