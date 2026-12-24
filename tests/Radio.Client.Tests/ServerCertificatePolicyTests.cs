using System.IO;
using System.Net.Http;
using System.Net.Security;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Certificats auto-signes jetables pour les tests de la politique (aucune cle privee necessaire cote poste).</summary>
internal static class TestCertificates
{
    public static X509Certificate2 Create(string commonName)
    {
        using var key = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        var request = new CertificateRequest($"CN={commonName}", key, HashAlgorithmName.SHA256);
        using var cert = request.CreateSelfSigned(DateTimeOffset.UtcNow.AddMinutes(-1), DateTimeOffset.UtcNow.AddYears(1));
        return new X509Certificate2(cert.Export(X509ContentType.Cert));
    }
}

/// <summary>
/// Politique de certificat du poste (TOFU, ADR-0039) : premier contact accepte et enregistre, contact suivant identique accepte, empreinte
/// differente refusee avec le message exact, chaine valide acceptee sans epingler, empreinte annoncee par /api/health exigee, cablage du
/// gestionnaire HTTP et du rappel WebSocket.
/// </summary>
public class ServerCertificatePolicyTests
{
    private static readonly DateTime Now = new(2026, 9, 25, 9, 30, 0, DateTimeKind.Utc);

    private static (ServerCertificatePolicy Policy, ClientConfig Config, List<string> Notices, Func<int> Persisted) Create()
    {
        var config = new ClientConfig { StoragePath = Path.Combine(Path.GetTempPath(), "radio-tls-policy", Guid.NewGuid().ToString("N"), "client.json") };
        int persisted = 0;
        var policy = new ServerCertificatePolicy(config, () => persisted++, () => Now);
        var notices = new List<string>();
        policy.Notice += notices.Add;
        return (policy, config, notices, () => persisted);
    }

    [Fact]
    public void First_contact_is_recorded_same_certificate_accepted_and_a_changed_one_refused_with_the_exact_message()
    {
        var (policy, config, notices, persisted) = Create();
        using var a = TestCertificates.Create("serveur");
        using var b = TestCertificates.Create("serveur");
        string fpA = ServerCertificatePolicy.Fingerprint(a), fpB = ServerCertificatePolicy.Fingerprint(b);
        fpA.Should().MatchRegex("^([0-9A-F]{2}:){31}[0-9A-F]{2}$");

        policy.Validate("Serveur", 8443, a, null, SslPolicyErrors.RemoteCertificateChainErrors).Should().BeTrue("premier contact");
        var pinned = config.TrustedServers.Should().ContainSingle().Subject;
        pinned.Host.Should().Be("serveur", "hote en minuscules");
        pinned.Port.Should().Be(8443);
        pinned.FingerprintSha256.Should().Be(fpA);
        pinned.FirstSeenUtc.Should().Be(Now);
        persisted().Should().Be(1, "ecrit dans client.json tout de suite");
        notices.Should().ContainSingle().Which.Should().Be($"Nouveau serveur : empreinte {fpA} enregistrée pour Serveur:8443.");
        policy.PresentedFingerprint("serveur", 8443).Should().Be(fpA);

        policy.Validate("serveur", 8443, a, null, SslPolicyErrors.RemoteCertificateChainErrors | SslPolicyErrors.RemoteCertificateNameMismatch).Should().BeTrue("meme empreinte, quelles que soient les erreurs de chaine");
        persisted().Should().Be(1);
        notices.Should().HaveCount(1, "pas de nouvel avis");
        policy.LastRefusal("serveur", 8443).Should().BeNull();

        policy.Validate("serveur", 8443, b, null, SslPolicyErrors.RemoteCertificateChainErrors).Should().BeFalse("certificat change");
        string expected = $"Le certificat du serveur a changé (empreinte SHA-256 reçue {fpB}, attendue {fpA}). Si le serveur a été réinstallé ou son certificat renouvelé, oubliez l'empreinte dans Paramètres › Serveur.";
        policy.LastRefusal("SERVEUR", 8443).Should().Be(expected);
        policy.LastRefusalMessage.Should().Be(expected);
        config.TrustedServers.Single().FingerprintSha256.Should().Be(fpA, "un refus n'ecrase jamais l'empreinte");
        persisted().Should().Be(1);

        // Le meme serveur sur un autre port est un autre premier contact ; le bon certificat efface le refus.
        policy.Validate("serveur", 8444, b, null, SslPolicyErrors.RemoteCertificateChainErrors).Should().BeTrue();
        config.TrustedServers.Should().HaveCount(2);
        policy.Validate("serveur", 8443, a, null, SslPolicyErrors.RemoteCertificateChainErrors).Should().BeTrue();
        policy.LastRefusal("serveur", 8443).Should().BeNull();
        policy.LastRefusalMessage.Should().BeNull();

        // « Oublier l'empreinte » : le certificat change devient un premier contact.
        config.ForgetTrustedServer("serveur", 8443).Should().BeTrue();
        policy.Validate("serveur", 8443, b, null, SslPolicyErrors.RemoteCertificateChainErrors).Should().BeTrue();
        config.FindTrustedServer("serveur", 8443)!.FingerprintSha256.Should().Be(fpB);
    }

    [Fact]
    public void A_valid_chain_is_accepted_without_pinning_and_a_missing_certificate_is_refused()
    {
        var (policy, config, notices, persisted) = Create();
        using var a = TestCertificates.Create("autorite");
        policy.Validate("radio.example.org", 443, a, null, SslPolicyErrors.None).Should().BeTrue();
        config.TrustedServers.Should().BeEmpty("une autorite publique n'a pas besoin d'epingle");
        persisted().Should().Be(0);
        notices.Should().BeEmpty();

        policy.Validate("serveur", 8443, null, null, SslPolicyErrors.RemoteCertificateNotAvailable).Should().BeFalse();
        policy.LastRefusal("serveur", 8443).Should().Be("Le serveur serveur:8443 n'a présenté aucun certificat : connexion refusée.");
    }

    [Fact]
    public void The_fingerprint_announced_by_health_must_be_the_one_presented()
    {
        var (policy, config, _, _) = Create();
        using var a = TestCertificates.Create("serveur");
        using var b = TestCertificates.Create("intrus");
        string fpA = ServerCertificatePolicy.Fingerprint(a), fpB = ServerCertificatePolicy.Fingerprint(b);

        policy.Expect("serveur", 8443, fpA);
        policy.Validate("serveur", 8443, b, null, SslPolicyErrors.RemoteCertificateChainErrors).Should().BeFalse("ce n'est pas le certificat annonce");
        policy.LastRefusal("serveur", 8443).Should().Be($"Le certificat présenté par serveur:8443 (empreinte SHA-256 {fpB}) n'est pas celui que le serveur annonce ({fpA}) : connexion refusée.");
        config.TrustedServers.Should().BeEmpty("rien n'est epingle sur un refus");

        // L'annonce a ete consommee : sans nouvelle annonce, la regle TOFU ordinaire reprend (premier contact).
        policy.Validate("serveur", 8443, b, null, SslPolicyErrors.RemoteCertificateChainErrors).Should().BeTrue();
        config.ForgetTrustedServer("serveur", 8443);

        policy.Expect("serveur", 8443, fpA.ToLowerInvariant().Replace(":", ""));
        policy.Validate("serveur", 8443, a, null, SslPolicyErrors.RemoteCertificateChainErrors).Should().BeTrue("annonce normalisee, meme empreinte");
        config.FindTrustedServer("serveur", 8443)!.FingerprintSha256.Should().Be(fpA);
    }

    [Fact]
    public void Http_handler_and_websocket_callback_are_wired_to_the_policy()
    {
        var (policy, config, _, _) = Create();
        using var a = TestCertificates.Create("serveur");
        using var handler = policy.CreateHandler();
        var inner = handler.Should().BeAssignableTo<DelegatingHandler>().Subject.InnerHandler.Should().BeOfType<HttpClientHandler>().Subject;
        inner.ServerCertificateCustomValidationCallback.Should().NotBeNull();
        using var request = new HttpRequestMessage(HttpMethod.Get, "https://serveur:8443/api/version");
        inner.ServerCertificateCustomValidationCallback!(request, a, null, SslPolicyErrors.RemoteCertificateChainErrors).Should().BeTrue();
        config.FindTrustedServer("serveur", 8443).Should().NotBeNull("le rappel HTTP passe par la politique");

        var callback = policy.CallbackFor("serveur", 8443);
        callback(new object(), a, null, SslPolicyErrors.RemoteCertificateChainErrors).Should().BeTrue();
        using var other = TestCertificates.Create("autre");
        callback(new object(), other, null, SslPolicyErrors.RemoteCertificateChainErrors).Should().BeFalse();
        policy.LastRefusal("serveur", 8443).Should().StartWith("Le certificat du serveur a changé");
    }
}
