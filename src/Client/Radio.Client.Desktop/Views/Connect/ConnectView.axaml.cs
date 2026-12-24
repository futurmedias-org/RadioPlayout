using System.ComponentModel;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Threading;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Connect;

/// <summary>
/// Ecran de connexion. Code-behind visuel : deplacement de la fenetre, onde decorative de la marque (pics synthetiques fixes), et, a chaque etape du second facteur, retour en haut de l'ecran
/// (les instructions se lisent depuis le debut) et curseur dans le champ du code quand il n'y a que lui a remplir. Au premier affichage, il lance la reprise « Rester connecté »
/// (<see cref="ConnectViewModel.StartAsync"/>, une seule fois par ecran ; la logique reste dans le ViewModel), comme ConnectWindow de l'ancien client Windows a son chargement.
/// </summary>
public partial class ConnectView : UserControl
{
    private ConnectViewModel? _vm;

    public ConnectView()
    {
        InitializeComponent();
        TitleBar.PointerPressed += (_, e) =>
        {
            if (e.GetCurrentPoint(this).Properties.IsLeftButtonPressed && TopLevel.GetTopLevel(this) is Window w) w.BeginMoveDrag(e);
        };
        var rng = new Random(42);
        var peaks = new byte[1500];
        double env = 0.5;
        for (int i = 0; i < peaks.Length; i++)
        {
            env = Math.Clamp(env + (rng.NextDouble() - 0.5) * 0.1, 0.15, 1);
            peaks[i] = (byte)(env * (0.6 + 0.4 * rng.NextDouble()) * 255);
        }
        Decor.Peaks = peaks;
        Decor.MsPerColumn = 20;
        Decor.CueInMs = 0;
        Decor.CueOutMs = 30_000;
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) _vm.PropertyChanged -= OnViewModelChanged;
        _vm = DataContext as ConnectViewModel;
        if (_vm is not null) _vm.PropertyChanged += OnViewModelChanged;
        // Reconnexion : le compte est prerempli, seul le mot de passe reste a saisir.
        if (_vm is { IsReconnect: true }) Dispatcher.UIThread.Post(() => PasswordBox.Focus(), DispatcherPriority.Background);
    }

    /// <summary>
    /// Lancement du poste : la session gardee par « Rester connecté » reprend sans mot de passe (et demande le code du telephone s'il est du). Rien ne lancait cette reprise, le
    /// poste relance redemandait le mot de passe et le code. Sans effet sur l'ecran qui revient apres « Se déconnecter », ni sur la reconnexion et le code redemande de l'antenne ouverte.
    /// </summary>
    protected override void OnLoaded(RoutedEventArgs e)
    {
        base.OnLoaded(e);
        if (DataContext is ConnectViewModel vm) _ = vm.StartAsync();
    }

    private void OnViewModelChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName != nameof(ConnectViewModel.Step) || _vm is not { } vm) return;
        Dispatcher.UIThread.Post(() =>
        {
            FormScroll.Offset = default(Vector);
            // Le code seul : a la connexion, et a la reprise au demarrage quand il est du (le volet de l'antenne ouverte ne prend pas le clavier de l'antenne).
            if (vm.Step == ConnectStep.Code || (vm.Step == ConnectStep.SessionCode && !vm.IsReconnect)) CodeBox.Focus();
            else if (vm.Step == ConnectStep.Credentials && vm.IsReconnect) PasswordBox.Focus();
        }, DispatcherPriority.Background);
    }
}
