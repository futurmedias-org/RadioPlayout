using FluentAssertions;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// « Administration du serveur… » (poste 0.3.4) : les fenetres Stereo Tool (navigateur integre WebView2) et Diffusion ont quitte le poste ;
/// sorties, Stereo Tool, comptes et reglages de la station se reglent dans l'administration web du serveur, ouverte dans le navigateur par
/// defaut a l'adresse de l'API suivie de « admin/ ». Entree de la barre du haut et section Administration des Parametres : actives pour
/// l'administrateur connecte seulement, sinon grisees avec leur raison ; certificat auto-signe annonce une fois.
/// </summary>
[Collection("Test collection for Radio.Client.Tests.VoiceTrackViewModelTests")]
public sealed class ServerAdminLinkTests
{
    private const string Pin = "AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89";

    private sealed class Browser
    {
        public List<Uri> Opened { get; } = new();
        public void Open(Uri address) => Opened.Add(address);
    }

    [Theory]
    [InlineData("https://203.0.113.24:8443", "https://203.0.113.24:8443/admin/")]
    [InlineData("https://203.0.113.24:8443/", "https://203.0.113.24:8443/admin/")]
    [InlineData("http://localhost:8080", "http://localhost:8080/admin/")]
    [InlineData("https://antenne.example.org/radio/", "https://antenne.example.org/radio/admin/")]
    public void Admin_address_is_the_api_address_followed_by_admin(string api, string expected)
        => ServerAdminLink.AdminAddress(new Uri(api)).AbsoluteUri.Should().Be(expected);

    [Fact]
    public void Only_an_administrator_opens_it_and_the_browser_receives_the_admin_address()
    {
        var browser = new Browser();
        var admin = ServerAdminLink.For(new Uri("https://203.0.113.24:8443"), LegacyRoles.Access(UserRole.Admin, null), null, browser.Open);
        admin.CanOpen.Should().BeTrue();
        admin.Hint.Should().BeEmpty();
        admin.ToolTip.Should().Be("Ouvre l'administration du serveur dans le navigateur (sorties, Stereo Tool, comptes, réglages de la station) : https://203.0.113.24:8443/admin/");
        admin.Open().Should().Be((true, "Administration du serveur ouverte dans le navigateur : https://203.0.113.24:8443/admin/"));
        browser.Opened.Should().Equal(new Uri("https://203.0.113.24:8443/admin/"));

        foreach (var role in new[] { UserRole.Programmer, UserRole.Host, UserRole.Observer })
        {
            var other = ServerAdminLink.For(new Uri("https://203.0.113.24:8443"), LegacyRoles.Access(role, null), Pin, browser.Open);
            other.CanOpen.Should().BeFalse(role.ToString());
            other.Hint.Should().Be("Administration du serveur : votre compte n'a rien à y régler.");
            other.ToolTip.Should().Be("Administration du serveur (sorties, Stereo Tool, comptes, réglages de la station) : votre compte n'a rien à y régler.");
            other.Open().Ok.Should().BeFalse();
        }
        var offline = ServerAdminLink.Offline(browser.Open);
        (offline.IsConnected, offline.CanOpen, offline.AddressText).Should().Be((false, false, ""));
        offline.Hint.Should().Be("Administration du serveur : disponible une fois connecté au serveur.");
        offline.Open().Ok.Should().BeFalse();
        browser.Opened.Should().HaveCount(1, "rien n'est ouvert sans administrateur connecte");
    }

    [Fact]
    public void Self_signed_certificate_is_announced_only_over_https_and_a_missing_browser_says_what_to_open()
    {
        var pinned = ServerAdminLink.For(new Uri("https://203.0.113.24:8443"), LegacyRoles.Access(UserRole.Admin, null), Pin, _ => { });
        pinned.IsSelfSigned.Should().BeTrue();
        pinned.CertificateNote.Should().Be("Certificat auto-signé : le navigateur avertit à la première visite ; acceptez-le s'il porte l'empreinte de Paramètres › Serveur.");
        pinned.ToolTip.Should().EndWith("\n" + pinned.CertificateNote);
        ServerAdminLink.For(new Uri("https://radio.example.org"), LegacyRoles.Access(UserRole.Admin, null), null, _ => { }).CertificateNote.Should().BeEmpty("certificat reconnu : rien a dire");
        ServerAdminLink.For(new Uri("http://localhost:8080"), LegacyRoles.Access(UserRole.Admin, null), Pin, _ => { }).IsSelfSigned.Should().BeFalse("en http, pas de certificat");

        var broken = ServerAdminLink.For(new Uri("https://203.0.113.24:8443"), LegacyRoles.Access(UserRole.Admin, null), Pin, _ => throw new System.ComponentModel.Win32Exception("Aucune application associée"));
        broken.Open().Should().Be((false, "Navigateur introuvable (Aucune application associée) : ouvrez https://203.0.113.24:8443/admin/ dans un navigateur."));
    }

}
