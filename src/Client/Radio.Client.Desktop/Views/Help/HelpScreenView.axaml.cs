using Avalonia.Controls;
using Avalonia.Threading;
using Radio.Client.Presentation.Help;

namespace Radio.Client.Desktop.Views.Help;

/// <summary>
/// Ecran Aide. Code-behind visuel seulement : classe de taille (« compact » sous 1400 px), focus du champ de recherche (Ctrl+F, et a
/// l'arrivee sur l'ecran : on tape tout de suite ce qu'on cherche). Toute decision est dans HelpScreenViewModel.
/// </summary>
public partial class HelpScreenView : UserControl
{
    private HelpScreenViewModel? _vm;

    public HelpScreenView() => InitializeComponent();

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        bool compact = e.NewSize.Width < 1400;
        Classes.Set("compact", compact);
        Body.ColumnDefinitions[0].Width = new Avalonia.Controls.GridLength(compact ? 220 : 250);
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) _vm.FocusSearchRequested -= FocusSearch;
        _vm = DataContext as HelpScreenViewModel;
        if (_vm is not null) _vm.FocusSearchRequested += FocusSearch;
    }

    protected override void OnAttachedToVisualTree(Avalonia.VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        Dispatcher.UIThread.Post(FocusSearch, DispatcherPriority.Loaded);
    }

    private void FocusSearch()
    {
        if (!IsEffectivelyVisible) return;
        Search.Focus();
        Search.SelectAll();
    }
}
