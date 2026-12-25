using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Radio.Automation.Cartwall;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Administration;
using Radio.Server.Core.Airchecks;
using Radio.Server.Core.Alerts;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Migration;
using Radio.Server.Core.Reporting;
using Radio.Server.Core.Security;
using Radio.Server.Core.Updates;
using Radio.Server.Data;
using Radio.Server.Encoders;

/// <summary>
/// Le reste du coeur : regles pures (texts), messages d'alerte (alerts), secrets chiffres (secrets), releves (reports), correspondance mAirList
/// (mairlist), et un scenario complet sur une base SQLite neuve, avec ce que chaque service rend et le contenu final de toutes les tables (scenario).
/// Une cle « commande arguments » se suffit : le test Rust la relit, fait la meme chose et compare la valeur.
/// </summary>
internal static partial class CoreSections
{
    private static readonly JsonSerializerOptions Web = new(JsonSerializerDefaults.Web);
    private static readonly JsonSerializerOptions Loose = new() { Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

    private static string Try(Func<string?> f)
    {
        try { return f() ?? "(null)"; }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or KeyNotFoundException or FormatException) { return "ERREUR " + ex.Message; }
    }

    private static async Task<string> TryAsync(Func<Task<string?>> f)
    {
        try { return await f() ?? "(null)"; }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or KeyNotFoundException or FormatException) { return "ERREUR " + ex.Message; }
    }

    // ------------------------------------------------------------------ texts

    public static Task TextsAsync()
    {
        using var lines = new Lines("texts.txt");
        void Add(string what, Func<JsonArray, string?> f, params object?[] args)
        {
            string json = JsonSerializer.Serialize(args, Loose);
            lines.Add(what + " " + json, Try(() => f(JsonNode.Parse(json)!.AsArray())));
        }
        string? S(JsonArray a, int i) => a[i]?.GetValue<string>();
        int I(JsonArray a, int i) => a[i]!.GetValue<int>();

        string[] names =
        {
            "", " ", "Titre.mp3", "../../etc/passwd", "C:\\Musique\\Été 2026.MP3", "a/b\\c.wav", "CON.mp3", "con", "nul.tar.gz", "LPT1.wav", "titre:*?\"<>|.mp3", ".cache", "...", "a..", "fin. ", " debut.mp3",
            "ligne\nsaut\t.mp3", "e\u0301te\u0301.flac", "日本語.mp3", "🎵 fête.ogg", new string('n', 300) + ".mp3", new string('é', 100) + ".mp3", "sans extension", "a.b.c.mp3", "~temp", "%2e%2e%2f.mp3", "\u202eabc.mp3", "\u0000zero.mp3",
        };
        foreach (var n in names)
        {
            Add("fichier", a => MediaUploadService.SanitizeFileName(S(a, 0)), n);
            Add("preset", a => StereoToolStore.SafeName(S(a, 0)), n);
        }
        string[] texts =
        {
            "", "  ", "Panne simple", "**gras** _souligné_ `code` ~~barré~~ ||caché||", "@everyone et @here", "<@123456789012345678> <#1> <@&2> <:e:3>", "[lien](https://exemple.org/a?b=c)", "https://utilisateur:motdepasse@exemple.org/x",
            "https://discord.com/api/webhooks/123456789012345678/abcdefghijklmnopqrstuvwxyz0123456789abcdefghijklmnopqrstuvwxyz012345", "password=secret token:abc clé", "ligne 1\r\nligne 2\n\n\nligne 3", "tab\tet\u0007sonnerie",
            "/var/lib/radio-server/secrets.key", "C:\\Users\\jean\\son.mp3", "source:hackme@icecast:8000", new string('x', 1200), "é" + string.Concat(Enumerable.Repeat("🎵", 460)), "# titre\n> citation\n- liste\n1. un", "\u200bzero\u200d\u202e",
            "Authorization: Bearer abc.def.ghi", "Server=db;User=radio;Password=radio;", "10.0.0.1:3306",
        };
        foreach (var t in texts)
        {
            Add("propre", a => AlertText.Clean(S(a, 0), I(a, 1)), t, 900);
            Add("propre", a => AlertText.Clean(S(a, 0), I(a, 1)), t, 40);
            Add("adresse?", a => AlertWebhookService.LooksLikeAddress(S(a, 0)).ToString(), t);
        }
        foreach (int ms in new[] { 0, 400, 999, 1000, 59_400, 59_600, 60_000, 61_000, 3_599_000, 3_600_000, 3_661_000, 86_400_000, 90_061_000, 1_000_000_000 })
        {
            Add("duree", a => AlertText.Duration(TimeSpan.FromMilliseconds(I(a, 0))), ms);
            Add("hms", a => ReportService.Hms(I(a, 0)), ms);
        }
        Add("hms", a => ReportService.Hms(I(a, 0)), -1);
        Add("hms", a => ReportService.Hms(I(a, 0)), 499);
        Add("hms", a => ReportService.Hms(I(a, 0)), 500);
        string id = "123456789012345678", token = string.Concat(Enumerable.Repeat("aB3-_", 14))[..68];
        foreach (var url in new[]
        {
            "", "https://discord.com/api/webhooks/" + id + "/" + token, " https://discord.com/api/webhooks/" + id + "/" + token + " ", "https://ptb.discord.com/api/webhooks/" + id + "/" + token, "https://canary.discord.com/api/v10/webhooks/" + id + "/" + token,
            "https://discordapp.com/api/webhooks/" + id + "/" + token, "http://discord.com/api/webhooks/" + id + "/" + token, "https://discord.com.exemple.org/api/webhooks/" + id + "/" + token, "https://discord.com/api/webhooks/" + id,
            "https://discord.com/api/webhooks/" + id + "/" + token + "?wait=true", "https://discord.com:8443/api/webhooks/" + id + "/" + token, "https://discord.com/api/webhooks/" + id + "/" + token + "/", "HTTPS://DISCORD.COM/api/webhooks/" + id + "/" + token,
            "https://discord.com/api/webhooks/" + id + "/" + token + "/slack", "https://a@discord.com/api/webhooks/" + id + "/" + token,
        })
            Add("webhook", a => DiscordWebhookUrl.Mask(S(a, 0)), url);
        foreach (var e in new[] { "", "*", "air.off", string.Join(",", AlertEvents.All.Select(x => x.Key)), " " + AlertEvents.All[0].Key + " , inconnu,," + AlertEvents.All[1].Key, "inconnu" })
        {
            Add("evenements", a => string.Join(",", AlertEvents.ChosenBy(S(a, 0))), e);
            Add("rangés", a => AlertEvents.ToStored(S(a, 0)!.Split(',')), e);
        }
        foreach (var e in AlertEvents.All)
            Add("evenement", a => { var x = AlertEvents.Find(S(a, 0))!; return $"{x.Label}|{x.Severity}|{AlertEvents.SeverityLabel(x.Severity)}|{x.Help}|{x.RecoveryTitle}|{x.ConfirmSeconds}|{x.OnByDefault}|{x.HasEnd}"; }, e.Key);

        foreach (var m in new[] { null, "", " ", "/", "live", "/live", " /live ", "//live", "live/", "/a b", "/é" }) Add("mount", a => RelayRules.Normalize(S(a, 0)), m);
        foreach (var c in new[] { "RADIO", " Radio Été ", "ma-radio_2" }) Add("mount-station", a => HouseIcecastOptions.MountFor(S(a, 0)!), c);
        foreach (var o in new[]
        {
            new Dictionary<string, string?>(), new() { ["ICECAST_HOST"] = " " }, new() { ["ICECAST_HOST"] = " icecast " }, new() { ["ICECAST_HOST"] = "icecast", ["ICECAST_PORT"] = "8010", ["ICECAST_SOURCE_PASSWORD"] = " secret-de-test ", ["ICECAST_PUBLIC_URL"] = "https://ecoute.exemple.org/" },
            new() { ["ICECAST_HOST"] = "icecast", ["ICECAST_PORT"] = "0" }, new() { ["ICECAST_HOST"] = "icecast", ["ICECAST_PORT"] = "abc", ["ICECAST_SOURCE_USER"] = "studio" }, new() { ["ICECAST_HOST"] = "icecast", ["ICECAST_PORT"] = "70000", ["ICECAST_PUBLIC_URL"] = "  " },
            new() { ["ICECAST_HOST"] = "icecast", ["ICECAST_PUBLIC_URL"] = "ecoute.exemple.org//" },
        })
            Add("maison", a =>
            {
                var h = HouseIcecastOptions.FromConfig(k => a[0]![k]?.GetValue<string>());
                return h is null ? null : $"{h}|{h.Port}|{h.SourceUser}|{h.SourcePassword?.Length}|{h.PublicUrl}|{h.PublicUrlFor("RADIO")}";
            }, o);
        // CountAsync rend null quand la réponse n'est pas lisible.
        string stats(string source) => "{\"icestats\":{\"source\":" + source + "}}";
        foreach (var (json, mount) in new (string, string)[]
        {
            (stats("{\"listenurl\":\"http://h:8000/live\",\"listeners\":7}"), "/live"), (stats("[{\"listenurl\":\"http://h:8000/a\",\"listeners\":1},{\"listenurl\":\"http://h:8000/live\",\"listeners\":9}]"), "live"),
            (stats("[{\"listenurl\":\"http://h:8000/a\",\"listeners\":1}]"), "/live"), ("{\"icestats\":{}}", "/live"), ("pas du json", "/live"), ("{}", "/live"), (stats("[{\"listeners\":3},{\"listenurl\":null}]"), "/live"),
            (stats("{\"listenurl\":\"http://h:8000/live\",\"listeners\":\"7\"}"), "/live"), (stats("{\"listenurl\":\"http://h:8000/LIVE\",\"listeners\":4}"), "/live"),
        })
            Add("icecast", a => { try { return ListenerPoller.ParseIcecast(S(a, 0)!, S(a, 1)!)?.ToString(); } catch (JsonException) { return null; } }, json, mount);
        foreach (var json in new[] { "{\"currentlisteners\":12}", "{\"streams\":[{\"currentlisteners\":3},{\"currentlisteners\":4}]}", "{\"uniquelisteners\":2}", "{}", "[]", "x" })
            Add("shoutcast", a => { try { return ListenerPoller.ParseShoutcast(S(a, 0)!)?.ToString(); } catch (Exception ex) when (ex is JsonException or InvalidOperationException) { return null; } }, json);
        foreach (var html in new[] { "<html><body>5,1,10,100,4,128,Artiste - Titre</body></html>", "5,1,10", "", "<body>x,1</body>", "<HTML><meta><body> 0,1,1,1,0,128,T</body>" })
            Add("shoutcast-v1", a => ListenerPoller.ParseShoutcastV1(S(a, 0)!)?.ToString(), html);
        foreach (double db in new[] { 0, -3.3, -3.25, -3.75, 0.25, 0.75, 99, -99, 1e300 }) Add("niveau", a => StereoToolSettings.ClampOutputGainDb(a[0]!.GetValue<double>()).ToString(System.Globalization.CultureInfo.InvariantCulture), db);
        foreach (var t in new[] { null, "", "x", "-3.5", " 2 ", "1,5", "1e1", "NaN", "-100" }) Add("niveau-lu", a => StereoToolSettings.ParseOutputGainDb(S(a, 0)).ToString(System.Globalization.CultureInfo.InvariantCulture), t);
        foreach (var k in new[] { null, "", "   ", "abc", "<12345678901234567890>", "clé avec\nsaut 1234567890", new string('a', 600), "0123456789abcdef0123456789abcdef" }) Add("licence", a => StereoToolStore.LicenceError(S(a, 0)), k);
        Add("licence-texte", a => StereoToolStore.LicenceText(true, S(a, 0)), "cdef");
        Add("licence-texte", a => StereoToolStore.LicenceText(false, S(a, 0)), (string?)null);
        foreach (var c in new[] { null, "", " ", "DEMO", "demo-1_b", "MA RADIO", "é", new string('A', 33), new string('A', 32), " DEMO " }) Add("code-station", a => StationAdminService.CodeError(S(a, 0)), c);
        foreach (var z in new[] { null, "", "Europe/Paris", "Mars/Olympus", "UTC", " Europe/Brussels " }) Add("fuseau", a => StationAdminService.TimeZoneError(S(a, 0)), z);
        foreach (var k in Enum.GetValues<ItemKind>()) Add("nature", a => MediaLibraryService.KindLabel((ItemKind)I(a, 0)), (int)k);
        foreach (var f in Enum.GetValues<AsRunExportFormat>())
            Add("releve", a => ReportService.FileNameFor(S(a, 0)!, (AsRunExportFormat)I(a, 1), new DateTime(2026, 7, 1), new DateTime(2026, 8, 1)), "RADIO", (int)f);
        var s3 = new AircheckS3Settings { Enabled = true, Endpoint = "https://s3.exemple.org", Bucket = "piges", Prefix = "a/b", AccessKey = "x", SecretKey = "y" };
        foreach (var k in new[] { "a/b/RADIO/2026-07-01/05.mp3", "a/b/RADIO/2026-07-01/24.mp3", "a/b/RADIO/2026-02-30/05.mp3", "a/b/RADIO/2026-07-01/05.wav", "a/b/radio/2026-07-01/05.mp3", "RADIO/2026-07-01/05.mp3", "a/b/RADIO/2026-07-01/5.mp3", "a/b/RADIO/2026-07-01/+5.mp3", "a/b/RADIO/2026-07-01/05.mp3x" })
            Add("cle-s3", a => s3.TryParseKey(S(a, 0)!, "RADIO", ".mp3", out var date, out int hour) ? $"{date:yyyy-MM-dd} {hour}" : "non", k);
        Add("cle-s3-ecrite", a => s3.KeyFor(S(a, 0)!, new DateOnly(2026, 7, 1), I(a, 1), ".mp3"), "RADIO", 5);
        Add("s3-texte", _ => $"{s3}|{new AircheckS3Settings { Endpoint = "http://a", Bucket = "b" }}");
        foreach (var (a1, b1) in new[] { ("1.2.3", "1.2.3"), ("1.2.3", "1.2.10"), ("1.10.0", "1.9.9"), ("1.2.3-beta.1", "1.2.3"), ("1.2", "1.2.0"), ("x", "1.0"), ("2.0.0", "10.0.0"), ("1.2.3.4", "1.2.3.5") })
            Add("versions", a => Math.Sign(PosteFeedMirror.Compare(S(a, 0)!, S(a, 1)!)).ToString(), a1, b1);
        string sha = new('a', 64);
        string setup = "{\"name\":\"a-Setup.exe\",\"size\":12,\"sha256\":\"" + sha + "\"}", releases = "{\"name\":\"releases.stable.json\",\"size\":3,\"sha256\":\"" + sha.ToUpperInvariant() + "\"}";
        string manifest(string files, string version = "1.2.3", string channel = "stable") => "{\"channel\":\"" + channel + "\",\"version\":\"" + version + "\",\"commit\":\"abc\",\"builtUtc\":\"2026-07-01T10:00:00Z\",\"contractMajor\":1,\"contractMinor\":40,\"files\":[" + files + "]}";
        foreach (var raw in new[]
        {
            manifest(setup + "," + releases), manifest(setup), manifest(""), manifest(releases + "," + releases), manifest(releases, "../1"), manifest(releases, "1.2.3-beta.1"), manifest(releases, channel: "beta"),
            manifest(releases + "," + setup.Replace("a-Setup.exe", "../a.exe")), manifest(releases + "," + setup.Replace("a-Setup.exe", "poste.stable.json")), manifest(releases + "," + setup.Replace("a-Setup.exe", "a..b")), manifest(releases + "," + setup.Replace("12", "0")),
            manifest(releases + "," + setup.Replace(sha, "court")), "{}", "[]", "x", "null", "{\"channel\":\"stable\",\"version\":\"1.2.3\"}", "{\"CHANNEL\":\"stable\",\"Version\":\"1.2.3\",\"files\":[" + releases + "]}",
        })
            Add("manifeste", a =>
            {
                try { var m = PosteFeedMirror.Parse(S(a, 0)!, "stable"); return $"{m.Channel}|{m.Version}|{m.Commit}|{m.BuiltUtc:yyyy-MM-dd HH:mm:ss}|{m.ContractMajor}.{m.ContractMinor}|{string.Join(",", m.Files.Select(f => $"{f.Name}:{f.Size}:{f.Sha256}"))}"; }
                catch (InvalidDataException ex) { return "REFUS " + (ex.Message.StartsWith("manifeste illisible", StringComparison.Ordinal) ? "manifeste illisible" : ex.Message); }
            }, raw);
        return Task.CompletedTask;
    }

    // ------------------------------------------------------------------ alerts

    /// <summary>« probleme|cle|station|sujet|detail|seconde », « retabli|… », « annule|… », « passe|cle|station||detail|seconde », « tic|seconde » : ce que Discord recevrait.</summary>
    public static Task AlertsAsync()
    {
        using var lines = new Lines("alerts.txt");
        var t0 = new DateTime(2026, 7, 1, 10, 0, 0, DateTimeKind.Utc);
        var station = new AlertStationInfo("RADIO", "Ma *radio*", TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris"));
        var steps = new List<string>();
        var withEnd = AlertEvents.All.Where(e => e.HasEnd).Select(e => e.Key).ToList();
        var without = AlertEvents.All.Where(e => !e.HasEnd).Select(e => e.Key).ToList();
        int t = 0;
        foreach (var k in withEnd) steps.Add($"probleme|{k}|RADIO||détail de {k}|{t}");
        for (int i = 0; i < 6; i++) steps.Add($"tic|{t += 30}");
        foreach (var k in withEnd) steps.Add($"probleme|{k}|RADIO||encore|{t}");
        steps.Add($"tic|{t += 700}");
        steps.Add($"tic|{t += 7200}");
        foreach (var k in withEnd) steps.Add($"retabli|{k}|RADIO||revenu|{t}");
        steps.Add($"tic|{t += 30}");
        foreach (var k in without) { steps.Add($"passe|{k}|RADIO||un <@1> **détail** de {k}|{t}"); steps.Add($"passe|{k}|||sur le serveur|{t}"); }
        steps.Add($"tic|{t += 30}");
        // Panne breve : ouverte et finie dans le delai de regroupement.
        steps.Add($"probleme|{withEnd[0]}|RADIO||bref|{t}"); steps.Add($"retabli|{withEnd[0]}|RADIO||fini|{t + 8}"); steps.Add($"tic|{t += 40}"); steps.Add($"tic|{t += 40}");
        // Va-et-vient.
        for (int i = 0; i < 8; i++) { steps.Add($"probleme|{withEnd[1]}|RADIO|sujet|oscille {i}|{t += 5}"); steps.Add($"retabli|{withEnd[1]}|RADIO|sujet||{t += 5}"); steps.Add($"tic|{t += 1}"); }
        steps.Add($"probleme|{withEnd[1]}|RADIO|sujet|reste|{t += 5}");
        for (int i = 0; i < 5; i++) steps.Add($"tic|{t += 60}");
        steps.Add($"annule|{withEnd[1]}|RADIO|sujet||{t}"); steps.Add($"tic|{t += 60}");
        for (int i = 0; i < 5; i++) steps.Add($"passe|{without[0]}|RADIO||répété {i}|{t += 1}");
        steps.Add($"tic|{t += 60}"); steps.Add($"tic|{t += 3600}");
        steps.Add($"probleme|{withEnd[0]}|AILLEURS|||{t}"); steps.Add($"tic|{t += 300}");

        var grouper = new AlertGrouper(TimeSpan.FromSeconds(20));
        for (int i = 0; i < steps.Count; i++)
        {
            var p = steps[i].Split('|');
            string got = "";
            if (p[0] == "tic")
            {
                var notices = grouper.Tick(t0.AddSeconds(int.Parse(p[1])));
                got = notices.Count == 0 ? "" : DiscordAlertMessage.Payload(notices.Select(n => DiscordAlertMessage.Build(n, n.StationCode == "RADIO" ? station : null)));
            }
            else
            {
                var ev = AlertEvents.Find(p[1])!;
                var at = t0.AddSeconds(int.Parse(p[5]));
                string? code = p[2].Length == 0 ? null : p[2], detail = p[4].Length == 0 ? null : p[4];
                grouper.Feed(p[0] switch
                {
                    "probleme" => AlertSignal.Problem(ev, code, detail, p[3], atUtc: at),
                    "retabli" => AlertSignal.Resolved(ev, code, detail, p[3], at),
                    "annule" => AlertSignal.Cancelled(ev, code, p[3], at),
                    _ => AlertSignal.Occurred(ev, code, detail, at),
                });
            }
            lines.Add(steps[i], got);
        }
        lines.Add("essai|Salon @everyone", DiscordAlertMessage.TestPayload("Salon @everyone", t0));
        return Task.CompletedTask;
    }

    // ------------------------------------------------------------------ secrets

    /// <summary>Texte chiffré par la version Rust (test « write_a_secret_for_the_reference ») : la version C# doit le relire.</summary>
    private const string WrittenByRust = "v1.N6cOAOAw0AMFKL4d.CHaPkr3CtJBJoWbh0IkNXQ==.370WASCF7A6DAazyMSoDrqbOgwU=";

    public static Task SecretsAsync()
    {
        using var lines = new Lines("secrets.txt");
        const string configured = "une-cle-de-test-de-plus-de-32-caracteres-é";
        var box = ServerSecretBox.FromConfiguration("  " + configured + " ", null);
        foreach (var text in new[] { "", "secret-de-test", "é🎵 accents", new string('z', 300) }) lines.Add("cle " + text, box.Protect(text, "essai"));
        string dir = Directory.CreateTempSubdirectory("radio-ref-").FullName;
        try
        {
            var file = ServerSecretBox.FromConfiguration(null, dir);
            lines.Add("fichier", File.ReadAllText(Path.Combine(dir, ServerSecretBox.KeyFileName)));
            lines.Add("droits", Convert.ToString((int)File.GetUnixFileMode(Path.Combine(dir, ServerSecretBox.KeyFileName)), 8));
            lines.Add("depuis fichier", file.Protect("secret-de-test", "essai"));
            File.WriteAllText(Path.Combine(dir, ServerSecretBox.KeyFileName), "pas du base64 !");
            lines.Add("probleme illisible", ServerSecretBox.FromConfiguration(null, dir).Problem);
            File.WriteAllText(Path.Combine(dir, ServerSecretBox.KeyFileName), "YWJj");
            lines.Add("probleme court", ServerSecretBox.FromConfiguration(null, dir).Problem);
            lines.Add("probleme trop courte", ServerSecretBox.FromConfiguration("court", dir).Problem);
            lines.Add("probleme rien", ServerSecretBox.FromConfiguration(null, null).Problem);
        }
        finally { Directory.Delete(dir, true); }
        lines.Add("rust " + WrittenByRust, box.TryUnprotect(WrittenByRust, "essai", out var read) ? read : "(illisible)");
        return Task.CompletedTask;
    }

    // ------------------------------------------------------------------ reports

    public static Task ReportsAsync()
    {
        using var lines = new Lines("reports.txt");
        var paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");
        var from = new DateTime(2026, 7, 1, 0, 0, 0, DateTimeKind.Utc);
        AsRunReportLineDto Line(int s, ItemKind kind, string title, string artist, string? extra, int played, string? note = null, int? start = null, int? end = null)
        {
            var at = from.AddSeconds(s);
            return new(at, TimeZoneInfo.ConvertTimeFromUtc(at, paris), kind, title, artist, extra, extra, null, extra, extra is null ? null : "FRX012600001", played, played + 1000, "server", note, start, end);
        }
        var rows = new List<AsRunReportLineDto>
        {
            Line(0, ItemKind.Music, "Titre", "Artiste", "Auteur", 180_000, null, 10, 12), Line(200, ItemKind.Jingle, "Point; virgule \"guillemets\"", "", null, 499),
            Line(300, ItemKind.Music, "Saut\r\nde ligne", "É & <C>", " espace ", 3_661_500, "note ' \t é", 0, null), Line(5000, ItemKind.Ad, "=1+1", "+33", "@x", 0), Line(6000, ItemKind.Music, "🎵", "日本", "", 59_999, ""),
        };
        lines.Add("lignes", JsonSerializer.Serialize(rows, Web));
        foreach (var f in Enum.GetValues<AsRunExportFormat>())
        {
            lines.Add("rendu " + (int)f, ReportService.Export(rows, f, "RADIO", from, from.AddDays(1), paris));
            lines.Add("vide " + (int)f, ReportService.Export(new List<AsRunReportLineDto>(), f, "R&B", from, from.AddDays(1), paris));
        }
        return Task.CompletedTask;
    }

    // ------------------------------------------------------------------ mairlist

    private static MairListSnapshot Snapshot() => new()
    {
        Folders =
        {
            new(10, null, "Music library"), new(11, 10, "Power"), new(12, 10, "Recurrents"), new(13, 10, "Trash"),
            new(20, null, "Station imaging"), new(21, 20, "Sweepers night"), new(22, 20, "Top horaire"),
            new(30, null, "Advertising"), new(40, null, "Divers"), new(41, 40, "Concerts"),
        },
        Storages = { new(1, "Songs", @"\\nas\audio\songs"), new(2, "Jingles", @"\\nas\audio\jingles"), new(3, "Spots", @"\\nas\audio\spots") },
        Items =
        {
            new(1, "Song A", "Artist", "Music", 180, 180, null, null, 1, "a.mp3", null, null),
            new(2, "Song B", "Artist", "Music", 180, 180, null, null, 1, "b.mp3", null, null),
        },
        ItemFolders = { new(1, 11), new(1, 12), new(2, 12), new(2, 13) },
        Subplaylists = { new(1, "Break :20", 90), new(2, "Commercial break H40", 120), new(3, "Specials", 0) },
        MusicTemplates = { new(1, "DAY", "<TDBMusicTemplate><BlockConfig Block=\"1\"><BlockConfigItem Folder=\"12\"/><BlockConfigItem Folder=\"11\"/></BlockConfig></TDBMusicTemplate>") },
    };

    private const string Mapping = """
        {
          // commentaires et virgules finales admis
          "folders": { "40": "News", "concerts": "Music", "Trash": "Other", },
          "storages": { "spots": "Jingle" },
          "rootRules": [ { "match": "divers|misc", "kind": "Bed" } ],
          "subfolderRules": [ { "match": "power", "kind": "Id" } ],
          "rotationFolders": [ "11", "Recurrents" ],
          "screenCodePrefix": "pub",
          "screens": { "Specials": { "code": "spec", "minute": 50 }, "2": { "minute": 41 } }
        }
        """;

    /// <summary>La lecture d'une vraie base source : `RADIO_TEST_MARIADB` (chaîne de connexion d'un serveur jetable, sans base), sinon la section est passée.</summary>
    public static async Task MairListSourceAsync()
    {
        if (Environment.GetEnvironmentVariable("RADIO_TEST_MARIADB") is not { Length: > 0 } server) { Console.WriteLine("mairlist-source : RADIO_TEST_MARIADB absente, section passée"); return; }
        string name = "radio_ref_" + Guid.NewGuid().ToString("N");
        await using var c = new MySqlConnector.MySqlConnection(server);
        await c.OpenAsync();
        async Task Run(string sql) { await using var cmd = c.CreateCommand(); cmd.CommandText = sql; await cmd.ExecuteNonQueryAsync(); }
        await Run($"CREATE DATABASE `{name}` CHARACTER SET utf8mb4");
        try
        {
            await Run($"USE `{name}`");
            foreach (var sql in File.ReadAllText(Path.Combine(Program.OutDir, "../migration/mairlist_src.sql")).Split(";\n", StringSplitOptions.RemoveEmptyEntries)) await Run(sql);
            using var lines = new Lines("mairlist-source.txt");
            var source = new MairListSource($"{server};Database={name}");
            var s = await source.LoadAsync();
            string D(DateTime? d) => d is { } v ? v.ToString("yyyy-MM-dd HH:mm:ss") : "";
            string N(double? v) => v?.ToString("R", System.Globalization.CultureInfo.InvariantCulture) ?? "";
            string O(string? v) => v is null ? "(null)" : v;
            void Add<T>(string table, IEnumerable<T> rows, Func<T, string> row) { int i = 0; foreach (var r in rows) lines.Add($"{table} {++i}", row(r)); }
            Add("dossier", s.Folders, f => $"{f.Idx}|{f.Parent}|{f.Name}");
            Add("stockage", s.Storages, f => $"{f.Idx}|{f.Name}|{f.DefaultLocation}");
            Add("element", s.Items, f => $"{f.Idx}|{f.Title}|{f.Artist}|{f.Type}|{N(f.Duration)}|{N(f.TotalDuration)}|{N(f.Amplification)}|{O(f.Comment)}|{f.Storage}|{O(f.Filename)}|{O(f.XmlData)}|{D(f.Created)}");
            Add("rangement", s.ItemFolders, f => $"{f.Item}|{f.Folder}");
            Add("repere", s.Cues, f => $"{f.Item}|{f.Type}|{N(f.Value)}");
            Add("attribut", s.Attributes, f => $"{f.Item}|{f.Name}|{f.Value}");
            Add("restriction", s.Restrictions, f => $"{f.Item}|{f.Hours}|{D(f.NotBefore)}|{D(f.NotAfter)}");
            Add("reglage", s.Config, f => $"{f.Name}|{f.Value}");
            Add("reglage-dossier", s.FolderConfig, f => $"{f.Folder}|{f.Name}|{f.Value}");
            Add("ecran", s.Subplaylists, f => $"{f.Idx}|{f.Name}|{f.TargetDurationSec}");
            Add("modele", s.Templates.Concat(s.MusicTemplates), f => $"{f.Idx}|{f.Name}|{f.Xml}");
            Add("affectation", s.TemplateAssignments.Concat(s.MusicTemplateAssignments), f => $"{f.Subplaylist}|{f.Condition}|{f.Weekday}|{f.Hour}|{f.Template}");
            Add("campagne", s.Campaigns, f => $"{f.Item}|{f.Campaign}|{O(f.Description)}|{f.Priority}|{D(f.NotBefore)}|{D(f.NotAfter)}|{(f.Enabled ? "true" : "false")}");
            Add("passage", s.CampaignEntries, f => $"{f.Item}|{f.Campaign}|{f.Weekday}|{f.Hour}|{f.Block}");
            foreach (var (label, from) in new (string, DateTime?)[] { ("diffuse", null), ("diffuse-depuis", new DateTime(2020, 1, 5, 8, 0, 1)) })
            {
                var rows = new List<MlPlayLog>();
                await foreach (var l in source.PlayLogAsync(from)) rows.Add(l);
                Add(label, rows, l => $"{D(l.StartLocal)}|{O(l.Studio)}|{l.Item}|{O(l.UniqueId)}|{N(l.Duration)}|{l.ListenersStart}|{l.ListenersStop}");
            }
        }
        finally { await Run($"DROP DATABASE `{name}`"); }
    }

    public static Task MairListAsync()
    {
        using var lines = new Lines("mairlist.txt");
        var s = Snapshot();
        foreach (var (name, m) in new[] { ("deduite", new MairListMapping()), ("fichier", MairListMapping.Parse(Mapping)) })
        {
            lines.Add("decrire " + name, m.Describe(s));
            lines.Add("raisons " + name, string.Join("|", m.ResolveFolders(s.Folders).Values.Select(d => $"{d.Folder.Idx}:{d.Reason}:{(d.Explicit ? "true" : "false")}")));
        }
        foreach (var n in new[]
        {
            "1 Nouveauté", "01 - Été 80's", "GOLD", " espaces   multiples ", "", "___", "12", "Œuvres & Co", "R&B / Soul", "A-B_C.D", "Très long nom de dossier avec beaucoup de mots", "日本語", "3 - 4 Stars", "ß straße", "tab\tet",
        })
        {
            lines.Add("code " + n, MairListImporter.Slug(n));
            lines.Add("court " + n, MairListImporter.Slug(n, 8));
        }
        foreach (var n in new[] { "Ecran pub H15", "PUB - H45", "Écran de 14h30", "Break :20", "h05 matin", "Hebdo spécial", "Écran H75", "Spécial 2 h", "H5", ":5", "12:30:45", "h 15", "14H30 et h45", "" })
            lines.Add("minute " + n, MairListMapping.MinuteFromName(n)?.ToString() ?? "aucune");
        return Task.CompletedTask;
    }
}
