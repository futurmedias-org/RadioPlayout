using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Presentation.Antenne;

namespace Radio.Client.Desktop.Views.Antenne;

/// <summary>« Ajouter un élément… » : code visuel seulement (focus de la recherche, un clic sur une ligne l'insere, ligne choisie gardee a l'ecran).</summary>
public partial class PlaylistAddPickerView : UserControl
{
    private PlaylistAddPickerViewModel? _vm;

    public PlaylistAddPickerView()
    {
        InitializeComponent();
        AddResults.Tapped += OnResultTapped;
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) _vm.PropertyChanged -= OnChanged;
        _vm = DataContext as PlaylistAddPickerViewModel;
        if (_vm is null) return;
        _vm.PropertyChanged += OnChanged;
        Dispatcher.UIThread.Post(() => { if (_vm is not null) AddSearchBox.Focus(); }, DispatcherPriority.Loaded);
    }

    private void OnChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(PlaylistAddPickerViewModel.Selected) && _vm?.Selected is { } row) AddResults.ScrollIntoView(row);
    }

    /// <summary>Un clic sur une ligne de resultat l'insere (la ligne devient d'abord la ligne choisie).</summary>
    private void OnResultTapped(object? sender, TappedEventArgs e)
    {
        if (_vm is null || (e.Source as Avalonia.Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true) is not { DataContext: CartPickRow row }) return;
        _vm.PickCommand.Execute(row);
        e.Handled = true;
    }
}
