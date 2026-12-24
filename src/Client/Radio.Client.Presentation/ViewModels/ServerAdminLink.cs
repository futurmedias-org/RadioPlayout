using System.Diagnostics;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Entree « Administration du serveur… » (poste 0.3.4) : les reglages de la station (sorties de diffusion, Stereo Tool, comptes, reglages de
/// la station) vivent dans l'administration web servie par le serveur, a l'adresse de l'API suivie de « admin/ ». Le poste l'ouvre dans le
/// navigateur par defaut (Process.Start avec UseShellExecute) ; il n'embarque plus de navigateur. Proposee au seul administrateur connecte ;
/// sinon desactivee, l'infobulle dit pourquoi. Certificat auto-signe epingle (TOFU, ADR-0039) : le navigateur avertit une fois, l'infobulle
/// et la section des Parametres le disent. Immuable, sans dependance a un framework d'interface : la fenetre d'antenne et les Parametres partagent la meme instance.
/// </summary>
public sealed class ServerAdminLink
{
    /// <summary>Libelle de l'entree (barre du haut, Parametres).</summary>
    public const string Label = "Administration du serveur…";
    /// <summary>Ce qu'on y regle, ecrit dans les infobulles.</summary>
    public const string Scope = "sorties, Stereo Tool, comptes, réglages de la station";

    private readonly Action<Uri> _launch;

    private ServerAdminLink(Uri? address, bool isAdmin, string? pinnedFingerprint, Action<Uri>? launch)
    {
        Address = address;
        IsAdmin = isAdmin;
        PinnedFingerprint = address?.Scheme == Uri.UriSchemeHttps && !string.IsNullOrWhiteSpace(pinnedFingerprint) ? pinnedFingerprint.Trim() : null;
        _launch = launch ?? OpenInBrowser;
    }

    /// <summary>Poste non relie a un serveur (ecran de connexion, demonstration) : entree desactivee.</summary>
    public static ServerAdminLink Offline(Action<Uri>? launch = null) => new(null, false, null, launch);

    /// <param name="apiBase">Adresse de l'API du serveur connecte (celle du client HTTP).</param>
    /// <param name="access">Droits du compte connecte : l'entree s'active s'il a de quoi faire dans l'administration.</param>
    /// <param name="pinnedFingerprint">Empreinte SHA-256 epinglee pour cet hote et ce port (certificat auto-signe) ; null si le certificat est reconnu ou en http.</param>
    /// <param name="launch">Ouverture de l'adresse (tests) ; par defaut le navigateur du poste.</param>
    public static ServerAdminLink For(Uri apiBase, AccountAccess access, string? pinnedFingerprint, Action<Uri>? launch = null)
        => new(AdminAddress(apiBase), Perm.OpensAdministration(access), pinnedFingerprint, launch);

    /// <summary>Adresse de l'administration : l'adresse de l'API suivie de « admin/ » (« https://serveur:8443/admin/ »).</summary>
    public static Uri AdminAddress(Uri apiBase)
    {
        var root = apiBase.AbsoluteUri.EndsWith('/') ? apiBase : new Uri(apiBase.AbsoluteUri + "/");
        return new Uri(root, "admin/");
    }

    /// <summary>Ouvre l'adresse dans le navigateur par defaut du poste.</summary>
    public static void OpenInBrowser(Uri address) => Process.Start(new ProcessStartInfo(address.AbsoluteUri) { UseShellExecute = true });

    /// <summary>Adresse de l'administration du serveur connecte ; null hors connexion.</summary>
    public Uri? Address { get; }
    public bool IsConnected => Address is not null;
    public bool IsAdmin { get; }
    /// <summary>L'entree est active : poste connecte, avec un compte qui a de quoi faire dans l'administration.</summary>
    public bool CanOpen => IsConnected && IsAdmin;
    /// <summary>Empreinte epinglee du certificat auto-signe (https seulement) ; null sinon.</summary>
    public string? PinnedFingerprint { get; }
    public bool IsSelfSigned => PinnedFingerprint is not null;
    public string AddressText => Address?.AbsoluteUri ?? "";

    /// <summary>Pourquoi l'entree est desactivee (vide quand elle est active).</summary>
    public string Hint => CanOpen ? ""
        : IsConnected ? "Administration du serveur : votre compte n'a rien à y régler."
        : "Administration du serveur : disponible une fois connecté au serveur.";

    /// <summary>Le certificat auto-signe, en une phrase (vide si le certificat est reconnu ou hors connexion).</summary>
    public string CertificateNote => IsSelfSigned
        ? "Certificat auto-signé : le navigateur avertit à la première visite ; acceptez-le s'il porte l'empreinte de Paramètres › Serveur."
        : "";

    /// <summary>Infobulle de l'entree, active ou non.</summary>
    public string ToolTip => CanOpen
        ? $"Ouvre l'administration du serveur dans le navigateur ({Scope}) : {AddressText}" + (IsSelfSigned ? "\n" + CertificateNote : "")
        : IsConnected ? $"Administration du serveur ({Scope}) : votre compte n'a rien à y régler."
        : $"Administration du serveur ({Scope}) : disponible une fois connecté au serveur.";

    /// <summary>Ouvre l'administration dans le navigateur ; la phrase a ecrire (reussite, ou ce qu'il faut faire) et si c'est une erreur.</summary>
    public (bool Ok, string Message) Open()
    {
        if (!CanOpen || Address is null) return (false, Hint);
        try
        {
            _launch(Address);
            return (true, $"Administration du serveur ouverte dans le navigateur : {AddressText}");
        }
        catch (Exception ex)
        {
            return (false, $"Navigateur introuvable ({ex.Message}) : ouvrez {AddressText} dans un navigateur.");
        }
    }
}
