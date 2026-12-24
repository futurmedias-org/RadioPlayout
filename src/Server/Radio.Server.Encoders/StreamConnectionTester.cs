using System.Diagnostics;
using System.Net.Sockets;
using System.Text;
using Radio.Contracts;

namespace Radio.Server.Encoders;

/// <summary>
/// « Tester la connexion » d'une sortie de diffusion (ADR-0041) : le serveur se connecte au serveur de streaming avec les reglages donnes,
/// s'authentifie comme source, lit la reponse, puis referme sans rien diffuser. Le resultat est une phrase francaise : mot de passe refuse,
/// point de montage occupe, adresse introuvable (DNS), connexion refusee, delai depasse, reponse inattendue. Jamais d'exception vers l'appelant.
/// </summary>
public static class StreamConnectionTester
{
    public static async Task<OutputTestResultDto> TestAsync(EncoderProfileDto profile, TimeSpan? timeout = null, CancellationToken ct = default)
    {
        var t = timeout ?? TimeSpan.FromSeconds(8);
        var sw = Stopwatch.StartNew();
        string target = profile.ServerKind == StreamServerKind.Shoutcast ? $"{profile.Host}:{profile.Port}" : $"{profile.Host}:{profile.Port}{Slash(profile.Mount)}";
        OutputTestResultDto Result(bool ok, OutputTestOutcome outcome, string message, string? detail = null) => new(ok, outcome, message, detail, (int)sw.ElapsedMilliseconds);
        if (string.IsNullOrWhiteSpace(profile.Host)) return Result(false, OutputTestOutcome.Invalid, "Indiquez l'adresse du serveur.");
        if (profile.Port is < 1 or > 65535) return Result(false, OutputTestOutcome.Invalid, "Port invalide (1 à 65535).");
        if (profile.ServerKind == StreamServerKind.Icecast2 && string.IsNullOrWhiteSpace(profile.Mount)) return Result(false, OutputTestOutcome.Invalid, "Indiquez le point de montage (par exemple /live).");

        TcpClient? client = null;
        try
        {
            int port = profile.ServerKind == StreamServerKind.Shoutcast && !int.TryParse(profile.Mount.Trim('/', '#'), out _) ? profile.Port + 1 : profile.Port;
            client = new TcpClient { NoDelay = true };
            using (var cts = CancellationTokenSource.CreateLinkedTokenSource(ct))
            {
                cts.CancelAfter(t);
                try { await client.ConnectAsync(profile.Host, port, cts.Token); }
                catch (OperationCanceledException) when (!ct.IsCancellationRequested)
                {
                    return Result(false, OutputTestOutcome.Timeout, $"Le serveur {profile.Host}:{port} ne répond pas ({t.TotalSeconds:F0} s) : vérifiez l'adresse, le port et le pare-feu.");
                }
            }
            var stream = client.GetStream();
            if (profile.ServerKind == StreamServerKind.Shoutcast) return await ShoutcastAsync(profile, stream, t, ct, Result, target);

            var sb = new StringBuilder();
            sb.Append("SOURCE ").Append(Slash(profile.Mount)).Append(" HTTP/1.0\r\n");
            sb.Append("Host: ").Append(profile.Host).Append(':').Append(profile.Port).Append("\r\n");
            sb.Append("Authorization: Basic ").Append(Convert.ToBase64String(Encoding.UTF8.GetBytes(profile.User + ":" + profile.Password))).Append("\r\n");
            sb.Append("User-Agent: RadioPlayout/1.0 (test de connexion)\r\n");
            sb.Append("Content-Type: ").Append(FfmpegStreamEncoder.ContentType(profile.Codec)).Append("\r\n");
            sb.Append("ice-public: 0\r\n\r\n");
            await stream.WriteAsync(Encoding.UTF8.GetBytes(sb.ToString()), ct);
            string response = await ReadResponseAsync(stream, t, ct);
            string first = response.Split('\n')[0].Trim();
            int status = 0;
            var parts = first.Split(' ', 3);
            if (parts.Length >= 2) int.TryParse(parts[1], out status);
            string lower = response.ToLowerInvariant();
            if (status == 200 || status == 100)
                return Result(true, OutputTestOutcome.Ok, $"Connexion réussie : {target} accepte la source (utilisateur « {profile.User} »). La connexion de test a été refermée sans rien diffuser.", first);
            if (first.Length == 0) return Result(false, OutputTestOutcome.Unexpected, $"{profile.Host}:{profile.Port} a fermé la connexion sans répondre : est-ce bien un serveur Icecast ?");
            if (status == 401) return Result(false, OutputTestOutcome.AuthRefused, $"Mot de passe refusé par {profile.Host} (401) : vérifiez l'utilisateur (souvent « source ») et le mot de passe source.", first);
            if (status == 403 && (lower.Contains("in use") || lower.Contains("already") || lower.Contains("utilis")))
                return Result(false, OutputTestOutcome.MountInUse, $"Point de montage {Slash(profile.Mount)} déjà utilisé : une autre source l'alimente (ancienne chaîne, autre encodeur). Le serveur n'accepte qu'une source par point de montage.", first);
            if (status == 403) return Result(false, OutputTestOutcome.Rejected, $"Refusé par le serveur (403) : point de montage non autorisé pour ce compte, ou format refusé.", Body(response) ?? first);
            if (status == 404) return Result(false, OutputTestOutcome.Rejected, $"Point de montage {Slash(profile.Mount)} inconnu du serveur (404).", first);
            if (first.StartsWith("ICY", StringComparison.OrdinalIgnoreCase) || lower.Contains("shoutcast"))
                return Result(false, OutputTestOutcome.Unexpected, "Ce serveur répond comme un SHOUTcast : choisissez le type SHOUTcast.", first);
            return Result(false, OutputTestOutcome.Unexpected, $"Réponse inattendue du serveur : {first}", Body(response));
        }
        catch (SocketException ex) when (ex.SocketErrorCode is SocketError.HostNotFound or SocketError.NoData or SocketError.TryAgain)
        {
            return Result(false, OutputTestOutcome.DnsFailure, $"Adresse introuvable : « {profile.Host} » ne correspond à aucun serveur (DNS). Vérifiez l'orthographe.", ex.Message);
        }
        catch (SocketException ex) when (ex.SocketErrorCode == SocketError.ConnectionRefused)
        {
            return Result(false, OutputTestOutcome.ConnectionRefused, $"Connexion refusée par {profile.Host} : rien n'écoute sur le port {profile.Port} (port, serveur arrêté ou pare-feu).", ex.Message);
        }
        catch (SocketException ex) when (ex.SocketErrorCode is SocketError.TimedOut or SocketError.HostUnreachable or SocketError.NetworkUnreachable)
        {
            return Result(false, OutputTestOutcome.Timeout, $"Le serveur {profile.Host}:{profile.Port} est injoignable (réseau ou pare-feu).", ex.Message);
        }
        catch (IOException ex) when (ex.Message.Contains("délai", StringComparison.OrdinalIgnoreCase))
        {
            return Result(false, OutputTestOutcome.Timeout, $"{profile.Host}:{profile.Port} accepte la connexion mais ne répond pas ({t.TotalSeconds:F0} s) : est-ce bien un serveur Icecast ?", ex.Message);
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { throw; }
        catch (Exception ex)
        {
            return Result(false, OutputTestOutcome.Unexpected, $"Test impossible : {ex.Message}", ex.GetType().Name);
        }
        finally { client?.Dispose(); }
    }

    private static async Task<OutputTestResultDto> ShoutcastAsync(EncoderProfileDto p, NetworkStream stream, TimeSpan t, CancellationToken ct,
        Func<bool, OutputTestOutcome, string, string?, OutputTestResultDto> result, string target)
    {
        string login = int.TryParse(p.Mount.Trim('/', '#'), out int id) && id > 0 ? $"{p.Password}:#{id}\r\n" : $"{p.Password}\r\n";
        await stream.WriteAsync(Encoding.ASCII.GetBytes(login), ct);
        string reply = (await ReadResponseAsync(stream, t, ct, lineOnly: true)).Trim();
        if (reply.StartsWith("OK", StringComparison.OrdinalIgnoreCase))
            return result(true, OutputTestOutcome.Ok, $"Connexion réussie : SHOUTcast {target} accepte le mot de passe. La connexion de test a été refermée sans rien diffuser.", reply);
        if (reply.Length == 0 || reply.Contains("invalid password", StringComparison.OrdinalIgnoreCase))
            return result(false, OutputTestOutcome.AuthRefused, "Mot de passe refusé par le serveur SHOUTcast.", reply);
        if (reply.Contains("in use", StringComparison.OrdinalIgnoreCase) || reply.Contains("already", StringComparison.OrdinalIgnoreCase))
            return result(false, OutputTestOutcome.MountInUse, "Ce flux SHOUTcast a déjà une source.", reply);
        return result(false, OutputTestOutcome.Unexpected, "Réponse inattendue du serveur SHOUTcast : " + reply, reply);
    }

    /// <summary>En-tetes et debut du corps (Icecast met la raison d'un 403 dans le corps : « Mountpoint in use »), ou la premiere ligne.</summary>
    private static async Task<string> ReadResponseAsync(NetworkStream stream, TimeSpan timeout, CancellationToken ct, bool lineOnly = false)
    {
        var sb = new StringBuilder();
        var buf = new byte[1024];
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        cts.CancelAfter(timeout);
        try
        {
            while (sb.Length < 8192)
            {
                int n = await stream.ReadAsync(buf, cts.Token);
                if (n <= 0) break;
                sb.Append(Encoding.UTF8.GetString(buf, 0, n));
                string s = sb.ToString();
                if (lineOnly && s.Contains('\n')) break;
                int end = s.IndexOf("\r\n\r\n", StringComparison.Ordinal);
                if (end >= 0)
                {
                    // 200 : rien d'autre a attendre ; erreur : laisser arriver le corps (court) avant de conclure.
                    if (s.Contains(" 200", StringComparison.Ordinal) || s.StartsWith("HTTP/1.1 100", StringComparison.Ordinal)) break;
                    cts.CancelAfter(TimeSpan.FromMilliseconds(300));
                }
            }
        }
        catch (OperationCanceledException) when (!ct.IsCancellationRequested)
        {
            if (sb.Length == 0) throw new IOException("réponse du serveur : délai dépassé");
        }
        catch (IOException) when (sb.Length > 0) { }
        return sb.ToString();
    }

    private static string? Body(string response)
    {
        int end = response.IndexOf("\r\n\r\n", StringComparison.Ordinal);
        if (end < 0) return null;
        string body = response[(end + 4)..].Trim();
        return body.Length == 0 ? null : body.Length > 200 ? body[..200] : body;
    }

    private static string Slash(string mount) => string.IsNullOrWhiteSpace(mount) ? "/" : mount.StartsWith('/') ? mount.Trim() : "/" + mount.Trim();
}
