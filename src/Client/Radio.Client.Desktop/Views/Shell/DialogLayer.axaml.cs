using System.ComponentModel;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Input;
using Avalonia.Threading;
using Radio.Client.Presentation.Shell;

namespace Radio.Client.Desktop.Views.Shell;

/// <summary>
/// Dialogue du poste. Regle T7 : focus sur le choix sur quand l'action detruit quelque chose, sur le verbe sinon. Avec une fenetre detachee, le
/// dialogue s'affiche des deux cotes et le focus va a la fenetre ou se trouve l'exploitant, puis la suit : Entree ne clique jamais ce qui est sous le voile.
/// </summary>
public partial class DialogLayer : UserControl
{
    private DialogHostViewModel? _vm;
    private Window? _window;

    public DialogLayer() => InitializeComponent();

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) _vm.PropertyChanged -= OnDialogsChanged;
        _vm = DataContext as DialogHostViewModel;
        if (_vm is not null) _vm.PropertyChanged += OnDialogsChanged;
    }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        _window = TopLevel.GetTopLevel(this) as Window;
        if (_window is not null) _window.Activated += OnWindowActivated;
    }

    protected override void OnDetachedFromVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnDetachedFromVisualTree(e);
        if (_window is not null) _window.Activated -= OnWindowActivated;
        _window = null;
    }

    private void OnDialogsChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName != nameof(DialogHostViewModel.Current) || _vm?.Current is null || OtherWindowHasTheUser()) return;
        FocusChoice();
    }

    private void OnWindowActivated(object? sender, EventArgs e)
    {
        if (_vm?.Current is not null) FocusChoice();
    }

    /// <summary>Une autre fenetre du poste est active : c'est elle qui prend le focus du dialogue (le focus clavier n'a qu'une place).</summary>
    private bool OtherWindowHasTheUser()
    {
        if (_window is not { IsActive: false } || Application.Current?.ApplicationLifetime is not IClassicDesktopStyleApplicationLifetime desktop) return false;
        return desktop.Windows.Any(w => !ReferenceEquals(w, _window) && w.IsActive);
    }

    private void FocusChoice() => Dispatcher.UIThread.Post(() =>
    {
        if (_vm?.Current is { } d) (d.IsDestructive ? SafeButton : VerbButton).Focus(NavigationMethod.Tab);
    }, DispatcherPriority.Loaded);
}
