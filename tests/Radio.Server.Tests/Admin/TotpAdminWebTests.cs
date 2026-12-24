using System.Net;
using System.Text.RegularExpressions;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Admin;
using Radio.Server.Api.Admin.Pages;
using Radio.Server.Api.Security;
using Radio.Server.Core.Security;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Admin;

/// <summary>
/// Double authentification de l'administration web (ADR-0056), parcours complets sur Kestrel reel avec les jetons antiforgery et les cookies d'un navigateur : pas de session avant le code,
/// instructions et QR code, codes de secours affiches une fois, reinitialisation par un administrateur, connexions suivantes, RADIO_TOTP=off.
/// </summary>
public sealed class TotpAdminWebTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private ApiServer? _api;
    private DateTime _now = new(2026, 11, 6, 12, 0, 10, DateTimeKind.Utc);

    private RadioDbContext Db() => new(_database.Options);

    public async Task InitializeAsync()
    {
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            db.Stations.Add(new Station { Code = "DEMO", Name = "Radio de démonstration", TimeZone = "Europe/Paris" });
            await db.SaveChangesAsync();
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "DEMO" }));
        _api = await StartAsync();
    }

    private Task<ApiServer> StartAsync(bool totp = true, ServerSecretBox? secrets = null) => ApiServer.StartAsync(
        new ApiOptions("127.0.0.1", 0, "secret-de-test-totp-web-assez-long", Totp: totp, TotpClockForTests: () => _now, LoginThrottle: new LoginThrottleOptions(MaxFailuresPerAccount: 3, MaxFailuresPerAddress: 50)),
        new ApiContext { Db = Db, VoiceTrackRoot = Path.GetTempPath(), ServerVersion = "test", Secrets = secrets ?? ServerSecretBox.FromKey(new byte[32]) });

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        _database.Dispose();
    }

    private AdminBrowser Browser() => new(_api!.BaseAddress);

    private void NextStep() => _now = _now.AddSeconds(Totp.PeriodSeconds);

    private string Current(byte[] secret, int offset = 0) => Totp.Code(secret, Totp.StepAt(_now) + offset);

    private static byte[] KeyOn(string html)
    {
        var m = Regex.Match(html, "<p class=\"enrol-key mono\">([^<]+)</p>");
        m.Success.Should().BeTrue("la page montre la cle a recopier");
        return Totp.FromBase32(m.Groups[1].Value);
    }

    private static IReadOnlyList<string> CodesOn(string html)
        => Regex.Matches(html, "<li>([0-9A-Z]{4}(?:-[0-9A-Z]{4}){3})</li>").Select(m => m.Groups[1].Value).ToList();

    private async Task<List<AuditRow>> AuditAsync(string action)
    {
        using var db = Db();
        return await db.Audit.AsNoTracking().Where(a => a.Action == action).OrderBy(a => a.Id).ToListAsync();
    }

    /// <summary>Enrolement complet d'un compte : rend le secret, les codes de secours et le navigateur connecte.</summary>
    private async Task<(AdminBrowser Browser, byte[] Secret, IReadOnlyList<string> Recovery)> EnrollAsync(string user = "admin", string password = "motdepasse1")
    {
        var b = Browser();
        var login = await b.LoginAsync(user, password);
        login.StatusCode.Should().Be(HttpStatusCode.Redirect);
        login.Headers.Location!.OriginalString.Should().StartWith("/admin/login/enrolement");
        string page = await b.PageAsync(login.Headers.Location.OriginalString);
        var secret = KeyOn(page);
        var confirmed = await b.PostAsync(login.Headers.Location.OriginalString, login.Headers.Location.OriginalString, ("Code", Current(secret)));
        confirmed.StatusCode.Should().Be(HttpStatusCode.OK);
        var codes = CodesOn(await confirmed.Content.ReadAsStringAsync());
        codes.Should().HaveCount(RecoveryCodes.Count);
        NextStep();
        return (b, secret, codes);
    }

    // ------------------------------------------------------------------ premiere connexion

    [Fact]
    public async Task First_login_shows_the_instructions_and_opens_no_session_until_the_first_code()
    {
        using var b = Browser();
        var login = await b.LoginAsync("admin", "motdepasse1");
        login.StatusCode.Should().Be(HttpStatusCode.Redirect);
        string target = login.Headers.Location!.OriginalString;
        target.Should().Be("/admin/login/enrolement");
        b.HasSession.Should().BeFalse("pas de cookie de session avant le premier code");

        // Le cookie de cette etape est court, HttpOnly, et limite a ces pages.
        string setCookie = string.Join("\n", login.Headers.GetValues("Set-Cookie"));
        setCookie.Should().Contain("radio_2fa=").And.Contain("httponly").And.Contain("samesite=strict").And.Contain("path=/admin/login");

        // En cours d'enrolement : aucune page, aucun acces.
        (await b.GetAsync("/admin")).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await b.GetAsync("/admin/comptes")).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await b.GetAsync("/admin/mon-compte")).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await b.GetAsync("/api/admin/auth-check")).StatusCode.Should().Be(HttpStatusCode.Unauthorized);

        string page = await b.PageAsync(target);
        page.Should().Contain(TotpGuide.EnrollTitle);
        foreach (string word in new[] { "Google Authenticator", "Microsoft Authenticator", "2FAS", "Authy", "trousseau", "QR code", "6 chiffres", "30 secondes" })
            page.Should().Contain(word);
        page.Should().Contain("<svg class=\"qr\"").And.NotContain("style=", "la CSP interdit le style en ligne");
        page.Should().NotContain("TOTP", "pas de jargon a l'ecran").And.NotContain(ContractVersion.Full);
        var secret = KeyOn(page);
        KeyOn(await b.PageAsync(target)).Should().Equal(secret, "recharger la page garde le meme QR code");

        // Mauvais code : on reste sur la page, avec le meme QR code et le conseil.
        string wrong = Current(secret) == "111111" ? "222222" : "111111";
        var refused = await b.PostAsync(target, target, ("Code", wrong));
        refused.StatusCode.Should().Be(HttpStatusCode.OK);
        string again = await refused.Content.ReadAsStringAsync();
        again.Should().Contain("en automatique");
        KeyOn(again).Should().Equal(secret);
        b.HasSession.Should().BeFalse();

        // Bon code : session ouverte, codes de secours affiches cette fois-ci seulement.
        var ok = await b.PostAsync(target, target, ("Code", Current(secret)));
        ok.StatusCode.Should().Be(HttpStatusCode.OK);
        string done = await ok.Content.ReadAsStringAsync();
        var codes = CodesOn(done);
        codes.Should().HaveCount(RecoveryCodes.Count);
        done.Should().Contain("href=\"/admin\"", "le bouton continue vers l'administration");
        done.Should().Contain("Ils ne s&#x27;afficheront plus");
        b.HasSession.Should().BeTrue();
        (await b.GetAsync("/admin")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await b.GetAsync("/api/admin/auth-check")).StatusCode.Should().Be(HttpStatusCode.OK);
        b.Cookies.GetCookies(_api!.BaseAddress).Should().NotContain(c => c.Name == AdminAuth.ChallengeCookie);

        // La page ne les rend plus jamais.
        var replay = await b.GetAsync(target);
        replay.StatusCode.Should().Be(HttpStatusCode.Redirect);
        replay.Headers.Location!.OriginalString.Should().StartWith("/admin/login?expire=true");

        (await AuditAsync("totp.enroll")).Should().ContainSingle().Which.Details.Should().Contain(LoginModel.AuditClient);
        (await AuditAsync("login")).Should().ContainSingle(a => a.Success);
    }

    [Fact]
    public async Task The_return_path_survives_every_step_and_never_leaves_the_site()
    {
        using var b = Browser();
        string login = "/admin/login?rd=" + Uri.EscapeDataString("/admin/comptes");
        var r = await b.PostAsync(login, login, ("Username", "admin"), ("Password", "motdepasse1"));
        string target = r.Headers.Location!.OriginalString;
        target.Should().Contain("rd=%2Fadmin%2Fcomptes");
        var secret = KeyOn(await b.PageAsync(target));
        var ok = await b.PostAsync(target, target, ("Code", Current(secret)));
        (await ok.Content.ReadAsStringAsync()).Should().Contain("href=\"/admin/comptes\"");
        NextStep();

        using var next = Browser();
        string outside = "/admin/login?rd=" + Uri.EscapeDataString("https://ailleurs.exemple/piege");
        var second = await next.PostAsync(outside, outside, ("Username", "admin"), ("Password", "motdepasse1"));
        string codePage = second.Headers.Location!.OriginalString;
        codePage.Should().StartWith("/admin/login/code");
        var entered = await next.PostAsync(codePage, codePage, ("Code", Current(secret)));
        entered.StatusCode.Should().Be(HttpStatusCode.Redirect);
        entered.Headers.Location!.OriginalString.Should().Be("/admin");
    }

    // ------------------------------------------------------------------ connexions suivantes

    [Fact]
    public async Task Later_logins_ask_the_code_then_open_the_session_and_refuse_a_replay()
    {
        var (first, secret, _) = await EnrollAsync();
        first.Dispose();

        using var b = Browser();
        var login = await b.LoginAsync("admin", "motdepasse1");
        login.Headers.Location!.OriginalString.Should().Be("/admin/login/code");
        b.HasSession.Should().BeFalse();
        (await b.GetAsync("/admin")).StatusCode.Should().Be(HttpStatusCode.Redirect);

        string page = await b.PageAsync("/admin/login/code");
        page.Should().Contain("code à 6 chiffres").And.Contain("codes de secours").And.NotContain("<svg class=\"qr\"");

        string wrong = Current(secret) == "111111" ? "222222" : "111111";
        var refused = await b.PostAsync("/admin/login/code", "/admin/login/code", ("Code", wrong));
        refused.StatusCode.Should().Be(HttpStatusCode.OK);
        (await refused.Content.ReadAsStringAsync()).Should().Contain("en automatique");
        b.HasSession.Should().BeFalse();

        string code = Current(secret);
        var ok = await b.PostAsync("/admin/login/code", "/admin/login/code", ("Code", code));
        ok.StatusCode.Should().Be(HttpStatusCode.Redirect);
        ok.Headers.Location!.OriginalString.Should().Be("/admin");
        b.HasSession.Should().BeTrue();

        using var other = Browser();
        await other.LoginAsync("admin", "motdepasse1");
        var replay = await other.PostAsync("/admin/login/code", "/admin/login/code", ("Code", code));
        replay.StatusCode.Should().Be(HttpStatusCode.OK);
        (await replay.Content.ReadAsStringAsync()).Should().Contain("vient déjà de servir");
        other.HasSession.Should().BeFalse();
    }

    [Fact]
    public async Task A_recovery_code_opens_the_session_once_and_warns_what_is_left()
    {
        var (first, _, recovery) = await EnrollAsync();
        first.Dispose();

        using var b = Browser();
        await b.LoginAsync("admin", "motdepasse1");
        var ok = await b.PostAsync("/admin/login/code", "/admin/login/code", ("Code", recovery[0].ToLowerInvariant()));
        ok.StatusCode.Should().Be(HttpStatusCode.Redirect);
        b.HasSession.Should().BeTrue();
        (await b.PageAsync("/admin")).Should().Contain("Il vous en reste 9");
        (await AuditAsync("login.recovery")).Should().ContainSingle().Which.Details.Should().Contain("9 restant");

        using var again = Browser();
        await again.LoginAsync("admin", "motdepasse1");
        var refused = await again.PostAsync("/admin/login/code", "/admin/login/code", ("Code", recovery[0]));
        refused.StatusCode.Should().Be(HttpStatusCode.OK);
        again.HasSession.Should().BeFalse();
    }

    [Fact]
    public async Task Code_failures_share_the_login_throttle_with_the_password()
    {
        var (first, secret, _) = await EnrollAsync();
        first.Dispose();
        using var b = Browser();
        await b.LoginAsync("admin", "motdepasse1");
        string wrong = Current(secret) == "111111" ? "222222" : "111111";
        for (int i = 0; i < 3; i++) await b.PostAsync("/admin/login/code", "/admin/login/code", ("Code", wrong));
        var blocked = await b.PostAsync("/admin/login/code", "/admin/login/code", ("Code", Current(secret)));
        blocked.StatusCode.Should().Be(HttpStatusCode.TooManyRequests);
        blocked.Headers.RetryAfter.Should().NotBeNull();
        b.HasSession.Should().BeFalse();
        (await AuditAsync("login.totp")).Should().Contain(a => a.Details!.Contains("trop d'échecs"));

        using var other = Browser();
        (await other.LoginAsync("admin", "motdepasse1")).StatusCode.Should().Be(HttpStatusCode.TooManyRequests);
    }

    [Theory]
    [InlineData("/admin/login/code")]
    [InlineData("/admin/login/enrolement")]
    public async Task Without_the_step_cookie_these_pages_send_back_to_the_password(string page)
    {
        using var b = Browser();
        var r = await b.GetAsync(page);
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        r.Headers.Location!.OriginalString.Should().StartWith("/admin/login?expire=true");
        (await b.PageAsync(r.Headers.Location.OriginalString)).Should().Contain("Cette étape a expiré");
    }

    [Fact]
    public async Task A_step_expires()
    {
        var (first, secret, _) = await EnrollAsync();
        first.Dispose();
        using var b = Browser();
        await b.LoginAsync("admin", "motdepasse1");
        string page = await b.PageAsync("/admin/login/code");
        _now += TotpService.VerifyLifetime + TimeSpan.FromSeconds(1);
        var content = new FormUrlEncodedContent(new[] { new KeyValuePair<string, string>("Code", Current(secret)), new("__af", AdminBrowser.Token(page)) });
        var r = await b.Http.PostAsync("/admin/login/code", content);
        r.StatusCode.Should().Be(HttpStatusCode.Redirect);
        r.Headers.Location!.OriginalString.Should().StartWith("/admin/login?expire=true");
        b.HasSession.Should().BeFalse();
    }

    // ------------------------------------------------------------------ comptes

    [Fact]
    public async Task Accounts_page_shows_the_state_and_an_admin_resets_a_lost_phone()
    {
        var (admin, _, _) = await EnrollAsync();
        var (julie, julieSecret, _) = await EnrollAsync("julie", "motdepasse2");
        julie.Dispose();

        string list = await admin.PageAsync("/admin/comptes");
        Regex.Matches(list, ">RELIÉ<").Count.Should().Be(2);

        // La case est obligatoire.
        var unchecked_ = await admin.PostAsync("/admin/comptes/julie", "/admin/comptes/julie?handler=TotpReset");
        unchecked_.StatusCode.Should().Be(HttpStatusCode.Redirect);
        using (var db = Db()) (await db.UserTotp.CountAsync()).Should().Be(2);

        var reset = await admin.PostAsync("/admin/comptes/julie", "/admin/comptes/julie?handler=TotpReset", ("ConfirmTotpReset", "true"));
        reset.StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await admin.PageAsync("/admin/comptes/julie")).Should().Contain("réinitialisé").And.Contain("PAS ENCORE");
        (await AuditAsync("totp.reset")).Should().ContainSingle().Which.Details.Should().Contain("julie");
        using (var db = Db())
        {
            var row = await db.Users.AsNoTracking().SingleAsync(u => u.Username == "julie");
            (await db.UserTotp.AnyAsync(t => t.UserId == row.Id)).Should().BeFalse();
            (await db.UserRecoveryCodes.AnyAsync(r => r.UserId == row.Id)).Should().BeFalse();
        }

        // Elle reliera un telephone a sa prochaine connexion, et l'ancien secret ne vaut plus rien.
        using var back = Browser();
        var login = await back.LoginAsync("julie", "motdepasse2");
        login.Headers.Location!.OriginalString.Should().Be("/admin/login/enrolement");
        KeyOn(await back.PageAsync("/admin/login/enrolement")).Should().NotEqual(julieSecret);
        admin.Dispose();
    }

    [Fact]
    public async Task A_non_admin_cannot_reset_a_phone()
    {
        var (admin, _, _) = await EnrollAsync();
        admin.Dispose();
        var (julie, _, _) = await EnrollAsync("julie", "motdepasse2");
        var r = await julie.Http.PostAsync("/admin/comptes/admin?handler=TotpReset", new FormUrlEncodedContent(new[] { new KeyValuePair<string, string>("ConfirmTotpReset", "true") }));
        r.StatusCode.Should().NotBe(HttpStatusCode.OK);
        using var db = Db();
        (await db.UserTotp.CountAsync()).Should().Be(2);
        julie.Dispose();
    }

    [Fact]
    public async Task My_account_shows_what_is_left_and_new_recovery_codes_replace_the_old_ones()
    {
        var (b, secret, old) = await EnrollAsync();
        string page = await b.PageAsync("/admin/mon-compte");
        page.Should().Contain("Codes de secours restants : 10").And.Contain("RELIÉ");

        string wrong = Current(secret) == "111111" ? "222222" : "111111";
        var refused = await b.PostAsync("/admin/mon-compte", "/admin/mon-compte?handler=Recovery", ("TotpCode", wrong));
        refused.StatusCode.Should().Be(HttpStatusCode.OK);
        CodesOn(await refused.Content.ReadAsStringAsync()).Should().BeEmpty();

        var ok = await b.PostAsync("/admin/mon-compte", "/admin/mon-compte?handler=Recovery", ("TotpCode", Current(secret)));
        ok.StatusCode.Should().Be(HttpStatusCode.OK);
        var fresh = CodesOn(await ok.Content.ReadAsStringAsync());
        fresh.Should().HaveCount(RecoveryCodes.Count);
        fresh.Should().NotIntersectWith(old);
        (await AuditAsync("totp.recovery-codes")).Should().ContainSingle();
        NextStep();

        using var next = Browser();
        await next.LoginAsync("admin", "motdepasse1");
        (await next.PostAsync("/admin/login/code", "/admin/login/code", ("Code", old[0]))).StatusCode.Should().Be(HttpStatusCode.OK, "l'ancien code ne vaut plus");
        next.HasSession.Should().BeFalse();
        (await next.PostAsync("/admin/login/code", "/admin/login/code", ("Code", fresh[0]))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        next.HasSession.Should().BeTrue();
        b.Dispose();
    }

    // ------------------------------------------------------------------ issue de secours

    [Fact]
    public async Task Radio_totp_off_keeps_the_password_alone_for_every_account()
    {
        var (first, _, _) = await EnrollAsync();
        first.Dispose();
        await _api!.DisposeAsync();
        _api = await StartAsync(totp: false);

        using var enrolled = Browser();
        var r = await enrolled.LoginAsync("admin", "motdepasse1");
        r.Headers.Location!.OriginalString.Should().Be("/admin");
        enrolled.HasSession.Should().BeTrue();

        using var fresh = Browser();
        (await fresh.LoginAsync("julie", "motdepasse2")).Headers.Location!.OriginalString.Should().Be("/admin");
        fresh.HasSession.Should().BeTrue();

        // Exigence coupée : l'administration ne parle plus du téléphone, même pour un compte déjà relié.
        (await enrolled.PageAsync("/admin/mon-compte")).Should().Contain("Changer mon mot de passe").And.NotContain("Code par téléphone");
        (await enrolled.PageAsync("/admin/comptes")).Should().Contain("julie").And.NotContain("Code par téléphone").And.NotContain("RELIÉ");
        (await enrolled.PageAsync("/admin/comptes/admin")).Should().NotContain("Code par téléphone").And.NotContain("Réinitialiser le téléphone");
    }

    [Fact]
    public async Task Without_any_key_the_enrollment_page_says_so_and_opens_nothing()
    {
        await _api!.DisposeAsync();
        _api = await StartAsync(secrets: ServerSecretBox.Unavailable("Aucune clé de chiffrement : définissez RADIO_SECRETS_KEY."));
        using var b = Browser();
        var login = await b.LoginAsync("admin", "motdepasse1");
        login.Headers.Location!.OriginalString.Should().Be("/admin/login/enrolement");
        string page = await b.PageAsync("/admin/login/enrolement");
        page.Should().Contain("ne peut pas relier de téléphone").And.NotContain("<svg class=\"qr\"").And.NotContain("RADIO_SECRETS_KEY");
        b.HasSession.Should().BeFalse();
        using var db = Db();
        (await db.UserTotp.CountAsync()).Should().Be(0);
    }

    [Fact]
    public async Task An_open_web_session_survives_the_requirement_and_the_reset()
    {
        var (b, _, _) = await EnrollAsync();
        await new UserService(Db).ResetTotpAsync("admin");
        (await b.GetAsync("/admin")).StatusCode.Should().Be(HttpStatusCode.OK, "seules les connexions par mot de passe passent par le code");
        b.Dispose();
    }
}
