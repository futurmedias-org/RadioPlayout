using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Encodings.Web;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Api.Admin;
using Radio.Server.Api.Metrics;
using Radio.Server.Api.Oidc;
using Radio.Server.Api.Security;

/// <summary>Les fonctions pures : units.json porte, par fonction, des listes « arguments, résultat » que tests/units.rs recalcule.</summary>
internal static class Units
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web) { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };
    private static readonly SortedDictionary<string, List<object?[]>> All = new(StringComparer.Ordinal);

    private static void Add(string function, params object?[] argumentsAndResult)
    {
        if (!All.TryGetValue(function, out var list)) All[function] = list = new();
        list.Add(argumentsAndResult);
    }

    private static object Try(Func<object?> run)
    {
        try { return new { ok = run() }; }
        catch (Exception e) { return new { error = e is ArgumentException a ? a.Message : e.GetType().Name }; }
    }

    public static void Write()
    {
        Passwords();
        Codes();
        Texts();
        Returns();
        Oidc();
        Permissions();
        Metrics();
        string text = "{\n" + string.Join(",\n", All.Select(f => $"{JsonSerializer.Serialize(f.Key)}:[\n{string.Join(",\n", f.Value.Select(v => JsonSerializer.Serialize(v, Json)))}\n]")) + "\n}\n";
        File.WriteAllText(Path.Combine(Program.OutDir, "units.json"), text, new UTF8Encoding(false));
    }

    private static void Passwords()
    {
        foreach (string p in new[] { "motdepasse1", "é à 😀 \u0301", "", new string('x', 256) })
        {
            string stored = UserService.Hash(p);
            Add("password_verify", p, stored, UserService.Verify(p, stored));
            Add("password_verify", p + "x", stored, UserService.Verify(p + "x", stored));
        }
        string one = UserService.Hash("a");
        var parts = one.Split('$');
        foreach (string stored in new[] { "", "abc", "pbkdf2$sha256$210000$$", "pbkdf2$sha256$0$" + parts[3] + "$" + parts[4], "pbkdf2$sha256$-1$" + parts[3] + "$" + parts[4], "pbkdf2$sha1$210000$" + parts[3] + "$" + parts[4], "pbkdf2$sha256$abc$x$y",
                     one + "$", one[..^2], "PBKDF2" + one[6..], string.Join('$', parts[0], parts[1], "1000", parts[3], parts[4]) })
            Add("password_verify", "a", stored, UserService.Verify("a", stored));
        // Un ancien réglage : moins d'itérations, une clé d'une autre taille.
        var salt = Convert.FromBase64String(parts[3]);
        string older = "pbkdf2$sha256$1000$" + parts[3] + "$" + Convert.ToBase64String(Rfc2898DeriveBytes.Pbkdf2("a", salt, 1000, HashAlgorithmName.SHA256, 32));
        Add("password_verify", "a", older, UserService.Verify("a", older));
    }

    private static void Codes()
    {
        var secret = Encoding.ASCII.GetBytes("12345678901234567890");
        foreach (long step in new long[] { 0, 1, 37037036, 41152263, 66666666, 666666666, 53978400 })
        {
            Add("totp_code", Totp.ToBase32(secret), step, 6, Totp.Code(secret, step));
            Add("totp_code", Totp.ToBase32(secret), step, 8, Totp.Code(secret, step, 8));
        }
        var random = new Random(42);
        for (int i = 0; i < 40; i++)
        {
            var bytes = new byte[random.Next(0, 40)];
            random.NextBytes(bytes);
            string text = Totp.ToBase32(bytes);
            Add("base32", Convert.ToHexString(bytes), text, Convert.ToHexString(Totp.FromBase32(text)), Totp.GroupKey(text));
        }
        foreach (string text in new[] { "jbsw y3dp-ehpk 3pxp", "JBSWY3DP====", "0189", "é", "A", "AB", " " })
            Add("from_base32", text, Try(() => Convert.ToHexString(Totp.FromBase32(text))));
        const long instant = 2251523289;
        var at = DateTimeOffset.FromUnixTimeSeconds(instant).UtcDateTime;
        long now = Totp.StepAt(at);
        for (int d = -3; d <= 3; d++) Add("totp_match", Totp.ToBase32(secret), Totp.Code(secret, now + d), instant, Totp.Match(secret, Totp.Code(secret, now + d), at));
        foreach (string code in new[] { "", "12345", "1234567", "abcdef", " " + Totp.Code(secret, now), Totp.Code(secret, now).Insert(3, " "), "１２３４５６" })
            Add("totp_match", Totp.ToBase32(secret), code, instant, Totp.Match(secret, code, at));
        foreach (string account in new[] { "julie", "Julie É.", "a:b&c=d", "", "@/?#" })
        {
            string uri = Totp.OtpAuthUri(account, "JBSWY3DPEHPK3PXP");
            Add("otp_auth_uri", account, "JBSWY3DPEHPK3PXP", uri);
            Add("qr_rows", uri, Totp.QrRows(uri));
        }
        foreach (string code in new[] { "ABCD-EFGH", "abcd efgh", " a-b_c.d ", "", "é", "I1O0-LLLL", "2345-6789", "abcdefghjk", "ABCDE-FGHJK", "abcde fghjk", "ABCDE-FGHJKM" })
        {
            string n = RecoveryCodes.Normalize(code);
            Add("recovery", code, 7, n, RecoveryCodes.LooksLikeRecoveryCode(n), RecoveryCodes.Hash(7, n));
        }
        foreach (string code in RecoveryCodes.New())
        {
            string n = RecoveryCodes.Normalize(code);
            Add("recovery", code, 12, n, RecoveryCodes.LooksLikeRecoveryCode(n), RecoveryCodes.Hash(12, n));
        }
    }

    private static void Texts()
    {
        foreach (string? v in new[] { null, "", " ", "2h", "90m", " 30 D ", "30j", "off", "OFF", "0", "0h", "-1h", "1,5h", "2 h", "h", "2x", "5m", "4m", "7d", "8d", "99999999999d", "2147483647d", "+2h", "2H", "٣h" })
            Add("parse_duration", v, Try(() => SessionService.ParseDuration(v, SessionService.DefaultReverify, SessionService.MinReverify, SessionService.MaxReverify, "RADIO_TOTP_REVERIFY")?.TotalSeconds));
        foreach (double s in new[] { 0, 29, 30, 60, 90, 150, 3600, 5400, 7200, 86400, 90000, 172800, 86400.5 })
            Add("describe_duration", s, SessionService.Describe(TimeSpan.FromSeconds(s)));
        foreach (double s in new[] { 0, 0.4, 1, 1.2, 59.1, 89.4, 90, 91, 120, 121, 900 }) Add("describe_wait", s, LoginThrottle.Describe(TimeSpan.FromSeconds(s)));
        foreach (string? v in new[] { null, "", " ", "on", "ON", "off", " Off ", "1", "0", "true", "false", "oui", "non", "required", "x" }) Add("totp_required", v, Try(() => TotpService.ParseRequired(v)));
        foreach (string? v in new[] { null, "", "1", "1.19", "1.20", "1.21", "2.0", "0.99", "1.x", "a.b", "1.20.3", " 1.20" }) Add("client_understands", v, TotpService.ClientUnderstands(v));
        foreach (string name in new[] { "Julie", "Julie É.", "a b", "..", "a..b", ".a.", "ÇA-Va_bien", "😀", "", new string('a', 80), "Œuf & Straße", "x@y", "İstanbul", "ﬁn" })
            Add("local_part", name, 12, OidcIdentity.LocalPart(name, 12));
    }

    private static void Returns()
    {
        var request = new DefaultHttpContext().Request;
        request.Host = new HostString("radio.test", 8443);
        foreach (string? rd in new[]
                 {
                     null, "", " ", "/", "/admin", "/admin/comptes?x=1#a", " /admin/x ", "//evil.example", "/\\evil", "/a\\b", "/a\nb", "https://evil.example/admin", "https://radio.test/admin/x?y=z", "https://RADIO.test:9999/admin/x",
                     "http://radio.test", "https://radio.test@evil.example/", "javascript:alert(1)", "admin", "/admin/login", "/Admin/LOGIN/code", "/admin/logout", "/admin/loginautre", "/stereotool/x", "https://radio.test/admin/login",
                     "https://radio.test/admin/é x", "https://user:pass@radio.test/admin/x", "https:/admin", "https:///admin", "/admin/../secret", "https://radio.test/a/../admin/login", "https://radio.test/admin/%6Cogin", "https://radio.test/x#frag",
                     "https://radio.test//evil.example", "HTTPS://radio.test/admin/y", "https://radio.test.evil.example/admin", "https://radio.test\\@evil.example/", "/admin/é",
                 })
        {
            Add("safe_return", rd, AdminAuth.SafeReturn(rd, request));
            Add("theme_return", rd, AdminTheme.SafeReturn(rd));
        }
    }

    private static void Oidc()
    {
        const string good = "[{\"id\":\"wiki\",\"redirectUri\":\"https://wiki.example.org/cb\",\"secretFile\":\"/run/s\"}]";
        void Case(string? clients, string? issuer = "https://radio.example.org", string? domain = "radio.example.org", string? minutes = null, string? plain = null)
        {
            var config = new Dictionary<string, string?> { ["OIDC_CLIENTS"] = clients, ["OIDC_ISSUER"] = issuer, ["OIDC_EMAIL_DOMAIN"] = domain, ["OIDC_ACCESS_TOKEN_MINUTES"] = minutes, ["OIDC_PLAIN_BACKCHANNEL"] = plain };
            var o = OidcOptions.FromConfiguration(k => config.GetValueOrDefault(k), NullLogger.Instance);
            Add("oidc_configuration", config, o is null ? null : new
            {
                o.Issuer, o.EmailDomain, Minutes = o.AccessTokenLifetimeValue.TotalMinutes, o.PlainBackchannel,
                Clients = o.Clients.Select(c => new { c.Id, c.RedirectUri, c.SecretFile, MinRole = c.LegacyMinRole?.ToString(), c.Label, c.Url }),
            });
        }
        foreach (string? c in new[]
                 {
                     null, "", " ", good, "[]", "{}", "abc", "[1]", "[null]", good.Replace("wiki\"", "WIKI\""), good.Replace("\"wiki\"", "\"-a\""), good.Replace("\"wiki\"", "\"\""), good.Replace("https://wiki", "http://wiki"),
                     good.Replace("https://wiki.example.org/cb", "http://localhost:3000/cb"), good.Replace("https://wiki.example.org/cb", "/cb"), good.Replace("/cb", "/cb#x"), good.Replace("/cb", "/cb?x=1"), good.Replace("https://wiki", "https://a:b@wiki"),
                     good.Replace("/run/s", ""), good.Replace("secretFile", "autre"), good.Replace("}", ",\"minRole\":\"Admin\"}"), good.Replace("}", ",\"minRole\":\"admin\"}"), good.Replace("}", ",\"minRole\":\"Chef\"}"), good.Replace("}", ",\"minRole\":3}"),
                     good.Replace("}", ",\"minRole\":\"\"}"), good.Replace("}", ",\"minRole\":null}"), good.Replace("}", ",\"label\":\"Le wiki\",\"url\":\"https://wiki.example.org/\"}"), good.Replace("}", ",\"url\":\"javascript:x\"}"), good.Replace("}", ",\"url\":\"http://wiki/\"}"),
                     good.Replace("}", ",\"label\":3}"), good.Replace("\"id\"", "\"ID\""), good.Replace("\"id\"", "\"Id\"").Replace("redirectUri", "REDIRECTURI"), good[..^1] + "," + good[1..], good[..^1] + "," + good[1..].Replace("wiki", "autre"), good[..^1] + ",]", good.Replace("}", ",\"inconnu\":1}"),
                     "[" + string.Join(',', Enumerable.Range(0, 40).Select(i => good[1..^1].Replace("wiki\"", "w" + i + "\""))) + "]",
                 }) Case(c);
        foreach (string? i in new[] { null, "", "https://radio.example.org/", " https://radio.example.org ", "http://radio.example.org", "http://localhost:8080", "http://127.0.0.1", "https://radio.example.org/x", "https://radio.example.org:8443", "HTTPS://Radio.Example.org", "radio.example.org", "https://radio.example.org?x", "https://a@radio.example.org", "ftp://x", "https://radio.example.org#x" })
            Case(good, issuer: i);
        foreach (string? d in new[] { null, "", "Radio.Example.ORG", " radio.example.org ", "radio", "-a.b", "a-.b", "a..b", "a.b.", "é.fr", new string('a', 189) + ".b", "a_b.c", "1.2" }) Case(good, domain: d);
        foreach (string? m in new[] { "", " ", "5", "0", "1", "720", "721", "-1", "abc", " 5", "5.0", "+5", "05" }) Case(good, minutes: m);
        foreach (string? p in new[] { "", " ", "true", "TRUE", "1", "on", "false", "0", "off", "oui", "yes", "x" }) Case(good, plain: p);
    }

    private static void Permissions()
    {
        var random = new Random(7);
        var catalog = PermissionCatalog.WithApplications(new[] { ("wiki", "Wiki"), ("outil", "Outil") });
        var stations = new[] { (Code: "DEMO", Name: "Démo"), (Code: "NORD", Name: "Nord") };
        var codes = PermissionCatalog.All.Select(p => p.Code).ToArray();
        var categories = PermissionCatalog.Categories.Select(c => c.Code + ".*").ToArray();
        string?[] scopes = { null, null, "DEMO", "demo", "NORD", "ANCIENNE" };
        PermissionRuleDto Rule()
        {
            string pattern = random.Next(10) switch { 0 => "*", 1 or 2 or 3 => categories[random.Next(categories.Length)], 4 => "applications.*", 5 => "applications.wiki", 6 => "applications.partie", _ => codes[random.Next(codes.Length)] };
            return new(pattern, scopes[random.Next(scopes.Length)], random.Next(4) == 0);
        }
        List<PermissionRuleDto> Rules(int max) => Enumerable.Range(0, random.Next(max)).Select(_ => Rule()).ToList();
        for (int i = 0; i < 60; i++)
        {
            var rules = Rules(6);
            var actor = i % 3 == 0 ? AccountAccess.Super : new AccountAccess(true, false, Rules(8));
            var blocks = PermissionForm.Build(rules, catalog, stations, actor);
            // Une ligne par case : longue en entier, une empreinte suffit à dire l'égalité et le résumé situe un écart.
            var lines = blocks.SelectMany(b => b.Categories.SelectMany(c => c.Rows.Select(r => $"{r.FieldName}|{r.State}|{r.CanAllow}")
                .Prepend($"{b.Scope}|{b.Station}|{b.StationName}|{b.HasRules}|{c.FieldName}|{c.Quick}|{c.CanChooseAll}|{c.GrantedCount}"))).ToList();
            Add("permission_form", rules, new { super = actor.IsSuperAdmin, rules = actor.Rules }, blocks.Select(b => string.Join(' ', b.Categories.Select(c => c.Quick + ":" + c.GrantedCount))),
                Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(string.Join('\n', lines)))));
            // Des réponses au hasard dans les champs du formulaire.
            var form = new SortedDictionary<string, string>(StringComparer.Ordinal);
            string[] quick = { "inherit", "none", "all", "custom", "custom", "x" }, state = { "inherit", "allow", "deny", "x" };
            foreach (var c in blocks.SelectMany(b => b.Categories))
            {
                if (random.Next(3) == 0) form[c.FieldName] = quick[random.Next(quick.Length)];
                foreach (var r in c.Rows) if (random.Next(8) == 0) form[r.FieldName] = state[random.Next(state.Length)];
            }
            Add("permission_parse", rules, form, PermissionForm.Parse(f => form.GetValueOrDefault(f), rules, catalog, stations));
            var after = Rules(6);
            Add("forbidden_grants", new { super = actor.IsSuperAdmin, rules = actor.Rules }, rules, after,
                UserService.ForbiddenGrants(actor, new AccountAccess(true, false, rules), new AccountAccess(true, false, after), new[] { "DEMO", "NORD" }));
        }
    }

    private static void Metrics()
    {
        double[] values = { 0, -0.0, 1, -1.5, 0.1, 1e21, 1e-7, 123456789.125, double.NaN, double.PositiveInfinity, double.NegativeInfinity, 1.0 / 3, 1e15, 1e16, 5e-324, double.MaxValue };
        var e = new PrometheusExposition();
        foreach (double v in values) e.Gauge("valeur", "Une valeur.\nSur deux lignes \\ fin", v, ("texte", v.ToString("R", CultureInfo.InvariantCulture)));
        e.Counter("compteur_total", "Un compteur", 3);
        e.Counter("compteur_total", "Un compteur", 4);
        e.Counter("compteur_total", "Un compteur", 5, ("a", "guillemet \" barre \\ ligne\nfin"), ("b", "é"));
        e.Gauge("valeur", "ignorée", 7, ("texte", "x"));
        Add("prometheus", e.Render());
    }
}
