using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Threading;
using Radio.Client.Presentation.Programming;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>
/// Programmation › VOICE TRACK. Code-behind visuel seulement : classe « compact » sous 1300 px (raccourcis ecrits sur les boutons masques),
/// la voix choisie ramenee a l'ecran apres chaque lecture, double-clic sur une voix = Enregistrer, focus de la liste a l'arrivee sur l'onglet.
/// Toute decision est dans VoiceTrackPageViewModel.
/// </summary>
public partial class VoiceTrackPage : UserControl
{
    private VoiceTrackPageViewModel? _vm;

    public VoiceTrackPage()
    {
        InitializeComponent();
        VoiceList.DoubleTapped += (_, _) =>
        {
            if (_vm?.SelectedItem is { } item && _vm.RecordCommand.CanExecute(item)) _ = _vm.RecordCommand.ExecuteAsync(item);
        };
    }

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        bool compact = e.NewSize.Width < 1300;
        Classes.Set("compact", compact);
        RecordNextKbd.IsVisible = !compact;
        // Etroit : les totaux passent sous la barre du jour, en entier (sinon coupes entre la periode et le filtre).
        Grid.SetRow(VtTotals, compact ? 1 : 0);
        Grid.SetColumn(VtTotals, compact ? 0 : 2);
        Grid.SetColumnSpan(VtTotals, compact ? 4 : 1);
        VtTotals.Margin = compact ? new Avalonia.Thickness(4, 8, 0, 0) : new Avalonia.Thickness(14, 0, 10, 0);
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) _vm.RowsRebuilt -= OnRowsRebuilt;
        _vm = DataContext as VoiceTrackPageViewModel;
        if (_vm is not null) _vm.RowsRebuilt += OnRowsRebuilt;
    }

    /// <summary>La voix choisie vient a l'ecran avec l'en-tete de son heure (on lit l'heure et l'horloge avant la voix).</summary>
    private void OnRowsRebuilt() => Dispatcher.UIThread.Post(() =>
    {
        if (_vm is null || VoiceList.SelectedItem is not VoiceTrackItemRow item) return;
        int index = _vm.Rows.IndexOf(item);
        for (int i = index - 1; i >= 0; i--)
        {
            if (_vm.Rows[i] is not VoiceTrackHourRow header) continue;
            VoiceList.ScrollIntoView(header);
            break;
        }
        VoiceList.ScrollIntoView(item);
    }, DispatcherPriority.Background);

    /// <summary>Donne le clavier a la liste des voix (arrivee sur l'onglet VOICE TRACK).</summary>
    public void FocusList()
    {
        if (!VoiceList.IsEffectivelyVisible) return;
        if (VoiceList.SelectedItem is { } item) VoiceList.ContainerFromItem(item)?.Focus(NavigationMethod.Tab);
        if (!VoiceList.IsKeyboardFocusWithin) VoiceList.Focus(NavigationMethod.Tab);
    }
}
