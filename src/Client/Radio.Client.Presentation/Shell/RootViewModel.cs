using CommunityToolkit.Mvvm.ComponentModel;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Shell;

/// <summary>
/// Racine de la fenetre du nouveau poste : l'ecran de connexion (<see cref="ConnectViewModel"/>, le meme que l'ancien client Windows), puis la
/// coquille d'antenne (<see cref="ShellViewModel"/>) une fois une antenne ouverte — par le serveur, ou en demonstration. La construction
/// d'une antenne (audio, liaison, magasins) est donnee par la racine de composition du client.
/// </summary>
public sealed partial class RootViewModel : ObservableObject
{
    private readonly Func<Task<ShellViewModel>> _openDemo;
    private readonly Func<ConnectionResult, Task<ShellViewModel>> _openLive;

    public RootViewModel(ConnectViewModel connect, Func<Task<ShellViewModel>> openDemo, Func<ConnectionResult, Task<ShellViewModel>> openLive)
    {
        Connect = connect;
        _openDemo = openDemo;
        _openLive = openLive;
        _page = connect;
        connect.DemoRequested += () => _ = OpenDemoAsync();
        connect.Connected += r => _ = OpenLiveAsync(r);
    }

    public ConnectViewModel Connect { get; }

    /// <summary>Ce que montre la fenetre : l'ecran de connexion ou la coquille.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Shell), nameof(IsConnecting))] private object _page;

    public ShellViewModel? Shell => Page as ShellViewModel;
    public bool IsConnecting => Page is ConnectViewModel;

    /// <summary>Ouvre l'antenne de demonstration (bouton « Mode démonstration », --demo).</summary>
    public async Task OpenDemoAsync()
    {
        try { Page = await _openDemo(); }
        catch (Exception ex) { Connect.Status = "Démonstration impossible : " + ex.Message; Connect.HasError = true; }
    }

    private async Task OpenLiveAsync(ConnectionResult result)
    {
        try { Page = await _openLive(result); }
        catch (Exception ex)
        {
            Connect.Status = "Impossible d'ouvrir l'antenne : " + ex.Message;
            Connect.HasError = true;
            Page = Connect; // apres un changement d'antenne, l'ancienne session n'existe plus
        }
    }

    /// <summary>Temps laisse au fondu local apres avoir rendu l'antenne au serveur, avant de liberer le moteur (reglable pour les tests).</summary>
    public TimeSpan AirReleaseFade { get; set; } = TimeSpan.FromSeconds(2);

    /// <summary>
    /// Changer d'antenne sans repasser par l'ecran de connexion. La nouvelle session se prepare d'abord : si le serveur refuse, l'antenne ouverte n'a pas bouge et le refus est rendu.
    /// Ensuite seulement l'ancienne se ferme (carts arretes, antenne rendue au serveur si ce poste la tient, ressources liberees) et la nouvelle s'ouvre. Rend le refus, ou null.
    /// </summary>
    public async Task<string?> SwitchAsync(StationSummaryDto station, bool studioLocal)
    {
        if (Shell is not { } current) return "Aucune antenne ouverte sur ce poste.";
        ConnectionResult target;
        try { target = await Connect.PrepareSwitchAsync(station, studioLocal); }
        catch (Exception ex) { return ex.Message; }
        await CloseSessionAsync(current.Session);
        await OpenLiveAsync(target);
        return null;
    }

    /// <summary>
    /// « Se déconnecter » (contrat 1.23, ADR-0016 complement du 2026-11-07), confirme par l'operateur : les carts s'arretent, l'antenne tenue en studio local est rendue au serveur (qui la
    /// reprend a l'heure courante), la session se termine sur le serveur pendant que son client est encore la, puis tout se libere et l'ecran de connexion revient, sans rien de garde. En
    /// telecommande, le serveur continue l'antenne : rien ne s'entend.
    /// </summary>
    public async Task LogoutAsync()
    {
        if (Shell is not { } current) return;
        var session = current.Session;
        bool heldAir = session.HoldsAir();
        await CloseSessionAsync(session, beforeDispose: session.EndServerSession);
        Connect.SignedOut(heldAir
            ? "Déconnecté : le serveur a repris l'antenne et la continue. Entrez votre mot de passe pour rouvrir une session."
            : "Déconnecté : le serveur continue l'antenne. Entrez votre mot de passe pour rouvrir une session.");
        Page = Connect;
    }

    private async Task CloseSessionAsync(StationSession session, Func<Task>? beforeDispose = null)
    {
        try { session.Cartwall.StopAllCommand.Execute(null); } catch (Exception) { }
        if (session.HoldsAir() && session.ReleaseAir is { } release)
        {
            try { await release(); } catch (Exception) { }
            await Task.Delay(AirReleaseFade);
        }
        if (beforeDispose is not null) { try { await beforeDispose(); } catch (Exception) { } }
        await session.DisposeAsync();
    }
}
