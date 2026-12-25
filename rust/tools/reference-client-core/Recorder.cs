using System.Globalization;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Text.RegularExpressions;

/// <summary>Une réponse à rendre : statut, corps, en-têtes en plus ; statut 0 = couper sans répondre.</summary>
internal sealed record Reply(int Status, string Body = "", string? Type = null, params string[] Headers);

/// <summary>Une requête reçue, telle qu'elle est sortie du client : ligne, en-têtes, corps (découpage « chunked » défait).</summary>
internal sealed record Received(string Line, List<string> Headers, string Body);

/// <summary>Petit serveur HTTP/1.1 local : note chaque requête octet par octet et rend les réponses prévues, dans l'ordre.</summary>
internal sealed class Recorder : IDisposable
{
    private readonly TcpListener _listener = new(IPAddress.Loopback, 0);
    private readonly object _gate = new();
    private readonly Queue<Reply> _replies = new();
    private readonly List<Received> _received = new();

    public Recorder()
    {
        _listener.Start();
        _ = AcceptAsync();
    }

    public int Port => ((IPEndPoint)_listener.LocalEndpoint).Port;
    public Uri Address => new($"http://127.0.0.1:{Port}/");

    public void Script(IEnumerable<Reply> replies)
    {
        lock (_gate)
        {
            _received.Clear();
            _replies.Clear();
            foreach (var r in replies) _replies.Enqueue(r);
        }
    }

    public List<Received> Received { get { lock (_gate) return _received.ToList(); } }

    private async Task AcceptAsync()
    {
        try { while (true) _ = ServeAsync(await _listener.AcceptTcpClientAsync()); }
        catch (Exception) { }
    }

    private async Task ServeAsync(TcpClient client)
    {
        using var _ = client;
        client.NoDelay = true;
        var stream = client.GetStream();
        try
        {
            while (await ReadHeadAsync(stream) is { } head)
            {
                var lines = head.Split("\r\n");
                var headers = lines.Skip(1).Where(l => l.Length > 0).ToList();
                var body = await ReadBodyAsync(stream, headers);
                Reply reply;
                lock (_gate)
                {
                    _received.Add(Mask(lines[0], headers, body));
                    reply = _replies.Count > 0 ? _replies.Dequeue() : new Reply(599, "réponse non prévue");
                }
                if (reply.Status == 0) return;
                var content = Encoding.UTF8.GetBytes(reply.Body);
                var sb = new StringBuilder($"HTTP/1.1 {reply.Status} X\r\n");
                if (reply.Status is not 204 and not 304) sb.Append($"Content-Length: {content.Length}\r\n");
                if (reply.Type is not null) sb.Append($"Content-Type: {reply.Type}\r\n");
                foreach (var h in reply.Headers) sb.Append(h).Append("\r\n");
                sb.Append("\r\n");
                await stream.WriteAsync(Encoding.UTF8.GetBytes(sb.ToString()));
                await stream.WriteAsync(content);
            }
        }
        catch (IOException) { }
    }

    /// <summary>Ce qui change d'une exécution à l'autre : le port, le séparateur multipart, les dates et les jetons tirés sur place.</summary>
    private Received Mask(string line, List<string> headers, byte[] body)
    {
        string text = Encoding.Latin1.GetString(body);
        try { text = new UTF8Encoding(false, true).GetString(body); } catch (ArgumentException) { }
        string Clean(string s)
        {
            s = s.Replace($"127.0.0.1:{Port}", "HOTE");
            s = Regex.Replace(s, "boundary=\"?[0-9a-f-]{36}\"?", m => m.Value.Contains('"') ? "boundary=\"SEPARATEUR\"" : "boundary=SEPARATEUR");
            s = Regex.Replace(s, "--[0-9a-f]{8}-[0-9a-f-]{27}", "--SEPARATEUR");
            s = Regex.Replace(s, "\"jobToken\":\"[0-9a-f]{32}\"", "\"jobToken\":\"JETON\"");
            s = Regex.Replace(s, "\"recordedAtUtc\":\"[^\"]+\"", "\"recordedAtUtc\":\"DATE\"");
            return Regex.Replace(s, "(?i)sec-websocket-key: .*", "Sec-WebSocket-Key: CLE");
        }
        return new Received(Clean(line), headers.Select(Clean).ToList(), Clean(text));
    }

    private static async Task<string?> ReadHeadAsync(NetworkStream stream)
    {
        var bytes = new List<byte>();
        var one = new byte[1];
        while (await stream.ReadAsync(one) == 1)
        {
            bytes.Add(one[0]);
            int n = bytes.Count;
            if (n >= 4 && bytes[n - 1] == '\n' && bytes[n - 2] == '\r' && bytes[n - 3] == '\n' && bytes[n - 4] == '\r')
                return Encoding.Latin1.GetString(bytes.ToArray(), 0, n - 4);
        }
        return null;
    }

    private static async Task<byte[]> ReadBodyAsync(NetworkStream stream, List<string> headers)
    {
        string? Value(string name) => headers.FirstOrDefault(h => h.StartsWith(name + ":", StringComparison.OrdinalIgnoreCase))?[(name.Length + 1)..].Trim();
        if (Value("Content-Length") is { } length)
        {
            var body = new byte[int.Parse(length, CultureInfo.InvariantCulture)];
            await stream.ReadExactlyAsync(body);
            return body;
        }
        var all = new MemoryStream();
        if (Value("Transfer-Encoding") != "chunked") return Array.Empty<byte>();
        while (true)
        {
            int size = int.Parse(await LineAsync(stream), NumberStyles.HexNumber, CultureInfo.InvariantCulture);
            var chunk = new byte[size];
            await stream.ReadExactlyAsync(chunk);
            all.Write(chunk);
            await LineAsync(stream);
            if (size == 0) return all.ToArray();
        }
    }

    private static async Task<string> LineAsync(NetworkStream stream)
    {
        var sb = new StringBuilder();
        var one = new byte[1];
        while (await stream.ReadAsync(one) == 1 && one[0] != '\n')
            if (one[0] != '\r') sb.Append((char)one[0]);
        return sb.ToString();
    }

    public void Dispose() => _listener.Stop();
}
