using System.Net;
using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Oidc;
using Radio.Server.Api.Security;
using Radio.Server.Data;
using Radio.Server.Tests.Alerts;
using Xunit;

namespace Radio.Server.Tests.Admin;

/// <summary>
/// Le serveur fournit la connexion d'applications declarees a partir de la session de l'administration web : Kestrel reel, un navigateur (<see cref="AdminBrowser"/>, qui suit les redirections
/// a la main) et un faux client qui echange le code comme le ferait l'application.
/// </summary>
public sealed class OidcProviderTests : IAsyncLifetime
{
    private const string Issuer = "https://radio.example.org";
    private const string Domain = "radio.example.org";
    private const string WikiRedirect = "https://wiki.example.org/auth/oidc.callback";
    private const string WikiSecret = "secret-du-wiki-suffisamment-long";
    private const string AdminOnlySecret = "secret-de-l-outil-reserve-aux-admins";

    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-oidc-" + Guid.NewGuid().ToString("N"));
    private readonly CapturedLog _log = new();
    private DateTime _now = new(2026, 11, 6, 12, 0, 0, DateTimeKind.Utc);
    private bool _frozen;
    private ApiServer? _api;

    public OidcProviderTests() => _options = _database.Options;

    private RadioDbContext Db() => new(_options);

    private string SecretFile(string name) => Path.Combine(_root, name);

    private OidcOptions Options(LoginThrottleOptions? throttle = null, bool plain = false) => new(Issuer, Domain, new[]
    {
        new OidcClient("wiki", WikiRedirect, SecretFile("wiki"), Label: "Wiki", Url: "https://wiki.example.org/"),
        new OidcClient("outil", "https://outil.example.org/retour", SecretFile("outil"), UserRole.Admin, "Outil", "https://outil.example.org/"),
    }, PlainBackchannel: plain, Throttle: throttle, UtcNow: () => _frozen ? _now : DateTime.UtcNow);

    public async Task InitializeAsync()
    {
        Directory.CreateDirectory(_root);
        await File.WriteAllTextAsync(SecretFile("wiki"), WikiSecret + "\n");
        await File.WriteAllTextAsync(SecretFile("outil"), AdminOnlySecret);
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            db.Stations.Add(new Station { Code = "DEMO", Name = "Radio de démonstration", TimeZone = "Europe/Paris" });
            await db.SaveChangesAsync();
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("Julie", "Julie Martin", "motdepasse2", UserRole.Host, true, new[] { "DEMO" }));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse3", UserRole.Observer, true, null));
        _api = await StartAsync(Options());
    }

    private Task<ApiServer> StartAsync(OidcOptions? oidc, string? trustedProxies = null) => ApiServer.StartAsync(
        new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", TrustedProxies: trustedProxies, Oidc: oidc),
        new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test", MediaRoot = _root }, _log.Factory());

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
        (await b.LoginAsync(user, password)).StatusCode.Should().Be(HttpStatusCode.Redirect);
        b.HasSession.Should().BeTrue();
        return b;
    }

    private static string AuthorizeUrl(string client = "wiki", string redirect = WikiRedirect, string state = "etat/42 +é", string? nonce = "le-nonce", string scope = "openid profile email", string? extra = null)
        => "/oidc/authorize?response_type=code&client_id=" + Uri.EscapeDataString(client) + "&redirect_uri=" + Uri.EscapeDataString(redirect) + "&scope=" + Uri.EscapeDataString(scope)
            + "&state=" + Uri.EscapeDataString(state) + (nonce is null ? "" : "&nonce=" + nonce) + (extra is null ? "" : "&" + extra);

    private static Dictionary<string, string> Query(Uri location) => location.Query.TrimStart('?').Split('&', StringSplitOptions.RemoveEmptyEntries)
        .Select(p => p.Split('=', 2)).ToDictionary(p => p[0], p => Uri.UnescapeDataString(p[1]));

    /// <summary>Lien de la page de relais, tel qu'un navigateur le suivrait (meme adresse que le rafraichissement automatique).</summary>
    private static string RelayLink(string html)
    {
        var refresh = Regex.Match(html, "<meta http-equiv=\"refresh\" content=\"0;url=([^\"]+)\">");
        refresh.Success.Should().BeTrue("la page rafraichit toute seule, sans script");
        string link = WebUtility.HtmlDecode(refresh.Groups[1].Value);
        WebUtility.HtmlDecode(Regex.Match(html, "<a class=\"btn btn-primary\" href=\"([^\"]+)\"").Groups[1].Value).Should().Be(link, "et le lien de secours va au meme endroit");
        html.Should().NotContain("<script");
        return link;
    }

    /// <summary>Navigation venue d'un autre site : le cookie SameSite=Strict n'est pas envoye, seul le rafraichissement de la page de relais le portera.</summary>
    private async Task<string> CrossSiteRelayAsync(string url)
    {
        using var other = new HttpClient(new HttpClientHandler { UseCookies = false, AllowAutoRedirect = false }) { BaseAddress = _api!.BaseAddress };
        var first = await other.GetAsync(url);
        first.StatusCode.Should().Be(HttpStatusCode.OK, "pas de renvoi vers la connexion tant que le cookie n'a pas eu sa chance");
        first.Headers.CacheControl!.NoStore.Should().BeTrue();
        return RelayLink(await first.Content.ReadAsStringAsync());
    }

    private async Task<string> CodeForAsync(AdminBrowser browser, string url)
    {
        var r = await browser.GetAsync(url);
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        r.Headers.Location!.GetLeftPart(UriPartial.Path).Should().Be(WikiRedirect);
        return Query(r.Headers.Location)["code"];
    }

    private HttpClient App() => new(new HttpClientHandler { AllowAutoRedirect = false }) { BaseAddress = _api!.BaseAddress };

    private async Task<HttpResponseMessage> ExchangeAsync(string code, string client = "wiki", string secret = WikiSecret, string redirect = WikiRedirect, string? verifier = null)
    {
        using var app = App();
        var form = new Dictionary<string, string> { ["grant_type"] = "authorization_code", ["code"] = code, ["redirect_uri"] = redirect, ["client_id"] = client, ["client_secret"] = secret };
        if (verifier is not null) form["code_verifier"] = verifier;
        return await app.PostAsync("/oidc/token", new FormUrlEncodedContent(form));
    }

    private static async Task<JsonElement> JsonAsync(HttpResponseMessage r) => JsonDocument.Parse(await r.Content.ReadAsStringAsync()).RootElement.Clone();

    private async Task<HttpResponseMessage> UserInfoAsync(string accessToken)
    {
        using var app = App();
        var request = new HttpRequestMessage(HttpMethod.Get, "/oidc/userinfo");
        request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", accessToken);
        return await app.SendAsync(request);
    }

    private static async Task ExpectGrantErrorAsync(HttpResponseMessage r, string because)
    {
        r.StatusCode.Should().Be(HttpStatusCode.BadRequest, because);
        (await JsonAsync(r)).GetProperty("error").GetString().Should().Be("invalid_grant", because);
    }

    private async Task<List<AuditRow>> AuditAsync(string action)
    {
        using var db = Db();
        return await db.Audit.AsNoTracking().Where(a => a.Action == action).OrderBy(a => a.Id).ToListAsync();
    }

    // ------------------------------------------------------------------ parcours complet

    [Fact]
    public async Task Full_flow_gives_a_code_a_signed_id_token_and_the_identity()
    {
        using var b = await SignedInAsync("Julie", "motdepasse2");
        var r = await b.GetAsync(AuthorizeUrl());
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        r.Headers.CacheControl!.NoStore.Should().BeTrue("un code ne reste dans aucun cache");
        var back = Query(r.Headers.Location!);
        r.Headers.Location!.GetLeftPart(UriPartial.Path).Should().Be(WikiRedirect);
        back["state"].Should().Be("etat/42 +é", "state rendu tel quel");

        var token = await ExchangeAsync(back["code"]);
        token.StatusCode.Should().Be(HttpStatusCode.OK);
        token.Headers.CacheControl!.NoStore.Should().BeTrue();
        token.Content.Headers.ContentEncoding.Should().BeEmpty();
        var json = await JsonAsync(token);
        json.GetProperty("token_type").GetString().Should().Be("Bearer");
        json.GetProperty("expires_in").GetInt64().Should().Be(300);
        string access = json.GetProperty("access_token").GetString()!;
        access.Should().NotContain(".", "jeton opaque").And.NotContain("Julie");

        // id_token : signature verifiee avec la cle publiee, revendications obligatoires, nonce rendu.
        string idToken = json.GetProperty("id_token").GetString()!;
        using var app = App();
        var discovery = await JsonAsync(await app.GetAsync("/.well-known/openid-configuration"));
        discovery.GetProperty("issuer").GetString().Should().Be(Issuer);
        discovery.GetProperty("authorization_endpoint").GetString().Should().Be(Issuer + "/oidc/authorize");
        discovery.GetProperty("token_endpoint").GetString().Should().Be(Issuer + "/oidc/token");
        discovery.GetProperty("userinfo_endpoint").GetString().Should().Be(Issuer + "/oidc/userinfo");
        discovery.GetProperty("jwks_uri").GetString().Should().Be(Issuer + "/oidc/jwks");
        discovery.GetProperty("code_challenge_methods_supported")[0].GetString().Should().Be("S256");
        var jwks = await JsonAsync(await app.GetAsync("/oidc/jwks"));
        var parts = idToken.Split('.');
        parts.Should().HaveCount(3);
        var header = JsonDocument.Parse(FromB64(parts[0])).RootElement;
        header.GetProperty("alg").GetString().Should().Be("RS256");
        var jwk = jwks.GetProperty("keys").EnumerateArray().Single(k => k.GetProperty("kid").GetString() == header.GetProperty("kid").GetString());
        jwk.TryGetProperty("d", out _).Should().BeFalse("seule la partie publique est publiée");
        using (var rsa = RSA.Create(new RSAParameters { Modulus = FromB64(jwk.GetProperty("n").GetString()!), Exponent = FromB64(jwk.GetProperty("e").GetString()!) }))
            rsa.VerifyData(Encoding.ASCII.GetBytes(parts[0] + "." + parts[1]), FromB64(parts[2]), HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1).Should().BeTrue();
        var claims = JsonDocument.Parse(FromB64(parts[1])).RootElement;
        claims.GetProperty("iss").GetString().Should().Be(Issuer);
        claims.GetProperty("aud").GetString().Should().Be("wiki");
        claims.GetProperty("nonce").GetString().Should().Be("le-nonce");
        claims.GetProperty("exp").GetInt64().Should().BeGreaterThan(claims.GetProperty("iat").GetInt64());
        claims.TryGetProperty("auth_time", out _).Should().BeTrue();
        claims.TryGetProperty("email_verified", out _).Should().BeFalse("une adresse synthétique n'a jamais été vérifiée");

        var info = await UserInfoAsync(access);
        info.StatusCode.Should().Be(HttpStatusCode.OK);
        var me = await JsonAsync(info);
        using var db = Db();
        int julieId = (await db.Users.AsNoTracking().SingleAsync(u => u.Username == "Julie")).Id;
        me.GetProperty("sub").GetString().Should().Be(julieId.ToString(System.Globalization.CultureInfo.InvariantCulture));
        me.GetProperty("name").GetString().Should().Be("Julie Martin");
        me.GetProperty("preferred_username").GetString().Should().Be("Julie");
        me.GetProperty("email").GetString().Should().Be("julie@" + Domain);
        claims.GetProperty("sub").GetString().Should().Be(me.GetProperty("sub").GetString());

        (await AuditAsync("oidc.connexion")).Should().ContainSingle(a => a.User == "Julie" && a.Success && a.Details!.StartsWith("wiki", StringComparison.Ordinal));
    }

    [Fact]
    public async Task The_secret_is_also_accepted_in_the_basic_header_and_the_nonce_stays_optional()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        string code = await CodeForAsync(b, AuthorizeUrl(nonce: null));
        using var app = App();
        var request = new HttpRequestMessage(HttpMethod.Post, "/oidc/token") { Content = new FormUrlEncodedContent(new Dictionary<string, string> { ["grant_type"] = "authorization_code", ["code"] = code, ["redirect_uri"] = WikiRedirect }) };
        request.Headers.Authorization = new AuthenticationHeaderValue("Basic", Convert.ToBase64String(Encoding.UTF8.GetBytes("wiki:" + WikiSecret)));
        var r = await app.SendAsync(request);
        r.StatusCode.Should().Be(HttpStatusCode.OK);
        var claims = JsonDocument.Parse(FromB64((await JsonAsync(r)).GetProperty("id_token").GetString()!.Split('.')[1])).RootElement;
        claims.TryGetProperty("nonce", out _).Should().BeFalse();
    }

    [Fact]
    public async Task Pkce_is_checked_when_the_application_uses_it()
    {
        string verifier = new('v', 50);
        string challenge = OidcProvider.Base64Url(SHA256.HashData(Encoding.ASCII.GetBytes(verifier)));
        string url = AuthorizeUrl(extra: "code_challenge=" + challenge + "&code_challenge_method=S256");
        using var b = await SignedInAsync("admin", "motdepasse1");
        (await ExchangeAsync(await CodeForAsync(b, url), verifier: verifier)).StatusCode.Should().Be(HttpStatusCode.OK);
        await ExpectGrantErrorAsync(await ExchangeAsync(await CodeForAsync(b, url), verifier: "mauvaise-preuve"), "preuve fausse");
        await ExpectGrantErrorAsync(await ExchangeAsync(await CodeForAsync(b, url)), "preuve absente");
        await ExpectGrantErrorAsync(await ExchangeAsync(await CodeForAsync(b, AuthorizeUrl()), verifier: verifier), "preuve sans défi");
        var plain = await b.GetAsync(AuthorizeUrl(extra: "code_challenge=" + challenge + "&code_challenge_method=plain"));
        Query(plain.Headers.Location!)["error"].Should().Be("invalid_request", "S256 seulement");
    }

    // ------------------------------------------------------------------ session de l'administration

    [Fact]
    public async Task Without_a_session_the_browser_goes_through_the_login_page_and_comes_back_on_authorize()
    {
        using var b = Browser();
        var relay = await b.GetAsync(AuthorizeUrl());
        relay.StatusCode.Should().Be(HttpStatusCode.OK, "premier passage : le cookie a peut-être été retenu par SameSite");
        relay.Headers.GetValues("Content-Security-Policy").Single().Should().Contain("default-src 'none'");
        string next = RelayLink(await relay.Content.ReadAsStringAsync());

        var second = await b.GetAsync(next);
        second.StatusCode.Should().Be(HttpStatusCode.Redirect);
        string loginUrl = second.Headers.Location!.OriginalString;
        loginUrl.Should().StartWith("/admin/login?rd=");

        // Connexion : le chemin de retour ramene sur authorize, pas sur l'administration.
        string rd = WebUtility.UrlDecode(Regex.Match(loginUrl, "rd=(.*)$").Groups[1].Value);
        rd.Should().StartWith("/oidc/authorize?").And.Contain("relais=2");
        var login = await b.PostAsync(loginUrl, "/admin/login", ("Username", "Julie"), ("Password", "motdepasse2"), ("rd", rd));
        login.StatusCode.Should().Be(HttpStatusCode.Redirect);
        login.Headers.Location!.OriginalString.Should().Be(rd);

        // Le formulaire ne s'enchaine jamais jusqu'a l'application : page intermediaire (form-action de la page de connexion).
        var afterForm = await b.GetAsync(rd);
        afterForm.StatusCode.Should().Be(HttpStatusCode.OK);
        string final = RelayLink(await afterForm.Content.ReadAsStringAsync());

        var granted = await b.GetAsync(final);
        granted.StatusCode.Should().Be(HttpStatusCode.Redirect);
        granted.Headers.Location!.GetLeftPart(UriPartial.Path).Should().Be(WikiRedirect);
        var back = Query(granted.Headers.Location);
        back["state"].Should().Be("etat/42 +é", "state conservé tout au long du détour");
        back.Should().NotContainKey("relais", "le marqueur reste chez nous");
        (await ExchangeAsync(back["code"])).StatusCode.Should().Be(HttpStatusCode.OK);
    }

    [Fact]
    public async Task A_signed_in_user_arriving_from_another_site_is_not_asked_for_a_password()
    {
        using var b = await SignedInAsync("Julie", "motdepasse2");
        string next = await CrossSiteRelayAsync(AuthorizeUrl());
        var second = await b.GetAsync(next);
        second.StatusCode.Should().Be(HttpStatusCode.Redirect);
        second.Headers.Location!.GetLeftPart(UriPartial.Path).Should().Be(WikiRedirect, "le rafraichissement part du serveur : le cookie arrive, pas de mot de passe");
        (await ExchangeAsync(Query(second.Headers.Location)["code"])).StatusCode.Should().Be(HttpStatusCode.OK);
    }

    [Fact]
    public async Task An_already_open_login_page_returns_to_authorize_without_a_form_and_no_step_loops()
    {
        using var b = await SignedInAsync("Julie", "motdepasse2");
        // Deja connecte : la page de connexion renvoie sur authorize, qui rend une page de relais, qui donne le code.
        string rd = AuthorizeUrl() + "&relais=2";
        var login = await b.GetAsync("/admin/login?rd=" + Uri.EscapeDataString(rd));
        login.StatusCode.Should().Be(HttpStatusCode.Redirect);
        login.Headers.Location!.OriginalString.Should().Be(rd);
        string final = RelayLink(await (await b.GetAsync(rd)).Content.ReadAsStringAsync());
        (await b.GetAsync(final)).Headers.Location!.GetLeftPart(UriPartial.Path).Should().Be(WikiRedirect);

        // Sans session, les marqueurs eux-memes ne mènent qu'au formulaire : il faut un humain pour continuer.
        using var anonymous = Browser();
        foreach (string relay in new[] { "1", "2" })
        {
            var r = await anonymous.GetAsync(AuthorizeUrl() + "&relais=" + relay);
            r.StatusCode.Should().Be(HttpStatusCode.Redirect, $"relais={relay}");
            r.Headers.Location!.OriginalString.Should().StartWith("/admin/login?rd=");
            (await anonymous.GetAsync(r.Headers.Location.OriginalString)).StatusCode.Should().Be(HttpStatusCode.OK, "le formulaire s'affiche");
        }
    }

    [Fact]
    public async Task A_disabled_account_gets_no_code_and_a_token_already_given_stops_working()
    {
        using var b = await SignedInAsync("Julie", "motdepasse2");
        var token = await JsonAsync(await ExchangeAsync(await CodeForAsync(b, AuthorizeUrl())));
        string access = token.GetProperty("access_token").GetString()!;
        string pending = await CodeForAsync(b, AuthorizeUrl());
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("Julie", "Julie Martin", null, UserRole.Host, false, new[] { "DEMO" }));

        var r = await b.GetAsync(AuthorizeUrl() + "&relais=1");
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        r.Headers.Location!.OriginalString.Should().StartWith("/admin/login", "session fermée : mêmes contrôles que l'administration");
        await ExpectGrantErrorAsync(await ExchangeAsync(pending), "code délivré avant la désactivation");
        (await UserInfoAsync(access)).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "l'application le découvre en interrogeant userinfo");
        (await AuditAsync("oidc.jeton")).Should().Contain(a => !a.Success && a.User == "Julie");
    }

    [Fact]
    public async Task A_changed_password_closes_the_session_and_invalidates_what_it_gave()
    {
        using var b = await SignedInAsync("Julie", "motdepasse2");
        string access = (await JsonAsync(await ExchangeAsync(await CodeForAsync(b, AuthorizeUrl())))).GetProperty("access_token").GetString()!;
        string pending = await CodeForAsync(b, AuthorizeUrl());
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("Julie", "Julie Martin", "nouveau-mot-de-passe", UserRole.Host, true, new[] { "DEMO" }));

        (await b.GetAsync(AuthorizeUrl() + "&relais=1")).Headers.Location!.OriginalString.Should().StartWith("/admin/login");
        await ExpectGrantErrorAsync(await ExchangeAsync(pending), "code d'avant le changement");
        (await UserInfoAsync(access)).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
    }

    [Fact]
    public async Task An_insufficient_role_is_told_to_the_application_and_audited_without_a_code()
    {
        using var b = await SignedInAsync("Julie", "motdepasse2");
        var r = await b.GetAsync(AuthorizeUrl("outil", "https://outil.example.org/retour", "mon-etat"));
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        r.Headers.Location!.GetLeftPart(UriPartial.Path).Should().Be("https://outil.example.org/retour");
        var back = Query(r.Headers.Location);
        back["error"].Should().Be("access_denied");
        back["state"].Should().Be("mon-etat");
        back.Should().NotContainKey("code");
        (await AuditAsync("oidc.connexion")).Should().ContainSingle(a => a.User == "Julie" && !a.Success && a.Details!.Contains("droit applications.outil manquant"));

        using var admin = await SignedInAsync("admin", "motdepasse1");
        var ok = await admin.GetAsync(AuthorizeUrl("outil", "https://outil.example.org/retour", "mon-etat"));
        Query(ok.Headers.Location!).Should().ContainKey("code");
    }

    [Fact]
    public async Task An_application_opens_by_its_own_right_or_a_joker_and_a_new_account_has_neither()
    {
        var users = new UserService(Db);
        async Task RulesAsync(params PermissionRuleDto[] rules) => await users.UpsertAsync(new UserUpsertRequest("neuf", "Neuf", "motdepasse4", UserRole.Observer, true, null, false, rules));
        async Task<Dictionary<string, string>> AnswerAsync(string client = "wiki", string redirect = WikiRedirect)
        {
            using var b = await SignedInAsync("neuf", "motdepasse4");
            var r = await b.GetAsync(AuthorizeUrl(client, redirect, "x"));
            r.StatusCode.Should().Be(HttpStatusCode.Redirect);
            return Query(r.Headers.Location!);
        }

        // Le wiki n'a pas de minRole : seul le droit decide. Un compte neuf n'a rien.
        await RulesAsync();
        (await AnswerAsync())["error"].Should().Be("access_denied");

        await RulesAsync(new PermissionRuleDto("applications.wiki"));
        (await AnswerAsync()).Should().ContainKey("code");
        (await AnswerAsync("outil", "https://outil.example.org/retour"))["error"].Should().Be("access_denied", "un droit vaut pour son application");

        await RulesAsync(new PermissionRuleDto("applications.*"));
        (await AnswerAsync()).Should().ContainKey("code");
        (await AnswerAsync("outil", "https://outil.example.org/retour"))["error"].Should().Be("access_denied", "minRole, encore lu, s'ajoute au droit : rien de plus n'est ouvert");

        await RulesAsync(new PermissionRuleDto("applications.*"), new PermissionRuleDto("applications.wiki", Deny: true));
        (await AnswerAsync())["error"].Should().Be("access_denied", "le refus gagne sur le joker");

        // Une regle sur une station n'existe pas pour un droit de tout le serveur.
        var act = () => users.UpsertAsync(new UserUpsertRequest("neuf", "Neuf", null, UserRole.Observer, true, null, false, new[] { new PermissionRuleDto("applications.wiki", "DEMO") }));
        await act.Should().ThrowAsync<Exception>();
    }

    [Fact]
    public async Task A_role_removed_between_the_code_and_the_exchange_stops_the_exchange()
    {
        using var admin = await SignedInAsync("visiteur", "motdepasse3");
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", null, UserRole.Admin, true, null));
        var r = await admin.GetAsync(AuthorizeUrl("outil", "https://outil.example.org/retour", "x"));
        string code = Query(r.Headers.Location!)["code"];
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", null, UserRole.Observer, true, null));
        await ExpectGrantErrorAsync(await ExchangeAsync(code, "outil", AdminOnlySecret, "https://outil.example.org/retour"), "rôle retiré");
    }

    [Fact]
    public async Task Prompt_none_never_shows_a_form_and_a_fresh_login_is_refused_rather_than_ignored()
    {
        using var anonymous = Browser();
        var r = await anonymous.GetAsync(AuthorizeUrl(extra: "prompt=none") + "&relais=1");
        r.Headers.Location!.GetLeftPart(UriPartial.Path).Should().Be(WikiRedirect);
        Query(r.Headers.Location)["error"].Should().Be("login_required");
        using var b = await SignedInAsync("Julie", "motdepasse2");
        Query((await b.GetAsync(AuthorizeUrl(extra: "prompt=none"))).Headers.Location!).Should().ContainKey("code");
        Query((await b.GetAsync(AuthorizeUrl(extra: "prompt=login"))).Headers.Location!)["error"].Should().Be("login_required");
        Query((await b.GetAsync(AuthorizeUrl(extra: "max_age=3600"))).Headers.Location!).Should().ContainKey("code");
    }

    // ------------------------------------------------------------------ adresse de retour et demandes fausses

    [Theory]
    [InlineData("https://evil.example.com/auth/oidc.callback")]
    [InlineData("https://wiki.example.org/auth/oidc.callback/")]
    [InlineData("https://wiki.example.org/auth/oidc.callback?x=1")]
    [InlineData("https://WIKI.example.org/auth/oidc.callback")]
    [InlineData("http://wiki.example.org/auth/oidc.callback")]
    [InlineData("https://wiki.example.org/auth/OIDC.callback")]
    public async Task A_redirect_address_that_is_not_exactly_the_declared_one_is_refused_without_a_redirect(string redirect)
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        var r = await b.GetAsync(AuthorizeUrl(redirect: redirect));
        r.StatusCode.Should().Be(HttpStatusCode.BadRequest);
        r.Headers.Location.Should().BeNull();
        WebUtility.HtmlDecode(await r.Content.ReadAsStringAsync()).Should().Contain("Demande refusée").And.NotContain(redirect);
        (await AuditAsync("oidc.connexion")).Should().Contain(a => !a.Success && a.Details!.Contains("adresse de retour"));
    }

    [Fact]
    public async Task An_unknown_application_is_refused_without_a_redirect()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        var r = await b.GetAsync(AuthorizeUrl(client: "inconnue"));
        r.StatusCode.Should().Be(HttpStatusCode.BadRequest);
        r.Headers.Location.Should().BeNull();
        (await AuditAsync("oidc.connexion")).Should().Contain(a => !a.Success && a.Details == "refusée : application inconnue");
    }

    [Fact]
    public async Task Only_the_code_flow_with_openid_is_accepted()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        Query((await b.GetAsync(AuthorizeUrl().Replace("response_type=code", "response_type=token", StringComparison.Ordinal))).Headers.Location!)["error"].Should().Be("unsupported_response_type");
        Query((await b.GetAsync(AuthorizeUrl(scope: "profile email"))).Headers.Location!)["error"].Should().Be("invalid_scope");
        Query((await b.GetAsync(AuthorizeUrl(extra: "request=abc"))).Headers.Location!)["error"].Should().Be("request_not_supported");
        Query((await b.GetAsync(AuthorizeUrl(extra: "state=doublon"))).Headers.Location!)["error"].Should().Be("invalid_request");

        // Le jeton d'acces ne donne que ce qui a ete demande.
        string code = await CodeForAsync(b, AuthorizeUrl(scope: "openid"));
        var me = await JsonAsync(await UserInfoAsync((await JsonAsync(await ExchangeAsync(code))).GetProperty("access_token").GetString()!));
        me.TryGetProperty("sub", out _).Should().BeTrue();
        me.TryGetProperty("email", out _).Should().BeFalse();
        me.TryGetProperty("name", out _).Should().BeFalse();
    }

    // ------------------------------------------------------------------ token

    [Fact]
    public async Task A_wrong_secret_is_refused_audited_and_the_code_survives()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        string code = await CodeForAsync(b, AuthorizeUrl());
        var r = await ExchangeAsync(code, secret: "pas-le-bon-secret-pas-le-bon");
        r.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await JsonAsync(r)).GetProperty("error").GetString().Should().Be("invalid_client");
        (await ExchangeAsync(code, client: "inconnue")).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        var audit = await AuditAsync("oidc.jeton");
        audit.Should().Contain(a => !a.Success && a.User == "wiki" && a.Details == "refusé : mauvais secret");
        audit.Should().Contain(a => !a.Success && a.Details == "refusé : application inconnue");
        (await ExchangeAsync(code)).StatusCode.Should().Be(HttpStatusCode.OK, "le code n'a pas été brûlé par un mauvais secret");
    }

    [Fact]
    public async Task A_code_works_once_and_a_replay_removes_the_token_it_gave()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        string code = await CodeForAsync(b, AuthorizeUrl());
        var first = await ExchangeAsync(code);
        first.StatusCode.Should().Be(HttpStatusCode.OK);
        string access = (await JsonAsync(first)).GetProperty("access_token").GetString()!;
        (await UserInfoAsync(access)).StatusCode.Should().Be(HttpStatusCode.OK);

        await ExpectGrantErrorAsync(await ExchangeAsync(code), "second usage");
        (await UserInfoAsync(access)).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "le jeton obtenu par ce code est retiré");
        (await AuditAsync("oidc.jeton")).Should().Contain(a => !a.Success && a.Details!.Contains("déjà utilisé"));
    }

    [Fact]
    public async Task A_code_expires_after_sixty_seconds_and_a_token_after_its_lifetime()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        _now = DateTime.UtcNow;
        _frozen = true;
        string late = await CodeForAsync(b, AuthorizeUrl());
        string good = await CodeForAsync(b, AuthorizeUrl());
        _now += TimeSpan.FromSeconds(59);
        var token = await ExchangeAsync(good);
        token.StatusCode.Should().Be(HttpStatusCode.OK, "59 s");
        string access = (await JsonAsync(token)).GetProperty("access_token").GetString()!;
        _now += TimeSpan.FromSeconds(1);
        await ExpectGrantErrorAsync(await ExchangeAsync(late), "60 s");
        (await AuditAsync("oidc.jeton")).Should().Contain(a => !a.Success && a.Details!.Contains("expiré"));

        (await UserInfoAsync(access)).StatusCode.Should().Be(HttpStatusCode.OK);
        _now += TimeSpan.FromSeconds(300);
        var expired = await UserInfoAsync(access);
        expired.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        expired.Headers.WwwAuthenticate.ToString().Should().Contain("invalid_token");
    }

    [Fact]
    public async Task A_code_is_bound_to_its_application_and_its_redirect_address()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        await ExpectGrantErrorAsync(await ExchangeAsync(await CodeForAsync(b, AuthorizeUrl()), "outil", AdminOnlySecret), "code d'une autre application");
        await ExpectGrantErrorAsync(await ExchangeAsync(await CodeForAsync(b, AuthorizeUrl()), redirect: "https://wiki.example.org/autre"), "autre adresse de retour");
        await ExpectGrantErrorAsync(await ExchangeAsync("code-invente"), "code inconnu");
        using var app = App();
        (await JsonAsync(await app.PostAsync("/oidc/token", new FormUrlEncodedContent(new Dictionary<string, string> { ["grant_type"] = "password", ["client_id"] = "wiki", ["client_secret"] = WikiSecret, ["username"] = "admin", ["password"] = "motdepasse1" }))))
            .GetProperty("error").GetString().Should().Be("unsupported_grant_type");
        (await app.PostAsync("/oidc/token", new StringContent("{}", Encoding.UTF8, "application/json"))).StatusCode.Should().Be(HttpStatusCode.BadRequest);
    }

    [Fact]
    public async Task Token_attempts_are_throttled_even_with_the_right_secret()
    {
        await _api!.DisposeAsync();
        _api = await StartAsync(Options(new LoginThrottleOptions(MaxFailuresPerAccount: 3, MaxFailuresPerAddress: 50)));
        for (int i = 0; i < 3; i++) (await ExchangeAsync("x", secret: "mauvais-secret-mauvais-secret-" + i)).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        var blocked = await ExchangeAsync("x");
        blocked.StatusCode.Should().Be((HttpStatusCode)429);
        blocked.Headers.RetryAfter.Should().NotBeNull();
        (await AuditAsync("oidc.jeton")).Should().Contain(a => !a.Success && a.Details!.Contains("trop de tentatives"));
    }

    [Fact]
    public async Task A_rotated_secret_applies_without_a_restart_and_an_unreadable_one_lets_nobody_in()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        string code = await CodeForAsync(b, AuthorizeUrl());
        await File.WriteAllTextAsync(SecretFile("wiki"), "le-nouveau-secret-du-wiki-tout-neuf");
        (await ExchangeAsync(code)).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "l'ancien secret ne vaut plus");
        (await ExchangeAsync(code, secret: "le-nouveau-secret-du-wiki-tout-neuf")).StatusCode.Should().Be(HttpStatusCode.OK);

        await File.WriteAllTextAsync(SecretFile("wiki"), "trop-court");
        (await ExchangeAsync("x", secret: "trop-court")).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "un secret trop court ne vaut pas");
        File.Delete(SecretFile("wiki"));
        (await ExchangeAsync("x", secret: "")).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "fichier absent : un secret vide n'ouvre rien");
        _log.All.Should().Contain("illisible");
        _log.All.Should().NotContain("le-nouveau-secret").And.NotContain("trop-court");
    }

    // ------------------------------------------------------------------ transport

    [Fact]
    public async Task Over_the_network_in_clear_the_browser_step_and_the_backchannel_are_refused_unless_the_operator_allowed_the_backchannel()
    {
        await _api!.DisposeAsync();
        _api = await StartAsync(Options(), trustedProxies: "127.0.0.1");
        using var clear = App();
        clear.DefaultRequestHeaders.Add("X-Forwarded-For", "203.0.113.7");
        clear.DefaultRequestHeaders.Add("X-Forwarded-Proto", "http");
        var page = await clear.GetAsync(AuthorizeUrl());
        page.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        (await page.Content.ReadAsStringAsync()).Should().Contain("Connexion chiffrée requise");
        var token = await clear.PostAsync("/oidc/token", new FormUrlEncodedContent(new Dictionary<string, string> { ["grant_type"] = "authorization_code", ["code"] = "x", ["client_id"] = "wiki", ["client_secret"] = WikiSecret }));
        token.StatusCode.Should().Be(HttpStatusCode.BadRequest);
        (await JsonAsync(token)).GetProperty("error").GetString().Should().Be("invalid_request");
        (await clear.GetAsync("/oidc/userinfo")).StatusCode.Should().Be(HttpStatusCode.BadRequest);

        await _api.DisposeAsync();
        _api = await StartAsync(Options(plain: true), trustedProxies: "127.0.0.1");
        using var neighbour = App();
        neighbour.DefaultRequestHeaders.Add("X-Forwarded-For", "10.42.0.9");
        neighbour.DefaultRequestHeaders.Add("X-Forwarded-Proto", "http");
        (await neighbour.GetAsync(AuthorizeUrl())).StatusCode.Should().Be(HttpStatusCode.Forbidden, "le navigateur, jamais en clair");
        var allowed = await neighbour.PostAsync("/oidc/token", new FormUrlEncodedContent(new Dictionary<string, string> { ["grant_type"] = "authorization_code", ["code"] = "x", ["client_id"] = "wiki", ["client_secret"] = WikiSecret }));
        (await JsonAsync(allowed)).GetProperty("error").GetString().Should().Be("invalid_grant", "le secret est accepté, seul le code est faux");
        (await neighbour.GetAsync("/oidc/userinfo")).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
    }

    // ------------------------------------------------------------------ declaration et menu

    [Fact]
    public async Task Without_a_declaration_no_route_answers_and_the_menu_stays_as_it_was()
    {
        await _api!.DisposeAsync();
        _api = await StartAsync(null);
        using var b = await SignedInAsync("admin", "motdepasse1");
        foreach (string path in new[] { "/oidc/authorize", "/oidc/userinfo", "/oidc/jwks", "/.well-known/openid-configuration" })
            (await b.GetAsync(path)).StatusCode.Should().Be(HttpStatusCode.NotFound, path);
        (await b.Http.PostAsync("/oidc/token", new FormUrlEncodedContent(new Dictionary<string, string>()))).StatusCode.Should().Be(HttpStatusCode.NotFound);
        (await b.PageAsync("/admin")).Should().NotContain("Applications");
        using var db = Db();
        (await db.ServerSettings.AnyAsync(s => s.Key == OidcSigner.SettingKey)).Should().BeFalse("aucune clé créée pour rien");
    }

    [Fact]
    public async Task The_menu_shows_each_account_what_it_may_open()
    {
        using var julie = await SignedInAsync("Julie", "motdepasse2");
        var page = await julie.PageAsync("/admin");
        page.Should().Contain("Applications").And.Contain("href=\"https://wiki.example.org/\"").And.Contain("rel=\"noopener noreferrer\"");
        page.Should().NotContain("outil.example.org", "réservé aux administrateurs");
        page.Should().NotContain("style=\"", "CSP sans style en ligne");
        using var admin = await SignedInAsync("admin", "motdepasse1");
        (await admin.PageAsync("/admin")).Should().Contain("href=\"https://wiki.example.org/\"").And.Contain("href=\"https://outil.example.org/\"");
    }

    [Fact]
    public void A_wrong_declaration_is_reported_and_never_stops_the_server()
    {
        var log = new CapturedLog();
        var logger = log.Factory().CreateLogger("Oidc");
        const string OneApp = "[{\"id\":\"wiki\",\"redirectUri\":\"https://wiki.example.org/cb\",\"secretFile\":\"/run/secret\",\"label\":\"Wiki\",\"url\":\"https://wiki.example.org\"}]";
        OidcOptions? Read(string? clients, string? issuer = Issuer, string? domain = Domain, string? minutes = null, string? plain = null) => OidcOptions.FromConfiguration(key => key switch
        {
            "OIDC_CLIENTS" => clients,
            "OIDC_ISSUER" => issuer,
            "OIDC_EMAIL_DOMAIN" => domain,
            "OIDC_ACCESS_TOKEN_MINUTES" => minutes,
            "OIDC_PLAIN_BACKCHANNEL" => plain,
            _ => null,
        }, logger);

        Read(null).Should().BeNull();
        log.All.Should().BeEmpty("rien de déclaré : aucun bruit");

        var ok = Read(OneApp, Issuer + "/", "Radio.Example.ORG", "10", "true")!;
        ok.Issuer.Should().Be(Issuer);
        ok.EmailDomain.Should().Be(Domain);
        ok.AccessTokenLifetimeValue.Should().Be(TimeSpan.FromMinutes(10));
        ok.PlainBackchannel.Should().BeTrue();
        ok.Clients.Should().ContainSingle().Which.LegacyMinRole.Should().BeNull("le droit applications.<id> décide seul");
        Read(OneApp)!.AccessTokenLifetimeValue.Should().Be(TimeSpan.FromMinutes(5));
        Read(OneApp)!.PlainBackchannel.Should().BeFalse();

        foreach (var broken in new[]
        {
            Read("pas du json"), Read("{}"), Read("[]"), Read(OneApp, issuer: null), Read(OneApp, issuer: "http://radio.example.org"), Read(OneApp, issuer: "https://radio.example.org/chemin"),
            Read(OneApp, domain: null), Read(OneApp, domain: "pas un domaine"), Read(OneApp, minutes: "0"), Read(OneApp, minutes: "721"), Read(OneApp, minutes: "abc"), Read(OneApp, plain: "peut-etre"),
        }) broken.Should().BeNull();
        log.All.Should().Contain("desactivee");

        // Une application fausse n'emporte pas les autres, et un role illisible ne devient jamais « tout le monde ».
        var some = Read("[{\"id\":\"wiki\",\"redirectUri\":\"https://wiki.example.org/cb\",\"secretFile\":\"/s\"},"
            + "{\"id\":\"Majuscule\",\"redirectUri\":\"https://a.example.org/cb\",\"secretFile\":\"/s\"},"
            + "{\"id\":\"fragment\",\"redirectUri\":\"https://a.example.org/cb#x\",\"secretFile\":\"/s\"},"
            + "{\"id\":\"sans-secret\",\"redirectUri\":\"https://a.example.org/cb\"},"
            + "{\"id\":\"role\",\"redirectUri\":\"https://a.example.org/cb\",\"secretFile\":\"/s\",\"minRole\":\"Chef\"},"
            + "{\"id\":\"role2\",\"redirectUri\":\"https://a.example.org/cb\",\"secretFile\":\"/s\",\"minRole\":\"99\"},"
            + "{\"id\":\"lien\",\"redirectUri\":\"https://a.example.org/cb\",\"secretFile\":\"/s\",\"url\":\"javascript:alert(1)\"},"
            + "{\"id\":\"wiki\",\"redirectUri\":\"https://b.example.org/cb\",\"secretFile\":\"/s\"}]")!;
        some.Clients.Should().ContainSingle().Which.RedirectUri.Should().Be("https://wiki.example.org/cb");
    }

    [Theory]
    [InlineData("julie", 3, "julie")]
    [InlineData("Julie", 3, "julie")]
    [InlineData("jean.dupont", 3, "jean.dupont")]
    [InlineData("a_b-c", 3, "a_b-c")]
    [InlineData("Éric", 12, "eric+12")]
    [InlineData("Jean Dupont", 7, "jean-dupont+7")]
    [InlineData("..a..b..", 7, "a.b+7")]
    [InlineData("株式会社", 7, "compte+7")]
    public void The_synthetic_address_is_stable_and_valid(string username, int id, string local) => OidcIdentity.LocalPart(username, id).Should().Be(local);

    [Fact]
    public void A_long_username_stays_a_valid_local_part()
    {
        OidcIdentity.LocalPart(new string('a', 64), 1).Should().HaveLength(64);
        var lossy = OidcIdentity.LocalPart(new string('é', 64), 12345);
        lossy.Length.Should().BeLessThanOrEqualTo(64);
        lossy.Should().EndWith("+12345");
    }

    // ------------------------------------------------------------------ journal

    [Fact]
    public async Task No_token_code_or_secret_reaches_the_log_or_the_audit()
    {
        using var b = await SignedInAsync("admin", "motdepasse1");
        string code = await CodeForAsync(b, AuthorizeUrl());
        var json = await JsonAsync(await ExchangeAsync(code));
        string access = json.GetProperty("access_token").GetString()!;
        string idToken = json.GetProperty("id_token").GetString()!;
        await UserInfoAsync(access);
        await ExchangeAsync(code);
        await ExchangeAsync(code, secret: "mauvais-secret-qui-ne-doit-pas-sortir");
        using var db = Db();
        var audit = string.Join("\n", (await db.Audit.AsNoTracking().ToListAsync()).Select(a => a.Details));
        foreach (string text in new[] { _log.All, audit })
        {
            text.Should().NotContain(code).And.NotContain(access).And.NotContain(idToken).And.NotContain(WikiSecret).And.NotContain("mauvais-secret");
        }
    }

    [Fact]
    public async Task The_signing_key_is_created_once_and_survives_a_restart()
    {
        using var app = App();
        string first = (await JsonAsync(await app.GetAsync("/oidc/jwks"))).GetProperty("keys")[0].GetProperty("kid").GetString()!;
        await _api!.DisposeAsync();
        _api = await StartAsync(Options());
        using var again = App();
        (await JsonAsync(await again.GetAsync("/oidc/jwks"))).GetProperty("keys")[0].GetProperty("kid").GetString().Should().Be(first);
    }

    private static byte[] FromB64(string s)
    {
        string p = s.Replace('-', '+').Replace('_', '/');
        switch (p.Length % 4) { case 2: p += "=="; break; case 3: p += "="; break; }
        return Convert.FromBase64String(p);
    }
}
