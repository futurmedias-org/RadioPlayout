using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Text.RegularExpressions;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Encoders;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Admin;

/// <summary>
/// Navigateur de test pour l'administration web : cookies gardes, redirections non suivies (on verifie chaque 302), jeton antiforgery lu dans
/// la page du formulaire avant chaque envoi, comme le ferait un navigateur.
/// </summary>
internal sealed class AdminBrowser : IDisposable
{
    public readonly CookieContainer Cookies = new();
    public readonly HttpClient Http;

    public AdminBrowser(Uri baseAddress)
    {
        Http = new HttpClient(new HttpClientHandler { CookieContainer = Cookies, UseCookies = true, AllowAutoRedirect = false }) { BaseAddress = baseAddress };
    }

    public Task<HttpResponseMessage> GetAsync(string path) => Http.GetAsync(path);

    public async Task<string> PageAsync(string path)
    {
        var r = await Http.GetAsync(path);
        r.StatusCode.Should().Be(HttpStatusCode.OK, $"GET {path}");
        return await r.Content.ReadAsStringAsync();
    }

    public static string Token(string html)
    {
        var m = Regex.Match(html, "<input[^>]*name=\"__af\"[^>]*value=\"([^\"]+)\"");
        m.Success.Should().BeTrue("la page porte un jeton antiforgery");
        return m.Groups[1].Value;
    }

    /// <summary>Ouvre <paramref name="formPage"/>, lit son jeton, puis envoie le formulaire a <paramref name="action"/>.</summary>
    public async Task<HttpResponseMessage> PostAsync(string formPage, string action, params (string Name, string Value)[] fields)
    {
        string token = Token(await PageAsync(formPage));
        var content = new FormUrlEncodedContent(fields.Select(f => new KeyValuePair<string, string>(f.Name, f.Value)).Append(new("__af", token)));
        return await Http.PostAsync(action, content);
    }

    public async Task<HttpResponseMessage> LoginAsync(string user, string password)
        => await PostAsync("/admin/login", "/admin/login", ("Username", user), ("Password", password));

    /// <summary>
    /// Champs qu'un navigateur enverrait pour le formulaire qui contient le champ <paramref name="marker"/> : champs caches et saisies avec leur valeur, option choisie
    /// des listes, cases cochees seulement. <paramref name="uncheck"/> : cases que l'utilisateur vient de decocher. C'est le balisage rendu qui decide de ce qui part.
    /// </summary>
    public static List<(string Name, string Value)> FormFields(string html, string marker, params string[] uncheck)
    {
        var form = Regex.Matches(html, "<form\\b.*?</form>", RegexOptions.Singleline).Select(m => m.Value).First(f => f.Contains($"name=\"{marker}\""));
        var fields = new List<(string Name, string Value)>();
        foreach (Match m in Regex.Matches(form, "<input\\b[^>]*>|<select\\b.*?</select>|<textarea\\b[^>]*>.*?</textarea>", RegexOptions.Singleline))
        {
            string tag = m.Value;
            string Attr(string a) => WebUtility.HtmlDecode(Regex.Match(tag, $"\\s{a}=\"([^\"]*)\"").Groups[1].Value);
            string name = Attr("name");
            if (name.Length == 0 || name == "__af") continue;
            if (tag.StartsWith("<select", StringComparison.Ordinal))
            {
                var option = Regex.Match(tag, "<option\\b[^>]*\\sselected[^>]*>");
                if (!option.Success) option = Regex.Match(tag, "<option\\b[^>]*>");
                fields.Add((name, WebUtility.HtmlDecode(Regex.Match(option.Value, "\\svalue=\"([^\"]*)\"").Groups[1].Value)));
            }
            else if (tag.StartsWith("<textarea", StringComparison.Ordinal))
                fields.Add((name, WebUtility.HtmlDecode(Regex.Match(tag, ">(.*)</textarea>", RegexOptions.Singleline).Groups[1].Value)));
            else
            {
                string type = Attr("type");
                if (type is "checkbox" or "radio" && (!Regex.IsMatch(tag, "\\schecked") || uncheck.Contains(name))) continue;
                fields.Add((name, Attr("value")));
            }
        }
        return fields;
    }

    public bool HasSession => Cookies.GetCookies(Http.BaseAddress!).Any(c => c.Name == "radio_admin");

    public void Dispose() => Http.Dispose();
}

/// <summary>
/// Administration web servie par le serveur sous /admin (ADR-0044), Kestrel reel en mode « donnees seules » (aucune station tenue, pas besoin de
/// FFmpeg) sur une base SQLite : connexion avec les comptes du poste, cookie de session, refus sans session ou sans role, antiforgery,
/// limitation des tentatives partagee avec /api/auth/login, secrets en ecriture seule, dernier administrateur protege, audit de chaque action,
/// auth-check pour l'ingress, en-tetes de securite, transport chiffre exige.
/// </summary>
public sealed class AdminWebTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-admin-web-" + Guid.NewGuid().ToString("N"));
    private string MediaRoot => Path.Combine(_root, "media");
    private int _demoId;
    private ApiServer? _api;

    public AdminWebTests()
    {
        _options = _database.Options;
    }

    private RadioDbContext Db() => new(_options);

    public async Task InitializeAsync()
    {
        Directory.CreateDirectory(Path.Combine(MediaRoot, "musique"));
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            var demo = new Station { Code = "DEMO", Name = "Radio de démonstration", TimeZone = "Europe/Paris" };
            db.Stations.AddRange(demo, new Station { Code = "AUTRE", Name = "Autre radio", TimeZone = "Europe/Paris" });
            await db.SaveChangesAsync();
            _demoId = demo.Id;
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "DEMO" }));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "DEMO" }));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse3", UserRole.Observer, true, null));
        await users.UpsertAsync(new UserUpsertRequest("bloque", "Bloqué", "motdepasse4", UserRole.Admin, false, null));
        _api = await StartAsync();
    }

    private Task<ApiServer> StartAsync(string? trustedProxies = null) => ApiServer.StartAsync(
        new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", TrustedProxies: trustedProxies, LoginThrottle: new LoginThrottleOptions(MaxFailuresPerAccount: 3, MaxFailuresPerAddress: 50)),
        new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test", MediaRoot = MediaRoot });

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private AdminBrowser Browser() => new(_api!.BaseAddress);

    private async Task<AdminBrowser> SignedInAsync(string user, string password)
    {
        var b = Browser();
        var r = await b.LoginAsync(user, password);
        r.StatusCode.Should().Be(HttpStatusCode.Redirect, $"connexion de {user}");
        b.HasSession.Should().BeTrue();
        return b;
    }

    private async Task<List<AuditRow>> AuditAsync(string action)
    {
        using var db = Db();
        return await db.Audit.AsNoTracking().Where(a => a.Action == action).OrderBy(a => a.Id).ToListAsync();
    }

    private static string Flash(string html) => Regex.Match(html, "<div class=\"flash[^\"]*\"[^>]*>.*?<div>(.*?)</div>", RegexOptions.Singleline).Groups[1].Value;

    // ------------------------------------------------------------------ connexion et session

    [Fact]
    public async Task Admin_pages_need_a_session_and_send_to_the_login_page_with_the_return_path()
    {
        using var b = Browser();
        var r = await b.GetAsync("/admin/comptes");
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        r.Headers.Location!.OriginalString.Should().StartWith("/admin/login?rd=").And.Contain("%2Fadmin%2Fcomptes");
        (await b.GetAsync("/admin/")).StatusCode.Should().Be(HttpStatusCode.Redirect, "le poste ouvre {API}/admin/");
        var login = await b.PageAsync("/admin/login?rd=%2Fadmin%2Fcomptes");
        login.Should().Contain("Connexion").And.Contain("name=\"__af\"").And.NotContain("<script");
    }

    [Fact]
    public async Task Login_with_the_poste_credentials_sets_a_strict_http_only_cookie_and_is_audited()
    {
        using var b = Browser();
        var r = await b.PostAsync("/admin/login?rd=%2Fadmin%2Fcomptes", "/admin/login", ("Username", "admin"), ("Password", "motdepasse1"), ("rd", "/admin/comptes"));
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        r.Headers.Location!.OriginalString.Should().Be("/admin/comptes");
        var setCookie = r.Headers.GetValues("Set-Cookie").Single(c => c.StartsWith("radio_admin=", StringComparison.Ordinal)).ToLowerInvariant();
        setCookie.Should().Contain("httponly").And.Contain("samesite=strict").And.Contain("path=/");
        setCookie.Should().NotContain("secure", "http sur la boucle locale : seul cas sans Secure");
        var page = await b.PageAsync("/admin");
        page.Should().Contain("Tableau de bord").And.Contain("DEMO").And.Contain("AUTRE").And.Contain(ContractVersion.Full);
        var audit = await AuditAsync("login");
        audit.Should().ContainSingle(a => a.User == "admin" && a.Success && a.Details == "administration web" && a.RemoteAddress == "127.0.0.1");
    }

    [Fact]
    public async Task Wrong_or_disabled_credentials_are_refused_and_audited()
    {
        using var b = Browser();
        var r = await b.LoginAsync("admin", "mauvais-mot-de-passe");
        r.StatusCode.Should().Be(HttpStatusCode.OK);
        (await r.Content.ReadAsStringAsync()).Should().Contain("Identifiants refusés");
        b.HasSession.Should().BeFalse();
        (await b.LoginAsync("bloque", "motdepasse4")).StatusCode.Should().Be(HttpStatusCode.OK, "un compte désactivé ne se connecte pas");
        b.HasSession.Should().BeFalse();
        var audit = await AuditAsync("login");
        audit.Should().HaveCount(2).And.OnlyContain(a => !a.Success && a.Details == "administration web");
    }

    [Fact]
    public async Task Return_path_never_leads_to_another_site()
    {
        foreach (var rd in new[] { "https://evil.example.com/x", "//evil.example.com/x", "/\\evil.example.com", "javascript:alert(1)" })
        {
            using var b = Browser();
            var r = await b.PostAsync("/admin/login", "/admin/login", ("Username", "admin"), ("Password", "motdepasse1"), ("rd", rd));
            r.StatusCode.Should().Be(HttpStatusCode.Redirect);
            r.Headers.Location!.OriginalString.Should().Be("/admin", rd);
        }
        using var ok = Browser();
        var same = await ok.PostAsync("/admin/login", "/admin/login", ("Username", "admin"), ("Password", "motdepasse1"), ("rd", "/stereotool/"));
        same.Headers.Location!.OriginalString.Should().Be("/stereotool/", "chemin local du même hôte (ingress Stereo Tool)");
    }

    [Fact]
    public async Task Logout_closes_the_session_and_is_audited()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        var r = await b.PostAsync("/admin", "/admin/logout");
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        r.Headers.Location!.OriginalString.Should().StartWith("/admin/login");
        (await b.GetAsync("/admin")).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await AuditAsync("logout")).Should().ContainSingle(a => a.User == "admin");
    }

    [Fact]
    public async Task Every_form_post_needs_the_antiforgery_token()
    {
        using var anonymous = Browser();
        await anonymous.PageAsync("/admin/login");
        var noToken = await anonymous.Http.PostAsync("/admin/login", new FormUrlEncodedContent(new Dictionary<string, string> { ["Username"] = "admin", ["Password"] = "motdepasse1" }));
        noToken.StatusCode.Should().Be(HttpStatusCode.BadRequest);
        anonymous.HasSession.Should().BeFalse();

        using var b = await SignedInAsync("admin", "motdepasse1");
        var forged = await b.Http.PostAsync("/admin/stations?handler=Create", new FormUrlEncodedContent(new Dictionary<string, string> { ["Code"] = "PIRATE", ["Name"] = "x", ["TimeZone"] = "Europe/Paris" }));
        forged.StatusCode.Should().Be(HttpStatusCode.BadRequest);
        (await forged.Content.ReadAsStringAsync()).Should().Contain("Formulaire expiré", "page lisible plutôt qu'une réponse vide");
        var wrong = await b.Http.PostAsync("/admin/stations?handler=Create", new FormUrlEncodedContent(new Dictionary<string, string> { ["Code"] = "PIRATE", ["Name"] = "x", ["TimeZone"] = "Europe/Paris", ["__af"] = "faux" }));
        wrong.StatusCode.Should().Be(HttpStatusCode.BadRequest);
        // Le jeton d'une autre session ne vaut pas : il est lie au compte.
        using var other = await SignedInAsync("visiteur", "motdepasse3");
        string otherToken = AdminBrowser.Token(await other.PageAsync("/admin/mon-compte"));
        var stolen = await b.Http.PostAsync("/admin/stations?handler=Create", new FormUrlEncodedContent(new Dictionary<string, string> { ["Code"] = "PIRATE", ["Name"] = "x", ["TimeZone"] = "Europe/Paris", ["__af"] = otherToken }));
        stolen.StatusCode.Should().Be(HttpStatusCode.BadRequest);
        using var db = Db();
        (await db.Stations.AnyAsync(s => s.Code == "PIRATE")).Should().BeFalse();
    }

    // ------------------------------------------------------------------ roles et perimetre

    [Fact]
    public async Task Pages_follow_the_role_and_the_allowed_stations()
    {
        using var visitor = await SignedInAsync("visiteur", "motdepasse3");
        (await visitor.GetAsync("/admin")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await visitor.GetAsync("/admin/mon-compte")).StatusCode.Should().Be(HttpStatusCode.OK);
        foreach (var path in new[] { "/admin/comptes", "/admin/stations", "/admin/diffusion", "/admin/stereotool", "/admin/journal", "/admin/mediatheque", "/admin/piges", "/admin/comptes/admin" })
        {
            var r = await visitor.GetAsync(path);
            r.StatusCode.Should().Be(HttpStatusCode.Redirect, path);
            r.Headers.Location!.OriginalString.Should().StartWith("/admin/refus", path);
        }
        var refusal = await visitor.GetAsync("/admin/refus");
        refusal.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        var nav = await visitor.PageAsync("/admin");
        nav.Should().NotContain("/admin/comptes").And.NotContain("/admin/mediatheque");

        using var prog = await SignedInAsync("prog", "motdepasse6");
        (await prog.GetAsync("/admin/mediatheque")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await prog.GetAsync("/admin/piges?station=DEMO")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await prog.GetAsync("/admin/diffusion")).Headers.Location!.OriginalString.Should().StartWith("/admin/refus");
        var other = await prog.GetAsync("/admin/mediatheque?station=AUTRE");
        other.StatusCode.Should().Be(HttpStatusCode.Redirect, "station non autorisée");
        other.Headers.Location!.OriginalString.Should().StartWith("/admin/refus");
        var dashboard = await prog.PageAsync("/admin");
        dashboard.Should().Contain("DEMO").And.NotContain("Autre radio");
        // Ecrire sur une station non autorisee par le formulaire : refuse aussi.
        var post = await prog.PostAsync("/admin/mediatheque?station=DEMO", "/admin/mediatheque?station=AUTRE&handler=CreateCategory", ("CategoryCode", "X"), ("CategoryKind", "Music"));
        post.Headers.Location!.OriginalString.Should().StartWith("/admin/refus");
    }

    [Fact]
    public async Task A_role_change_applies_to_the_open_session()
    {
        using var prog = await SignedInAsync("prog", "motdepasse6");
        (await prog.GetAsync("/admin/mediatheque")).StatusCode.Should().Be(HttpStatusCode.OK);
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("prog", "Programmateur", null, UserRole.Observer, true, new[] { "DEMO" }));
        (await prog.GetAsync("/admin/mediatheque")).Headers.Location!.OriginalString.Should().StartWith("/admin/refus", "droits relus à chaque page");
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("prog", "Programmateur", null, UserRole.Observer, false, new[] { "DEMO" }));
        (await prog.GetAsync("/admin")).Headers.Location!.OriginalString.Should().StartWith("/admin/login", "compte désactivé : session fermée");
    }

    // ------------------------------------------------------------------ auth-check (ingress) et separation avec l'API

    [Fact]
    public async Task Auth_check_answers_200_only_for_an_admin_session_and_the_cookie_never_opens_the_api()
    {
        using var anonymous = Browser();
        (await anonymous.GetAsync("/api/admin/auth-check")).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "sans en-tête de contrat ni session");
        using var admin = await SignedInAsync("admin", "motdepasse1");
        var ok = await admin.GetAsync("/api/admin/auth-check");
        ok.StatusCode.Should().Be(HttpStatusCode.OK);
        ok.Headers.CacheControl!.NoStore.Should().BeTrue();
        using var prog = await SignedInAsync("prog", "motdepasse6");
        (await prog.GetAsync("/api/admin/auth-check")).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "programmateur : pas administrateur");

        // Le cookie de session n'authentifie jamais l'API des postes (schéma Bearer).
        var req = new HttpRequestMessage(HttpMethod.Get, "/api/users");
        req.Headers.Add("X-Radio-Contract", ContractVersion.Full);
        (await admin.Http.SendAsync(req)).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        // Un jeton porteur valide n'ouvre pas l'administration web non plus.
        var api = new ApiClient(_api!.BaseAddress);
        await api.LoginAsync("admin", "motdepasse1", "test");
        using var bearer = new HttpClient(new HttpClientHandler { AllowAutoRedirect = false }) { BaseAddress = _api.BaseAddress };
        bearer.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", api.Token);
        (await bearer.GetAsync("/admin/comptes")).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await bearer.GetAsync("/api/admin/auth-check")).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
    }

    // ------------------------------------------------------------------ limitation des tentatives

    [Fact]
    public async Task Login_attempts_are_throttled_for_the_web_and_the_api_alike()
    {
        using var b = Browser();
        for (int i = 0; i < 3; i++) (await b.LoginAsync("admin", "faux-" + i)).StatusCode.Should().Be(HttpStatusCode.OK);
        var blocked = await b.LoginAsync("admin", "motdepasse1");
        blocked.StatusCode.Should().Be((HttpStatusCode)429, "bloqué même avec le bon mot de passe");
        blocked.Headers.RetryAfter.Should().NotBeNull();
        WebUtility.HtmlDecode(await blocked.Content.ReadAsStringAsync()).Should().Contain("Trop d'échecs");
        b.HasSession.Should().BeFalse();

        using var raw = new HttpClient { BaseAddress = _api!.BaseAddress };
        raw.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        var api = await raw.PostAsJsonAsync("/api/auth/login", new LoginRequest("admin", "motdepasse1", "poste"));
        api.StatusCode.Should().Be((HttpStatusCode)429, "même limitation pour /api/auth/login");
        var err = await api.Content.ReadFromJsonAsync<ApiErrorDto>(ApiClient.Json);
        err!.Error.Should().Be("trop de tentatives");
        // Un autre compte depuis la même adresse reste possible (seuil par adresse plus haut).
        (await Browser().LoginAsync("visiteur", "motdepasse3")).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await AuditAsync("login")).Should().Contain(a => !a.Success && a.Details!.Contains("trop de tentatives"));
    }

    [Fact]
    public async Task Api_login_failures_count_towards_the_same_limit()
    {
        using var raw = new HttpClient { BaseAddress = _api!.BaseAddress };
        raw.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        for (int i = 0; i < 3; i++)
            (await raw.PostAsJsonAsync("/api/auth/login", new LoginRequest("julie", "faux", "poste"))).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await raw.PostAsJsonAsync("/api/auth/login", new LoginRequest("julie", "motdepasse2", "poste"))).StatusCode.Should().Be((HttpStatusCode)429);
        using var b = Browser();
        (await b.LoginAsync("julie", "motdepasse2")).StatusCode.Should().Be((HttpStatusCode)429);
    }

    // ------------------------------------------------------------------ secrets en ecriture seule

    [Fact]
    public async Task An_output_is_relayed_from_its_page_a_different_format_is_refused_and_the_list_says_so()
    {
        // Relais du flux de secours (ADR-0051) : la sortie locale, puis la sortie externe posee en relais depuis sa fiche.
        var service = new EncoderProfileService(Db);
        EncoderProfileDto Output(string name, string mount, int bitrate = 128) => new(0, _demoId, name, true, StreamServerKind.Icecast2, "h.example.org", 8000, mount, "source", "x", StreamCodec.Mp3, bitrate, 48000, 2, null, null, null, null, false, MetadataMode.Off, 0, null, null, null, EncoderSignalSource.Processed);
        await service.SaveAsync(Output("web", "/demo"));
        var external = await service.SaveAsync(Output("externe", "/flux", bitrate: 192));
        using var b = await SignedInAsync("admin", "motdepasse1");
        string edit = $"/admin/diffusion/sortie?station=DEMO&id={external.Id}";
        (string, string)[] Form(int bitrate, string relay) => new[]
        {
            ("Input.Name", "externe"), ("Input.IsEnabled", "true"), ("Input.ServerKind", "Icecast2"), ("Input.Host", "h.example.org"), ("Input.Port", "8000"), ("Input.Mount", "/flux"), ("Input.User", "source"), ("Input.Password", ""),
            ("Input.Codec", "Mp3"), ("Input.BitrateKbps", bitrate.ToString()), ("Input.SampleRate", "48000"), ("Input.Channels", "2"), ("Input.MetadataMode", "Off"), ("Input.SignalSource", "Processed"), ("Input.RelayFromMount", relay),
        };

        var refused = await b.PostAsync(edit, edit + "&handler=Save", Form(192, "/demo"));
        refused.StatusCode.Should().Be(HttpStatusCode.OK);
        (await refused.Content.ReadAsStringAsync()).Should().Contain("Relais refusé").And.Contain("débit 192 / 128 kb/s");
        (await service.GetRelaysAsync(_demoId)).Should().BeEmpty();

        var saved = await b.PostAsync(edit, edit + "&handler=Save", Form(128, "demo"));
        saved.StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await service.GetRelaysAsync(_demoId)).Should().ContainKey(external.Id).WhoseValue.Should().Be("/demo");
        (await service.GetServerEncodersAsync(_demoId)).Select(p => p.Name).Should().Equal("web");
        (await AuditAsync("output.save")).Should().Contain(a => a.Success && a.Details!.Contains("relais depuis /demo"));
        (await (await b.GetAsync(edit)).Content.ReadAsStringAsync()).Should().Contain("value=\"/demo\"", "la fiche montre le relais");
        (await (await b.GetAsync("/admin/diffusion?station=DEMO")).Content.ReadAsStringAsync()).Should().Contain("RELAIS /demo");

        // Champ vide : relais retire, en meme temps qu'un changement de format qu'il aurait refuse.
        var removed = await b.PostAsync(edit, edit + "&handler=Save", Form(192, ""));
        removed.StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await service.GetRelaysAsync(_demoId)).Should().BeEmpty();
        (await service.GetByIdAsync(_demoId, external.Id))!.BitrateKbps.Should().Be(192);
    }

    [Fact]
    public async Task Output_password_is_write_only_and_kept_when_left_empty()
    {
        const string secret = "s3cret-de-source-icecast";
        using var b = await SignedInAsync("admin", "motdepasse1");
        var created = await b.PostAsync("/admin/diffusion/sortie?station=DEMO", "/admin/diffusion/sortie?station=DEMO&id=0&handler=Save",
            ("Input.Name", "Hébergeur externe"), ("Input.IsEnabled", "true"), ("Input.ServerKind", "Icecast2"), ("Input.Host", "stream.example.com"), ("Input.Port", "8000"),
            ("Input.Mount", "/live"), ("Input.User", "source"), ("Input.Password", secret), ("Input.Codec", "Mp3"), ("Input.BitrateKbps", "128"), ("Input.SampleRate", "48000"),
            ("Input.Channels", "2"), ("Input.MetadataMode", "Delayed"), ("Input.MetadataDelaySeconds", "8"), ("Input.SignalSource", "Processed"));
        created.StatusCode.Should().Be(HttpStatusCode.Redirect);
        string editUrl = created.Headers.Location!.OriginalString;
        editUrl.Should().Contain("id=");
        var profile = (await new EncoderProfileService(Db).GetAsync(_demoId)).Single();
        profile.Password.Should().Be(secret);

        var page = await b.PageAsync(editUrl);
        page.Should().NotContain(secret).And.Contain("inchangé").And.Contain("stream.example.com");
        (await b.PageAsync("/admin/diffusion?station=DEMO")).Should().NotContain(secret).And.Contain("ENREGISTRÉ");

        // Modification sans retaper le mot de passe : il est garde.
        var kept = await b.PostAsync(editUrl, editUrl + "&handler=Save",
            ("Input.Name", "Hébergeur externe"), ("Input.IsEnabled", "true"), ("Input.ServerKind", "Icecast2"), ("Input.Host", "stream2.example.com"), ("Input.Port", "8000"),
            ("Input.Mount", "/live"), ("Input.User", "source"), ("Input.Password", ""), ("Input.Codec", "Aac"), ("Input.BitrateKbps", "96"), ("Input.SampleRate", "48000"),
            ("Input.Channels", "2"), ("Input.MetadataMode", "Delayed"), ("Input.MetadataDelaySeconds", "8"), ("Input.SignalSource", "Dry"));
        kept.StatusCode.Should().Be(HttpStatusCode.Redirect);
        profile = (await new EncoderProfileService(Db).GetAsync(_demoId)).Single();
        profile.Password.Should().Be(secret);
        profile.Host.Should().Be("stream2.example.com");
        profile.Codec.Should().Be(StreamCodec.Aac);
        profile.SignalSource.Should().Be(EncoderSignalSource.Dry);

        // Une saisie refusee (port invalide) ne renvoie jamais le mot de passe tape.
        var refused = await b.PostAsync(editUrl, editUrl + "&handler=Save",
            ("Input.Name", "Hébergeur externe"), ("Input.ServerKind", "Icecast2"), ("Input.Host", "stream.example.com"), ("Input.Port", "0"),
            ("Input.Mount", "/live"), ("Input.User", "source"), ("Input.Password", "nouveau-secret-tape"), ("Input.Codec", "Mp3"), ("Input.BitrateKbps", "128"),
            ("Input.SampleRate", "48000"), ("Input.Channels", "2"), ("Input.MetadataMode", "Off"), ("Input.SignalSource", "Processed"));
        refused.StatusCode.Should().Be(HttpStatusCode.OK);
        (await refused.Content.ReadAsStringAsync()).Should().Contain("Port invalide").And.NotContain("nouveau-secret-tape");

        // Ni l'audit ni l'API ne le rendent.
        (await AuditAsync("output.save")).Should().HaveCount(3).And.OnlyContain(a => !a.Details!.Contains(secret) && !a.Details.Contains("nouveau-secret-tape"));
        var api = new ApiClient(_api!.BaseAddress);
        await api.LoginAsync("admin", "motdepasse1", "test");
        var outputs = await api.GetAsync<List<BroadcastOutputDto>>("/api/stations/DEMO/outputs");
        outputs.Single().PasswordSet.Should().BeTrue();
        System.Text.Json.JsonSerializer.Serialize(outputs).Should().NotContain(secret);
    }

    [Fact]
    public async Task Output_can_be_disabled_tested_and_deleted_with_an_audit_line_each()
    {
        await new EncoderProfileService(Db).SaveOutputAsync(_demoId, new BroadcastOutputUpsertDto(0, "Contrôle", true, StreamServerKind.Icecast2, "127.0.0.1", 1, "/controle", "source", "x",
            StreamCodec.Mp3, 128, 48000, 2, null, null, null, null, false, MetadataMode.Off, 0, null, EncoderSignalSource.Processed));
        long id = (await new EncoderProfileService(Db).GetAsync(_demoId)).Single().Id;
        using var b = await SignedInAsync("admin", "motdepasse1");
        var toggle = await b.PostAsync("/admin/diffusion?station=DEMO", "/admin/diffusion?station=DEMO&handler=Toggle", ("OutputId", id.ToString()), ("Enable", "false"));
        toggle.StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await new EncoderProfileService(Db).GetAsync(_demoId)).Single().IsEnabled.Should().BeFalse();

        string edit = $"/admin/diffusion/sortie?station=DEMO&id={id}";
        var test = await b.PostAsync(edit, edit + "&handler=Test", ("Input.Name", "Contrôle"), ("Input.ServerKind", "Icecast2"), ("Input.Host", "127.0.0.1"), ("Input.Port", "1"),
            ("Input.Mount", "/controle"), ("Input.User", "source"), ("Input.Password", ""), ("Input.Codec", "Mp3"), ("Input.BitrateKbps", "128"), ("Input.SampleRate", "48000"),
            ("Input.Channels", "2"), ("Input.MetadataMode", "Off"), ("Input.SignalSource", "Processed"));
        test.StatusCode.Should().Be(HttpStatusCode.OK);
        (await test.Content.ReadAsStringAsync()).Should().Contain("Test en échec");

        var noConfirm = await b.PostAsync(edit, edit + "&handler=Delete");
        noConfirm.StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await new EncoderProfileService(Db).GetAsync(_demoId)).Should().ContainSingle("sans confirmation, rien n'est supprimé");
        var delete = await b.PostAsync(edit, edit + "&handler=Delete", ("ConfirmDelete", "true"));
        delete.Headers.Location!.OriginalString.Should().Be("/admin/diffusion?station=DEMO");
        (await new EncoderProfileService(Db).GetAsync(_demoId)).Should().BeEmpty();

        (await AuditAsync("output.save")).Should().ContainSingle(a => a.Details!.Contains("désactivée") && a.StationId == _demoId);
        (await AuditAsync("output.test")).Should().ContainSingle(a => !a.Success && a.User == "admin");
        (await AuditAsync("output.delete")).Should().ContainSingle(a => a.Success && a.Details!.Contains("Contrôle"));
    }

    [Fact]
    public async Task Titles_card_shows_the_defaults_then_saves_kinds_format_and_default_text_and_keeps_files_and_webhook()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        string page = WebUtility.HtmlDecode(await b.PageAsync("/admin/diffusion?station=DEMO"));
        page.Should().Contain("id=\"titrage\"").And.Contain("PAR DÉFAUT").And.Contain("value=\"{artist} - {title}\"");
        Regex.IsMatch(page, "name=\"TitleSettings.Kinds\" value=\"Music\"[^>]*\\schecked").Should().BeTrue("musique seule par défaut");
        Regex.IsMatch(page, "name=\"TitleSettings.Kinds\" value=\"Other\"[^>]*\\schecked").Should().BeFalse();
        page.Should().NotContain("value=\"Command\"", "une commande ne prend jamais l'antenne");

        // Fichiers et webhook reglés par l'API : l'écran ne les touche pas.
        await new EncoderProfileService(Db).SaveNowPlayingAsync(_demoId, new Radio.Server.Encoders.NowPlayingOptions(WebhookUrl: "https://hook.example.org/np", TextFile: "/tmp/np.txt"));

        var save = await b.PostAsync("/admin/diffusion?station=DEMO", "/admin/diffusion?station=DEMO&handler=Titles", ("TitleSettings.Format", " {title} ({artist}) "), ("TitleSettings.DefaultDisplay", "Ma radio"),
            ("TitleSettings.Kinds", "Music"), ("TitleSettings.Kinds", "Other"), ("TitleSettings.Kinds", "Command"), ("TitleSettings.ResetOnOtherKinds", "true"));
        save.StatusCode.Should().Be(HttpStatusCode.Redirect);
        save.Headers.Location!.OriginalString.Should().Be("/admin/diffusion?station=DEMO#titrage");
        using (var db = Db())
        {
            var row = await db.NowPlayingSettings.AsNoTracking().SingleAsync(r => r.StationId == _demoId);
            row.TitleFormat.Should().Be("{title} ({artist})");
            row.DefaultDisplay.Should().Be("Ma radio");
            row.Kinds.Should().Be("Music,Other", "une nature hors de la liste de l'écran est ignorée");
            row.ResetOnOtherKinds.Should().BeTrue();
            row.WebhookUrl.Should().Be("https://hook.example.org/np");
            row.TextFile.Should().Be("/tmp/np.txt");
        }
        (await AuditAsync("nowplaying.save")).Should().ContainSingle(a => a.StationId == _demoId && a.User == "admin" && a.Details!.Contains("musique, autre"));

        string after = WebUtility.HtmlDecode(await b.PageAsync("/admin/diffusion?station=DEMO"));
        Flash(after).Should().Contain("Titrage enregistré (musique, autre)");
        after.Should().Contain("MUSIQUE, AUTRE").And.Contain("value=\"Ma radio\"");
        Regex.IsMatch(after, "name=\"TitleSettings.Kinds\" value=\"Other\"[^>]*\\schecked").Should().BeTrue();
        Regex.IsMatch(after, "name=\"TitleSettings.ResetOnOtherKinds\" value=\"true\"[^>]*\\schecked").Should().BeTrue();

        // Raccourcis : tout, puis musique seule ; le format et le texte du formulaire sont gardés.
        await b.PostAsync("/admin/diffusion?station=DEMO", "/admin/diffusion?station=DEMO&handler=Titles", ("TitleSettings.Format", "{artist} - {title}"), ("TitleSettings.DefaultDisplay", ""), ("TitleSettings.Preset", "all"), ("TitleSettings.ResetOnOtherKinds", "false"));
        var opts = await new EncoderProfileService(Db).GetNowPlayingAsync(_demoId, "DEMO");
        opts.KindsValue.Should().BeEquivalentTo(Radio.Server.Api.Admin.Pages.DiffusionModel.TitleKinds);
        opts.DefaultDisplay.Should().Be("DEMO", "texte vide : le code de la station");
        opts.ResetOnOtherKinds.Should().BeFalse();
        (await b.PageAsync("/admin/diffusion?station=DEMO")).Should().Contain("TOUS LES ÉLÉMENTS");
        await b.PostAsync("/admin/diffusion?station=DEMO", "/admin/diffusion?station=DEMO&handler=Titles", ("TitleSettings.Format", "{artist} - {title}"), ("TitleSettings.Preset", "music"), ("TitleSettings.Kinds", "Ad"));
        (await new EncoderProfileService(Db).GetNowPlayingAsync(_demoId, "DEMO")).KindsValue.Should().Equal(ItemKind.Music);
    }

    [Fact]
    public void Stored_kinds_unknown_to_this_server_are_ignored_and_the_card_badge_stays_short()
    {
        EncoderProfileService.ToOptions(new NowPlayingSettingsRow { Kinds = "Music, Podcast,42,99,other" }, "DEMO").KindsValue.Should().Equal(ItemKind.Music, ItemKind.Other);
        EncoderProfileService.ToOptions(new NowPlayingSettingsRow { Kinds = "Podcast" }, "DEMO").KindsValue.Should().Equal(new[] { ItemKind.Music }, "aucune reconnue : musique seule, pas un titre figé");
        EncoderProfileService.ToOptions(new NowPlayingSettingsRow { Kinds = "" }, "DEMO").KindsValue.Should().BeEmpty("vide par l'API : rien n'est titré, comme demandé");
        Radio.Server.Api.Admin.Pages.DiffusionModel.KindsBadge(new[] { ItemKind.Music, ItemKind.Jingle, ItemKind.Ad, ItemKind.Other }).Should().Be("4 NATURES SUR 11");
        Radio.Server.Api.Admin.Pages.DiffusionModel.KindsBadge(new[] { ItemKind.Music, ItemKind.Other }).Should().Be("MUSIQUE, AUTRE");
        Radio.Server.Api.Admin.Pages.DiffusionModel.KindsBadge(Array.Empty<ItemKind>()).Should().Be("AUCUN ÉLÉMENT");
        Radio.Server.Api.Admin.Pages.DiffusionModel.KindsBadge(Radio.Server.Api.Admin.Pages.DiffusionModel.TitleKinds).Should().Be("TOUS LES ÉLÉMENTS");
    }

    [Fact]
    public async Task Titles_without_any_kind_or_format_are_refused_and_an_account_without_the_encoder_right_cannot_save_them()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        var none = await b.PostAsync("/admin/diffusion?station=DEMO", "/admin/diffusion?station=DEMO&handler=Titles", ("TitleSettings.Format", "{artist} - {title}"));
        none.StatusCode.Should().Be(HttpStatusCode.Redirect);
        Flash(WebUtility.HtmlDecode(await b.PageAsync("/admin/diffusion?station=DEMO"))).Should().Contain("Cochez au moins une nature");
        await b.PostAsync("/admin/diffusion?station=DEMO", "/admin/diffusion?station=DEMO&handler=Titles", ("TitleSettings.Format", "  "), ("TitleSettings.Kinds", "Music"));
        using (var db = Db()) (await db.NowPlayingSettings.AnyAsync()).Should().BeFalse("rien n'est écrit sur un refus");
        (await AuditAsync("nowplaying.save")).Should().BeEmpty();

        // Compte qui gère les sorties sans « Modifier les encodeurs » : la carte est en lecture seule, et le formulaire posté quand même est refusé par le gestionnaire.
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("sorties", "Sorties seules", "motdepasse7", UserRole.Admin, true, null,
            Rules: new[] { new PermissionRuleDto(Perm.DiffusionSorties) }));
        using (var outputsOnly = await SignedInAsync("sorties", "motdepasse7"))
        {
            string card = await outputsOnly.PageAsync("/admin/diffusion?station=DEMO");
            card.Should().Contain("id=\"titrage\"").And.Contain("Lecture seule").And.NotContain("Enregistrer le titrage").And.NotContain("name=\"TitleSettings.Preset\"");
            Regex.IsMatch(card, "name=\"TitleSettings.Format\"[^>]*\\sdisabled").Should().BeTrue("champ grisé");
            var forged = await outputsOnly.PostAsync("/admin/diffusion?station=DEMO", "/admin/diffusion?station=DEMO&handler=Titles", ("TitleSettings.Format", "x"), ("TitleSettings.Preset", "all"));
            forged.Headers.Location!.OriginalString.Should().StartWith("/admin/refus").And.Contain(Uri.EscapeDataString(Perm.DiffusionEncodeurs));
            using var db = Db();
            (await db.NowPlayingSettings.AnyAsync()).Should().BeFalse("refusé : rien n'est écrit");
        }

        using var host = await SignedInAsync("julie", "motdepasse2");
        var refused = await host.PostAsync("/admin/mon-compte", "/admin/diffusion?station=DEMO&handler=Titles", ("TitleSettings.Format", "x"), ("TitleSettings.Preset", "all"));
        refused.Headers.Location!.OriginalString.Should().StartWith("/admin/refus");
        using (var db = Db()) (await db.NowPlayingSettings.AnyAsync()).Should().BeFalse();
    }

    [Fact]
    public async Task Unchecking_active_on_an_output_page_really_disables_it_and_checking_it_enables_it_again()
    {
        var created = await new EncoderProfileService(Db).SaveOutputAsync(_demoId, new BroadcastOutputUpsertDto(0, "Principale", true, StreamServerKind.Icecast2, "h.example.org", 8000, "/flux", "source", "x",
            StreamCodec.Mp3, 128, 48000, 2, null, null, null, null, false, MetadataMode.Off, 0, null, EncoderSignalSource.Processed));
        using var b = await SignedInAsync("admin", "motdepasse1");
        string edit = $"/admin/diffusion/sortie?station=DEMO&id={created.Id}";

        var off = AdminBrowser.FormFields(await b.PageAsync(edit), "Input.Host", uncheck: "Input.IsEnabled");
        (await b.PostAsync(edit, edit + "&handler=Save", off.ToArray())).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await new EncoderProfileService(Db).GetByIdAsync(_demoId, created.Id))!.IsEnabled.Should().BeFalse("case décochée : la sortie est désactivée");

        string disabled = await b.PageAsync(edit);
        Regex.IsMatch(disabled, "name=\"Input.IsEnabled\"[^>]*\\schecked").Should().BeFalse("la page montre la sortie désactivée");
        var on = AdminBrowser.FormFields(disabled, "Input.Host").Append(("Input.IsEnabled", "true")).ToArray();
        (await b.PostAsync(edit, edit + "&handler=Save", on)).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await new EncoderProfileService(Db).GetByIdAsync(_demoId, created.Id))!.IsEnabled.Should().BeTrue("case cochée : la sortie est réactivée");

        // Une nouvelle sortie part cochée : c'est le défaut proposé, mais il ne s'impose plus à un envoi où la case est décochée.
        string form = await b.PageAsync("/admin/diffusion/sortie?station=DEMO");
        Regex.IsMatch(form, "name=\"Input.IsEnabled\"[^>]*\\schecked").Should().BeTrue("une nouvelle sortie est proposée active");
        var fresh = AdminBrowser.FormFields(form, "Input.Host", uncheck: "Input.IsEnabled").Where(f => f.Name is not ("Input.Name" or "Input.Host" or "Input.Password"))
            .Concat(new[] { ("Input.Name", "Essai"), ("Input.Host", "h.example.org"), ("Input.Password", "x") }).ToArray();
        (await b.PostAsync("/admin/diffusion/sortie?station=DEMO", "/admin/diffusion/sortie?station=DEMO&id=0&handler=Save", fresh)).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await new EncoderProfileService(Db).GetAsync(_demoId)).Single(p => p.Name == "Essai").IsEnabled.Should().BeFalse();
    }

    [Fact]
    public async Task Unchecking_subfolders_on_a_scan_root_form_is_kept()
    {
        using var b = await SignedInAsync("prog", "motdepasse6");
        const string page = "/admin/mediatheque?station=DEMO";
        string html = await b.PageAsync(page);
        Regex.IsMatch(html, "name=\"RootRecursive\"[^>]*\\schecked").Should().BeTrue("proposé coché par défaut");
        var fields = AdminBrowser.FormFields(html, "RootPath", uncheck: "RootRecursive").Where(f => f.Name != "RootPath").Append(("RootPath", "musique")).ToArray();
        (await b.PostAsync(page, page + "&handler=AddRoot", fields)).StatusCode.Should().Be(HttpStatusCode.Redirect);
        using var db = Db();
        (await db.ScanRoots.SingleAsync(r => r.StationId == _demoId)).Recursive.Should().BeFalse("case décochée : pas de sous-dossiers");
    }

    // ------------------------------------------------------------------ comptes

    [Fact]
    public async Task The_last_admin_cannot_demote_disable_or_delete_itself()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        // Ses propres droits ne se changent pas, et sa propre case « actif » ne compte pas : un navigateur ne l'envoie pas, elle est grisee.
        var demote = await b.PostAsync("/admin/comptes/admin", "/admin/comptes/admin?handler=Rights", ("SuperInput", "false"));
        demote.StatusCode.Should().Be(HttpStatusCode.Redirect);
        Flash(await b.PageAsync("/admin/comptes/admin")).Should().Contain("vos propres droits");
        var disable = await b.PostAsync("/admin/comptes/admin", "/admin/comptes/admin?handler=Save", ("DisplayNameInput", "Admin"));
        disable.StatusCode.Should().Be(HttpStatusCode.Redirect);
        var delete = await b.PostAsync("/admin/comptes/admin", "/admin/comptes/admin?handler=Delete", ("ConfirmDelete", "true"));
        delete.StatusCode.Should().Be(HttpStatusCode.Redirect);
        Flash(await b.PageAsync("/admin/comptes/admin")).Should().Contain("propre compte");
        var row = await new UserService(Db).GetAsync((await new UserService(Db).ListAsync()).Single(u => u.Username == "admin").Id);
        row!.Role.Should().Be(UserRole.Admin);
        row.IsEnabled.Should().BeTrue();
        (await AuditAsync("user.upsert")).Should().Contain(a => !a.Success && a.Details!.Contains("droits refusés"));
        (await AuditAsync("user.delete")).Should().ContainSingle(a => !a.Success);

        // Le seul autre administrateur est desactive : celui-ci reste le dernier actif, la regle du service tient sans acteur aussi.
        var act = () => new UserService(Db).UpsertAsync(new UserUpsertRequest("admin", "Admin", null, UserRole.Host, true, null));
        await act.Should().ThrowAsync<InvalidOperationException>().WithMessage("*dernier super administrateur*");
    }

    [Fact]
    public async Task Accounts_are_created_edited_reset_and_deleted_from_the_web()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        var mismatch = await b.PostAsync("/admin/comptes", "/admin/comptes?handler=Create", ("NewUsername", "marc"), ("NewPassword", "motdepasse9"), ("NewConfirm", "autre-chose"), ("NewScope", "all"));
        mismatch.StatusCode.Should().Be(HttpStatusCode.OK);
        (await mismatch.Content.ReadAsStringAsync()).Should().Contain("diffèrent");
        var create = await b.PostAsync("/admin/comptes", "/admin/comptes?handler=Create", ("NewUsername", "marc"), ("NewDisplayName", "Marc"), ("NewCopyFrom", "prog"),
            ("NewPassword", "motdepasse9"), ("NewConfirm", "motdepasse9"));
        create.StatusCode.Should().Be(HttpStatusCode.Redirect);
        var marc = (await new UserService(Db).ListAsync()).Single(u => u.Username == "marc");
        marc.Role.Should().Be(UserRole.Programmer);
        marc.AllowedStations.Should().Equal("DEMO");
        (await b.PageAsync("/admin/comptes")).Should().Contain("marc").And.NotContain("motdepasse9");

        var edit = await b.PostAsync("/admin/comptes/marc", "/admin/comptes/marc?handler=Save", ("DisplayNameInput", "Marc D."), ("EnabledInput", "true"));
        edit.StatusCode.Should().Be(HttpStatusCode.Redirect);
        marc = (await new UserService(Db).ListAsync()).Single(u => u.Username == "marc");
        marc.DisplayName.Should().Be("Marc D.");
        marc.Role.Should().Be(UserRole.Programmer, "le profil ne touche pas aux droits");

        using var marcBrowser = await SignedInAsync("marc", "motdepasse9");
        var reset = await b.PostAsync("/admin/comptes/marc", "/admin/comptes/marc?handler=Password", ("ResetPassword", "nouveau-mdp-1"), ("ResetConfirm", "nouveau-mdp-1"));
        reset.StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await marcBrowser.GetAsync("/admin")).Headers.Location!.OriginalString.Should().StartWith("/admin/login", "réinitialisé : ses sessions sont fermées");
        (await new UserService(Db).CheckPasswordAsync("marc", "nouveau-mdp-1")).Should().NotBeNull();

        var delete = await b.PostAsync("/admin/comptes/marc", "/admin/comptes/marc?handler=Delete", ("ConfirmDelete", "true"));
        delete.Headers.Location!.OriginalString.Should().Be("/admin/comptes");
        (await new UserService(Db).ListAsync()).Should().NotContain(u => u.Username == "marc");

        var audit = await AuditAsync("user.upsert");
        audit.Should().Contain(a => a.Success && a.Details!.Contains("création")).And.Contain(a => a.Details!.Contains("réinitialisation"));
        audit.Should().OnlyContain(a => !a.Details!.Contains("motdepasse9") && !a.Details.Contains("nouveau-mdp-1"));
        (await AuditAsync("user.delete")).Should().ContainSingle(a => a.Success && a.Details == "marc");
    }

    [Fact]
    public async Task Own_password_change_keeps_this_session_and_closes_the_others()
    {
        using var a = await SignedInAsync("julie", "motdepasse2");
        using var other = await SignedInAsync("julie", "motdepasse2");
        var wrong = await a.PostAsync("/admin/mon-compte", "/admin/mon-compte", ("Current", "pas-le-bon"), ("NewPassword", "julie-nouveau"), ("Confirm", "julie-nouveau"));
        wrong.StatusCode.Should().Be(HttpStatusCode.OK);
        (await wrong.Content.ReadAsStringAsync()).Should().Contain("Mot de passe actuel incorrect");
        var ok = await a.PostAsync("/admin/mon-compte", "/admin/mon-compte", ("Current", "motdepasse2"), ("NewPassword", "julie-nouveau"), ("Confirm", "julie-nouveau"));
        ok.StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await a.GetAsync("/admin")).StatusCode.Should().Be(HttpStatusCode.OK, "cette session est réémise");
        (await other.GetAsync("/admin")).Headers.Location!.OriginalString.Should().StartWith("/admin/login", "les autres sessions sont fermées");
        (await new UserService(Db).CheckPasswordAsync("julie", "julie-nouveau")).Should().NotBeNull();
        var audit = await AuditAsync("password.change");
        audit.Should().HaveCount(2);
        audit[0].Success.Should().BeFalse();
        audit[1].Success.Should().BeTrue();
        audit.Should().OnlyContain(x => !x.Details!.Contains("julie-nouveau"));
    }

    // ------------------------------------------------------------------ stations, mediatheque, journal

    /// <summary>Le formulaire est tout en bas de la page : l'erreur d'une creation refusee s'y affiche, ce qui a ete saisi reste, et le navigateur y descend (autofocus, sans script).</summary>
    [Fact]
    public async Task A_refused_station_creation_shows_its_error_next_to_the_form_and_keeps_the_input()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        var refused = await b.PostAsync("/admin/stations", "/admin/stations?handler=Create", ("Code", "NOUVELLE"), ("Name", "Radio saisie"), ("TimeZone", "Mars/Olympus"));
        refused.StatusCode.Should().Be(HttpStatusCode.OK);
        string html = WebUtility.HtmlDecode(await refused.Content.ReadAsStringAsync());
        int message = html.IndexOf("Fuseau horaire inconnu", StringComparison.Ordinal);
        int card = html.IndexOf("<h2>Créer une station</h2>", StringComparison.Ordinal);
        int field = html.IndexOf("id=\"code\"", StringComparison.Ordinal);
        message.Should().BeGreaterThan(card, "l'erreur est dans le cadre du formulaire").And.BeLessThan(field);
        html.IndexOf("Fuseau horaire inconnu", message + 1, StringComparison.Ordinal).Should().Be(-1, "une seule fois, plus en haut de page");
        html.Should().Contain("value=\"NOUVELLE\"").And.Contain("value=\"Radio saisie\"").And.Contain("value=\"Mars/Olympus\"");
        Regex.IsMatch(html, "<input id=\"code\"[^>]*autofocus").Should().BeTrue("le navigateur descend jusqu'au formulaire");

        // Sans erreur, la page ne descend pas toute seule.
        WebUtility.HtmlDecode(await b.PageAsync("/admin/stations")).Should().NotContain("autofocus");
    }

    [Fact]
    public async Task Stations_are_created_renamed_moved_to_another_time_zone_and_disabled()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        var badTz = await b.PostAsync("/admin/stations", "/admin/stations?handler=Create", ("Code", "NOUVELLE"), ("Name", "Nouvelle"), ("TimeZone", "Mars/Olympus"));
        badTz.StatusCode.Should().Be(HttpStatusCode.OK);
        (await badTz.Content.ReadAsStringAsync()).Should().Contain("Fuseau horaire inconnu");
        var badCode = await b.PostAsync("/admin/stations", "/admin/stations?handler=Create", ("Code", "avec espace"), ("Name", "x"), ("TimeZone", "Europe/Paris"));
        (await badCode.Content.ReadAsStringAsync()).Should().Contain("sans espace");
        var dup = await b.PostAsync("/admin/stations", "/admin/stations?handler=Create", ("Code", "demo"), ("Name", "x"), ("TimeZone", "Europe/Paris"));
        (await dup.Content.ReadAsStringAsync()).Should().Contain("existe déjà");
        var create = await b.PostAsync("/admin/stations", "/admin/stations?handler=Create", ("Code", "NOUVELLE"), ("Name", "Nouvelle radio"), ("TimeZone", "Europe/Brussels"));
        create.StatusCode.Should().Be(HttpStatusCode.Redirect);
        var update = await b.PostAsync("/admin/stations", "/admin/stations?handler=Update", ("Code", "NOUVELLE"), ("Name", "Nouvelle radio FM"), ("TimeZone", "America/Montreal"));
        update.StatusCode.Should().Be(HttpStatusCode.Redirect);
        using (var db = Db())
        {
            var st = await db.Stations.SingleAsync(s => s.Code == "NOUVELLE");
            st.Name.Should().Be("Nouvelle radio FM");
            st.TimeZone.Should().Be("America/Montreal");
            st.IsEnabled.Should().BeFalse("case décochée");
        }
        using var raw = new HttpClient { BaseAddress = _api!.BaseAddress };
        (await raw.GetFromJsonAsync<ServerInfoDto>("/api/version", ApiClient.Json))!.Stations.Should().NotContain("NOUVELLE", "désactivée : plus proposée aux postes");
        (await AuditAsync("station.create")).Should().HaveCount(4).And.ContainSingle(a => a.Success);
        (await AuditAsync("station.update")).Should().ContainSingle(a => a.Details!.Contains("fuseau Europe/Brussels → America/Montreal") && a.Details.Contains("désactivée"));

        // Un administrateur limite a certaines stations ne cree pas de station.
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("admin-demo", "Admin DEMO", "motdepasse7", UserRole.Admin, true, new[] { "DEMO" }));
        using var limited = await SignedInAsync("admin-demo", "motdepasse7");
        (await limited.PageAsync("/admin/stations")).Should().Contain("pas le droit de créer une station").And.NotContain("Autre radio");
        var forbidden = await limited.PostAsync("/admin/stations", "/admin/stations?handler=Update", ("Code", "AUTRE"), ("Name", "pirate"), ("TimeZone", "UTC"), ("Enabled", "true"));
        forbidden.Headers.Location!.OriginalString.Should().StartWith("/admin/refus");
    }

    [Fact]
    public async Task Categories_and_scan_roots_are_managed_under_the_media_mount_and_audited()
    {
        using var b = await SignedInAsync("prog", "motdepasse6");
        const string page = "/admin/mediatheque?station=DEMO";
        (await b.PostAsync(page, page + "&handler=CreateCategory", ("CategoryCode", "GOLD"), ("CategoryName", "Classiques"), ("CategoryKind", "Music"), ("CategoryColor", "#6c9cff")))
            .StatusCode.Should().Be(HttpStatusCode.Redirect);
        var badColor = await b.PostAsync(page, page + "&handler=CreateCategory", ("CategoryCode", "PUB"), ("CategoryKind", "Ad"), ("CategoryColor", "rouge"));
        (await badColor.Content.ReadAsStringAsync()).Should().Contain("#RRGGBB");
        var outside = await b.PostAsync(page, page + "&handler=AddRoot", ("RootPath", Path.GetTempPath()), ("RootKind", "Music"), ("RootRecursive", "true"));
        (await outside.Content.ReadAsStringAsync()).Should().Contain("sous la médiathèque montée");
        var escape = await b.PostAsync(page, page + "&handler=AddRoot", ("RootPath", "../.."), ("RootKind", "Music"));
        (await escape.Content.ReadAsStringAsync()).Should().Contain("sous la médiathèque montée");
        var missing = await b.PostAsync(page, page + "&handler=AddRoot", ("RootPath", "absent"), ("RootKind", "Music"));
        (await missing.Content.ReadAsStringAsync()).Should().Contain("Dossier introuvable");
        var add = await b.PostAsync(page, page + "&handler=AddRoot", ("RootPath", "musique"), ("RootKind", "Music"), ("RootCategory", "GOLD"), ("RootRecursive", "true"));
        add.StatusCode.Should().Be(HttpStatusCode.Redirect);
        using (var db = Db())
        {
            var root = await db.ScanRoots.SingleAsync(r => r.StationId == _demoId);
            root.Path.Should().Be(Path.Combine(MediaRoot, "musique"));
            root.DefaultCategoryId.Should().Be((await db.Categories.SingleAsync(c => c.Code == "GOLD")).Id);
            (await db.Categories.SingleAsync(c => c.Code == "GOLD")).Color.Should().Be("#6C9CFF");
        }
        var scan = await b.PostAsync(page, page + "&handler=Scan");
        scan.StatusCode.Should().Be(HttpStatusCode.Redirect);
        // Dossier vide : le scan finit vite et laisse sa ligne dans l'historique.
        var deadline = DateTime.UtcNow.AddSeconds(20);
        string html;
        do { await Task.Delay(200); html = await b.PageAsync(page); } while (!html.Contains("TERMINÉ") && DateTime.UtcNow < deadline);
        html.Should().Contain("TERMINÉ").And.Contain("Derniers passages");
        (await b.PageAsync(page)).Should().Contain(Path.Combine(MediaRoot, "musique"));

        (await AuditAsync("category.create")).Should().HaveCount(2).And.ContainSingle(a => a.Success && a.User == "prog" && a.StationId == _demoId);
        (await AuditAsync("root.add")).Should().HaveCount(4).And.ContainSingle(a => a.Success);
        (await AuditAsync("scan.start")).Should().ContainSingle(a => a.Success);
    }

    [Fact]
    public async Task A_category_is_deleted_from_the_web_and_its_button_is_greyed_while_it_holds_items()
    {
        using var b = await SignedInAsync("prog", "motdepasse6");
        const string page = "/admin/mediatheque?station=DEMO";
        var media = new Radio.Server.Core.Administration.MediaAdminService(Db);
        var full = await media.CreateCategoryAsync(_demoId, "PLEINE", "Avec un titre", ItemKind.Music, null);
        var empty = await media.CreateCategoryAsync(_demoId, "VIDE", "Sans rien", ItemKind.Music, null);
        using (var db = Db())
        {
            db.MediaItems.Add(new MediaItem { StationId = _demoId, CategoryId = full.Id, Kind = ItemKind.Music, Artist = "A", Title = "T", FilePath = "/m/1.flac", FilePathHash = "h1", DurationMs = 1000, SearchText = "a t" });
            await db.SaveChangesAsync();
        }

        string html = await b.PageAsync(page);
        Regex.IsMatch(html, "<button[^>]*\\sdisabled[^>]*title=\"La catégorie PLEINE porte encore 1 élément").Should().BeTrue("bouton grisé, avec la raison");
        Regex.IsMatch(html, $"handler=DeleteCategory[^>]*>\\s*<input type=\"hidden\" name=\"CategoryId\" value=\"{empty.Id}\"").Should().BeTrue("catégorie vide : suppression proposée");
        Regex.IsMatch(html, $"name=\"CategoryId\" value=\"{full.Id}\"><input type=\"hidden\" name=\"ConfirmDelete\"").Should().BeFalse("pas de formulaire de suppression pour une catégorie pleine");
        (await b.PageAsync(page + "&categorie=" + full.Id)).Should().Contain("Suppression impossible pour");

        (await b.PostAsync(page, page + "&handler=DeleteCategory", ("CategoryId", empty.Id.ToString()))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        Flash(await b.PageAsync(page)).Should().Contain("Cochez la case");
        // Envoi forgé malgré le bouton grisé : la règle tient côté serveur.
        (await b.PostAsync(page, page + "&handler=DeleteCategory", ("CategoryId", full.Id.ToString()), ("ConfirmDelete", "true"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        Flash(await b.PageAsync(page)).Should().Contain("porte encore 1 élément");
        (await b.PostAsync(page, page + "&handler=DeleteCategory", ("CategoryId", empty.Id.ToString()), ("ConfirmDelete", "true"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        Flash(await b.PageAsync(page)).Should().Contain("Catégorie VIDE supprimée");
        using (var db = Db()) (await db.Categories.Where(c => c.StationId == _demoId).Select(c => c.Code).ToListAsync()).Should().Contain("PLEINE").And.NotContain("VIDE");
        (await AuditAsync("category.delete")).Should().HaveCount(2)
            .And.ContainSingle(a => a.Success && a.User == "prog" && a.StationId == _demoId && a.Details!.Contains("VIDE"))
            .And.ContainSingle(a => !a.Success && a.Details!.Contains("PLEINE"));
    }

    /// <summary>
    /// Le rechargement automatique effacait la saisie pendant un scan. Une page qui porte des champs ne se recharge plus jamais seule ; le suivi en direct est une vue a part, sans aucun champ
    /// a perdre, qui rend la page complete des que le scan est fini.
    /// </summary>
    [Fact]
    public async Task A_running_scan_never_reloads_a_page_with_fields_and_is_followed_on_a_view_without_any()
    {
        var gate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        await using var api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test", MediaRoot = MediaRoot, BeforeScanForTests = ct => gate.Task.WaitAsync(ct) });
        using var b = new AdminBrowser(api.BaseAddress);
        (await b.LoginAsync("prog", "motdepasse6")).StatusCode.Should().Be(HttpStatusCode.Redirect);
        const string page = "/admin/mediatheque?station=DEMO";
        (await b.PostAsync(page, page + "&handler=AddRoot", ("RootPath", "musique"), ("RootKind", "Music"))).StatusCode.Should().Be(HttpStatusCode.Redirect);

        var scan = await b.PostAsync(page, page + "&handler=Scan");
        scan.StatusCode.Should().Be(HttpStatusCode.Redirect);
        string followed = scan.Headers.Location!.OriginalString;
        followed.Should().Contain("suivi=", "lancer un scan ouvre son suivi");

        string live = WebUtility.HtmlDecode(await b.PageAsync(followed));
        live.Should().Contain("http-equiv=\"refresh\" content=\"5\"").And.Contain("EN COURS").And.Contain("Arrêter le scan");
        Regex.IsMatch(live, "<(input|textarea|select)\b(?![^>]*type=\"hidden\")(?![^>]*type=\"radio\")").Should().BeFalse("aucun champ dans une page qui se recharge");

        string plain = WebUtility.HtmlDecode(await b.PageAsync(page));
        plain.Should().NotContain("http-equiv=\"refresh\"", "une saisie en cours ne doit pas disparaitre").And.Contain("name=\"CategoryCode\"").And.Contain("name=\"RootPath\"");
        plain.Should().Contain("EN COURS").And.Contain("Actualiser").And.Contain("Suivre le scan");

        gate.SetResult();
        await Hosting.HostingTestBed.EventuallyAsync(async () => WebUtility.HtmlDecode(await b.PageAsync(followed)).Contains("TERMINÉ"), "fin du scan");
        string done = WebUtility.HtmlDecode(await b.PageAsync(followed));
        done.Should().NotContain("http-equiv=\"refresh\"", "le scan fini : plus rien a suivre").And.Contain("name=\"CategoryCode\"", "la page complete revient toute seule");
    }

    [Fact]
    public async Task Audit_journal_lists_and_filters_actions()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        await b.PostAsync("/admin/stations", "/admin/stations?handler=Create", ("Code", "JOURNAL"), ("Name", "Journal"), ("TimeZone", "UTC"));
        await Browser().LoginAsync("visiteur", "faux");
        var all = await b.PageAsync("/admin/journal");
        all.Should().Contain("station.create").And.Contain("login").And.Contain("RÉUSSIE").And.Contain("REFUSÉE");
        var refused = await b.PageAsync("/admin/journal?issue=refus");
        refused.Should().Contain("data-label=\"Compte\">visiteur</td>").And.NotContain("data-label=\"Action\">station.create</td>", "la liste du filtre « Action » cite toutes les actions, pas le tableau");
        var byAction = await b.PageAsync("/admin/journal?action=station.");
        byAction.Should().Contain("JOURNAL").And.NotContain("data-label=\"Action\">login</td>");
        var byUser = await b.PageAsync("/admin/journal?compte=personne");
        byUser.Should().Contain("Aucune action");
    }

    // ------------------------------------------------------------------ presentation : theme, pont de preselections

    [Fact]
    public async Task The_theme_follows_the_system_until_this_browser_forces_it_and_never_loads_a_script()
    {
        using var b = Browser();
        string login = await b.PageAsync("/admin/login");
        login.Should().NotContain("data-theme=").And.Contain("name=\"mode\" value=\"dark\"").And.Contain("content=\"light dark\"");

        // Sans session : la page de connexion le propose aussi ; le retour reste sur l'administration.
        var dark = await b.PostAsync("/admin/login", "/admin/theme", ("mode", "dark"), ("rd", "/admin/login"));
        dark.StatusCode.Should().Be(HttpStatusCode.Redirect);
        dark.Headers.Location!.OriginalString.Should().Be("/admin/login");
        var cookie = dark.Headers.GetValues("Set-Cookie").Single(c => c.StartsWith("radio_theme=dark", StringComparison.Ordinal)).ToLowerInvariant();
        cookie.Should().Contain("path=/admin").And.Contain("httponly").And.Contain("samesite=lax").And.Contain("max-age=");
        string forced = await b.PageAsync("/admin/login");
        forced.Should().Contain("<html lang=\"fr\" data-theme=\"dark\">").And.Contain("<meta name=\"color-scheme\" content=\"dark\">");
        Regex.IsMatch(forced, "value=\"dark\" aria-pressed=\"true\"").Should().BeTrue("le bouton du thème forcé est enfoncé");
        forced.Should().NotContain("<script");

        // Connecte : meme choix, sur toutes les pages.
        (await b.PostAsync("/admin/login", "/admin/login", ("Username", "admin"), ("Password", "motdepasse1"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await b.PageAsync("/admin/comptes")).Should().Contain("data-theme=\"dark\"").And.Contain("name=\"rd\" value=\"/admin/comptes\"");
        var light = await b.PostAsync("/admin/comptes", "/admin/theme", ("mode", "light"), ("rd", "/admin/comptes"));
        light.Headers.Location!.OriginalString.Should().Be("/admin/comptes");
        (await b.PageAsync("/admin/comptes")).Should().Contain("data-theme=\"light\"");

        // Retour au systeme : cookie retire. Une valeur inconnue, ou un cookie forge, vaut « systeme ».
        (await b.PostAsync("/admin/comptes", "/admin/theme", ("mode", "system"), ("rd", "/admin/comptes"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await b.PageAsync("/admin/comptes")).Should().NotContain("data-theme=").And.Contain("content=\"light dark\"");
        b.Cookies.Add(b.Http.BaseAddress!, new Cookie("radio_theme", "x%22%3E%3Cscript%3E", "/admin"));
        (await b.PageAsync("/admin/comptes")).Should().NotContain("data-theme=").And.NotContain("<script");
    }

    [Fact]
    public async Task The_theme_form_needs_its_token_and_only_returns_inside_the_administration()
    {
        using var b = Browser();
        await b.PageAsync("/admin/login");
        (await b.Http.PostAsync("/admin/theme", new FormUrlEncodedContent(new Dictionary<string, string> { ["mode"] = "dark" }))).StatusCode.Should().Be(HttpStatusCode.BadRequest, "antiforgery, comme tout formulaire");
        foreach (var rd in new[] { "https://evil.example.com/admin", "//evil.example.com/admin", "/\\evil.example.com", "/api/users", "/admin/../api/users", "javascript:alert(1)", "" })
        {
            var r = await b.PostAsync("/admin/login", "/admin/theme", ("mode", "light"), ("rd", rd));
            r.StatusCode.Should().Be(HttpStatusCode.Redirect, rd);
            r.Headers.Location!.OriginalString.Should().Be("/admin", rd);
        }
        (await b.GetAsync("/admin/theme")).Headers.Location!.OriginalString.Should().Be("/admin", "rien à voir en GET");
    }

    [Fact]
    public async Task The_return_path_of_the_theme_form_drops_the_form_handler_and_keeps_the_query()
    {
        await new EncoderProfileService(Db).SaveOutputAsync(_demoId, new BroadcastOutputUpsertDto(0, "Essai", true, StreamServerKind.Icecast2, "127.0.0.1", 1, "/essai", "source", "x",
            StreamCodec.Mp3, 128, 48000, 2, null, null, null, null, false, MetadataMode.Off, 0, null, EncoderSignalSource.Processed));
        long id = (await new EncoderProfileService(Db).GetAsync(_demoId)).Single().Id;
        using var b = await SignedInAsync("admin", "motdepasse1");
        string edit = $"/admin/diffusion/sortie?station=DEMO&id={id}";
        var refused = await b.PostAsync(edit, edit + "&handler=Save", ("Input.Name", "Essai"), ("Input.ServerKind", "Icecast2"), ("Input.Host", "h"), ("Input.Port", "0"), ("Input.User", "source"), ("Input.Codec", "Mp3"),
            ("Input.BitrateKbps", "128"), ("Input.SampleRate", "48000"), ("Input.Channels", "2"), ("Input.MetadataMode", "Off"), ("Input.SignalSource", "Processed"));
        string html = WebUtility.HtmlDecode(await refused.Content.ReadAsStringAsync());
        html.Should().Contain($"name=\"rd\" value=\"/admin/diffusion/sortie?station=DEMO&id={id}\"").And.NotContain("name=\"rd\" value=\"/admin/diffusion/sortie?station=DEMO&id=" + id + "&handler");
    }

    [Fact]
    public async Task Station_keys_show_only_the_allowed_stations_light_the_current_one_and_the_menu_keeps_it()
    {
        using var admin = await SignedInAsync("admin", "motdepasse1");
        string dashboard = await admin.PageAsync("/admin");
        dashboard.Should().Contain("class=\"preset").And.Contain("preset-code\">DEMO<").And.Contain("preset-code\">AUTRE<");
        Regex.Count(dashboard, "href=\"/admin\\?station=AUTRE\"").Should().BeGreaterThan(0, "une touche ouvre la fiche de la station au tableau de bord");
        Regex.IsMatch(dashboard, "href=\"/admin/diffusion\"").Should().BeTrue("sans station choisie, le menu reste sans paramètre");

        // Une page par station : les touches gardent la page, le menu garde la station, la touche courante est allumee.
        string diffusion = WebUtility.HtmlDecode(await admin.PageAsync("/admin/diffusion?station=AUTRE"));
        diffusion.Should().Contain("href=\"/admin/diffusion?station=DEMO\"").And.Contain("href=\"/admin/stereotool?station=AUTRE\"").And.Contain("href=\"/admin/mediatheque?station=AUTRE\"");
        Regex.IsMatch(diffusion, "href=\"/admin/diffusion\\?station=AUTRE\" aria-current=\"true\"").Should().BeTrue("la touche de la station courante est allumée");
        diffusion.Should().Contain("href=\"/admin/comptes\"", "les pages de tout le serveur n'ont pas de station");

        // La fiche d'une sortie appartient a sa station : une touche ramene a la liste de l'autre.
        var saved = await new EncoderProfileService(Db).SaveOutputAsync(_demoId, new BroadcastOutputUpsertDto(0, "Essai", true, StreamServerKind.Icecast2, "127.0.0.1", 1, "/essai", "source", "x",
            StreamCodec.Mp3, 128, 48000, 2, null, null, null, null, false, MetadataMode.Off, 0, null, EncoderSignalSource.Processed));
        string sortie = WebUtility.HtmlDecode(await admin.PageAsync($"/admin/diffusion/sortie?station=DEMO&id={saved.Id}"));
        sortie.Should().Contain("href=\"/admin/diffusion?station=AUTRE\"").And.Contain("Sorties de Radio de démonstration");

        // Un compte limite ne voit ni la touche ni la fiche d'une autre station.
        using var prog = await SignedInAsync("prog", "motdepasse6");
        string own = await prog.PageAsync("/admin");
        own.Should().Contain("preset-code\">DEMO<").And.NotContain("preset-code\">AUTRE<").And.NotContain("station=AUTRE");
        var forbidden = await prog.GetAsync("/admin?station=AUTRE");
        forbidden.Headers.Location!.OriginalString.Should().StartWith("/admin/refus", "la fiche d'une station non autorisée est refusée");
        (await admin.GetAsync("/admin?station=INCONNUE")).StatusCode.Should().Be(HttpStatusCode.NotFound);
    }

    [Fact]
    public async Task A_limited_account_only_counts_its_own_stations()
    {
        using var prog = await SignedInAsync("prog", "motdepasse6");
        string limited = WebUtility.HtmlDecode(await prog.PageAsync("/admin"));
        limited.Should().NotContain("déclarée", "le nombre de stations du serveur ne le regarde pas").And.NotContain("AUTRE").And.NotContain("Autre radio");
        limited.Should().Contain("1 station(s) autorisée(s) pour ce compte");

        using var admin = await SignedInAsync("admin", "motdepasse1");
        WebUtility.HtmlDecode(await admin.PageAsync("/admin")).Should().Contain("2 station(s) déclarée(s) sur ce serveur");
    }

    [Fact]
    public async Task The_dashboard_says_in_a_sentence_how_things_are_and_shows_the_chosen_station()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        string html = WebUtility.HtmlDecode(await b.PageAsync("/admin"));
        html.Should().Contain("Aucune antenne ne tourne sur ce serveur.").And.Contain("NON TENUE PAR CE SERVEUR").And.Contain("Fiche de Autre radio", "aucune tenue : la première par code");
        string chosen = WebUtility.HtmlDecode(await b.PageAsync("/admin?station=DEMO"));
        chosen.Should().Contain("Fiche de Radio de démonstration").And.Contain("http-equiv=\"refresh\"");
        Regex.IsMatch(chosen, "<tr class=\"[^\"]*\" aria-current=\"true\">").Should().BeTrue("la ligne de la station choisie est marquée");
    }

    // ------------------------------------------------------------------ en-tetes et transport

    [Fact]
    public async Task Admin_responses_carry_strict_security_headers_and_no_script()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        foreach (var path in new[] { "/admin", "/admin/login", "/admin/stations", "/admin/comptes", "/admin/diffusion", "/admin/stereotool", "/admin/mediatheque", "/admin/piges", "/admin/journal", "/admin/mon-compte", "/admin/voicetracks" })
        {
            var r = await b.GetAsync(path);
            r.StatusCode.Should().BeOneOf(HttpStatusCode.OK, HttpStatusCode.Redirect);
            string csp = r.Headers.GetValues("Content-Security-Policy").Single();
            csp.Should().Contain("default-src 'none'").And.Contain("frame-ancestors 'none'").And.Contain("form-action 'self'").And.NotContain("unsafe");
            r.Headers.GetValues("X-Content-Type-Options").Single().Should().Be("nosniff");
            r.Headers.GetValues("X-Frame-Options").Single().Should().Be("DENY");
            r.Headers.GetValues("Referrer-Policy").Single().Should().Be("no-referrer");
            r.Headers.CacheControl!.NoStore.Should().BeTrue(path);
            if (r.StatusCode == HttpStatusCode.OK)
            {
                string html = await r.Content.ReadAsStringAsync();
                html.Should().NotContain("<script", path).And.NotContain(" style=\"", path).And.NotContain("http://", path);
            }
        }
        var css = await b.GetAsync(Radio.Server.Api.Admin.AdminAssets.Url("admin.css"));
        css.StatusCode.Should().Be(HttpStatusCode.OK);
        css.Content.Headers.ContentType!.MediaType.Should().Be("text/css");
        css.Headers.CacheControl!.ToString().Should().Contain("immutable");
        (await b.GetAsync("/admin/assets/Inter-Regular.ttf")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await b.GetAsync("/admin/assets/OFL-Inter.txt")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await b.GetAsync("/admin/assets/../../appsettings.json")).StatusCode.Should().Be(HttpStatusCode.NotFound);
    }

    [Fact]
    public async Task Plain_http_from_the_network_is_refused_and_https_through_a_trusted_proxy_gets_a_secure_cookie()
    {
        await using var proxied = await StartAsync(trustedProxies: "127.0.0.1");
        using var clear = new AdminBrowser(proxied.BaseAddress);
        clear.Http.DefaultRequestHeaders.Add("X-Forwarded-For", "203.0.113.7");
        clear.Http.DefaultRequestHeaders.Add("X-Forwarded-Proto", "http");
        var refused = await clear.GetAsync("/admin/login");
        refused.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        (await refused.Content.ReadAsStringAsync()).Should().Contain("Connexion chiffrée requise");
        (await clear.GetAsync("/api/admin/auth-check")).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "auth-check : appel interne de l'ingress, jamais un mot de passe");

        // Requete https vue par le mandataire : les cookies sont Secure (un CookieContainer ne les renverrait pas en http : on les porte a la main).
        using var secure = new HttpClient(new HttpClientHandler { UseCookies = false, AllowAutoRedirect = false }) { BaseAddress = proxied.BaseAddress };
        secure.DefaultRequestHeaders.Add("X-Forwarded-For", "203.0.113.7");
        secure.DefaultRequestHeaders.Add("X-Forwarded-Proto", "https");
        var form = await secure.GetAsync("/admin/login");
        form.StatusCode.Should().Be(HttpStatusCode.OK);
        var formCookies = form.Headers.GetValues("Set-Cookie").ToList();
        formCookies.Should().OnlyContain(c => c.ToLowerInvariant().Contains("secure"), "antiforgery aussi");
        var post = new HttpRequestMessage(HttpMethod.Post, "/admin/login")
        {
            Content = new FormUrlEncodedContent(new Dictionary<string, string> { ["Username"] = "admin", ["Password"] = "motdepasse1", ["__af"] = AdminBrowser.Token(await form.Content.ReadAsStringAsync()) }),
        };
        post.Headers.Add("Cookie", string.Join("; ", formCookies.Select(c => c.Split(';')[0])));
        var login = await secure.SendAsync(post);
        login.StatusCode.Should().Be(HttpStatusCode.Redirect);
        login.Headers.GetValues("Set-Cookie").Single(c => c.StartsWith("radio_admin=", StringComparison.Ordinal)).ToLowerInvariant().Should().Contain("secure");
        using var db = Db();
        (await db.Audit.AsNoTracking().Where(a => a.Action == "login" && a.Success).Select(a => a.RemoteAddress).ToListAsync()).Should().Contain("203.0.113.7");
    }
}
