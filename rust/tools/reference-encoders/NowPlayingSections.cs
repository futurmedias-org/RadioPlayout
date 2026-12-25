using System.Net;
using System.Net.Sockets;
using System.Text;
using Radio.Contracts;
using Radio.Server.Encoders;

/// <summary>Titre en cours : gabarits, fichiers exportés, requête du webhook, textes du journal.</summary>
internal static class NowPlayingSections
{
    private static readonly DateTime Started = new(2026, 11, 5, 7, 8, 9, DateTimeKind.Utc);

    public static async Task RunAsync()
    {
        Formats();
        await FilesAsync();
        await WebhookAsync();
    }

    private static void Formats()
    {
        using var w = new Lines("now-playing-format.txt");
        string[] templates =
        {
            "{artist} - {title}", "{ARTIST} – {Title}", "{station} {kind} {duration} {started}", "{title}", "{artist}{title}{inconnu}", "", "   ", "- {artist} -", "À l'antenne : {title} ({artist})",
        };
        (string Artist, string Title, int Ms)[] items =
        {
            ("Daft Punk", "One More Time", 320_357), ("", "Sans artiste", 59_999), ("Sans titre", "", 60_000), ("", "", 0), (" ", " ", -61_000), ("{title} & co", "{artist}", 3_600_000), ("Édith", "Non, je ne regrette rien", 3_665_000),
            ("- tiret -", "– demi –", 86_399_999),
        };
        int i = 0;
        foreach (var t in templates)
            foreach (var (artist, title, ms) in items)
                w.Add($"{i++:000}", NowPlayingFormatter.Format(t, "RADIO", ItemKind.Music, artist, title, ms, Started));

        NowPlayingOptions[] options =
        {
            new(), new(DefaultDisplay: "Ma radio"), new(DefaultDisplay: "Ma radio", ResetOnOtherKinds: true), new(ResetOnOtherKinds: true),
            new(TitleFormat: "{title}", DefaultDisplay: "Ma radio", Kinds: new[] { ItemKind.Music, ItemKind.Jingle, ItemKind.Command }),
        };
        for (int o = 0; o < options.Length; o++)
            foreach (var kind in Enum.GetValues<ItemKind>())
                foreach (var (artist, title) in new[] { ("A", "T"), ("", "") })
                    w.Add($"affichage {o} {(int)kind} [{artist}]", NowPlayingFormatter.Display(options[o], "RADIO", kind, artist, title, 1000, Started));
    }

    private static readonly NowPlayingDto Plain = new(7, "RADIO", Started, ItemKind.Music, "Non, je ne regrette rien", "Édith Piaf", 142_000, "Édith Piaf - Non, je ne regrette rien");
    private static readonly NowPlayingDto Special = new(-1, "R&\"D\"\t\n\r<é>'", Started.AddTicks(1234567), ItemKind.Jingle, "a<b>&\"c\"'d'\r\ne\nf\tg]]>\rh", "", 0, "€ 🎵 a\u2028b");
    private static readonly NowPlayingDto Control = Plain with { Title = "x\u0001y" };
    private static readonly NowPlayingDto ControlInCode = Plain with { StationCode = "x\u001fy" };

    private static async Task FilesAsync()
    {
        using var w = new Lines("now-playing-files.txt");
        string root = Path.Combine(Path.GetTempPath(), "ref-nowplaying-" + Guid.NewGuid().ToString("N"));
        try
        {
            foreach (var (name, np) in new[] { ("simple", Plain), ("special", Special), ("controle", Control), ("controle code", ControlInCode) })
            {
                string dir = Path.Combine(root, name, "sous-dossier");
                var log = new List<string>();
                var options = new NowPlayingOptions(TextFile: Path.Combine(dir, "np.txt"), JsonFile: Path.Combine(dir, "np.json"), XmlFile: Path.Combine(dir, "np.xml"));
                await new NowPlayingExporter(options, new Journal(log.Add)).ExportAsync(np);
                foreach (var f in new[] { "np.txt", "np.json", "np.xml" })
                    w.Add($"{name} {f}", File.Exists(Path.Combine(dir, f)) ? Encoding.UTF8.GetString(File.ReadAllBytes(Path.Combine(dir, f))) : null);
                w.Add($"{name} fichiers", string.Join(" ", Directory.GetFiles(dir).Select(Path.GetFileName).Order(StringComparer.Ordinal)));
                w.Add($"{name} journal", string.Join(" | ", log).Replace(root, "RACINE"));
            }
            // Chemins impossibles : un fichier à la place du dossier, un dossier à la place du fichier.
            string file = Path.Combine(root, "fichier");
            File.WriteAllText(file, "");
            string folder = Path.Combine(root, "dossier");
            Directory.CreateDirectory(folder);
            foreach (var (name, path) in new[] { ("dossier impossible", Path.Combine(file, "np.txt")), ("destination dossier", folder) })
            {
                var log = new List<string>();
                await new NowPlayingExporter(new NowPlayingOptions(TextFile: path), new Journal(log.Add)).ExportAsync(Plain);
                w.Add($"{name} journal", string.Join(" | ", log).Replace(root, "RACINE"));
            }
        }
        finally { Directory.Delete(root, true); }
    }

    private static async Task WebhookAsync()
    {
        using var w = new Lines("now-playing-webhook.txt");
        foreach (var (name, reply) in new[] { ("200", "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"), ("204", "HTTP/1.1 204 No Content\r\n\r\n"), ("500", "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n") })
        {
            var listener = new TcpListener(IPAddress.Loopback, 0);
            listener.Start();
            int port = ((IPEndPoint)listener.LocalEndpoint).Port;
            var server = Task.Run(async () =>
            {
                using var c = await listener.AcceptTcpClientAsync();
                var s = c.GetStream();
                var received = new StringBuilder();
                var buf = new byte[4096];
                while (true)
                {
                    int n = await s.ReadAsync(buf);
                    if (n <= 0) break;
                    received.Append(Encoding.Latin1.GetString(buf, 0, n));
                    string text = received.ToString();
                    int end = text.IndexOf("\r\n\r\n", StringComparison.Ordinal);
                    if (end < 0) continue;
                    int length = int.Parse(text.Split("\r\n").First(l => l.StartsWith("Content-Length:", StringComparison.Ordinal))[15..]);
                    if (text.Length >= end + 4 + length) break;
                }
                await s.WriteAsync(Encoding.ASCII.GetBytes(reply));
                return received.ToString();
            });
            var log = new List<string>();
            await new NowPlayingExporter(new NowPlayingOptions(WebhookUrl: $"http://127.0.0.1:{port}/hook?a=1&b=é"), new Journal(log.Add)).ExportAsync(Special);
            w.Add($"{name} requête", (await server).Replace($"{port}", "PORT"));
            w.Add($"{name} journal", string.Join(" | ", log).Replace($"{port}", "PORT"));
            listener.Stop();
        }
        foreach (var (name, url) in new[] { ("refus", "http://127.0.0.1:9/hook"), ("relative", "pas une adresse"), ("inconnu", "http://hote.invalid/hook") })
        {
            var log = new List<string>();
            await new NowPlayingExporter(new NowPlayingOptions(WebhookUrl: url), new Journal(log.Add)).ExportAsync(Plain);
            w.Add($"{name} journal", string.Join(" | ", log));
        }
    }
}
