using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Presentation.Antenne;

namespace Radio.Client.Desktop.Views.Antenne;

/// <summary>Choisir le son d'une case : code visuel seulement (focus de la recherche, double-clic = placer, ligne choisie gardee a l'ecran).</summary>
public partial class CartPickerView : UserControl
{
    private CartPickerViewModel? _vm;

    /// <summary>« Médiathèque… » : l'ecran ferme le choix et ouvre la mediatheque.</summary>
    public event EventHandler<RoutedEventArgs>? OpenLibraryRequested;

    public CartPickerView()
    {
        InitializeComponent();
        OpenLibraryButton.Click += (_, e) => OpenLibraryRequested?.Invoke(this, e);
        List.DoubleTapped += OnListDoubleTapped;
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) _vm.PropertyChanged -= OnChanged;
        _vm = DataContext as CartPickerViewModel;
        if (_vm is null) return;
        _vm.PropertyChanged += OnChanged;
        Dispatcher.UIThread.Post(() => { if (_vm is not null) SearchBox.Focus(); }, DispatcherPriority.Loaded);
    }

    private void OnChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(CartPickerViewModel.Selected) && _vm?.Selected is { } row) List.ScrollIntoView(row);
    }

    private void OnListDoubleTapped(object? sender, TappedEventArgs e)
    {
        if (_vm is null || (e.Source as Avalonia.Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true) is null) return;
        if (_vm.ConfirmCommand.CanExecute(null)) _ = _vm.ConfirmCommand.ExecuteAsync(null);
        e.Handled = true;
    }
}
