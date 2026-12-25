using System.Globalization;
using System.Net;
using System.Net.Security;
using System.Net.Sockets;
using System.Net.WebSockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio;
using Radio.Audio.Analysis;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Hosting;
using Radio.Server.Api.Oidc;
using Radio.Server.Api.Security;
using Radio.Server.Core.Security;
using Radio.Server.Data;

/// <summary>Base SQLite dans un dossier temporaire, avec les réglages du serveur.</summary>
internal sealed class TempDb : IDisposable
{
    public readonly string Dir = Directory.CreateTempSubdirectory("reference-server-api-").FullName;
    private readonly DbContextOptions<RadioDbContext> _options;
    public string File => Path.Combine(Dir, "radio.db");

    public TempDb()
    {
        _options = OptionsFor(File);
        using var db = Db();
        db.Database.EnsureCreated();
    }

    public static DbContextOptions<RadioDbContext> OptionsFor(string file)
    {
        var b = new DbContextOptionsBuilder<RadioDbContext>();
        RadioDbOptions.Configure(b, DbProvider.Sqlite, new SqliteConnectionStringBuilder { DataSource = file }.ToString());
        return b.Options;
    }

    public RadioDbContext Db() => new(_options);

    public void Dispose()
    {
        SqliteConnection.ClearAllPools();
        Directory.Delete(Dir, true);
    }
}

/// <summary>
/// Joue un scénario : une ligne JSON par étape, la première étant la configuration du serveur. Le jeu est décrit en tête de tests/scenario.rs, qui rejoue les mêmes
/// étapes contre le serveur Rust et doit obtenir le même texte.
/// </summary>
internal sealed class Scenario
{
    private static readonly JsonSerializerOptions Web = new(JsonSerializerDefaults.Web);
    public static readonly byte[] SecretsKey = Enumerable.Range(1, 32).Select(i => (byte)i).ToArray();

    /// <summary>Valeurs retenues, la dernière à la fin : deux jetons de la même seconde sont égaux, le plus récent donne son nom.</summary>
    private readonly List<(string Name, string Value)> _vars = new();
    private readonly StringBuilder _out = new();
    private DateTime? _clock;
    private TempDb _db = null!;
    private ApiServer _api = null!;
    private StationHost? _host;
    /// <summary>Valeurs JSON qui changent d'une fois à l'autre (positions, durées) : « hide » de la configuration, puis de l'étape.</summary>
    private string[] _hidden = Array.Empty<string>();
    private readonly Dictionary<string, ClientWebSocket> _sockets = new();

    public async Task<string> PlayAsync(string file)
    {
        using var db = _db = new TempDb();
        var lines = System.IO.File.ReadLines(file).Where(l => l.Trim().Length > 0 && !l.StartsWith('#')).ToList();
        var options = JsonDocument.Parse(lines[0]).RootElement;
        foreach (string line in lines.Skip(1).TakeWhile(l => l.StartsWith("{\"station\"") || l.StartsWith("{\"user\"")))
            await SeedAsync(JsonDocument.Parse(line).RootElement);
        Keep("dir", db.Dir);
        _hidden = Names(options, "hide");
        _api = await StartAsync(options);
        Keep("port", _api.BaseAddress.Port.ToString(CultureInfo.InvariantCulture));
        if (_api.HttpsAddress is { } https) Keep("tls_port", https.Port.ToString(CultureInfo.InvariantCulture));
        if (_api.TlsFingerprint is { } print) Keep("fingerprint", print);
        try
        {
            foreach (string line in lines.Skip(1).SkipWhile(l => l.StartsWith("{\"station\"") || l.StartsWith("{\"user\"")))
            {
                try { await StepAsync(JsonDocument.Parse(Fill(line)).RootElement); }
                catch (Exception e) { throw new InvalidOperationException($"{Path.GetFileName(file)}, étape {line}", e); }
            }
        }
        finally
        {
            await _api.DisposeAsync();
            if (_host is not null) await _host.DisposeAsync();
        }
        return _out.ToString();
    }

    private void Keep(string name, string value)
    {
        _vars.RemoveAll(v => v.Name == name);
        _vars.Add((name, value));
    }

    private string Kept(string name) => _vars.Where(v => v.Name == name).Select(v => v.Value).SingleOrDefault() ?? throw new InvalidOperationException("valeur inconnue : " + name);

    private async Task<ApiServer> StartAsync(JsonElement o)
    {
        string? Text(string name) => o.TryGetProperty(name, out var v) ? v.GetString() : null;
        double? Number(JsonElement e, string name) => e.TryGetProperty(name, out var v) ? v.GetDouble() : null;
        if (Text("clock") is { } start) _clock = DateTime.Parse(start, CultureInfo.InvariantCulture, DateTimeStyles.AdjustToUniversal | DateTimeStyles.AssumeUniversal);
        LoginThrottleOptions? Throttle(JsonElement e) => e.TryGetProperty("throttle", out var t)
            ? new((int)(Number(t, "account") ?? 5), (int)(Number(t, "address") ?? 20), TimeSpan.FromSeconds(Number(t, "window") ?? 900), TimeSpan.FromSeconds(Number(t, "lock") ?? 900))
            : null;
        OidcOptions? oidc = null;
        if (o.TryGetProperty("oidc", out var s))
        {
            var clients = s.GetProperty("clients").EnumerateArray().Select(c =>
            {
                string id = c.GetProperty("id").GetString()!, secret = Path.Combine(_db.Dir, id + ".secret");
                System.IO.File.WriteAllText(secret, c.GetProperty("secret").GetString());
                string? At(string name) => c.TryGetProperty(name, out var v) ? v.GetString() : null;
                return new OidcClient(id, At("redirect")!, secret, At("minRole") is { } r ? Enum.Parse<UserRole>(r) : null, At("label"), At("url"));
            }).ToArray();
            oidc = new(s.GetProperty("issuer").GetString()!, s.GetProperty("domain").GetString()!, clients, PlainBackchannel: s.TryGetProperty("plain", out var p) && p.GetBoolean(), Throttle: Throttle(s));
        }
        bool totp = o.TryGetProperty("totp", out var on) && on.GetBoolean();
        var opts = new ApiOptions("127.0.0.1", 0, Text("jwt") ?? "secret-de-test-suffisamment-long",
            Tls: Text("tls") ?? "off", TlsPort: 0, TlsDirectory: Path.Combine(_db.Dir, "tls"), Http: Text("http") ?? "public",
            TrustedProxies: Text("trusted"), LoginThrottle: Throttle(o), Oidc: oidc, Totp: totp, TotpClockForTests: _clock is null ? null : () => _clock.Value,
            TotpReverify: Number(o, "reverify") is { } r ? TimeSpan.FromSeconds(r) : null, SessionRemember: Number(o, "remember") is { } m ? TimeSpan.FromSeconds(m) : null);
        bool On(string name) => o.TryGetProperty(name, out var v) && v.GetBoolean();
        string Folder(string name) => Directory.CreateDirectory(Path.Combine(_db.Dir, name)).FullName;
        if (Text("air") is { } code)
        {
            Station station;
            using (var db = _db.Db()) station = await db.Stations.AsNoTracking().SingleAsync(x => x.Code == code);
            _host = await StationHost.StartAsync(station, new StationHostOptions
            {
                FfmpegPath = "ffmpeg", InstanceId = "test", LoggerRoot = Path.Combine(_db.Dir, "logger"), VoiceTrackRoot = Path.Combine(_db.Dir, "vt"), StereoToolRoot = Path.Combine(_db.Dir, "stereotool"),
                Encoders = On("encoders"), AudioLogger = On("logger"), AutoLoad = false, AutoGenerate = false, CheckFilesExist = false, HookDirectory = Path.Combine(_db.Dir, "hooks"),
                Engine = new AudioEngineOptions(PlayerRingSeconds: 1), StatusLineEvery = TimeSpan.FromHours(1), EncoderReloadEvery = TimeSpan.FromHours(1),
            }, _db.Db);
        }
        var context = new ApiContext
        {
            Db = _db.Db, VoiceTrackRoot = Path.Combine(_db.Dir, "vt"), ServerVersion = "test", Secrets = ServerSecretBox.FromKey(SecretsKey), Hosting = new SingleStationHosting(_host?.Runtime),
            MediaRoot = On("media") ? Folder("media") : null, UpdatesRoot = On("updates") ? Folder("updates") : null,
            Analyzer = On("media") ? new AudioAnalyzer(new Radio.Audio.Decoding.FfmpegDecoderFactory("ffmpeg")) : null,
        };
        return await ApiServer.StartAsync(opts, context, NullLoggerFactory.Instance);
    }

    private async Task SeedAsync(JsonElement step)
    {
        if (step.TryGetProperty("station", out var station))
        {
            using var db = _db.Db();
            db.Stations.Add(new Station { Code = station.GetProperty("code").GetString()!, Name = station.GetProperty("name").GetString()!, IsEnabled = !station.TryGetProperty("off", out _) });
            await db.SaveChangesAsync();
        }
        else await new UserService(_db.Db).UpsertAsync(step.GetProperty("user").Deserialize<UserUpsertRequest>(Web)!);
    }

    private async Task StepAsync(JsonElement step)
    {
        string kind = step.EnumerateObject().First().Name;
        var value = step.GetProperty(kind);
        switch (kind)
        {
            case "station" or "user": await SeedAsync(step); break;
            case "clock": _clock = _clock!.Value.AddSeconds(value.GetDouble()); break;
            case "sql":
                using (var db = _db.Db()) await db.Database.ExecuteSqlRawAsync(value.GetString()!.Replace("{", "{{").Replace("}", "}}"));
                break;
            case "dump": await DumpAsync(value.GetString()!, step); break;
            case "jwt":
                // Un jeton porteur a trois morceaux, celui de la deuxième étape deux ; le dernier est la signature.
                foreach (string part in value.GetString()!.Split('.').SkipLast(1))
                    _out.Append(Regex.Replace(Mask(Encoding.UTF8.GetString(FromBase64Url(part))), "\"(st|n|sid)\":\"([^\"]*)\"", m => $"\"{m.Groups[1].Value}\":\"<{m.Groups[2].Length}>\"")).Append('\n');
                _out.Append('\n');
                break;
            case "let":
                foreach (var v in value.EnumerateObject()) Keep(v.Name, v.Value.GetString()!);
                break;
            case "login": await WebLoginAsync(value, step); break;
            case "file": WriteFile(Path.Combine(_db.Dir, value.GetString()!), step); break;
            case "wait": await Task.Delay(value.GetInt32()); break;
            case "ws":
                var socket = _sockets[step.GetProperty("name").GetString()!] = new ClientWebSocket();
                await socket.ConnectAsync(new Uri($"ws://127.0.0.1:{_api.BaseAddress.Port}{value.GetString()}"), CancellationToken.None);
                break;
            case "read": await ReadAsync(_sockets[value.GetString()!], step); break;
            default: await RequestAsync(kind, value.GetString()!, step); break;
        }
    }

    private static string[] Names(JsonElement e, string name) => e.TryGetProperty(name, out var v) ? v.EnumerateArray().Select(x => x.GetString()!).ToArray() : Array.Empty<string>();

    /// <summary><c>"seconds"</c> : un son WAV de cette durée ; <c>"text"</c> : ce texte.</summary>
    private static void WriteFile(string path, JsonElement step)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        if (step.TryGetProperty("text", out var text)) { System.IO.File.WriteAllText(path, text.GetString(), new UTF8Encoding(false)); return; }
        int frames = (int)(step.GetProperty("seconds").GetDouble() * 48000);
        using var w = new BinaryWriter(System.IO.File.Create(path));
        w.Write("RIFF"u8); w.Write(36 + frames * 4); w.Write("WAVEfmt "u8); w.Write(16); w.Write((short)1); w.Write((short)2); w.Write(48000); w.Write(48000 * 4); w.Write((short)4); w.Write((short)16);
        w.Write("data"u8); w.Write(frames * 4);
        // Signal carré à 480 Hz : entiers seuls, les mêmes octets partout.
        for (int i = 0; i < frames; i++) { short v = (short)(i / 50 % 2 == 0 ? 8000 : -8000); w.Write(v); w.Write(v); }
    }

    /// <summary>Attend un message de ce type (les autres passent), ou la fermeture : <c>"until"</c>.</summary>
    private async Task ReadAsync(ClientWebSocket socket, JsonElement step)
    {
        string type = step.GetProperty("until").GetString()!;
        string? holding = step.TryGetProperty("holding", out var h) ? h.GetString() : null;
        using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(30));
        var buffer = new byte[1 << 20];
        while (true)
        {
            int length = 0;
            WebSocketReceiveResult r;
            do { r = await socket.ReceiveAsync(new ArraySegment<byte>(buffer, length, buffer.Length - length), limit.Token); length += r.Count; } while (!r.EndOfMessage);
            if (r.MessageType == WebSocketMessageType.Close)
            {
                if (type != "close") throw new InvalidOperationException($"fermé {r.CloseStatus} avant {type}");
                await socket.CloseOutputAsync(WebSocketCloseStatus.NormalClosure, null, limit.Token);
                _out.Append($"== ws fermé\n{(int)r.CloseStatus!} {r.CloseStatusDescription}\n\n");
                return;
            }
            string text = Encoding.UTF8.GetString(buffer, 0, length);
            if (!text.StartsWith($"{{\"type\":\"{type}\"", StringComparison.Ordinal) || holding is not null && !text.Contains(holding, StringComparison.Ordinal)) continue;
            _out.Append("== ws ").Append(type).Append('\n').Append(Hide(Mask(text), step)).Append("\n\n");
            return;
        }
    }

    private IEnumerable<string> HiddenIn(JsonElement step) => _hidden.Concat(step.ValueKind == JsonValueKind.Object ? Names(step, "hide") : Array.Empty<string>());

    private bool IsHidden(string header, JsonElement step) => HiddenIn(step).Contains(header);

    private string Hide(string text, JsonElement step)
    {
        foreach (string name in HiddenIn(step))
            text = Regex.Replace(text, $"\"{name}\": ?(\"[^\"]*\"|-?[0-9][-+.0-9eE]*|true|false)", $"\"{name}\":\"…\"");
        return text;
    }

    /// <summary>« {nom} », « {totp:secret} » (le code du moment), « {totp:secret:-1} » (celui d'un pas voisin), « {url:nom} » (échappé pour une adresse).</summary>
    private string Fill(string line) => Regex.Replace(line, @"\{([a-z_0-9]+)(?::([a-z_0-9]+))?(?::([-+]?\d+))?\}", m =>
    {
        string name = m.Groups[1].Value, arg = m.Groups[2].Value;
        return name switch
        {
            "totp" => Totp.Code(Totp.FromBase32(Kept(arg)), Totp.StepAt(_clock!.Value) + (m.Groups[3].Success ? int.Parse(m.Groups[3].Value, CultureInfo.InvariantCulture) : 0)),
            "url" => Uri.EscapeDataString(Kept(arg)),
            _ => Kept(name).Replace("\\", "\\\\").Replace("\"", "\\\""),
        };
    });

    /// <summary>Texte comparable : valeurs retenues par leur nom, dates proches de maintenant par leur écart.</summary>
    private string Mask(string text)
    {
        foreach (var (name, value) in Enumerable.Reverse(_vars).OrderByDescending(v => v.Value.Length))
            if (value.Length > 0) text = text.Replace(value, "<" + name + ">", StringComparison.Ordinal);
        var now = DateTime.UtcNow;
        string? Near(DateTime at)
        {
            double minutes = Math.Round((at - now).TotalMinutes);
            return Math.Abs(minutes) > 400 * 1440 ? null : minutes == 0 ? "<now>" : $"<now{(minutes > 0 ? "+" : "")}{minutes.ToString(CultureInfo.InvariantCulture)}min>";
        }
        text = Regex.Replace(text, @"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?Z?", m =>
            Near(DateTime.Parse(m.Value, CultureInfo.InvariantCulture, DateTimeStyles.AdjustToUniversal | DateTimeStyles.AssumeUniversal)) ?? m.Value);
        text = Regex.Replace(text, @"(?<![0-9A-Za-z])\d{10}(?![0-9A-Za-z])", m => Near(DateTime.UnixEpoch.AddSeconds(long.Parse(m.Value, CultureInfo.InvariantCulture))) ?? m.Value);
        text = Regex.Replace(text, @"\b\d\d/\d\d à \d\d:\d\d", "<jour>");
        text = Regex.Replace(text, @"\b(en|après) \d+,\d s", "$1 … s");
        text = Regex.Replace(text, @"\b\d\d:\d\d:\d\d UTC", "<heure> UTC");
        text = Regex.Replace(text, "\"qrRows\":\\[[^\\]]*\\]", "\"qrRows\":[]");
        return Regex.Replace(text, "\"uptimeSeconds\":\\d+", "\"uptimeSeconds\":0");
    }

    private async Task DumpAsync(string sql, JsonElement step)
    {
        using var db = _db.Db();
        await using var connection = db.Database.GetDbConnection();
        await connection.OpenAsync();
        await using var command = connection.CreateCommand();
        command.CommandText = sql;
        await using var reader = await command.ExecuteReaderAsync();
        while (await reader.ReadAsync())
            _out.Append("| ").Append(Hide(Mask(string.Join(" | ", Enumerable.Range(0, reader.FieldCount).Select(i => reader.IsDBNull(i) ? "<null>" : Convert.ToString(reader.GetValue(i), CultureInfo.InvariantCulture)))), step)).Append('\n');
        _out.Append('\n');
    }

    private async Task RequestAsync(string method, string target, JsonElement step)
    {
        var headers = new List<(string Name, string Value)> { ("Host", "radio.test"), ("X-Radio-Contract", ContractVersion.Full), ("Connection", "close") };
        void Set(string name, string? value)
        {
            headers.RemoveAll(h => h.Name.Equals(name, StringComparison.OrdinalIgnoreCase));
            if (value is not null) headers.Add((name, value));
        }
        string body = "";
        if (step.TryGetProperty("body", out var json)) { Set("Content-Type", "application/json"); body = json.GetRawText(); }
        if (step.TryGetProperty("text", out var raw)) body = raw.GetString()!;
        if (step.TryGetProperty("form", out var form))
        {
            Set("Content-Type", "application/x-www-form-urlencoded");
            body = string.Join('&', form.EnumerateObject().Select(f => f.Name + "=" + Uri.EscapeDataString(f.Value.GetString()!)));
        }
        if (step.TryGetProperty("as", out var token)) Set("Authorization", "Bearer " + token.GetString());
        if (step.TryGetProperty("cookie", out var cookie)) Set("Cookie", "radio_admin=" + cookie.GetString());
        if (step.TryGetProperty("headers", out var more)) foreach (var h in more.EnumerateObject()) Set(h.Name, h.Value.GetString());
        byte[] content = step.TryGetProperty("send", out var file) ? System.IO.File.ReadAllBytes(Path.Combine(_db.Dir, file.GetString()!)) : Encoding.UTF8.GetBytes(body);
        if (content.Length > 0 || method is "POST" or "PUT") Set("Content-Length", content.Length.ToString(CultureInfo.InvariantCulture));
        bool tls = step.TryGetProperty("tls", out _);
        var response = await Wire.SendAsync(tls ? _api.HttpsAddress!.Port : _api.BaseAddress.Port, tls, method, target, headers, content);
        // Retenu avant d'écrire : la réponse montre déjà les noms.
        if (step.TryGetProperty("keep", out var keep)) foreach (var k in keep.EnumerateObject()) Keep(k.Name, response.Read(k.Value.GetString()!));
        string note = step.TryGetProperty("note", out var n) ? "   (" + n.GetString() + ")" : "";
        Show($"{(tls ? "https " : "")}{method} {target}{note}", response, step: step);
    }

    private static readonly HashSet<string> Transport = new(StringComparer.OrdinalIgnoreCase) { "date", "server", "content-length", "transfer-encoding", "connection" };

    private void Show(string title, Wire response, Func<(string Name, string Value), bool>? only = null, JsonElement step = default)
    {
        _out.Append("== ").Append(Mask(title)).Append('\n').Append(response.Status).Append('\n');
        foreach (var (name, value) in response.Headers.Where(h => !Transport.Contains(h.Name) && (only is null || only(h))).OrderBy(h => h.Name, StringComparer.Ordinal))
            _out.Append(name).Append(": ").Append(IsHidden(name, step) ? "…" : Mask(value)).Append('\n');
        if (response.Body.Length > 0 && only is null)
        {
            string type = response.Header("content-type") ?? "";
            bool text = type.Contains("json") || type.Contains("xml") || type.Contains("mpegurl") || type.StartsWith("text/", StringComparison.Ordinal);
            byte[] content = response.Text();
            if (text) content = Encoding.UTF8.GetBytes(Hide(Mask(Encoding.UTF8.GetString(content)), step));
            text &= response.Header("content-encoding") is null && content.Length < 20_000;
            _out.Append(text ? Encoding.UTF8.GetString(content) : $"<{content.Length} octets, {Convert.ToHexString(SHA256.HashData(content))[..16]}>").Append('\n');
        }
        _out.Append('\n');
    }

    /// <summary>Connexion à l'administration web, par sa page : la réponse et la session qu'elle pose.</summary>
    private async Task WebLoginAsync(JsonElement user, JsonElement step)
    {
        var headers = new List<(string, string)> { ("Host", "radio.test"), ("Connection", "close") };
        int port = _api.BaseAddress.Port;
        var page = await Wire.SendAsync(port, false, "GET", "/admin/login", headers, Array.Empty<byte>());
        string html = Encoding.UTF8.GetString(page.Body);
        string form = Regex.Match(html, "<input[^>]*name=\"__af\"[^>]*value=\"([^\"]+)\"").Groups[1].Value;
        string cookies = string.Join("; ", page.Headers.Where(h => h.Name == "set-cookie").Select(h => h.Value.Split(';')[0]));
        string body = $"Username={Uri.EscapeDataString(user.GetString()!)}&Password={Uri.EscapeDataString(step.GetProperty("password").GetString()!)}&__af={Uri.EscapeDataString(WebUtility.HtmlDecode(form))}";
        headers.AddRange(new[] { ("Cookie", cookies), ("Content-Type", "application/x-www-form-urlencoded"), ("Content-Length", body.Length.ToString(CultureInfo.InvariantCulture)) });
        var response = await Wire.SendAsync(port, false, "POST", "/admin/login", headers, Encoding.UTF8.GetBytes(body));
        Keep(step.GetProperty("as").GetString()!, response.Read("cookie:radio_admin"));
        Show("connexion web de " + user.GetString(), response, h => h.Name is "location" or "cache-control" or "pragma" or "expires" || h is { Name: "set-cookie" } && h.Value.StartsWith("radio_admin", StringComparison.Ordinal));
    }

    public static byte[] FromBase64Url(string s) => Convert.FromBase64String(s.Replace('-', '+').Replace('_', '/').PadRight((s.Length + 3) / 4 * 4, '='));
}

/// <summary>Une réponse HTTP lue telle quelle sur la connexion ; la requête part octet pour octet comme le scénario la décrit.</summary>
internal sealed class Wire
{
    public int Status;
    public readonly List<(string Name, string Value)> Headers = new();
    public byte[] Body = Array.Empty<byte>();

    public string? Header(string name) => Headers.Where(h => h.Name == name).Select(h => h.Value).FirstOrDefault();

    /// <summary>Le corps, décompressé.</summary>
    public byte[] Text()
    {
        Stream? s = Header("content-encoding") switch
        {
            "br" => new System.IO.Compression.BrotliStream(new MemoryStream(Body), System.IO.Compression.CompressionMode.Decompress),
            "gzip" => new System.IO.Compression.GZipStream(new MemoryStream(Body), System.IO.Compression.CompressionMode.Decompress),
            _ => null,
        };
        if (s is null) return Body;
        var all = new MemoryStream();
        s.CopyTo(all);
        return all.ToArray();
    }

    public static async Task<Wire> SendAsync(int port, bool tls, string method, string target, List<(string Name, string Value)> headers, byte[] body)
    {
        using var tcp = new TcpClient();
        await tcp.ConnectAsync(IPAddress.Loopback, port);
        Stream stream = tcp.GetStream();
        if (tls)
        {
            var ssl = new SslStream(stream, false, (_, _, _, _) => true);
            await ssl.AuthenticateAsClientAsync("localhost");
            stream = ssl;
        }
        await using var _ = stream;
        string head = $"{method} {target} HTTP/1.1\r\n" + string.Concat(headers.Select(h => $"{h.Name}: {h.Value}\r\n")) + "\r\n";
        await stream.WriteAsync(Encoding.UTF8.GetBytes(head).Concat(body).ToArray());
        var all = new MemoryStream();
        await stream.CopyToAsync(all);
        return Parse(all.ToArray(), method == "HEAD");
    }

    private static Wire Parse(byte[] bytes, bool noBody)
    {
        int end = bytes.AsSpan().IndexOf("\r\n\r\n"u8);
        var lines = Encoding.UTF8.GetString(bytes, 0, end).Split("\r\n");
        var r = new Wire { Status = int.Parse(lines[0].Split(' ')[1], CultureInfo.InvariantCulture) };
        foreach (string line in lines.Skip(1)) r.Headers.Add((line[..line.IndexOf(':')].ToLowerInvariant(), line[(line.IndexOf(':') + 1)..].Trim()));
        var body = bytes.AsSpan(end + 4);
        if (noBody && body.Length > 0) throw new InvalidOperationException("un corps après HEAD");
        if (r.Header("transfer-encoding") != "chunked") { r.Body = body.ToArray(); return r; }
        var all = new MemoryStream();
        while (true)
        {
            int eol = body.IndexOf("\r\n"u8);
            int size = int.Parse(Encoding.ASCII.GetString(body[..eol]), NumberStyles.HexNumber, CultureInfo.InvariantCulture);
            if (size == 0) break;
            all.Write(body.Slice(eol + 2, size));
            body = body[(eol + 2 + size + 2)..];
        }
        r.Body = all.ToArray();
        return r;
    }

    /// <summary>« a.b.0 » : une valeur du corps JSON ; « location:code » : un paramètre de la redirection ; « location » ; « header:nom » ; « cookie:nom » ; « refresh » : l'adresse d'une page de relais.</summary>
    public string Read(string where)
    {
        if (where.StartsWith("header:", StringComparison.Ordinal)) return Header(where[7..])!;
        if (where == "location") return Header("location")!;
        if (where.StartsWith("location:", StringComparison.Ordinal))
            return Header("location")!.Split('?', 2)[1].Split('&').Select(p => p.Split('=', 2)).Where(p => p[0] == where[9..]).Select(p => Uri.UnescapeDataString(p[1])).First();
        if (where.StartsWith("cookie:", StringComparison.Ordinal))
            return Headers.Where(h => h.Name == "set-cookie" && h.Value.StartsWith(where[7..] + "=", StringComparison.Ordinal)).Select(h => h.Value.Split(';')[0][(where.Length - 7 + 1)..]).First();
        if (where == "refresh") return WebUtility.HtmlDecode(Regex.Match(Encoding.UTF8.GetString(Body), "content=\"0;url=([^\"]+)\"").Groups[1].Value);
        var at = JsonDocument.Parse(Body).RootElement;
        foreach (string key in where.Split('.')) at = int.TryParse(key, NumberStyles.None, CultureInfo.InvariantCulture, out int i) ? at[i] : at.GetProperty(key);
        return at.ValueKind == JsonValueKind.String ? at.GetString()! : at.GetRawText();
    }
}
