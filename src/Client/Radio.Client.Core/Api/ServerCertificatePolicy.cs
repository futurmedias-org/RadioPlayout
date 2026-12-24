using System.Net.Security;
using System.Security.Authentication;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;

namespace Radio.Client.Core.Api;

/// <summary>Le certificat du serveur a ete refuse par la politique du poste : le message est celui a montrer a l'operateur, tel quel.</summary>
public sealed class CertificateRejectedException : HttpRequestException
{
    public CertificateRejectedException(string message, Exception? inner = null) : base(message, inner) { }
}

/// <summary>
/// Politique de certificat du poste (ADR-0039), partagee par le client API, le WebSocket et le flux de mise a jour Velopack. Regle
/// « confiance au premier contact » (TOFU, comme SSH) : chaine valide (autorite publique) acceptee ; sinon empreinte SHA-256 egale a celle
/// epinglee pour hote:port acceptee ; sinon aucune empreinte connue pour hote:port : acceptee et enregistree dans client.json
/// (<see cref="ClientConfig.TrustedServers"/>) ; sinon (empreinte connue differente) refus ecrit, a lever par « Oublier l'empreinte ».
/// Une empreinte annoncee par /api/health (<see cref="Expect"/>) est exigee au contact suivant : c'est ce qui borne la bascule http vers https.
/// </summary>
public sealed class ServerCertificatePolicy
{
    private readonly ClientConfig _config;
    private readonly Action _persist;
    private readonly Func<DateTime> _nowUtc;
    private readonly object _gate = new();
    private readonly Dictionary<string, string> _announced = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, string> _refusals = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, string> _presented = new(StringComparer.OrdinalIgnoreCase);

    /// <param name="config">Configuration du poste : les empreintes y vivent.</param>
    /// <param name="persist">Ecriture de la configuration apres un premier contact (config.Save() par defaut ; les echecs sont avales : l'empreinte reste en memoire).</param>
    /// <param name="nowUtc">Horloge (date du premier contact).</param>
    public ServerCertificatePolicy(ClientConfig config, Action? persist = null, Func<DateTime>? nowUtc = null)
    {
        _config = config;
        _persist = persist ?? (() => config.Save());
        _nowUtc = nowUtc ?? (() => DateTime.UtcNow);
    }

    /// <summary>« Nouveau serveur : empreinte … enregistrée » (premier contact) ; leve depuis le thread de la poignee de main TLS.</summary>
    public event Action<string>? Notice;

    /// <summary>Dernier message de refus, tous serveurs confondus (null si le dernier contact a ete accepte).</summary>
    public string? LastRefusalMessage { get; private set; }

    /// <summary>Empreinte SHA-256 d'un certificat, « AB:CD:… ».</summary>
    public static string Fingerprint(X509Certificate certificate)
    {
        var hash = certificate.GetCertHash(HashAlgorithmName.SHA256);
        var sb = new StringBuilder(hash.Length * 3);
        foreach (var b in hash)
        {
            if (sb.Length > 0) sb.Append(':');
            sb.Append(b.ToString("X2"));
        }
        return sb.ToString();
    }

    /// <summary>Exige que le prochain certificat presente par hote:port ait cette empreinte (annoncee par /api/health) ; consommee au contact suivant.</summary>
    public void Expect(string host, int port, string fingerprint)
    {
        lock (_gate) _announced[Key(host, port)] = ClientConfig.NormalizeFingerprint(fingerprint);
    }

    /// <summary>Message du dernier refus pour ce serveur, null s'il a ete accepte.</summary>
    public string? LastRefusal(string host, int port)
    {
        lock (_gate) return _refusals.GetValueOrDefault(Key(host, port));
    }

    /// <summary>Derniere empreinte presentee par ce serveur (acceptee ou non) ; null s'il n'y a pas eu de poignee de main.</summary>
    public string? PresentedFingerprint(string host, int port)
    {
        lock (_gate) return _presented.GetValueOrDefault(Key(host, port));
    }

    /// <summary>Applique la regle TOFU au certificat presente par hote:port. Vrai = connexion acceptee.</summary>
    public bool Validate(string host, int port, X509Certificate? certificate, X509Chain? chain, SslPolicyErrors errors)
    {
        if (errors == SslPolicyErrors.None) return Accept(host, port, certificate);
        if (certificate is null) return Refuse(host, port, $"Le serveur {host}:{port} n'a présenté aucun certificat : connexion refusée.");
        string fingerprint = Fingerprint(certificate);
        string key = Key(host, port);
        string? notice = null;
        bool accepted;
        lock (_gate)
        {
            _presented[key] = fingerprint;
            if (_announced.Remove(key, out var announced) && !string.Equals(announced, fingerprint, StringComparison.OrdinalIgnoreCase))
                return RefuseLocked(key, $"Le certificat présenté par {host}:{port} (empreinte SHA-256 {fingerprint}) n'est pas celui que le serveur annonce ({announced}) : connexion refusée.");
            var pinned = _config.FindTrustedServer(host, port);
            if (pinned is null)
            {
                _config.Trust(host, port, fingerprint, _nowUtc());
                try { _persist(); } catch (Exception) { /* l'empreinte reste en memoire pour la session */ }
                notice = $"Nouveau serveur : empreinte {fingerprint} enregistrée pour {host}:{port}.";
                accepted = true;
            }
            else if (string.Equals(pinned.FingerprintSha256, fingerprint, StringComparison.OrdinalIgnoreCase)) accepted = true;
            else
                return RefuseLocked(key, $"Le certificat du serveur a changé (empreinte SHA-256 reçue {fingerprint}, attendue {pinned.FingerprintSha256}). Si le serveur a été réinstallé ou son certificat renouvelé, oubliez l'empreinte dans Paramètres › Serveur.");
            _refusals.Remove(key);
            LastRefusalMessage = null;
        }
        if (notice is not null) Notice?.Invoke(notice);
        return accepted;
    }

    private bool Accept(string host, int port, X509Certificate? certificate)
    {
        lock (_gate)
        {
            string key = Key(host, port);
            _announced.Remove(key);
            _refusals.Remove(key);
            if (certificate is not null) _presented[key] = Fingerprint(certificate);
            LastRefusalMessage = null;
        }
        return true;
    }

    private bool Refuse(string host, int port, string message)
    {
        lock (_gate) return RefuseLocked(Key(host, port), message);
    }

    private bool RefuseLocked(string key, string message)
    {
        _refusals[key] = message;
        LastRefusalMessage = message;
        return false;
    }

    private static string Key(string host, int port) => $"{host.Trim().TrimStart('[').TrimEnd(']').ToLowerInvariant()}:{port}";

    /// <summary>Gestionnaire HTTP pour un <see cref="ApiClient"/> (ou le telechargeur Velopack) : validation par cette politique, refus traduit en <see cref="CertificateRejectedException"/>.</summary>
    public HttpMessageHandler CreateHandler()
    {
        var inner = new HttpClientHandler
        {
            // Reponses JSON compressees par le serveur (journee du log, grille, mediatheque) ou par l'Ingress : Accept-Encoding gzip / br.
            AutomaticDecompression = System.Net.DecompressionMethods.All,
            ServerCertificateCustomValidationCallback = (request, certificate, chain, errors) =>
            {
                var uri = request.RequestUri ?? throw new InvalidOperationException("Requete sans adresse");
                return Validate(uri.Host, uri.Port, certificate, chain, errors);
            },
        };
        return new RejectionHandler(this, inner);
    }

    /// <summary>Rappel de validation pour un <see cref="System.Net.WebSockets.ClientWebSocket"/> vers hote:port (wss://).</summary>
    public RemoteCertificateValidationCallback CallbackFor(string host, int port) => (_, certificate, chain, errors) => Validate(host, port, certificate, chain, errors);

    /// <summary>Un refus de certificat sort de HttpClient en HttpRequestException sur AuthenticationException, sans le pourquoi : on le remplace par le message de la politique.</summary>
    private sealed class RejectionHandler : DelegatingHandler
    {
        private readonly ServerCertificatePolicy _policy;

        public RejectionHandler(ServerCertificatePolicy policy, HttpMessageHandler inner) : base(inner) => _policy = policy;

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            try { return await base.SendAsync(request, ct); }
            catch (HttpRequestException ex) when (ex is not CertificateRejectedException && HasAuthenticationFailure(ex) && request.RequestUri is { } uri && _policy.LastRefusal(uri.Host, uri.Port) is { } message)
            {
                throw new CertificateRejectedException(message, ex);
            }
        }

        private static bool HasAuthenticationFailure(Exception ex)
        {
            for (var e = ex.InnerException; e is not null; e = e.InnerException)
                if (e is AuthenticationException) return true;
            return false;
        }
    }
}
