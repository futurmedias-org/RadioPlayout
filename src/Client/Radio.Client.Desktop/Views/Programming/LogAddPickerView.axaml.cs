using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Presentation.Antenne;
using Radio.Client.Presentation.Programming;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>
/// « Ajouter des éléments » du LOG : code visuel seulement (focus de la recherche, selection multiple transmise, double-clic = inserer, resultat
/// actif garde a l'ecran, lignes glissees vers l'heure).
/// </summary>
public partial class LogAddPickerView : UserControl
{
    private LogAddPickerViewModel? _vm;

    public LogAddPickerView()
    {
        InitializeComponent();
        PickerResults.DoubleTapped += OnResultDoubleTapped;
        PickerResults.SelectionChanged += (_, _) =>
        {
            if (_vm is not null && PickerResults.SelectedItems is { } items) _vm.SetSelectedRows(items.OfType<CartPickRow>());
        };
        RowDrag = new MediaRowsDragSource(PickerResults, item => _vm is not null && item is CartPickRow row ? _vm.RowsToDrag(row).Select(r => r.Id).ToList() : Array.Empty<long>());
    }

    /// <summary>Glisser des resultats vers l'heure.</summary>
    internal MediaRowsDragSource RowDrag { get; }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) { _vm.PropertyChanged -= OnChanged; _vm.FocusSearchRequested -= FocusSearch; }
        _vm = DataContext as LogAddPickerViewModel;
        if (_vm is null) return;
        _vm.PropertyChanged += OnChanged;
        _vm.FocusSearchRequested += FocusSearch;
        FocusSearch();
    }

    /// <summary>Donne le clavier a la recherche (ouverture, Inser alors que la fenetre est ouverte).</summary>
    public void FocusSearch() => Dispatcher.UIThread.Post(() =>
    {
        if (_vm is null) return;
        PickerSearch.Focus();
        PickerSearch.SelectAll();
    }, DispatcherPriority.Loaded);

    private void OnChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(LogAddPickerViewModel.Selected) && _vm?.Selected is { } row) PickerResults.ScrollIntoView(row);
    }

    /// <summary>Double-clic sur une ligne de resultat : elle s'insere apres la ligne choisie du LOG.</summary>
    private void OnResultDoubleTapped(object? sender, TappedEventArgs e)
    {
        if (_vm is null || (e.Source as Avalonia.Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true) is not { DataContext: CartPickRow row }) return;
        _vm.PickCommand.Execute(row);
        e.Handled = true;
    }
}
