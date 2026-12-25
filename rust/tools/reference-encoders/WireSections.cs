using System.Net;
using System.Net.Sockets;
using System.Text;
using Radio.Contracts;
using Radio.Server.Encoders;

/// <summary>Octets envoyés aux serveurs de streaming, et ce que le client conclut de chaque réponse.</summary>
internal static class WireSections
{
    /// <summary>Un serveur d'un seul échange : garde ce qu'il reçoit, répond ce qu'on lui dit une fois la requête finie, puis ferme (ou non).</summary>
    private sealed class OneShot : IDisposable
    {
        private readonly TcpListener _l;
        private readonly byte[] _reply;
        private readonly Func<string, bool> _complete;
        private readonly bool _hold;
        private readonly MemoryStream _got = new();
        public Task Done { get; }
        public int Port { get; }

        public OneShot(string reply, Func<string, bool> complete, bool hold = false, int port = 0)
        {
            _reply = Encoding.UTF8.GetBytes(reply);
            _complete = complete;
            _hold = hold;
            _l = new TcpListener(IPAddress.Loopback, port);
            _l.Start();
            Port = ((IPEndPoint)_l.LocalEndpoint).Port;
            Done = Task.Run(ServeAsync);
        }

        public string Received { get { lock (_got) return Encoding.Latin1.GetString(_got.ToArray()).Replace(":" + (Port - 1), ":PORT").Replace(":" + Port, ":PORT"); } }

        private async Task ServeAsync()
        {
            try
            {
                using var c = await _l.AcceptTcpClientAsync();
                var s = c.GetStream();
                var buf = new byte[4096];
                bool replied = false;
                while (true)
                {
                    int n = await s.ReadAsync(buf);
                    if (n <= 0) break;
                    lock (_got) _got.Write(buf, 0, n);
                    if (!replied && _complete(Encoding.Latin1.GetString(_got.ToArray())))
                    {
                        replied = true;
                        if (_reply.Length > 0) await s.WriteAsync(_reply);
                        if (!_hold) { c.Client.Shutdown(SocketShutdown.Send); }
                    }
                }
            }
            catch (Exception) { }
        }

        public void Dispose() => _l.Stop();
    }

    private static bool Head(string s) => s.Contains("\r\n\r\n");
    private static bool Line(string s) => s.Contains('\n');

    public static async Task RunAsync()
    {
        await IcecastAsync();
        await ShoutcastAsync();
        await RepliesAsync();
        await TesterAsync();
        await ErrorsAsync();
    }

    private static SinkOptions Opt(int port) => new("127.0.0.1", port, "/live", "source", "p@ss:é", "audio/mpeg", 128, 48000, 2, "Radio Été", "Une\r\ndescription\nlongue", "Pop", "https://example.test/?a=b&c", true);

    private static async Task IcecastAsync()
    {
        using var o = new Lines("wire-icecast.txt");
        var cases = new (string, Func<SinkOptions, SinkOptions>)[]
        {
            ("complet", x => x),
            ("nu", x => x with { StreamName = null, Description = "", Genre = null, Url = null, IsPublic = false, Mount = "live", BitrateKbps = 0, ContentType = "audio/ogg", Channels = 1, SampleRate = 44100 }),
        };
        foreach (var (name, change) in cases)
        {
            using var srv = new OneShot("HTTP/1.0 200 OK\r\n\r\n", Head);
            using (var sink = new IcecastSink(change(Opt(srv.Port)), TimeSpan.FromSeconds(3)))
            {
                await sink.ConnectAsync(default);
                await sink.WriteAsync(new byte[] { 1, 2, 3 }, default);
                o.Add(name + " cible", sink.Target.Replace(":" + srv.Port, ":PORT"));
                o.Add(name + " fermeture", await sink.Closed);
                o.Add(name + " connecte", sink.IsConnected.ToString());
            }
            await srv.Done;
            o.Add(name, srv.Received);
        }
        foreach (var (name, change, song) in new (string, Func<SinkOptions, SinkOptions>, string)[]
        {
            ("titre", x => x, "Beyoncé - Halo & Co / 100% «été» ~*'()!_.-+\"🎵"),
            ("titre mount", x => x with { MetadataMount = "public" }, "a b"),
            ("titre mount vide", x => x with { MetadataMount = "  ", Mount = "sans-barre é" }, ""),
        })
        {
            using var srv = new OneShot("HTTP/1.0 200 OK\r\n\r\nok", Head);
            using (var sink = new IcecastSink(change(Opt(srv.Port)), TimeSpan.FromSeconds(3))) await sink.UpdateMetadataAsync(song, default);
            await srv.Done;
            o.Add(name, srv.Received);
        }
    }

    private static async Task ShoutcastAsync()
    {
        using var o = new Lines("wire-shoutcast.txt");
        foreach (var (name, change) in new (string, Func<SinkOptions, SinkOptions>)[]
        {
            ("v1", x => x with { Mount = "/" }),
            ("v2", x => x with { Mount = "/3" }),
            ("v2 diese", x => x with { Mount = "#12", Genre = null, Url = null, StreamName = null, IsPublic = false, BitrateKbps = 0 }),
            ("mount zero", x => x with { Mount = "0" }),
            ("mount texte", x => x with { Mount = "/live" }),
            ("mount espace", x => x with { Mount = " 7 " }),
        })
        {
            using var srv = new OneShot("OK2\r\nicy-caps:11\r\n\r\n", s => s.Count(c => c == '\n') >= 1);
            var opt = change(Opt(srv.Port));
            bool v2 = int.TryParse(opt.Mount.Trim('/', '#'), out int id) && id > 0;
            opt = opt with { Port = v2 ? srv.Port : srv.Port - 1 };
            using (var sink = new ShoutcastSink(opt, TimeSpan.FromSeconds(3)))
            {
                await sink.ConnectAsync(default);
                o.Add(name + " cible", sink.Target.Replace(":" + opt.Port, ":PORT"));
            }
            await srv.Done;
            o.Add(name, srv.Received);

            using var admin = new OneShot("HTTP/1.0 200 OK\r\n\r\n", Head);
            using (var sink = new ShoutcastSink(opt with { Port = admin.Port }, TimeSpan.FromSeconds(3))) await sink.UpdateMetadataAsync("Beyoncé & Co", default);
            await admin.Done;
            o.Add(name + " titre", admin.Received);
        }
    }

    private static async Task<string> Fail(Func<Task> f)
    {
        try { await f(); return "ok"; }
        catch (MetadataRejectedException ex) { return $"MetadataRejected {ex.Status} missing={ex.SourceMissing} <{ex.Body}> {ex.Message}"; }
        catch (Exception ex) { return $"{ex.GetType().Name}: {ex.Message}"; }
    }

    private static readonly string[] HttpReplies =
    {
        "", "HTTP/1.0 200 OK\r\n\r\n", "HTTP/1.1 200\r\n\r\n", "HTTP/1.0 401 Unauthorized\r\nWWW-Authenticate: Basic\r\n\r\n", "HTTP/1.0 403 Forbidden\r\nContent-Type: text/plain\r\n\r\nMountpoint in use",
        "HTTP/1.0 403 Mountpoint in use\r\n\r\n", "HTTP/1.0 403 Forbidden\r\n\r\nContent-type not supported", "HTTP/1.0 403 Forbidden\r\n\r\n", "HTTP/1.0 404 Not Found\r\n\r\nperdu", "HTTP/1.0 500 Erreur é\r\n\r\n  corps é  ",
        "HTTP/1.1 100 Continue\r\n\r\n", "ICY 401 Service Unavailable\r\n\r\n", "invalid password\r\n", "HTTP/1.0 200 OK\n\n", "\r\n\r\n", "HTTP/1.0 503 x\r\nServer: SHOUTcast/2\r\n\r\n", "garbage", " 200 ", "HTTP/1.0  200 OK\r\n\r\n",
    };

    private static readonly string[] LineReplies = { "", "OK2\r\nicy-caps:11\r\n\r\n", "ok\n", "invalid password\r\n", "Invalid Password (stream 3)\r\n", "ERROR stream already in use\r\n", "Stream In Use\r\n", "HTTP/1.0 200 OK\r\n\r\n", "é\r\n", "OK sans fin", "\r\n" };

    private static async Task RepliesAsync()
    {
        using var o = new Lines("replies.txt");
        foreach (var r in HttpReplies)
        {
            using (var srv = new OneShot(r, Head))
            using (var sink = new IcecastSink(Opt(srv.Port), TimeSpan.FromSeconds(3)))
                o.Add($"icecast <{r}>", await Fail(() => sink.ConnectAsync(default)));
            using (var srv = new OneShot(r, Head))
            using (var sink = new IcecastSink(Opt(srv.Port), TimeSpan.FromSeconds(3)))
                o.Add($"titre <{r}>", await Fail(() => sink.UpdateMetadataAsync("x", default)));
        }
        foreach (var body in new[] { "Source does not exist", "metadata on non-existent source", "No Such mount", "Unknown Mount /x", "autre chose" })
        {
            using var srv = new OneShot("HTTP/1.0 400 Bad Request\r\n\r\n" + body, Head);
            using var sink = new IcecastSink(Opt(srv.Port), TimeSpan.FromSeconds(3));
            o.Add($"titre corps <{body}>", await Fail(() => sink.UpdateMetadataAsync("x", default)));
        }
        foreach (var r in LineReplies)
        {
            using var srv = new OneShot(r, Line);
            using var sink = new ShoutcastSink(Opt(srv.Port) with { Mount = "1" }, TimeSpan.FromSeconds(3));
            o.Add($"shoutcast <{r}>", await Fail(() => sink.ConnectAsync(default)));
        }
    }

    private static EncoderProfileDto Profile(int port, StreamServerKind kind, string mount = "/live", string host = "127.0.0.1")
        => new(1, 1, "test", true, kind, host, port, mount, "source", "p@ss:é", StreamCodec.Mp3, 96, 48000, 2, "Radio Test", null, null, null, false, MetadataMode.Off, 0, null, null);

    private static string Show(OutputTestResultDto r, int port) => $"{r.Success} {r.Outcome} | {r.Message} | {r.Detail ?? "<null>"}".Replace(":" + port, ":PORT").Replace("port " + port, "port PORT");

    private static async Task TesterAsync()
    {
        using var o = new Lines("tester.txt");
        foreach (var r in HttpReplies)
        {
            using var srv = new OneShot(r, Head);
            var res = await StreamConnectionTester.TestAsync(Profile(srv.Port, StreamServerKind.Icecast2), TimeSpan.FromSeconds(3));
            await srv.Done;
            o.Add($"icecast <{r}>", Show(res, srv.Port));
            if (r == "") o.Add("icecast requete", srv.Received);
        }
        foreach (var r in LineReplies)
        {
            using var srv = new OneShot(r, Line);
            var res = await StreamConnectionTester.TestAsync(Profile(srv.Port, StreamServerKind.Shoutcast, "3"), TimeSpan.FromSeconds(3));
            await srv.Done;
            o.Add($"shoutcast <{r}>", Show(res, srv.Port));
            if (r == "") o.Add("shoutcast requete", srv.Received);
        }
        // Montage : « 0 » ou négatif, le testeur reste sur le port de base alors que le flux partirait sur port + 1.
        foreach (var mount in new[] { "0", "-3", "/", "", "live", " 7 ", "#2", "7x" })
        {
            using var srv = new OneShot("OK2\r\n", Line);
            var direct = await StreamConnectionTester.TestAsync(Profile(srv.Port, StreamServerKind.Shoutcast, mount), TimeSpan.FromSeconds(3));
            bool atBase = direct.Success;
            if (!atBase) await StreamConnectionTester.TestAsync(Profile(srv.Port - 1, StreamServerKind.Shoutcast, mount), TimeSpan.FromSeconds(3));
            await srv.Done;
            o.Add($"shoutcast mount <{mount}>", (atBase ? "port de base" : "port + 1") + " " + srv.Received);
        }
        using (var hold = new OneShot("", _ => false, hold: true))
            o.Add("muet", Show(await StreamConnectionTester.TestAsync(Profile(hold.Port, StreamServerKind.Icecast2), TimeSpan.FromMilliseconds(600)), hold.Port));
        foreach (var (name, p) in new[]
        {
            ("hote vide", Profile(8000, StreamServerKind.Icecast2, host: "  ")), ("port 0", Profile(0, StreamServerKind.Icecast2)), ("port 65536", Profile(65536, StreamServerKind.Shoutcast)),
            ("mount vide", Profile(8000, StreamServerKind.Icecast2, mount: " ")), ("port + 1 hors borne", Profile(65535, StreamServerKind.Shoutcast, mount: "")),
            ("dns", Profile(8000, StreamServerKind.Icecast2, host: "nom-inexistant.invalid")), ("refus", Profile(1, StreamServerKind.Icecast2)), ("refus shoutcast v1", Profile(1, StreamServerKind.Shoutcast, mount: "")),
        })
            o.Add(name, Show(await StreamConnectionTester.TestAsync(p, TimeSpan.FromSeconds(5)), -1));
        foreach (var mount in new[] { "live", " live ", "/live ", " /live" })
        {
            using var srv = new OneShot("HTTP/1.0 200 OK\r\n\r\n", Head);
            var res = await StreamConnectionTester.TestAsync(Profile(srv.Port, StreamServerKind.Icecast2, mount), TimeSpan.FromSeconds(3));
            await srv.Done;
            o.Add($"icecast mount <{mount}>", Show(res, srv.Port) + " " + srv.Received.Split('\r')[0]);
        }
    }

    private static async Task ErrorsAsync()
    {
        using var o = new Lines("net-errors.txt");
        async Task<string> Connect(string host, int port) { using var s = new IcecastSink(Opt(port) with { Host = host }, TimeSpan.FromSeconds(3)); return await Fail(() => s.ConnectAsync(default)); }
        o.Add("refus", await Connect("127.0.0.1", 1));
        o.Add("dns", await Connect("nom-inexistant.invalid", 8000));
        o.Add("port trop grand", await Connect("127.0.0.1", 70000));
        o.Add("port zero", await Connect("127.0.0.1", 0));
        o.Add("hote vide", await Connect("", 8000));
        o.Add("non connecte", await Fail(() => new IcecastSink(Opt(1)).WriteAsync(new byte[1], default)));
        using (var hold = new OneShot("", _ => false, hold: true))
        {
            using var s = new IcecastSink(Opt(hold.Port), TimeSpan.FromMilliseconds(400));
            o.Add("reponse muette", await Fail(() => s.ConnectAsync(default)));
        }
        // Reset par le serveur : raison de la fermeture et de l'écriture.
        var l = new TcpListener(IPAddress.Loopback, 0);
        l.Start();
        var accept = l.AcceptTcpClientAsync();
        using var sink = new IcecastSink(Opt(((IPEndPoint)l.LocalEndpoint).Port), TimeSpan.FromSeconds(3));
        var connecting = sink.ConnectAsync(default);
        using (var c = await accept)
        {
            var s = c.GetStream();
            await s.ReadAsync(new byte[4096]);
            await s.WriteAsync(Encoding.ASCII.GetBytes("HTTP/1.0 200 OK\r\n\r\n"));
            await connecting;
            c.Client.LingerState = new LingerOption(true, 0);
            c.Client.Close(); // fermeture brutale : reset, sans FIN
        }
        o.Add("reset fermeture", await sink.Closed);
        o.Add("reset ecriture", await Fail(() => sink.WriteAsync(new byte[1], default)));
        o.Add("reset ecriture 2", await Fail(() => sink.WriteAsync(new byte[1], default)));
        // Fermeture propre puis écritures : la première part, le noyau répond par un reset, la suite échoue.
        accept = l.AcceptTcpClientAsync();
        using var sink2 = new IcecastSink(Opt(((IPEndPoint)l.LocalEndpoint).Port), TimeSpan.FromSeconds(3));
        connecting = sink2.ConnectAsync(default);
        using (var c = await accept)
        {
            var s = c.GetStream();
            await s.ReadAsync(new byte[4096]);
            await s.WriteAsync(Encoding.ASCII.GetBytes("HTTP/1.0 200 OK\r\n\r\n"));
            await connecting;
        }
        o.Add("fin fermeture", await sink2.Closed);
        await sink2.WriteAsync(new byte[1], default);
        await Task.Delay(100);
        o.Add("fin ecriture 2", await Fail(() => sink2.WriteAsync(new byte[1], default)));
        l.Stop();
    }
}
