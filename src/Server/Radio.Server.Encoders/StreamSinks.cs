using System.Net.Sockets;
using System.Text;
using Radio.Contracts;

namespace Radio.Server.Encoders;

/// <summary>Connexion source vers un serveur de streaming : poignee de main, envoi des octets, mise a jour du titre.</summary>
public interface IStreamSink : IDisposable
{
    string Target { get; }
    /// <summary>Se connecte et negocie ; leve avec un message explicite (refus d'authentification, montage occupe, hote injoignable).</summary>
    Task ConnectAsync(CancellationToken ct);
    Task WriteAsync(ReadOnlyMemory<byte> data, CancellationToken ct);
    /// <summary>Met a jour le titre (connexion HTTP separee, jamais sur le flux). Leve en cas d'echec (<see cref="MetadataRejectedException"/> si le serveur refuse).</summary>
    Task UpdateMetadataAsync(string song, CancellationToken ct);
    bool IsConnected { get; }
    /// <summary>
    /// Se termine (avec la raison) quand le serveur ferme la connexion source (FIN, ou reset) ; jamais avant la connexion, jamais apres un
    /// Dispose de notre fait. Le serveur n'envoie rien sur une connexion source : une lecture qui rend 0 ou qui leve est une fermeture
    /// (complement ADR-0013 du 2026-10-08 : Icecast avait ferme la source sur « socket timeout », la socket est restee en CLOSE-WAIT 2 jours).
    /// </summary>
    Task<string> Closed { get; }
}

/// <summary>Titre refuse par le serveur (code HTTP non 200). <see cref="SourceMissing"/> : le serveur dit ne pas connaitre la source du mount.</summary>
public sealed class MetadataRejectedException : IOException
{
    public MetadataRejectedException(int status, string? body) : base($"métadonnées refusées (HTTP {status})")
    {
        Status = status;
        Body = body ?? "";
    }

    public int Status { get; }
    public string Body { get; }

    /// <summary>Icecast : « Source does not exist » (journal « metadata on non-existent source ») ; SHOUTcast : flux inconnu.</summary>
    public bool SourceMissing => Body.Contains("does not exist", StringComparison.OrdinalIgnoreCase) || Body.Contains("non-existent", StringComparison.OrdinalIgnoreCase)
        || Body.Contains("no such", StringComparison.OrdinalIgnoreCase) || Body.Contains("unknown mount", StringComparison.OrdinalIgnoreCase);
}

/// <summary>
/// Guet de la fermeture d'une connexion source par le serveur : une lecture en attente sur la socket (le serveur n'envoie rien apres sa
/// reponse) se termine sur FIN (0 octet) ou sur reset (exception). Les octets eventuels (en-tetes tardifs de SHOUTcast) sont ignores.
/// </summary>
internal sealed class PeerCloseWatch : IDisposable
{
    private static readonly Task<string> NeverTask = new TaskCompletionSource<string>().Task;
    private readonly TaskCompletionSource<string> _closed = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private volatile bool _disposed;

    /// <summary>Tache qui ne se termine jamais (sink pas encore connecte).</summary>
    public static Task<string> Never => NeverTask;
    public Task<string> Closed => _closed.Task;

    public void Start(NetworkStream stream) => _ = WatchAsync(stream);

    private async Task WatchAsync(NetworkStream stream)
    {
        var buf = new byte[512];
        string reason;
        try
        {
            while (true)
            {
                int n = await stream.ReadAsync(buf).ConfigureAwait(false);
                if (n <= 0) { reason = "le serveur a fermé la connexion source"; break; }
            }
        }
        catch (Exception ex) { reason = "connexion source interrompue : " + ex.Message; }
        if (!_disposed) _closed.TrySetResult(reason);
    }

    public void Dispose() => _disposed = true;
}

/// <summary>Parametres communs aux serveurs.</summary>
public sealed record SinkOptions(
    string Host,
    int Port,
    string Mount,
    string User,
    string Password,
    string ContentType,
    int BitrateKbps,
    int SampleRate,
    int Channels,
    string? StreamName,
    string? Description,
    string? Genre,
    string? Url,
    bool IsPublic,
    string UserAgent = "RadioPlayout/1.0",
    /// <summary>Point de montage qui recoit les titres quand ce n'est pas celui alimente (mount public tenu par Stereo Tool, ADR-0040) ; null = le mount alimente.</summary>
    string? MetadataMount = null)
{
    /// <summary>Debit annonce au serveur : 0 pour un codec sans perte (rien d'annonce, le debit du profil ne s'applique pas).</summary>
    public static SinkOptions From(EncoderProfileDto p) => new(p.Host, p.Port, p.Mount, p.User, p.Password, FfmpegStreamEncoder.ContentType(p.Codec),
        FfmpegStreamEncoder.IsLossless(p.Codec) ? 0 : p.BitrateKbps, p.SampleRate, p.Channels, p.StreamName, p.Description, p.Genre, p.Url, p.IsPublic,
        MetadataMount: string.IsNullOrWhiteSpace(p.MetadataMount) ? null : p.MetadataMount);
}

public static class SinkFactory
{
    public static IStreamSink Create(StreamServerKind kind, SinkOptions o, TimeSpan? timeout = null) => kind switch
    {
        StreamServerKind.Shoutcast => new ShoutcastSink(o, timeout),
        _ => new IcecastSink(o, timeout),
    };
}

internal static class NetHelpers
{
    public static async Task<TcpClient> ConnectAsync(string host, int port, TimeSpan timeout, CancellationToken ct)
    {
        var client = new TcpClient { NoDelay = true, SendTimeout = (int)timeout.TotalMilliseconds, ReceiveTimeout = (int)timeout.TotalMilliseconds };
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        cts.CancelAfter(timeout);
        try { await client.ConnectAsync(host, port, cts.Token); }
        catch (OperationCanceledException) when (!ct.IsCancellationRequested) { client.Dispose(); throw new IOException($"connexion à {host}:{port} : délai dépassé ({timeout.TotalSeconds:F0} s)"); }
        catch (Exception ex) when (ex is not OperationCanceledException) { client.Dispose(); throw new IOException($"connexion à {host}:{port} : {ex.Message}"); }
        return client;
    }

    /// <summary>Lit jusqu'a une ligne vide (fin d'en-tetes HTTP) ou jusqu'au delai. Retourne le texte lu.</summary>
    public static async Task<string> ReadHeadersAsync(NetworkStream stream, TimeSpan timeout, CancellationToken ct)
    {
        var sb = new StringBuilder();
        var buf = new byte[1];
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        cts.CancelAfter(timeout);
        try
        {
            while (sb.Length < 16 * 1024)
            {
                int n = await stream.ReadAsync(buf, cts.Token);
                if (n <= 0) break;
                sb.Append((char)buf[0]);
                if (sb.Length >= 4 && sb[^1] == '\n' && sb[^2] == '\r' && sb[^3] == '\n' && sb[^4] == '\r') break;
                if (sb.Length >= 2 && sb[^1] == '\n' && sb[^2] == '\n') break;
            }
        }
        catch (OperationCanceledException) when (!ct.IsCancellationRequested) { throw new IOException("réponse du serveur : délai dépassé"); }
        return sb.ToString();
    }

    public static string UrlEncode(string s) => Uri.EscapeDataString(s).Replace("%20", "+", StringComparison.Ordinal);

    public static string Basic(string user, string password) => Convert.ToBase64String(Encoding.UTF8.GetBytes(user + ":" + password));

    /// <summary>Requete HTTP GET courte (une connexion), retourne (code, corps).</summary>
    public static async Task<(int Status, string Body)> SimpleGetAsync(string host, int port, string pathAndQuery, IEnumerable<string> headers, TimeSpan timeout, CancellationToken ct)
    {
        using var client = await ConnectAsync(host, port, timeout, ct);
        var stream = client.GetStream();
        var sb = new StringBuilder();
        sb.Append("GET ").Append(pathAndQuery).Append(" HTTP/1.0\r\n").Append("Host: ").Append(host).Append("\r\n");
        foreach (var h in headers) sb.Append(h).Append("\r\n");
        sb.Append("Connection: close\r\n\r\n");
        var bytes = Encoding.ASCII.GetBytes(sb.ToString());
        await stream.WriteAsync(bytes, ct);
        string head = await ReadHeadersAsync(stream, timeout, ct);
        int status = 0;
        var firstLine = head.Split('\n')[0];
        var parts = firstLine.Split(' ');
        if (parts.Length >= 2) int.TryParse(parts[1], out status);
        string body = "";
        try
        {
            var buf = new byte[4096];
            using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
            cts.CancelAfter(timeout);
            int n;
            var bodySb = new StringBuilder();
            while ((n = await stream.ReadAsync(buf, cts.Token)) > 0 && bodySb.Length < 64 * 1024) bodySb.Append(Encoding.UTF8.GetString(buf, 0, n));
            body = bodySb.ToString();
        }
        catch (Exception) { }
        return (status, body);
    }
}

/// <summary>
/// Icecast 2 : methode SOURCE (HTTP/1.0, compatible 2.3 a 2.5 et libshout), authentification Basic, en-tetes ice-*,
/// reponse 200 attendue avant d'envoyer le flux. Metadonnees : GET /admin/metadata?mode=updinfo (MP3 / AAC ; les flux Ogg
/// portent leurs propres commentaires, la mise a jour est ignoree par le serveur), sur le mount alimente ou sur MetadataMount
/// quand le flux public est tenu par un autre processus (Stereo Tool, ADR-0040).
/// </summary>
public sealed class IcecastSink : IStreamSink
{
    private readonly SinkOptions _o;
    private readonly TimeSpan _timeout;
    private TcpClient? _client;
    private NetworkStream? _stream;
    private PeerCloseWatch? _watch;

    public IcecastSink(SinkOptions options, TimeSpan? timeout = null)
    {
        _o = options;
        _timeout = timeout ?? TimeSpan.FromSeconds(10);
    }

    public string Target => $"icecast://{_o.Host}:{_o.Port}{Mount}";
    public bool IsConnected => _client is { Connected: true } && _stream is not null && _watch is { Closed.IsCompleted: false };
    public Task<string> Closed => _watch?.Closed ?? PeerCloseWatch.Never;
    private string Mount => Slash(_o.Mount);
    /// <summary>Mount des titres : celui du profil s'il est renseigne, sinon le mount alimente.</summary>
    public string MetadataMount => string.IsNullOrWhiteSpace(_o.MetadataMount) ? Mount : Slash(_o.MetadataMount!);
    private static string Slash(string mount) => mount.StartsWith('/') ? mount : "/" + mount;

    public async Task ConnectAsync(CancellationToken ct)
    {
        Dispose();
        var client = await NetHelpers.ConnectAsync(_o.Host, _o.Port, _timeout, ct);
        var stream = client.GetStream();
        var sb = new StringBuilder();
        sb.Append("SOURCE ").Append(Mount).Append(" HTTP/1.0\r\n");
        sb.Append("Host: ").Append(_o.Host).Append(':').Append(_o.Port).Append("\r\n");
        sb.Append("Authorization: Basic ").Append(NetHelpers.Basic(_o.User, _o.Password)).Append("\r\n");
        sb.Append("User-Agent: ").Append(_o.UserAgent).Append("\r\n");
        sb.Append("Content-Type: ").Append(_o.ContentType).Append("\r\n");
        sb.Append("ice-public: ").Append(_o.IsPublic ? 1 : 0).Append("\r\n");
        if (!string.IsNullOrEmpty(_o.StreamName)) sb.Append("ice-name: ").Append(Clean(_o.StreamName)).Append("\r\n");
        if (!string.IsNullOrEmpty(_o.Description)) sb.Append("ice-description: ").Append(Clean(_o.Description)).Append("\r\n");
        if (!string.IsNullOrEmpty(_o.Genre)) sb.Append("ice-genre: ").Append(Clean(_o.Genre)).Append("\r\n");
        if (!string.IsNullOrEmpty(_o.Url)) sb.Append("ice-url: ").Append(Clean(_o.Url)).Append("\r\n");
        // Sans perte : pas de debit annonce (il n'y en a pas de fixe).
        sb.Append("ice-audio-info: ").Append(_o.BitrateKbps > 0 ? $"bitrate={_o.BitrateKbps};" : "").Append("channels=").Append(_o.Channels).Append(";samplerate=").Append(_o.SampleRate).Append("\r\n");
        sb.Append("\r\n");
        await stream.WriteAsync(Encoding.UTF8.GetBytes(sb.ToString()), ct);
        string response = await NetHelpers.ReadHeadersAsync(stream, _timeout, ct);
        string first = response.Split('\n')[0].Trim();
        if (!first.Contains(" 200", StringComparison.Ordinal))
        {
            client.Dispose();
            throw new IOException(first.Length == 0 ? "le serveur a fermé la connexion sans répondre" : first switch
            {
                var s when s.Contains(" 401") => "authentification refusée (401) : utilisateur ou mot de passe source",
                var s when s.Contains(" 403") => "refus du serveur (403) : montage occupé, source non autorisée ou format refusé",
                _ => "réponse du serveur : " + first,
            });
        }
        _client = client;
        _stream = stream;
        _watch = new PeerCloseWatch();
        _watch.Start(stream);
    }

    public async Task WriteAsync(ReadOnlyMemory<byte> data, CancellationToken ct)
    {
        var s = _stream ?? throw new IOException("non connecté");
        await s.WriteAsync(data, ct);
    }

    public async Task UpdateMetadataAsync(string song, CancellationToken ct)
    {
        // charset : le titre est encode en UTF-8, et Icecast le lit en Latin-1 sans ce parametre (« Beyoncé » devient « BeyoncÃ© »).
        string query = $"/admin/metadata?mode=updinfo&mount={NetHelpers.UrlEncode(MetadataMount)}&song={NetHelpers.UrlEncode(song)}&charset=UTF-8";
        var (status, body) = await NetHelpers.SimpleGetAsync(_o.Host, _o.Port, query, new[] { "Authorization: Basic " + NetHelpers.Basic(_o.User, _o.Password), "User-Agent: " + _o.UserAgent }, _timeout, ct);
        if (status != 200) throw new MetadataRejectedException(status, body);
    }

    private static string Clean(string s) => s.Replace("\r", " ").Replace("\n", " ");

    public void Dispose()
    {
        _watch?.Dispose(); // notre fermeture n'est pas celle du serveur
        try { _stream?.Dispose(); } catch (Exception) { }
        try { _client?.Dispose(); } catch (Exception) { }
        _stream = null;
        _client = null;
    }
}

/// <summary>
/// SHOUTcast : connexion sur port + 1 (v1) ou port avec « mot de passe:#id » (v2 mode compatible), mot de passe puis en-tetes
/// icy-*, reponse « OK2 » attendue. Metadonnees : GET /admin.cgi?pass=...&amp;mode=updinfo&amp;song=... sur le port de base
/// (User-Agent contenant « Mozilla », exige par le serveur).
/// </summary>
public sealed class ShoutcastSink : IStreamSink
{
    private readonly SinkOptions _o;
    private readonly TimeSpan _timeout;
    private TcpClient? _client;
    private NetworkStream? _stream;
    private PeerCloseWatch? _watch;

    public ShoutcastSink(SinkOptions options, TimeSpan? timeout = null)
    {
        _o = options;
        _timeout = timeout ?? TimeSpan.FromSeconds(10);
    }

    /// <summary>Identifiant de flux v2 : montage "1", "2"... ; vide ou "/" = v1 sur port + 1.</summary>
    private int? StreamId => int.TryParse(_o.Mount.Trim('/', '#'), out int id) && id > 0 ? id : null;
    public string Target => $"shoutcast://{_o.Host}:{_o.Port}" + (StreamId is { } id ? $"/#{id}" : "");
    public bool IsConnected => _client is { Connected: true } && _stream is not null && _watch is { Closed.IsCompleted: false };
    public Task<string> Closed => _watch?.Closed ?? PeerCloseWatch.Never;

    public async Task ConnectAsync(CancellationToken ct)
    {
        Dispose();
        int port = StreamId is null ? _o.Port + 1 : _o.Port;
        var client = await NetHelpers.ConnectAsync(_o.Host, port, _timeout, ct);
        var stream = client.GetStream();
        string login = StreamId is { } id ? $"{_o.Password}:#{id}\r\n" : $"{_o.Password}\r\n";
        await stream.WriteAsync(Encoding.ASCII.GetBytes(login), ct);
        string reply = await ReadLineAsync(stream, ct);
        if (!reply.StartsWith("OK", StringComparison.OrdinalIgnoreCase))
        {
            client.Dispose();
            throw new IOException(reply.Length == 0 ? "le serveur a fermé la connexion (mot de passe refusé ?)" : reply.Contains("invalid password", StringComparison.OrdinalIgnoreCase) ? "mot de passe refusé" : "réponse du serveur : " + reply);
        }
        var sb = new StringBuilder();
        sb.Append("icy-name:").Append(_o.StreamName ?? "Radio").Append("\r\n");
        sb.Append("icy-genre:").Append(_o.Genre ?? "").Append("\r\n");
        sb.Append("icy-url:").Append(_o.Url ?? "").Append("\r\n");
        sb.Append("icy-pub:").Append(_o.IsPublic ? 1 : 0).Append("\r\n");
        sb.Append("icy-br:").Append(_o.BitrateKbps).Append("\r\n");
        sb.Append("content-type:").Append(_o.ContentType).Append("\r\n");
        sb.Append("\r\n");
        await stream.WriteAsync(Encoding.UTF8.GetBytes(sb.ToString()), ct);
        _client = client;
        _stream = stream;
        _watch = new PeerCloseWatch();
        _watch.Start(stream);
    }

    private async Task<string> ReadLineAsync(NetworkStream stream, CancellationToken ct)
    {
        var sb = new StringBuilder();
        var buf = new byte[1];
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        cts.CancelAfter(_timeout);
        try
        {
            while (sb.Length < 1024)
            {
                int n = await stream.ReadAsync(buf, cts.Token);
                if (n <= 0) break;
                if (buf[0] == '\n') break;
                if (buf[0] != '\r') sb.Append((char)buf[0]);
            }
        }
        catch (OperationCanceledException) when (!ct.IsCancellationRequested) { throw new IOException("réponse du serveur : délai dépassé"); }
        return sb.ToString();
    }

    public async Task WriteAsync(ReadOnlyMemory<byte> data, CancellationToken ct)
    {
        var s = _stream ?? throw new IOException("non connecté");
        await s.WriteAsync(data, ct);
    }

    public async Task UpdateMetadataAsync(string song, CancellationToken ct)
    {
        string query = $"/admin.cgi?pass={NetHelpers.UrlEncode(_o.Password)}&mode=updinfo&song={NetHelpers.UrlEncode(song)}" + (StreamId is { } id ? $"&sid={id}" : "");
        var (status, body) = await NetHelpers.SimpleGetAsync(_o.Host, _o.Port, query, new[] { "User-Agent: Mozilla/5.0 (compatible; " + _o.UserAgent + ")" }, _timeout, ct);
        if (status != 200) throw new MetadataRejectedException(status, body);
    }

    public void Dispose()
    {
        _watch?.Dispose();
        try { _stream?.Dispose(); } catch (Exception) { }
        try { _client?.Dispose(); } catch (Exception) { }
        _stream = null;
        _client = null;
    }
}
