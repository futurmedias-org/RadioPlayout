using System.Net;
using System.Text.RegularExpressions;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Oidc;
using Radio.Server.Api.Security;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Admin;

/// <summary>
/// La connexion d'une application declaree quand la double authentification est exigee (ADR-0056, ADR-0058) : le retour vers <c>/oidc/authorize</c> traverse l'etape du premier code comme celle des
/// connexions suivantes, sans session avant le code, et aucune etape ne s'enchaine jusqu'a l'application sans repasser par la page de relais.
/// </summary>
public sealed class OidcTotpTests : IAsyncLifetime
{
    private const string Redirect = "https://wiki.example.org/auth/oidc.callback";
    private const string Secret = "secret-du-wiki-suffisamment-long";

    private readonly TestDatabase _database = new();
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-oidc-totp-" + Guid.NewGuid().ToString("N"));
    private DateTime _now = new(2026, 11, 6, 12, 0, 0, DateTimeKind.Utc);
    private ApiServer? _api;

    private RadioDbContext Db() => new(_database.Options);

    public async Task InitializeAsync()
    {
        Directory.CreateDirectory(_root);
        string secretFile = Path.Combine(_root, "wiki");
        await File.WriteAllTextAsync(secretFile, Secret);
        using (var db = Db()) await db.Database.EnsureCreatedAsync();
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, null));
        _api = await ApiServer.StartAsync(
            new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", Totp: true, TotpClockForTests: () => _now,
                Oidc: new OidcOptions("https://radio.example.org", "radio.example.org", new[] { new OidcClient("wiki", Redirect, secretFile) })),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test", MediaRoot = _root, Secrets = Radio.Server.Core.Security.ServerSecretBox.FromKey(new byte[32]) });
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private static string AuthorizeUrl => "/oidc/authorize?response_type=code&client_id=wiki&redirect_uri=" + Uri.EscapeDataString(Redirect) + "&scope=openid%20profile%20email&state=etat-42";

    private static string RelayLink(string html) => WebUtility.HtmlDecode(Regex.Match(html, "<meta http-equiv=\"refresh\" content=\"0;url=([^\"]+)\">").Groups[1].Value);

    private string Current(byte[] secret) => Totp.Code(secret, Totp.StepAt(_now));

    private async Task<string> ExpectCodeAsync(AdminBrowser b, string rd)
    {
        // Fin du formulaire : la page de relais casse la chaine de redirections, puis le code part vers l'application.
        var relay = await b.GetAsync(rd);
        relay.StatusCode.Should().Be(HttpStatusCode.OK);
        var granted = await b.GetAsync(RelayLink(await relay.Content.ReadAsStringAsync()));
        granted.StatusCode.Should().Be(HttpStatusCode.Redirect);
        granted.Headers.Location!.GetLeftPart(UriPartial.Path).Should().Be(Redirect);
        granted.Headers.Location.Query.Should().Contain("state=etat-42").And.Contain("code=");
        return Regex.Match(granted.Headers.Location.Query, "code=([^&]+)").Groups[1].Value;
    }

    [Fact]
    public async Task The_way_back_to_authorize_goes_through_both_second_factor_steps()
    {
        using var b = new AdminBrowser(_api!.BaseAddress);
        var relay = await b.GetAsync(AuthorizeUrl);
        var second = await b.GetAsync(RelayLink(await relay.Content.ReadAsStringAsync()));
        string loginUrl = second.Headers.Location!.OriginalString;
        loginUrl.Should().StartWith("/admin/login?rd=");
        string rd = WebUtility.UrlDecode(Regex.Match(loginUrl, "rd=(.*)$").Groups[1].Value);

        // Premiere connexion : enrolement, retour conserve, aucune session et donc aucun code avant le premier code a 6 chiffres.
        var login = await b.PostAsync(loginUrl, "/admin/login", ("Username", "julie"), ("Password", "motdepasse2"), ("rd", rd));
        login.StatusCode.Should().Be(HttpStatusCode.Redirect);
        string enrol = login.Headers.Location!.OriginalString;
        enrol.Should().StartWith("/admin/login/enrolement").And.Contain("rd=");
        b.HasSession.Should().BeFalse();
        (await b.GetAsync(rd)).Headers.Location!.OriginalString.Should().StartWith("/admin/login?rd=", "password seul : pas de session, donc pas de code");
        string page = await b.PageAsync(enrol);
        byte[] secret = Totp.FromBase32(Regex.Match(page, "<p class=\"enrol-key mono\">([^<]+)</p>").Groups[1].Value);
        var confirmed = await b.PostAsync(enrol, enrol, ("Code", Current(secret)));
        confirmed.StatusCode.Should().Be(HttpStatusCode.OK);
        b.HasSession.Should().BeTrue();
        string done = await confirmed.Content.ReadAsStringAsync();
        done.Should().Contain("href=\"" + WebUtility.HtmlEncode(rd).Replace("&#x27;", "'", StringComparison.Ordinal), "le bouton de la page finale ramène à la connexion de l'application");
        string first = await ExpectCodeAsync(b, rd);
        using (var app = new HttpClient { BaseAddress = _api.BaseAddress })
            (await app.PostAsync("/oidc/token", new FormUrlEncodedContent(new Dictionary<string, string> { ["grant_type"] = "authorization_code", ["code"] = first, ["redirect_uri"] = Redirect, ["client_id"] = "wiki", ["client_secret"] = Secret }))).StatusCode.Should().Be(HttpStatusCode.OK);

        // Connexion suivante, navigateur neuf : etape du code, puis meme retour.
        _now = _now.AddSeconds(Totp.PeriodSeconds);
        using var next = new AdminBrowser(_api.BaseAddress);
        var again = await next.PostAsync(loginUrl, "/admin/login", ("Username", "julie"), ("Password", "motdepasse2"), ("rd", rd));
        string codePage = again.Headers.Location!.OriginalString;
        codePage.Should().StartWith("/admin/login/code").And.Contain("rd=");
        next.HasSession.Should().BeFalse();
        var entered = await next.PostAsync(codePage, codePage, ("Code", Current(secret)));
        entered.StatusCode.Should().Be(HttpStatusCode.Redirect);
        entered.Headers.Location!.OriginalString.Should().Be(rd, "le formulaire du code ne va que jusqu'à authorize");
        await ExpectCodeAsync(next, rd);
    }
}
