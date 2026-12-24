using System.ComponentModel;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Desktop.Views.Shell;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>
/// Programmation › LOG. Code-behind visuel seulement : largeurs selon la place (rail et volet plus etroits sous 1400 px), la ligne choisie
/// (et l'heure choisie dans le rail) ramenees a l'ecran, double-clic sur un en-tete d'heure = le plier ou le deplier, clic sur un conflit =
/// aller a sa ligne, double-clic sur un element du volet Médiathèque = sa fiche, focus du volet Médiathèque (Ctrl+F, Ctrl+M), aide des conflits amenee sur l'entree visee. Toute decision est dans
/// LogPageViewModel.
/// </summary>
public partial class LogPage : UserControl
{
    private LogPageViewModel? _vm;

    public LogPage()
    {
        InitializeComponent();
        DayList.DoubleTapped += OnDayListDoubleTapped;
        MediaList.DoubleTapped += OnMediaDoubleTapped;
        MediaPane.GotFocus += (_, _) => { if (_vm is not null) _vm.FocusInMedia = true; };
        MediaPane.LostFocus += (_, _) => { if (_vm is not null) _vm.FocusInMedia = false; };
        DayList.AddHandler(PointerPressedEvent, OnDayListPointerPressed, RoutingStrategies.Tunnel, handledEventsToo: true);
        DayList.AddHandler(PointerPressedEvent, OnDayListModifiedPress, RoutingStrategies.Tunnel); // plusieurs lignes
        InitAddMedia();
        // Une ligne d'une heure planifiee se glisse a la souris dans son heure (2026-11-07) ; Ctrl+↑ / ↓ et Monter / Descendre restent. Un ecran pub
        // (son en-tete ou une de ses lignes) part en entier, et un ecran vise compte comme un seul bloc : le trait se pose a son bord ; un refus se dit
        //.
        RowDrag = new ListRowDrag(DayList,
            row => _vm is not null && Unit(row) is { } u && _vm.Log.CanDragRow(u.Entry, u.Header),
            (row, target, after) => DropPosition(row, target, after) >= 0,
            (row, target, after) =>
            {
                if (_vm is null || Unit(row) is not { } u || DropPosition(row, target, after) is not (>= 0 and var position)) return;
                _ = _vm.Log.DropAsync(u.Entry, u.Header, position);
            },
            dragRefusal: row => _vm is not null && Unit(row) is { } u ? _vm.Log.DragRefusal(u.Entry, u.Header) : null,
            dropRefusal: (row, target, after) => _vm is not null && Unit(row) is { } u && Unit(target) is { } t ? _vm.Log.DropRefusal(u.Entry, u.Header, t.Entry, t.Header, after) : null,
            refused: why => _vm?.Log.ShowRefusal(why),
            markAt: (row, target, after) => MarkAt(target, after));
    }

    /// <summary>Glisser une ligne du log pour la deplacer dans son heure.</summary>
    internal ListRowDrag RowDrag { get; }

    /// <summary>Ce qu'une rangee designe : une ligne, ou un ecran par son en-tete (sa premiere ligne).</summary>
    private static (LogEntryViewModel Entry, bool Header)? Unit(object row) => row switch
    {
        LogLineRow l => (l.Entry, false),
        LogScreenRow s => (s.First, true),
        _ => null,
    };

    private int DropPosition(object row, object target, bool after)
        => _vm is not null && Unit(row) is { } u && Unit(target) is { } t ? _vm.Log.DropPositionFor(u.Entry, u.Header, t.Entry, t.Header, after) : -1;

    /// <summary>Rangee qui porte le trait : avant un ecran, son en-tete ; apres lui, sa derniere ligne ; ailleurs, la rangee visee.</summary>
    private (object Item, bool After)? MarkAt(object target, bool after)
    {
        if (_vm is null || Unit(target) is not { } t || _vm.Log.DropEdge(t.Entry, t.Header, after) is not { } edge) return null;
        var (line, edgeAfter) = edge;
        if (!edgeAfter && line.HasScreenHeader && _vm.Rows.OfType<LogScreenRow>().FirstOrDefault(r => ReferenceEquals(r.First, line)) is { } head) return (head, false);
        return _vm.Rows.OfType<LogLineRow>().FirstOrDefault(r => ReferenceEquals(r.Entry, line)) is { } row ? (row, edgeAfter) : null;
    }

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        bool compact = e.NewSize.Width < 1300;
        Classes.Set("compact", compact);
        Body.ColumnDefinitions[0].Width = new GridLength(228);
        Body.ColumnDefinitions[2].Width = new GridLength(SideWidth(compact));
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null)
        {
            _vm.RowsRebuilt -= OnRowsRebuilt;
            _vm.FocusMediaSearchRequested -= FocusMediaSearch;
            _vm.PropertyChanged -= OnPageChanged;
            _vm.Log.PropertyChanged -= OnLogChanged;
            DetachAddMedia(_vm);
        }
        _vm = DataContext as LogPageViewModel;
        if (_vm is null) return;
        _vm.RowsRebuilt += OnRowsRebuilt;
        _vm.FocusMediaSearchRequested += FocusMediaSearch;
        _vm.PropertyChanged += OnPageChanged;
        _vm.Log.PropertyChanged += OnLogChanged;
        AttachAddMedia(_vm);
    }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        // La journee a pu se charger avant que la vue existe (demonstration : chargement immediat) : l'heure choisie vient en haut.
        _revealedHour = null;
        Dispatcher.UIThread.Post(RevealSelection, DispatcherPriority.Loaded);
    }

    /// <summary>Donne le clavier a la liste du jour (arrivee sur l'onglet LOG).</summary>
    public void FocusList()
    {
        if (!DayList.IsEffectivelyVisible) return;
        if (DayList.SelectedItem is { } item) DayList.ContainerFromItem(item)?.Focus(NavigationMethod.Tab);
        if (!DayList.IsKeyboardFocusWithin) DayList.Focus(NavigationMethod.Tab);
    }

    private void OnLogChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(LogEditorViewModel.SelectedHour) or nameof(LogEditorViewModel.SelectedEntry))
            Dispatcher.UIThread.Post(RevealSelection, DispatcherPriority.Background);
    }

    private void OnPageChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(LogPageViewModel.FocusedHelp) && _vm?.FocusedHelp is { } help)
            Dispatcher.UIThread.Post(() => HelpList.ContainerFromItem(help)?.BringIntoView(), DispatcherPriority.Loaded);
    }

    private LogHourViewModel? _revealedHour;

    private void OnRowsRebuilt() => Dispatcher.UIThread.Post(RevealSelection, DispatcherPriority.Loaded);

    /// <summary>
    /// Une autre heure est choisie : son bloc vient en haut de la liste (l'en-tete, puis ses lignes). Dans la meme heure : la ligne choisie
    /// reste a l'ecran. L'heure du rail reste visible aussi.
    /// </summary>
    private void RevealSelection()
    {
        if (_vm is null) return;
        try
        {
            var hour = _vm.Log.SelectedHour;
            if (hour is not null && !ReferenceEquals(hour, _revealedHour) && _vm.Rows.FirstOrDefault(r => r is LogHourRow h && ReferenceEquals(h.Hour, hour)) is { } header)
            {
                _revealedHour = hour;
                int start = _vm.Rows.IndexOf(header);
                int end = start;
                while (end + 1 < _vm.Rows.Count && _vm.Rows[end + 1] is not LogHourRow) end++;
                // Descendre jusqu'a la fin du bloc puis remonter sur son en-tete : il se pose en haut de la liste.
                DayList.ScrollIntoView(Math.Min(_vm.Rows.Count - 1, end + 1));
                DayList.UpdateLayout();
                DayList.ScrollIntoView(start);
                DayList.UpdateLayout();
                if (_vm.SelectedRow is { } selected) DayList.ScrollIntoView(selected);
            }
            else if (_vm.SelectedRow is { } row) DayList.ScrollIntoView(row);
            if (hour is not null) HourRail.ScrollIntoView(hour);
        }
        catch (Exception) { /* liste en cours de regeneration */ }
    }

    private void OnDayListPointerPressed(object? sender, PointerPressedEventArgs e)
    {
        // Clic droit sur une ligne : elle devient la ligne choisie avant le menu (les actions portent sur elle).
        if (_vm is null || !e.GetCurrentPoint(DayList).Properties.IsRightButtonPressed) return;
        if ((e.Source as Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext is LogRow row) _vm.SelectedRow = row;
    }

    private void OnDayListDoubleTapped(object? sender, TappedEventArgs e)
    {
        if (_vm is null || (e.Source as Visual)?.FindAncestorOfType<Button>() is not null) return;
        if ((e.Source as Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext is LogHourRow hour)
        {
            _vm.ToggleHourCommand.Execute(hour);
            e.Handled = true;
        }
    }

    private void OnMediaDoubleTapped(object? sender, TappedEventArgs e)
    {
        // Double-clic sur un element du volet : sa fiche, comme dans la mediatheque ; rien ne s'insere dans l'heure (Entrée le fait).
        if (_vm?.Media is not { } media || (e.Source as Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext is not MediaRowViewModel row) return;
        if (media.OpenRowDetailCommand.CanExecute(row)) media.OpenRowDetailCommand.Execute(row);
        e.Handled = true;
    }

    private void OnConflictPressed(object? sender, PointerPressedEventArgs e)
    {
        if ((e.Source as Visual)?.FindAncestorOfType<Button>() is not null) return;
        if (sender is Control { DataContext: LogConflictViewModel conflict }) _vm?.GoToConflictCommand.Execute(conflict);
    }

    private void FocusMediaSearch() => Dispatcher.UIThread.Post(() =>
    {
        MediaSearch.Focus();
        MediaSearch.SelectAll();
    }, DispatcherPriority.Loaded);

    private void OnHelpScrimPressed(object? sender, PointerPressedEventArgs e) => _vm?.CloseConflictHelpCommand.Execute(null);
}
