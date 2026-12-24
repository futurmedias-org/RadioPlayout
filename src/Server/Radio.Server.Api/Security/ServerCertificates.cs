using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;

namespace Radio.Server.Api.Security;

/// <summary>
/// Certificat TLS de l'API (ADR-0039). Mode « auto » : certificat auto-signe genere au premier demarrage (ECDSA P-256, dix ans,
/// CN = nom d'hote, SAN = nom d'hote + adresses IP unicast de la machine + localhost + 127.0.0.1 + ::1), ecrit en PEM
/// (server.crt / server.key, 0600) dans le dossier TLS et relu tel quel ensuite : l'empreinte ne change que si on le demande
/// (« radio-server tls renew »). Sinon un certificat fourni : PEM + cle, ou PKCS#12. Tout certificat charge depuis un PEM est
/// reimporte en PKCS#12 : sous Windows, Kestrel (SChannel) refuse une cle ephemere.
/// </summary>
public static class ServerCertificates
{
    public const string CertificateFileName = "server.crt";
    public const string KeyFileName = "server.key";
    public const int ValidityYears = 10;

    /// <summary>Empreinte SHA-256 du certificat, octets en hexadecimal majuscule separes par « : » (« AB:CD:… ») : ce que les postes epinglent et ce que le journal ecrit.</summary>
    public static string Fingerprint(X509Certificate certificate) => Format(certificate.GetCertHash(HashAlgorithmName.SHA256));

    public static string Format(byte[] hash)
    {
        var sb = new StringBuilder(hash.Length * 3);
        foreach (var b in hash)
        {
            if (sb.Length > 0) sb.Append(':');
            sb.Append(b.ToString("X2"));
        }
        return sb.ToString();
    }

    public static string CertificatePath(string directory) => Path.Combine(directory, CertificateFileName);
    public static string KeyPath(string directory) => Path.Combine(directory, KeyFileName);

    /// <summary>Le certificat auto-signe du dossier, lu s'il existe (les deux fichiers), genere sinon.</summary>
    public static X509Certificate2 LoadOrCreate(string directory, out bool created)
    {
        string certPath = CertificatePath(directory), keyPath = KeyPath(directory);
        if (File.Exists(certPath) && File.Exists(keyPath))
        {
            created = false;
            return LoadPem(certPath, keyPath);
        }
        created = true;
        return Create(directory);
    }

    /// <summary>Remplace le certificat du dossier par un nouveau (nouvelle cle, nouvelle empreinte) : les postes devront oublier l'ancienne.</summary>
    public static X509Certificate2 Renew(string directory) => Create(directory);

    private static X509Certificate2 Create(string directory)
    {
        Directory.CreateDirectory(directory);
        if (!OperatingSystem.IsWindows()) File.SetUnixFileMode(directory, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
        var (cert, certPem, keyPem) = GenerateSelfSigned(HostName(), LocalUnicastAddresses());
        WriteSecret(KeyPath(directory), keyPem);
        WriteSecret(CertificatePath(directory), certPem);
        return cert;
    }

    /// <summary>
    /// Certificat auto-signe ECDSA P-256 valable <see cref="ValidityYears"/> ans a partir de <paramref name="notBefore"/> (maintenant par defaut,
    /// moins cinq minutes de tolerance d'horloge) ; SAN = <paramref name="hostName"/>, localhost, les <paramref name="addresses"/>, 127.0.0.1 et ::1.
    /// Retourne aussi le certificat et la cle en PEM (PKCS#8) pour les ecrire.
    /// </summary>
    public static (X509Certificate2 Certificate, string CertificatePem, string KeyPem) GenerateSelfSigned(string hostName, IEnumerable<IPAddress> addresses, DateTimeOffset? notBefore = null)
    {
        using var key = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        var request = new CertificateRequest($"CN={hostName}", key, HashAlgorithmName.SHA256);
        var san = new SubjectAlternativeNameBuilder();
        san.AddDnsName(hostName);
        if (!hostName.Equals("localhost", StringComparison.OrdinalIgnoreCase)) san.AddDnsName("localhost");
        var ips = new List<IPAddress> { IPAddress.Loopback, IPAddress.IPv6Loopback };
        foreach (var a in addresses) if (!ips.Contains(a)) ips.Add(a);
        foreach (var ip in ips) san.AddIpAddress(ip);
        request.CertificateExtensions.Add(san.Build());
        request.CertificateExtensions.Add(new X509BasicConstraintsExtension(false, false, 0, true));
        request.CertificateExtensions.Add(new X509KeyUsageExtension(X509KeyUsageFlags.DigitalSignature, true));
        request.CertificateExtensions.Add(new X509EnhancedKeyUsageExtension(new OidCollection { new Oid("1.3.6.1.5.5.7.3.1", "Server Authentication") }, false));
        request.CertificateExtensions.Add(new X509SubjectKeyIdentifierExtension(request.PublicKey, false));
        var start = (notBefore ?? DateTimeOffset.UtcNow).AddMinutes(-5);
        using var ephemeral = request.CreateSelfSigned(start, start.AddYears(ValidityYears));
        return (Reimport(ephemeral), ephemeral.ExportCertificatePem(), key.ExportPkcs8PrivateKeyPem());
    }

    /// <summary>Certificat PEM et sa cle (fichier separe, ou dans le meme fichier quand <paramref name="keyPath"/> est null), reimporte en PKCS#12.</summary>
    public static X509Certificate2 LoadPem(string certPath, string? keyPath)
    {
        using var pem = X509Certificate2.CreateFromPemFile(certPath, keyPath);
        return Reimport(pem);
    }

    /// <summary>Certificat PKCS#12 (.pfx / .p12) avec sa cle.</summary>
    public static X509Certificate2 LoadPfx(string path, string? password) => new(File.ReadAllBytes(path), password, X509KeyStorageFlags.DefaultKeySet);

    /// <summary>Reimport systematique en PKCS#12 : la cle privee rejoint un conteneur que SChannel accepte (Windows) ; sans effet ailleurs.</summary>
    public static X509Certificate2 Reimport(X509Certificate2 certificate) => new(certificate.Export(X509ContentType.Pkcs12), (string?)null, X509KeyStorageFlags.DefaultKeySet);

    /// <summary>Un certificat auto-signe est son propre emetteur.</summary>
    public static bool IsSelfSigned(X509Certificate2 certificate) => string.Equals(certificate.Subject, certificate.Issuer, StringComparison.Ordinal);

    /// <summary>Nom d'hote de la machine (DNS, sinon nom de machine).</summary>
    public static string HostName()
    {
        try { return Dns.GetHostName(); }
        catch (Exception) { return Environment.MachineName; }
    }

    /// <summary>Adresses IP unicast de la machine (IPv4 et IPv6 hors boucle locale et lien local, sans identifiant de zone), toutes interfaces.</summary>
    public static IReadOnlyList<IPAddress> LocalUnicastAddresses()
    {
        var list = new List<IPAddress>();
        try
        {
            foreach (var nic in NetworkInterface.GetAllNetworkInterfaces())
            {
                if (nic.NetworkInterfaceType == NetworkInterfaceType.Loopback) continue;
                foreach (var unicast in nic.GetIPProperties().UnicastAddresses)
                {
                    var address = unicast.Address;
                    if (IPAddress.IsLoopback(address)) continue;
                    if (address.AddressFamily == AddressFamily.InterNetworkV6)
                    {
                        if (address.IsIPv6LinkLocal || address.IsIPv6Multicast) continue;
                        address = new IPAddress(address.GetAddressBytes());
                    }
                    else if (address.AddressFamily != AddressFamily.InterNetwork) continue;
                    if (!list.Contains(address)) list.Add(address);
                }
            }
        }
        catch (Exception) { /* pas d'interfaces lisibles : le certificat porte au moins le nom d'hote et la boucle locale */ }
        return list;
    }

    /// <summary>Ecriture atomique d'un fichier lisible par le seul proprietaire (0600 hors Windows).</summary>
    private static void WriteSecret(string path, string content)
    {
        string tmp = path + ".tmp";
        if (File.Exists(tmp)) File.Delete(tmp);
        var options = new FileStreamOptions { Mode = FileMode.CreateNew, Access = FileAccess.Write, Share = FileShare.None };
        if (!OperatingSystem.IsWindows()) options.UnixCreateMode = UnixFileMode.UserRead | UnixFileMode.UserWrite;
        using (var fs = new FileStream(tmp, options))
        {
            var bytes = Encoding.ASCII.GetBytes(content);
            fs.Write(bytes, 0, bytes.Length);
        }
        File.Move(tmp, path, overwrite: true);
        if (!OperatingSystem.IsWindows()) File.SetUnixFileMode(path, UnixFileMode.UserRead | UnixFileMode.UserWrite);
    }
}

/// <summary>Materiel TLS resolu pour l'API : certificat, empreinte, origine, et le port reellement ecoute une fois Kestrel demarre.</summary>
public sealed class TlsMaterial : IDisposable
{
    public TlsMaterial(X509Certificate2 certificate, string description)
    {
        Certificate = certificate;
        Description = description;
        Fingerprint = ServerCertificates.Fingerprint(certificate);
        SelfSigned = ServerCertificates.IsSelfSigned(certificate);
    }

    public X509Certificate2 Certificate { get; }
    public string Fingerprint { get; }
    public bool SelfSigned { get; }
    /// <summary>« certificat auto-signe genere dans … », « certificat PEM … » : pour le journal.</summary>
    public string Description { get; }
    /// <summary>Port HTTPS effectif (celui demande, ou celui attribue quand 0 est demande dans les tests).</summary>
    public int Port { get; set; }

    /// <summary>
    /// Resout la configuration : « off » (ou vide) = pas de TLS ; « auto » = certificat auto-signe de <paramref name="directory"/> (cree s'il manque) ;
    /// sinon un chemin : .pfx / .p12 avec <paramref name="pfxPassword"/>, ou PEM avec la cle <paramref name="keyPath"/> (ou dans le meme fichier).
    /// </summary>
    public static TlsMaterial? Resolve(string? mode, string? keyPath, string? pfxPassword, string? directory)
    {
        string value = (mode ?? "").Trim();
        if (value.Length == 0 || value.Equals("off", StringComparison.OrdinalIgnoreCase) || value.Equals("false", StringComparison.OrdinalIgnoreCase) || value == "0") return null;
        if (value.Equals("auto", StringComparison.OrdinalIgnoreCase))
        {
            if (string.IsNullOrWhiteSpace(directory)) throw new ArgumentException("TLS auto : dossier du certificat requis (RADIO_TLS_DIR)");
            var cert = ServerCertificates.LoadOrCreate(directory, out bool created);
            return new TlsMaterial(cert, (created ? "certificat auto-signe genere dans " : "certificat auto-signe lu dans ") + Path.GetFullPath(directory));
        }
        if (!File.Exists(value)) throw new FileNotFoundException($"Certificat TLS introuvable : {value}", value);
        string ext = Path.GetExtension(value).ToLowerInvariant();
        if (ext is ".pfx" or ".p12") return new TlsMaterial(ServerCertificates.LoadPfx(value, pfxPassword), "certificat PKCS#12 " + value);
        if (keyPath is not null && !File.Exists(keyPath)) throw new FileNotFoundException($"Cle privee TLS introuvable : {keyPath}", keyPath);
        return new TlsMaterial(ServerCertificates.LoadPem(value, keyPath), "certificat PEM " + value);
    }

    public void Dispose() => Certificate.Dispose();
}

/// <summary>Commandes « radio-server tls fingerprint | renew » : affichent l'empreinte du certificat auto-signe, le generent ou le remplacent.</summary>
public static class TlsCommands
{
    /// <summary>Execute la sous-commande ; 0 = fait, 2 = sous-commande inconnue (l'appelant affiche l'aide).</summary>
    public static int Run(string command, string directory, TextWriter output)
    {
        string certPath = ServerCertificates.CertificatePath(directory), keyPath = ServerCertificates.KeyPath(directory);
        switch (command.ToLowerInvariant())
        {
            case "fingerprint":
            {
                using var cert = ServerCertificates.LoadOrCreate(directory, out bool created);
                if (created) output.WriteLine($"Certificat auto-signe genere dans {Path.GetFullPath(directory)} ({ServerCertificates.CertificateFileName} / {ServerCertificates.KeyFileName})");
                output.WriteLine($"Empreinte SHA-256 : {ServerCertificates.Fingerprint(cert)}");
                output.WriteLine($"Sujet {cert.Subject}, valable jusqu'au {cert.NotAfter:yyyy-MM-dd} ; fichiers {certPath} et {keyPath}");
                output.WriteLine("A communiquer aux studios : le poste enregistre cette empreinte au premier contact et refuse toute autre.");
                return 0;
            }
            case "renew":
            {
                string? previous = null;
                if (File.Exists(certPath))
                {
                    try { using var old = X509Certificate2.CreateFromPem(File.ReadAllText(certPath)); previous = ServerCertificates.Fingerprint(old); }
                    catch (Exception) { previous = null; }
                }
                using var cert = ServerCertificates.Renew(directory);
                output.WriteLine($"Nouveau certificat auto-signe ecrit dans {Path.GetFullPath(directory)}");
                output.WriteLine($"Empreinte SHA-256 : {ServerCertificates.Fingerprint(cert)}" + (previous is null ? "" : $" (ancienne : {previous})"));
                output.WriteLine("Attention : les postes qui avaient enregistre l'ancienne empreinte refuseront la connexion tant qu'ils ne l'auront pas oubliee");
                output.WriteLine("(Parametres > Serveur > Oublier l'empreinte). Redemarrez le serveur (conteneur ou pod) pour qu'il serve le nouveau certificat");
                return 0;
            }
            default:
                return 2;
        }
    }
}
