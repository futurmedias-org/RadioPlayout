using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Radio.Client.Presentation.Shell;

namespace Radio.Client.Desktop.Views.Shell;

/// <summary>
/// Fenetre principale. Code-behind visuel seulement : le clavier global passe par <see cref="KeyRouter"/> (en premier, par tunnel) ; la
/// fermeture demande confirmation (dans la fenetre, en nommant ce qui serait perdu) quand la Programmation ou les Parametres gardent des
/// modifications non enregistrees, ou que des piges se telechargent (ShellViewModel.ConfirmCloseAsync).
/// </summary>
public partial class MainWindow : Window
{
    private bool _closeConfirmed;

    public MainWindow()
    {
        InitializeComponent();
        AddHandler(KeyDownEvent, OnKeyDownTunnel, RoutingStrategies.Tunnel);
        WindowKeyboard.Follow(this);
        Detached = new DetachedWindows(this);
    }

    /// <summary>Fenetres des ecrans detaches : elles suivent la coquille et se ferment avec cette fenetre.</summary>
    public DetachedWindows Detached { get; }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        Detached.Bind(DataContext as RootViewModel);
    }

    /// <summary>Garde des modifications non enregistrees a la fermeture (les tests la coupent avant de fermer leur fenetre).</summary>
    public bool GuardUnsavedOnClose { get; set; } = true;

    private void OnKeyDownTunnel(object? sender, KeyEventArgs e)
    {
        if (DataContext is RootViewModel { Shell: { } shell }) KeyRouter.Handle(shell, e, FocusManager?.GetFocusedElement());
    }

    protected override void OnClosing(WindowClosingEventArgs e)
    {
        base.OnClosing(e);
        if (e.Cancel || _closeConfirmed || !GuardUnsavedOnClose || DataContext is not RootViewModel { Shell: { } shell }) return;
        // Une heure tapee dans un champ des horloges, pas encore appliquee : elle s'applique d'abord (la confirmation la compte) ; refusee, le poste
        // reste ouvert sur la Programmation et dit pourquoi, au lieu de fermer en la perdant.
        if (shell.ApplyPendingInput() is { } refused)
        {
            e.Cancel = true;
            shell.Navigate("programmation");
            shell.Programming.Clocks.ReportInputRefusal(refused);
            return;
        }
        if (!shell.NeedsCloseConfirmation) return;
        e.Cancel = true;
        _ = ConfirmCloseAsync(shell);
    }

    private async Task ConfirmCloseAsync(ShellViewModel shell)
    {
        // « Continuer l'édition » : l'ecran concerne s'ouvre (la Programmation sur l'onglet qui garde la modification).
        if (!await shell.ConfirmCloseAsync()) return;
        _closeConfirmed = true;
        Close();
    }
}
