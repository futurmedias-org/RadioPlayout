using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.VisualTree;
using Radio.Client.Presentation.Library;

namespace Radio.Client.Desktop.Views.Library;

/// <summary>« Déplacer vers… » : code visuel seulement (focus du filtre, double-clic = valider, ligne choisie gardee a l'ecran).</summary>
public partial class MoveTargetPickerView : UserControl
{
    /// <summary>« Nouveau dossier… » : l'ecran ouvre la saisie du nom (le ViewModel de l'ecran porte cette saisie, pas celui de la liste).</summary>
    public event Action? NewFolderRequested;

    private MoveTargetPickerViewModel? _vm;

    public MoveTargetPickerView()
    {
        InitializeComponent();
        NewFolderButton.Click += (_, _) => NewFolderRequested?.Invoke();
        List.DoubleTapped += OnListDoubleTapped;
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) _vm.PropertyChanged -= OnChanged;
        _vm = DataContext as MoveTargetPickerViewModel;
        if (_vm is not null) _vm.PropertyChanged += OnChanged;
    }

    private void OnChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(MoveTargetPickerViewModel.Selected) && _vm?.Selected is { } row) List.ScrollIntoView(row);
    }

    public void FocusFilter()
    {
        FilterBox.Focus();
        FilterBox.SelectAll();
    }

    private void OnListDoubleTapped(object? sender, TappedEventArgs e)
    {
        if (_vm is null || (e.Source as Avalonia.Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true) is null) return;
        if (_vm.ConfirmCommand.CanExecute(null)) _ = _vm.ConfirmCommand.ExecuteAsync(null);
        e.Handled = true;
    }
}
