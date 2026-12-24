using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Shell;

/// <summary>
/// Session expiree, antenne ouverte (ADR-0016 ; docs/ux/poste-avalonia.md) : un bandeau propose « Se reconnecter », l'ecran de connexion s'ouvre dans un volet de cette coquille, sans voile : l'antenne
/// reste visible et utilisable. Ni la session, ni l'audio, ni la page de la fenetre ne changent (<see cref="RootViewModel.Page"/> reste cette coquille) : le jeton neuf arrive sur le client de l'antenne,
/// qui repart de lui-meme (<see cref="Radio.Client.Core.Api.ApiClient.SessionRestored"/>). Le jeton est aussi garde en memoire dans la configuration, d'ou le changement d'antenne le relit
/// (<see cref="ConnectViewModel.PrepareSwitchAsync"/>).
/// <para>
/// Code du telephone redemande (contrat 1.23, ADR-0016 complement du 2026-11-07) : a l'echeance, ou des que le serveur refuse un geste pour cette raison, le meme volet s'ouvre de lui-meme sur le
/// seul champ du code et un bandeau le rappelle. Rien ne s'arrete : l'antenne continue, ce poste regarde ; le serveur refuse les gestes jusqu'au code. Cinq minutes avant, un bandeau previent.
/// </para>
/// </summary>
public sealed partial class ShellViewModel
{
    /// <summary>Le code se prevoit : un bandeau le dit ce temps avant l'echeance.</summary>
    public static readonly TimeSpan CodeWarning = TimeSpan.FromMinutes(5);

    private AppUpdateService? _updates;
    private Func<DateTime> _utcNow = () => DateTime.UtcNow;
    private TimeSpan _sinceCodeCheck;
    private DateTime? _warnedFor;

    /// <summary>Ecran de reconnexion ouvert a cote de l'antenne ; null sinon.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsReconnecting))] private ConnectViewModel? _reconnection;

    public bool IsReconnecting => Reconnection is not null;

    /// <summary>Le serveur a refuse le jeton et ce poste sait rouvrir la session : jamais sur une session valide, jamais en demonstration.</summary>
    public bool ShowSessionExpiredBanner => Main.IsSessionExpired && Session.Reconnect is not null;

    /// <summary>Le code du telephone est attendu (contrat 1.23) ; pose a chaque seconde d'horloge.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowCodeDueBanner))] private bool _isCodeDue;

    /// <summary>Bandeau du code attendu : jamais par-dessus une session expiree (« Se reconnecter » passe d'abord), jamais en demonstration.</summary>
    public bool ShowCodeDueBanner => IsCodeDue && !Main.IsSessionExpired && Session.EnterCode is not null;

    public string CodeDueText => "Code de votre téléphone à saisir : en attendant, ce poste regarde sans rien changer.";

    public string CodeDueDetail => (Session.HoldsAir() ? "L'antenne que ce poste tient continue de jouer. " : "L'antenne continue sur le serveur. ")
        + TotpGuide.ReverifyIntro(Session.CodeMinutes?.Invoke()).Replace(" L'antenne continue pendant que vous le saisissez.", "", StringComparison.Ordinal);

    /// <summary>Branche « Se reconnecter » (la commande vit dans <see cref="MainViewModel"/>) et le code redemande sur le volet de cette coquille.</summary>
    private void BindReconnection(AppUpdateService? updates, IUiClock clock, Func<DateTime>? utcNow)
    {
        _updates = updates;
        if (utcNow is not null) _utcNow = utcNow;
        if (Session.Reconnect is not null) Main.ReconnectHandler = OpenReconnection;
        if (Session.IsCodeDue is null) return;
        clock.Tick += OnCodeTick;
        Session.Own(new Unsubscribe(() => clock.Tick -= OnCodeTick));
    }

    private void OpenReconnection()
    {
        if (Reconnection is not null || Session.Reconnect is not { } create) return;
        Show(create());
    }

    /// <summary>« Saisir le code » du bandeau, ou l'echeance elle-meme : le volet du code, sauf si un autre volet est deja ouvert.</summary>
    [RelayCommand]
    private void EnterCode()
    {
        if (Reconnection is not null || Session.EnterCode is not { } create || Main.IsSessionExpired) return;
        Show(create());
    }

    private void Show(ConnectViewModel screen)
    {
        // Serveur passe a un contrat que ce poste ne parle plus : meme parcours qu'a la connexion, la version attend la sortie du poste (antenne ouverte).
        screen.Updates = _updates;
        screen.Reconnected += () =>
        {
            Close(screen);
            // Ce que l'ecran vient d'ecrire (codes de secours restants compris) survit a sa fermeture.
            Toasts.Show(screen.Status);
            CheckCode();
        };
        screen.ReconnectCancelled += () => Close(screen);
        Reconnection = screen;
    }

    private void Close(ConnectViewModel screen)
    {
        if (ReferenceEquals(Reconnection, screen)) Reconnection = null;
    }

    private void OnCodeTick(TimeSpan delta, DateTime now)
    {
        _sinceCodeCheck += delta;
        if (_sinceCodeCheck < TimeSpan.FromSeconds(1)) return;
        _sinceCodeCheck = TimeSpan.Zero;
        CheckCode();
    }

    /// <summary>Relit l'echeance : bandeau, volet ouvert une fois a l'echeance, rappel cinq minutes avant.</summary>
    internal void CheckCode()
    {
        if (Session.IsCodeDue is not { } isDue) return;
        var now = _utcNow();
        bool due = isDue(now);
        if (due != IsCodeDue)
        {
            IsCodeDue = due;
            OnPropertyChanged(nameof(CodeDueDetail));
            if (due) EnterCode();
        }
        if (!due && Session.CodeDueUtc?.Invoke() is { } at && at - now <= CodeWarning && at > now && _warnedFor != at)
        {
            _warnedFor = at;
            Toasts.Show("Code de votre téléphone dans quelques minutes", Severity.Info, TotpGuide.ReverifyIntro(Session.CodeMinutes?.Invoke()));
        }
    }

    private sealed class Unsubscribe(Action action) : IDisposable
    {
        public void Dispose() => action();
    }
}
