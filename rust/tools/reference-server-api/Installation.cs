using System.Globalization;
using System.Net;
using System.Net.Http.Json;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Microsoft.AspNetCore.DataProtection;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Oidc;
using Radio.Server.Api.Security;
using Radio.Server.Core.Security;
using Radio.Server.Data;

/// <summary>
/// Une installation qui a servi : comptes, sessions ouvertes, téléphone relié, codes de secours, clés, certificats. Les tables d'un côté (« tables »), ce que tiennent
/// les utilisateurs et leurs navigateurs de l'autre. Écrite ici, elle est reprise par tests/installation.rs ; écrite par le serveur Rust, elle est reprise par
/// <see cref="VerifyAsync"/>.
/// </summary>
internal static class Installation
{
    private static readonly string[] Tables = { "Stations", "Users", "UserPermissions", "UserTotp", "UserRecoveryCodes", "ApiSessions", "ServerSettings" };
    private const string PfxPassword = "mot de passe du pfx";
    private static readonly string[] Purposes = { "un usage", "précis" };

    public static async Task WriteAsync(string file)
    {
        using var db = new TempDb();
        await SeedAsync(db);
        var secrets = ServerSecretBox.FromKey(Scenario.SecretsKey);
        var result = new JsonObject { ["at"] = DateTime.UtcNow.ToString("O", CultureInfo.InvariantCulture) };
        // Aucun secret configuré : le serveur tire celui des jetons et le garde en base. Un jeton très long, pour que l'essai ne périme pas.
        await using (var api = await StartAsync(db, null, TimeSpan.FromDays(36500)))
        {
            using var http = Client(api);
            var login = (await (await http.PostAsJsonAsync("/api/auth/login", new LoginRequest("julie", "motdepasse1", "poste du studio", true))).Content.ReadFromJsonAsync<LoginResponse>())!;
            result["bearer"] = login.Token;
            result["renewal"] = login.RenewalToken;
            result["cookie"] = await WebLoginAsync(api, "julie", "motdepasse1");
            // Une session du poste sans « Rester connecté », puis terminée.
            var ended = (await (await http.PostAsJsonAsync("/api/auth/login", new LoginRequest("julie", "motdepasse1", "poste 2"))).Content.ReadFromJsonAsync<LoginResponse>())!;
            http.DefaultRequestHeaders.Authorization = new("Bearer", ended.Token);
            (await http.PostAsync("/api/auth/logout", null)).EnsureSuccessStatusCode();
            result["ended"] = ended.Token;
        }
        var tokens = await TokenService.CreateAsync(db.Db);
        var admin = (await new UserService(db.Db).CheckPasswordAsync("admin", "motdepasse2 é"))!;
        var totp = Totp2(db, tokens, secrets);
        var first = totp.ReadChallenge(totp.IssueChallenge(admin, TotpStep.Enroll), TotpStep.Enroll)!;
        var enrollment = (await totp.BeginEnrollmentAsync(admin, first))!;
        var key = Totp.FromBase32(enrollment.Secret);
        // Le code d'avant : celui du moment servira à la reprise.
        var confirmed = await totp.ConfirmEnrollmentAsync(admin, first, Totp.Code(key, Totp.StepAt(DateTime.UtcNow) - 1), null, null);
        result["totp"] = enrollment.Secret;
        result["recovery"] = new JsonArray(confirmed.RecoveryCodes!.Select(c => (JsonNode)c!).ToArray());
        result["challenge"] = totp.IssueChallenge(admin, TotpStep.Verify);

        var signer = new OidcSigner(db.Db);
        result["idToken"] = await signer.SignAsync(new() { ["sub"] = "2", ["é"] = "à" }, default);
        result["jwks"] = JsonSerializer.SerializeToNode(await signer.JwksAsync(default));
        result["purposes"] = new JsonArray(Purposes.Select(p => (JsonNode)p!).ToArray());
        result["protected"] = Protection(db).CreateProtector(Purposes).Protect("un texte à garder");

        string tls = Path.Combine(db.Dir, "tls");
        using (var certificate = ServerCertificates.LoadOrCreate(tls, out _))
        {
            result["fingerprint"] = ServerCertificates.Fingerprint(certificate);
            result["certificate"] = File.ReadAllText(ServerCertificates.CertificatePath(tls));
            result["key"] = File.ReadAllText(ServerCertificates.KeyPath(tls));
            result["pfx"] = Convert.ToBase64String(certificate.Export(X509ContentType.Pkcs12, PfxPassword));
        }
        result["pfxPassword"] = PfxPassword;
        result["tables"] = await DumpAsync(db);
        await File.WriteAllTextAsync(file + ".json", result.ToJsonString(new JsonSerializerOptions { WriteIndented = true, Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping }) + "\n", new UTF8Encoding(false));
    }

    private static async Task SeedAsync(TempDb db)
    {
        using (var ctx = db.Db())
        {
            ctx.Stations.Add(new Station { Code = "DEMO", Name = "Radio de démonstration" });
            await ctx.SaveChangesAsync();
        }
        var users = new UserService(db.Db);
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse1", UserRole.Host, true, new[] { "DEMO" }));
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse2 é", UserRole.Admin, true, null));
    }

    private static TotpService Totp2(TempDb db, TokenService tokens, ServerSecretBox secrets) => new(db.Db, tokens, secrets, true, new LoginThrottle(), new AuditService(db.Db, NullLogger.Instance));

    private static Task<ApiServer> StartAsync(TempDb db, string? secret, TimeSpan? lifetime = null) => ApiServer.StartAsync(
        new ApiOptions("127.0.0.1", 0, secret, lifetime), new ApiContext { Db = db.Db, VoiceTrackRoot = Path.Combine(db.Dir, "vt"), ServerVersion = "test", Secrets = ServerSecretBox.FromKey(Scenario.SecretsKey) }, NullLoggerFactory.Instance);

    private static IDataProtectionProvider Protection(TempDb db)
    {
        var services = new ServiceCollection();
        services.AddLogging();
        services.AddDataProtection().SetApplicationName("radio-server").AddKeyManagementOptions(o => o.XmlRepository = new DbXmlRepository(db.Db));
        return services.BuildServiceProvider().GetRequiredService<IDataProtectionProvider>();
    }

    private static HttpClient Client(ApiServer api, string? bearer = null)
    {
        var http = new HttpClient(new HttpClientHandler { UseCookies = false, AllowAutoRedirect = false }) { BaseAddress = api.BaseAddress };
        http.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        if (bearer is not null) http.DefaultRequestHeaders.Authorization = new("Bearer", bearer);
        return http;
    }

    /// <summary>La session posée par la page de connexion.</summary>
    private static async Task<string> WebLoginAsync(ApiServer api, string user, string password)
    {
        var cookies = new CookieContainer();
        using var http = new HttpClient(new HttpClientHandler { CookieContainer = cookies, AllowAutoRedirect = false }) { BaseAddress = api.BaseAddress };
        string page = await http.GetStringAsync("/admin/login");
        string form = WebUtility.HtmlDecode(Regex.Match(page, "<input[^>]*name=\"__af\"[^>]*value=\"([^\"]+)\"").Groups[1].Value);
        await http.PostAsync("/admin/login", new FormUrlEncodedContent(new Dictionary<string, string> { ["Username"] = user, ["Password"] = password, ["__af"] = form }));
        return cookies.GetCookies(api.BaseAddress)["radio_admin"]!.Value;
    }

    private static async Task<JsonObject> DumpAsync(TempDb db)
    {
        var tables = new JsonObject();
        using var ctx = db.Db();
        await using var connection = ctx.Database.GetDbConnection();
        await connection.OpenAsync();
        foreach (string table in Tables)
        {
            await using var command = connection.CreateCommand();
            command.CommandText = $"SELECT * FROM `{table}`";
            await using var reader = await command.ExecuteReaderAsync();
            var rows = new JsonArray();
            while (await reader.ReadAsync())
            {
                var row = new JsonObject();
                for (int i = 0; i < reader.FieldCount; i++)
                    row[reader.GetName(i)] = reader.IsDBNull(i) ? null : reader.GetValue(i) switch { long n => n, double d => d, var v => Convert.ToString(v, CultureInfo.InvariantCulture) };
                rows.Add(row);
            }
            tables[table] = rows;
        }
        return tables;
    }

    private static async Task RestoreAsync(TempDb db, JsonObject tables)
    {
        using var ctx = db.Db();
        await using var connection = ctx.Database.GetDbConnection();
        await connection.OpenAsync();
        foreach (var (table, rows) in tables)
        {
            foreach (var row in rows!.AsArray().Select(r => r!.AsObject()))
            {
                await using var command = connection.CreateCommand();
                command.CommandText = $"INSERT INTO `{table}` ({string.Join(", ", row.Select(c => $"`{c.Key}`"))}) VALUES ({string.Join(", ", row.Select((_, i) => "@p" + i))})";
                int n = 0;
                foreach (var (_, value) in row)
                {
                    var p = command.CreateParameter();
                    p.ParameterName = "@p" + n++;
                    p.Value = value is null ? DBNull.Value : value.GetValueKind() == JsonValueKind.Number ? value.GetValue<long>() : value.GetValue<string>();
                    command.Parameters.Add(p);
                }
                await command.ExecuteNonQueryAsync();
            }
        }
    }

    /// <summary>Le serveur C# reprend l'installation : chaque ligne écrite est un contrôle ; le code de sortie compte les échecs.</summary>
    public static async Task<int> VerifyAsync(string file)
    {
        int failures = 0;
        void Check(string name, bool ok)
        {
            Console.WriteLine((ok ? "ok    " : "ECHEC ") + name);
            if (!ok) failures++;
        }
        var given = JsonNode.Parse(await File.ReadAllTextAsync(file))!.AsObject();
        string Text(string name) => given[name]!.GetValue<string>();
        using var db = new TempDb();
        await RestoreAsync(db, given["tables"]!.AsObject());
        string[] keysBefore = await KeysAsync(db);
        await using (var api = await StartAsync(db, null))
        {
            using var anonymous = Client(api);
            using var bearer = Client(api, Text("bearer"));
            using var ended = Client(api, Text("ended"));
            foreach (var (user, password) in new[] { ("julie", "motdepasse1"), ("admin", "motdepasse2 é") })
                Check("mot de passe de " + user, (await anonymous.PostAsJsonAsync("/api/auth/login", new LoginRequest(user, password, null))).StatusCode == HttpStatusCode.OK);
            Check("mauvais mot de passe refusé", (await anonymous.PostAsJsonAsync("/api/auth/login", new LoginRequest("julie", "motdepasse2", null))).StatusCode == HttpStatusCode.Unauthorized);
            Check("jeton porteur", (await bearer.GetAsync("/api/auth/me")).StatusCode == HttpStatusCode.OK);
            Check("jeton renouvelé", (await bearer.PostAsync("/api/auth/refresh", null)).StatusCode == HttpStatusCode.OK);
            Check("session terminée refusée", (await ended.PostAsync("/api/auth/refresh", null)).StatusCode == HttpStatusCode.Unauthorized);
            Check("session « Rester connecté » reprise", (await anonymous.PostAsJsonAsync("/api/auth/resume", new SessionResumeRequest(Text("renewal"), "poste"))).StatusCode == HttpStatusCode.OK);
            using var browser = Client(api);
            browser.DefaultRequestHeaders.Add("Cookie", "radio_admin=" + Text("cookie"));
            var page = await browser.GetAsync("/admin/mon-compte");
            Check($"session du navigateur ({(int)page.StatusCode})", page.StatusCode == HttpStatusCode.OK);
            using var stranger = Client(api);
            stranger.DefaultRequestHeaders.Add("Cookie", "radio_admin=" + Text("cookie")[..^4] + "AAAA");
            Check("cookie modifié refusé", (await stranger.GetAsync("/admin/mon-compte")).StatusCode == HttpStatusCode.Redirect);
        }
        var tokens = await TokenService.CreateAsync(db.Db);
        var totp = Totp2(db, tokens, ServerSecretBox.FromKey(Scenario.SecretsKey));
        var challenge = totp.ReadChallenge(Text("challenge"), TotpStep.Verify);
        var admin = challenge is null ? null : await totp.ResolveAsync(challenge);
        Check("jeton de deuxième étape", admin?.Username == "admin");
        if (admin is not null)
        {
            string code = Totp.Code(Totp.FromBase32(Text("totp")), Totp.StepAt(DateTime.UtcNow));
            Check("code du téléphone", (await totp.VerifyAsync(admin, code, null, null)).Outcome == TotpOutcome.Accepted);
            string recovery = given["recovery"]![0]!.GetValue<string>();
            Check("code de secours", (await totp.VerifyAsync(admin, recovery, null, null)).Outcome == TotpOutcome.AcceptedRecovery);
            Check("code de secours, une seule fois", (await totp.VerifyAsync(admin, recovery, null, null)).Outcome == TotpOutcome.Invalid);
        }
        var signer = new OidcSigner(db.Db);
        var jwks = JsonSerializer.SerializeToNode(await signer.JwksAsync(default))!;
        Check("clé publique des applications", JsonNode.DeepEquals(jwks, given["jwks"]));
        var parts = Text("idToken").Split('.');
        using (var rsa = RSA.Create(new RSAParameters { Modulus = Scenario.FromBase64Url(jwks["keys"]![0]!["n"]!.GetValue<string>()), Exponent = Scenario.FromBase64Url(jwks["keys"]![0]!["e"]!.GetValue<string>()) }))
            Check("jeton d'identité signé", rsa.VerifyData(Encoding.ASCII.GetBytes(parts[0] + "." + parts[1]), Scenario.FromBase64Url(parts[2]), HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1));
        var purposes = given["purposes"]!.AsArray().Select(p => p!.GetValue<string>()).ToArray();
        string? opened = null;
        try { opened = Protection(db).CreateProtector(purposes).Unprotect(Text("protected")); } catch (CryptographicException e) { Console.WriteLine(e.Message); }
        Check("texte protégé", opened == "un texte à garder");
        Check("aucune clé de protection en plus", keysBefore.Length > 0 && keysBefore.SequenceEqual(await KeysAsync(db)));

        string tls = Path.Combine(db.Dir, "tls");
        Directory.CreateDirectory(tls);
        await File.WriteAllTextAsync(ServerCertificates.CertificatePath(tls), Text("certificate"));
        await File.WriteAllTextAsync(ServerCertificates.KeyPath(tls), Text("key"));
        using (var certificate = ServerCertificates.LoadOrCreate(tls, out bool created))
        {
            Check("certificat repris", !created && ServerCertificates.Fingerprint(certificate) == Text("fingerprint") && certificate.HasPrivateKey && ServerCertificates.IsSelfSigned(certificate));
            Check("certificat valable dix ans", certificate.NotBefore < DateTime.Now && certificate.NotAfter > DateTime.Now.AddDays(3640));
            var names = certificate.Extensions.OfType<X509SubjectAlternativeNameExtension>().Single();
            Check("noms du certificat", names.EnumerateDnsNames().Contains("localhost") && names.EnumerateIPAddresses().Contains(IPAddress.Loopback));
        }
        Console.WriteLine(failures == 0 ? "installation reprise" : $"{failures} échec(s)");
        return failures;
    }

    private static async Task<string[]> KeysAsync(TempDb db)
    {
        using var ctx = db.Db();
        return await ctx.ServerSettings.Where(s => s.Key.StartsWith(DbXmlRepository.Prefix)).OrderBy(s => s.Key).Select(s => s.Key).ToArrayAsync();
    }
}
