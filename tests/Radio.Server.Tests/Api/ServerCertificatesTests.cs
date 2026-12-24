using System.Net;
using System.Security.Cryptography.X509Certificates;
using FluentAssertions;
using Radio.Server.Api.Security;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Certificat auto-signe de l'API (ADR-0039) : genere dans un dossier vide (fichiers PEM, empreinte au bon format, SAN avec localhost et une IP),
/// relu tel quel au demarrage suivant (meme empreinte), PEM fourni charge avec la meme empreinte, commandes « tls fingerprint » et « tls renew ».
/// </summary>
public sealed class ServerCertificatesTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-tls-" + Guid.NewGuid().ToString("N"));

    public void Dispose()
    {
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private static string FingerprintOfFile(string path)
    {
        using var cert = X509Certificate2.CreateFromPem(File.ReadAllText(path));
        return ServerCertificates.Fingerprint(cert);
    }

    [Fact]
    public void Self_signed_certificate_is_written_once_as_pem_with_a_colon_fingerprint_and_a_useful_san()
    {
        using var first = ServerCertificates.LoadOrCreate(_dir, out bool created);
        created.Should().BeTrue("dossier vide");
        File.Exists(Path.Combine(_dir, "server.crt")).Should().BeTrue();
        File.Exists(Path.Combine(_dir, "server.key")).Should().BeTrue();
        File.ReadAllText(Path.Combine(_dir, "server.crt")).Should().StartWith("-----BEGIN CERTIFICATE-----");
        File.ReadAllText(Path.Combine(_dir, "server.key")).Should().StartWith("-----BEGIN PRIVATE KEY-----", "cle PKCS#8 en PEM");

        string fingerprint = ServerCertificates.Fingerprint(first);
        fingerprint.Should().MatchRegex("^([0-9A-F]{2}:){31}[0-9A-F]{2}$");
        fingerprint.Should().Be(FingerprintOfFile(Path.Combine(_dir, "server.crt")), "l'empreinte du fichier est celle du certificat servi");
        first.HasPrivateKey.Should().BeTrue();
        first.GetECDsaPublicKey().Should().NotBeNull("ECDSA P-256");
        ServerCertificates.IsSelfSigned(first).Should().BeTrue();
        first.Subject.Should().Be("CN=" + ServerCertificates.HostName());
        (first.NotAfter - first.NotBefore).TotalDays.Should().BeGreaterThan(365 * 10 - 5, "dix ans");

        var san = first.Extensions.OfType<X509SubjectAlternativeNameExtension>().Single();
        san.EnumerateDnsNames().Should().Contain("localhost").And.Contain(ServerCertificates.HostName());
        var ips = san.EnumerateIPAddresses().ToList();
        ips.Should().Contain(IPAddress.Loopback).And.Contain(IPAddress.IPv6Loopback);
        foreach (var local in ServerCertificates.LocalUnicastAddresses()) ips.Should().Contain(local, "chaque adresse unicast de la machine est dans le SAN");

        // Second demarrage : rien n'est regenere, meme empreinte.
        using var second = ServerCertificates.LoadOrCreate(_dir, out bool createdAgain);
        createdAgain.Should().BeFalse();
        ServerCertificates.Fingerprint(second).Should().Be(fingerprint);
        second.HasPrivateKey.Should().BeTrue("le PEM relu porte la cle, reimportee en PKCS#12");
    }

    [Fact]
    public void Provided_pem_certificate_and_key_are_loaded_with_the_same_fingerprint_and_pfx_too()
    {
        var (generated, certPem, keyPem) = ServerCertificates.GenerateSelfSigned("studio-a", new[] { IPAddress.Parse("192.168.1.20") });
        using (generated)
        {
            Directory.CreateDirectory(_dir);
            string certPath = Path.Combine(_dir, "fourni.pem"), keyPath = Path.Combine(_dir, "fourni.key");
            File.WriteAllText(certPath, certPem);
            File.WriteAllText(keyPath, keyPem);
            using var loaded = ServerCertificates.LoadPem(certPath, keyPath);
            ServerCertificates.Fingerprint(loaded).Should().Be(ServerCertificates.Fingerprint(generated));
            loaded.HasPrivateKey.Should().BeTrue();
            loaded.Extensions.OfType<X509SubjectAlternativeNameExtension>().Single().EnumerateIPAddresses().Should().Contain(IPAddress.Parse("192.168.1.20"));

            using var material = TlsMaterial.Resolve(certPath, keyPath, null, null)!;
            material.Fingerprint.Should().Be(ServerCertificates.Fingerprint(generated));
            material.SelfSigned.Should().BeTrue();
            material.Description.Should().StartWith("certificat PEM");

            // PKCS#12 protege par mot de passe, construit depuis le PEM (le certificat reimporte n'a pas de cle exportable sous Windows).
            string pfxPath = Path.Combine(_dir, "fourni.pfx");
            using (var fromPem = X509Certificate2.CreateFromPem(certPem, keyPem)) File.WriteAllBytes(pfxPath, fromPem.Export(X509ContentType.Pkcs12, "secret"));
            using var pfx = TlsMaterial.Resolve(pfxPath, null, "secret", null)!;
            pfx.Fingerprint.Should().Be(material.Fingerprint);
            pfx.Certificate.HasPrivateKey.Should().BeTrue();
        }
        TlsMaterial.Resolve("off", null, null, _dir).Should().BeNull();
        TlsMaterial.Resolve(null, null, null, _dir).Should().BeNull();
        var missing = () => TlsMaterial.Resolve(Path.Combine(_dir, "absent.pem"), null, null, null);
        missing.Should().Throw<FileNotFoundException>();
        var noDir = () => TlsMaterial.Resolve("auto", null, null, null);
        noDir.Should().Throw<ArgumentException>().WithMessage("*RADIO_TLS_DIR*");
    }

    [Fact]
    public void Tls_fingerprint_command_generates_then_prints_and_renew_replaces_the_certificate_with_a_warning()
    {
        var output = new StringWriter();
        TlsCommands.Run("fingerprint", _dir, output).Should().Be(0);
        string first = output.ToString();
        first.Should().Contain("Certificat auto-signe genere dans").And.Contain("Empreinte SHA-256 : ");
        string fingerprint = FingerprintOfFile(Path.Combine(_dir, "server.crt"));
        first.Should().Contain(fingerprint);

        output = new StringWriter();
        TlsCommands.Run("fingerprint", _dir, output).Should().Be(0);
        output.ToString().Should().NotContain("genere dans", "deja present").And.Contain(fingerprint);

        output = new StringWriter();
        TlsCommands.Run("renew", _dir, output).Should().Be(0);
        string renewed = FingerprintOfFile(Path.Combine(_dir, "server.crt"));
        renewed.Should().NotBe(fingerprint, "nouvelle cle");
        output.ToString().Should().Contain("Empreinte SHA-256 : " + renewed).And.Contain("(ancienne : " + fingerprint + ")").And.Contain("Attention").And.Contain("Oublier l'empreinte");

        TlsCommands.Run("inconnue", _dir, new StringWriter()).Should().Be(2);
    }
}
