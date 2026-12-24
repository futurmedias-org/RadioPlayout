using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using System.Text;

namespace Radio.Server.Encoders.Diagnostics;

/// <summary>Une requete recue par un mini-serveur (diagnostic, tests).</summary>
public sealed record ReceivedRequest(DateTime AtUtc, string Method, string Path, IReadOnlyDictionary<string, string> Headers);

/// <summary>
/// Mini serveur Icecast 2 : accepte SOURCE / PUT avec authentification Basic, compte les octets recus, repond a
/// /admin/metadata. Sert a tester un encodeur sans Icecast (tests, CLI `encoder listen`, staging). Ce n'est pas un
/// serveur de diffusion : il n'a pas d'auditeurs.
/// </summary>
public sealed class MiniIcecastServer : IDisposable
{
    private readonly TcpListener _listener;
    private readonly string _user, _password;
    private readonly CancellationTokenSource _cts = new();
    private readonly ConcurrentBag<TcpClient> _sources = new();
    private long _bytes;
    private int _sourceConnections;

    public MiniIcecastServer(int port = 0, string user = "source", string password = "hackme")
    {
        _user = user;
        _password = password;
        _listener = new TcpListener(IPAddress.Loopback, port);
    }

    public int Port => ((IPEndPoint)_listener.LocalEndpoint).Port;
    public long BytesReceived => Volatile.Read(ref _bytes);
    public int SourceConnections => Volatile.Read(ref _sourceConnections);
    public ConcurrentQueue<ReceivedRequest> Requests { get; } = new();
    public ConcurrentQueue<string> Metadata { get; } = new();
    public string? LastContentType { get; private set; }
    public string? LastMount { get; private set; }
    /// <summary>Premiers octets recus du dernier flux (verification du format).</summary>
    public byte[] FirstBytes { get; private set; } = Array.Empty<byte>();
    public bool RejectAll { get; set; }
    /// <summary>Comme un vrai Icecast : une seule source par point de montage, la seconde recoit « 403 Mountpoint in use ».</summary>
    public bool RefuseBusyMount { get; set; }
    /// <summary>
    /// Comme le source-timeout d'Icecast (10 s par defaut chez lui) : une source qui n'envoie rien pendant ce delai est deconnectee
    /// (« Disconnecting source due to socket timeout ») et son mount disparait. Null = jamais.
    /// </summary>
    public TimeSpan? SourceTimeout { get; set; }
    /// <summary>Comme Icecast : un titre pour un mount sans source recoit « 400 Source does not exist » (« metadata on non-existent source »).</summary>
    public bool RejectMetadataWithoutSource { get; set; }
    private readonly ConcurrentDictionary<string, byte> _busyMounts = new();
    private readonly ConcurrentDictionary<string, int> _liveMounts = new(); // mount -> numero de la connexion source qui le tient
    public event Action<string>? Log;

    /// <summary>Oublie les sources (mounts inconnus pour les titres) sans fermer leurs connexions : un serveur qui a perdu la source sans le dire.</summary>
    public void ForgetSources() => _liveMounts.Clear();

    /// <summary>Points de montage tenus par une source connectee en ce moment.</summary>
    public IReadOnlyCollection<string> LiveMounts => _liveMounts.Keys.ToList();

    public void Start()
    {
        _listener.Start();
        _ = Task.Run(AcceptLoopAsync);
    }

    private async Task AcceptLoopAsync()
    {
        while (!_cts.IsCancellationRequested)
        {
            TcpClient client;
            try { client = await _listener.AcceptTcpClientAsync(_cts.Token); }
            catch (Exception) { break; }
            _ = Task.Run(() => HandleAsync(client));
        }
    }

    private async Task HandleAsync(TcpClient client)
    {
        string? mount = null;
        int connectionId = 0;
        try
        {
            var stream = client.GetStream();
            string head = await ReadHeadersAsync(stream, _cts.Token);
            var lines = head.Split('\n').Select(l => l.TrimEnd('\r')).ToList();
            var first = lines[0].Split(' ');
            if (first.Length < 2) { client.Dispose(); return; }
            string method = first[0], path = first[1];
            var headers = lines.Skip(1).Where(l => l.Contains(':')).Select(l => l.Split(':', 2)).ToDictionary(p => p[0].Trim(), p => p[1].Trim(), StringComparer.OrdinalIgnoreCase);
            Requests.Enqueue(new ReceivedRequest(DateTime.UtcNow, method, path, headers));
            bool authOk = headers.TryGetValue("Authorization", out var auth) && auth == "Basic " + Convert.ToBase64String(Encoding.UTF8.GetBytes(_user + ":" + _password));
            Log?.Invoke($"{method} {path} auth={(authOk ? "ok" : "refusee")}");

            if (method is "SOURCE" or "PUT")
            {
                if (!authOk || RejectAll)
                {
                    await Write(stream, "HTTP/1.0 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"Icecast2 Server\"\r\n\r\n");
                    client.Dispose();
                    return;
                }
                if (RefuseBusyMount && !_busyMounts.TryAdd(path, 0))
                {
                    await Write(stream, "HTTP/1.0 403 Forbidden\r\nContent-Type: text/plain\r\n\r\nMountpoint in use");
                    client.Dispose();
                    return;
                }
                mount = path;
                LastContentType = headers.GetValueOrDefault("Content-Type");
                LastMount = path;
                connectionId = Interlocked.Increment(ref _sourceConnections);
                _sources.Add(client);
                _liveMounts[path] = connectionId;
                if (headers.TryGetValue("Expect", out var expect) && expect.Contains("100-continue", StringComparison.OrdinalIgnoreCase)) await Write(stream, "HTTP/1.1 100 Continue\r\n\r\n");
                else await Write(stream, "HTTP/1.0 200 OK\r\n\r\n");
                var buf = new byte[16 * 1024];
                bool firstChunk = true;
                while (!_cts.IsCancellationRequested)
                {
                    int n;
                    using (var read = CancellationTokenSource.CreateLinkedTokenSource(_cts.Token))
                    {
                        if (SourceTimeout is { } timeout) read.CancelAfter(timeout);
                        try { n = await stream.ReadAsync(buf, read.Token); }
                        catch (OperationCanceledException) when (!_cts.IsCancellationRequested)
                        {
                            Log?.Invoke($"source {path} : socket timeout, deconnexion");
                            break;
                        }
                    }
                    if (n <= 0) break;
                    if (firstChunk) { FirstBytes = buf[..Math.Min(n, 64)]; firstChunk = false; }
                    Interlocked.Add(ref _bytes, n);
                }
            }
            else if (method == "GET" && path.StartsWith("/admin/metadata", StringComparison.Ordinal))
            {
                if (!authOk) { await Write(stream, "HTTP/1.0 401 Unauthorized\r\n\r\n"); client.Dispose(); return; }
                var query = path.Contains('?') ? path[(path.IndexOf('?') + 1)..] : "";
                var metaMount = query.Split('&').Select(p => p.Split('=', 2)).Where(p => p[0] == "mount" && p.Length == 2).Select(p => Uri.UnescapeDataString(p[1].Replace('+', ' '))).FirstOrDefault();
                if (RejectMetadataWithoutSource && (metaMount is null || !_liveMounts.ContainsKey(metaMount)))
                {
                    Log?.Invoke($"metadata on non-existent source {metaMount}");
                    await Write(stream, "HTTP/1.0 400 Bad Request\r\nContent-Type: text/xml\r\n\r\n<?xml version=\"1.0\"?><iceresponse><message>Source does not exist</message><return>0</return></iceresponse>");
                    client.Dispose();
                    return;
                }
                var song = query.Split('&').Select(p => p.Split('=', 2)).Where(p => p[0] == "song" && p.Length == 2).Select(p => Uri.UnescapeDataString(p[1].Replace('+', ' '))).FirstOrDefault();
                if (song is not null) Metadata.Enqueue(song);
                await Write(stream, "HTTP/1.0 200 OK\r\nContent-Type: text/xml\r\n\r\n<?xml version=\"1.0\"?><iceresponse><message>Metadata update successful</message><return>1</return></iceresponse>");
                client.Dispose();
            }
            else
            {
                await Write(stream, "HTTP/1.0 404 Not Found\r\n\r\n");
                client.Dispose();
            }
        }
        catch (Exception) { }
        finally
        {
            if (mount is not null) { _busyMounts.TryRemove(mount, out _); _liveMounts.TryRemove(new KeyValuePair<string, int>(mount, connectionId)); }
            try { client.Dispose(); } catch (Exception) { }
        }
    }

    /// <summary>Coupe toutes les sources connectees (simule un redemarrage du serveur).</summary>
    public void DropSources()
    {
        foreach (var c in _sources) { try { c.Dispose(); } catch (Exception) { } }
        _sources.Clear();
    }

    internal static async Task<string> ReadHeadersAsync(NetworkStream stream, CancellationToken ct)
    {
        var sb = new StringBuilder();
        var b = new byte[1];
        while (sb.Length < 32 * 1024)
        {
            int n = await stream.ReadAsync(b, ct);
            if (n <= 0) break;
            sb.Append((char)b[0]);
            if (sb.Length >= 4 && sb[^1] == '\n' && sb[^2] == '\r' && sb[^3] == '\n' && sb[^4] == '\r') break;
        }
        return sb.ToString();
    }

    private static Task Write(NetworkStream s, string text) => s.WriteAsync(Encoding.ASCII.GetBytes(text)).AsTask();

    public void Dispose()
    {
        _cts.Cancel();
        DropSources();
        try { _listener.Stop(); } catch (Exception) { }
    }
}

/// <summary>Mini serveur SHOUTcast v1 : port de base pour /admin.cgi, port + 1 pour la source (mot de passe, OK2, en-tetes icy-*).</summary>
public sealed class MiniShoutcastServer : IDisposable
{
    private readonly TcpListener _admin, _source;
    private readonly string _password;
    private readonly CancellationTokenSource _cts = new();
    private long _bytes;
    private int _sourceConnections;

    public MiniShoutcastServer(int basePort, string password = "hackme")
    {
        _password = password;
        _admin = new TcpListener(IPAddress.Loopback, basePort);
        _source = new TcpListener(IPAddress.Loopback, basePort + 1);
    }

    public int Port => ((IPEndPoint)_admin.LocalEndpoint).Port;
    public long BytesReceived => Volatile.Read(ref _bytes);
    public int SourceConnections => Volatile.Read(ref _sourceConnections);
    public ConcurrentQueue<string> Metadata { get; } = new();
    public ConcurrentDictionary<string, string> LastIcyHeaders { get; } = new(StringComparer.OrdinalIgnoreCase);

    public void Start()
    {
        _admin.Start();
        _source.Start();
        _ = Task.Run(() => AcceptAsync(_admin, HandleAdminAsync));
        _ = Task.Run(() => AcceptAsync(_source, HandleSourceAsync));
    }

    private async Task AcceptAsync(TcpListener l, Func<TcpClient, Task> handler)
    {
        while (!_cts.IsCancellationRequested)
        {
            TcpClient c;
            try { c = await l.AcceptTcpClientAsync(_cts.Token); } catch (Exception) { break; }
            _ = Task.Run(() => handler(c));
        }
    }

    private async Task HandleSourceAsync(TcpClient client)
    {
        try
        {
            var stream = client.GetStream();
            string pass = (await ReadLineAsync(stream)).Split(':')[0];
            if (pass != _password) { await stream.WriteAsync(Encoding.ASCII.GetBytes("invalid password\r\n"), _cts.Token); client.Dispose(); return; }
            await stream.WriteAsync(Encoding.ASCII.GetBytes("OK2\r\nicy-caps:11\r\n\r\n"), _cts.Token);
            string head = await MiniIcecastServer.ReadHeadersAsync(stream, _cts.Token);
            foreach (var line in head.Split('\n')) { var p = line.TrimEnd('\r').Split(':', 2); if (p.Length == 2) LastIcyHeaders[p[0].Trim()] = p[1].Trim(); }
            Interlocked.Increment(ref _sourceConnections);
            var buf = new byte[16 * 1024];
            while (!_cts.IsCancellationRequested)
            {
                int n = await stream.ReadAsync(buf, _cts.Token);
                if (n <= 0) break;
                Interlocked.Add(ref _bytes, n);
            }
        }
        catch (Exception) { }
        finally { try { client.Dispose(); } catch (Exception) { } }
    }

    private async Task HandleAdminAsync(TcpClient client)
    {
        try
        {
            var stream = client.GetStream();
            string head = await MiniIcecastServer.ReadHeadersAsync(stream, _cts.Token);
            string path = head.Split('\n')[0].Split(' ').Skip(1).FirstOrDefault() ?? "";
            var query = path.Contains('?') ? path[(path.IndexOf('?') + 1)..] : "";
            var kv = query.Split('&').Select(p => p.Split('=', 2)).Where(p => p.Length == 2).ToDictionary(p => p[0], p => Uri.UnescapeDataString(p[1].Replace('+', ' ')));
            bool ok = path.StartsWith("/admin.cgi", StringComparison.Ordinal) && kv.GetValueOrDefault("pass") == _password && kv.GetValueOrDefault("mode") == "updinfo";
            if (ok && kv.TryGetValue("song", out var song)) Metadata.Enqueue(song);
            await stream.WriteAsync(Encoding.ASCII.GetBytes(ok ? "HTTP/1.0 200 OK\r\n\r\nUpdated" : "HTTP/1.0 401 Unauthorized\r\n\r\n"), _cts.Token);
        }
        catch (Exception) { }
        finally { try { client.Dispose(); } catch (Exception) { } }
    }

    private async Task<string> ReadLineAsync(NetworkStream stream)
    {
        var sb = new StringBuilder();
        var b = new byte[1];
        while (sb.Length < 1024)
        {
            int n = await stream.ReadAsync(b, _cts.Token);
            if (n <= 0 || b[0] == '\n') break;
            if (b[0] != '\r') sb.Append((char)b[0]);
        }
        return sb.ToString();
    }

    public void Dispose()
    {
        _cts.Cancel();
        try { _admin.Stop(); _source.Stop(); } catch (Exception) { }
    }
}
