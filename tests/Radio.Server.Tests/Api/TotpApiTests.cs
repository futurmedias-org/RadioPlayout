using System.Collections.Concurrent;
using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Security;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Double authentification (ADR-0056) sur l'API reelle, Kestrel et base de fichier : parcours complets, jeton de deuxieme etape sans acces, anti-rejeu, tolerance, codes de secours,
/// limitation, poste trop ancien, sessions existantes jamais coupees, RADIO_TOTP=off, secret de l'API change. L'horloge de la double authentification est celle du test : l'anti-rejeu
/// ne laisse pas deux connexions dans le meme pas de 30 s.
/// </summary>
public sealed class TotpApiTests : IAsyncLifetime
{
    private const string ApiSecret = "secret-de-test-totp-suffisamment-long";
    private readonly TestDatabase _database = new();
    private readonly CapturingLogs _logs = new();
    private readonly ServerSecretBox _secrets = ServerSecretBox.FromKey(System.Security.Cryptography.RandomNumberGenerator.GetBytes(32));
    private ApiServer? _api;
    private DateTime _now = new(2026, 11, 6, 12, 0, 10, DateTimeKind.Utc);

    private RadioDbContext Db() => new(_database.Options);

    public async Task InitializeAsync()
    {
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            db.Stations.Add(new Station { Code = "DEMO", Name = "Radio de démonstration" });
            await db.SaveChangesAsync();
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse1", UserRole.Host, true, new[] { "DEMO" }));
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse2", UserRole.Admin, true, null));
        _api = await StartAsync();
    }

    private Task<ApiServer> StartAsync(bool totp = true, string secret = ApiSecret, ServerSecretBox? secrets = null)
    {
        var loggers = LoggerFactory.Create(b => b.AddProvider(_logs).SetMinimumLevel(LogLevel.Trace));
        return ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, secret, Totp: totp, TotpClockForTests: () => _now,
                LoginThrottle: new LoginThrottleOptions(MaxFailuresPerAccount: 5, MaxFailuresPerAddress: 50)),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.GetTempPath(), ServerVersion = "test", Secrets = secrets ?? _secrets }, loggers);
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        _database.Dispose();
    }

    private HttpClient Client(string? contract = null, string? bearer = null)
    {
        var http = new HttpClient { BaseAddress = _api!.BaseAddress };
        http.DefaultRequestHeaders.Add("X-Radio-Contract", contract ?? ContractVersion.Full);
        if (bearer is not null) http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", bearer);
        return http;
    }

    private async Task<HttpResponseMessage> LoginAsync(string user = "julie", string password = "motdepasse1", string? contract = null)
    {
        using var http = Client(contract);
        return await http.PostAsJsonAsync("/api/auth/login", new LoginRequest(user, password, "poste-test"));
    }

    private static async Task<ApiErrorDto> ErrorAsync(HttpResponseMessage r) => (await r.Content.ReadFromJsonAsync<ApiErrorDto>())!;

    private async Task<string> ChallengeAsync(string expectedCode, string user = "julie", string password = "motdepasse1")
    {
        var r = await LoginAsync(user, password);
        r.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        var error = await ErrorAsync(r);
        error.Code.Should().Be(expectedCode);
        error.Challenge.Should().NotBeNullOrEmpty();
        return error.Challenge!;
    }

    private async Task<TotpEnrollmentDto> BeginAsync(string challenge)
    {
        using var http = Client();
        var r = await http.PostAsJsonAsync("/api/auth/totp/enroll", new TotpEnrollRequest(challenge));
        r.StatusCode.Should().Be(HttpStatusCode.OK);
        return (await r.Content.ReadFromJsonAsync<TotpEnrollmentDto>())!;
    }

    private async Task<HttpResponseMessage> ConfirmAsync(string challenge, string code)
    {
        using var http = Client();
        return await http.PostAsJsonAsync("/api/auth/totp/enroll/confirm", new TotpEnrollConfirmRequest(challenge, code, "poste-test"));
    }

    private async Task<HttpResponseMessage> VerifyAsync(string challenge, string code)
    {
        using var http = Client();
        return await http.PostAsJsonAsync("/api/auth/totp/verify", new TotpVerifyRequest(challenge, code, "poste-test"));
    }

    private string Current(byte[] secret, int stepOffset = 0) => Totp.Code(secret, Totp.StepAt(_now) + stepOffset);

    private void NextStep() => _now = _now.AddSeconds(Totp.PeriodSeconds);

    /// <summary>Enrolement complet : rend le secret lu par l'appli du telephone et les codes de secours.</summary>
    private async Task<(byte[] Secret, IReadOnlyList<string> Recovery, LoginResponse Login)> EnrollAsync(string user = "julie", string password = "motdepasse1")
    {
        string challenge = await ChallengeAsync(ApiErrorCodes.TotpEnrollmentRequired, user, password);
        var enrollment = await BeginAsync(challenge);
        var secret = Totp.FromBase32(enrollment.Secret);
        var r = await ConfirmAsync(challenge, Current(secret));
        r.StatusCode.Should().Be(HttpStatusCode.OK);
        var body = (await r.Content.ReadFromJsonAsync<TotpEnrollConfirmResponse>())!;
        NextStep();
        return (secret, body.RecoveryCodes, body.Login);
    }

    private async Task<List<AuditRow>> AuditAsync(string action)
    {
        using var db = Db();
        return await db.Audit.AsNoTracking().Where(a => a.Action == action).OrderBy(a => a.Id).ToListAsync();
    }

    private async Task<UserRow> UserAsync(string name)
    {
        using var db = Db();
        return await db.Users.AsNoTracking().SingleAsync(u => u.Username == name);
    }

    // ------------------------------------------------------------------ premiere connexion

    [Fact]
    public async Task First_login_with_the_right_password_opens_nothing_until_the_first_code()
    {
        var r = await LoginAsync();
        r.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        var error = await ErrorAsync(r);
        error.Code.Should().Be(ApiErrorCodes.TotpEnrollmentRequired);
        error.ServerContract.Should().Be(ContractVersion.Full);
        (await r.Content.ReadAsStringAsync()).Should().NotContain("\"token\"", "pas de jeton de session avant le premier code");
        string challenge = error.Challenge!;

        // Le jeton de cette etape ne vaut rien ailleurs.
        using (var asBearer = Client(bearer: challenge))
        {
            (await asBearer.GetAsync("/api/auth/me")).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
            (await asBearer.GetAsync("/api/stations")).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
            (await asBearer.PostAsync("/api/auth/refresh", null)).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        }

        var enrollment = await BeginAsync(challenge);
        enrollment.Issuer.Should().Be(TotpGuide.Issuer);
        enrollment.Account.Should().Be("julie");
        enrollment.Digits.Should().Be(6);
        enrollment.PeriodSeconds.Should().Be(30);
        enrollment.OtpAuthUri.Should().Contain("secret=" + enrollment.Secret);
        enrollment.QrRows.Should().NotBeEmpty();
        var secret = Totp.FromBase32(enrollment.Secret);

        // En cours d'enrolement : toujours aucun acces, une nouvelle connexion redemande l'enrolement.
        (await LoginAsync()).StatusCode.Should().Be(HttpStatusCode.Forbidden);
        (await UserAsync("julie")).LastLoginUtc.Should().BeNull("le mot de passe seul n'est pas une connexion");

        string fresh = await ChallengeAsync(ApiErrorCodes.TotpEnrollmentRequired);
        var second = await BeginAsync(fresh);
        second.Secret.Should().NotBe(enrollment.Secret, "un autre jeton tire un autre secret");
        (await BeginAsync(fresh)).Secret.Should().Be(second.Secret, "le meme jeton rend le meme secret");

        // Le premier jeton ne confirme plus rien, meme avec le bon code de son secret : qui connaitrait le mot de passe ne garde pas la main sur l'enrolement du titulaire.
        var stale = await ConfirmAsync(challenge, Current(secret));
        stale.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await ErrorAsync(stale)).Code.Should().Be(ApiErrorCodes.TotpChallengeExpired);
        secret = Totp.FromBase32(second.Secret);

        var refused = await ConfirmAsync(fresh, Current(secret) == "000000" ? "000001" : "000000");
        refused.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await ErrorAsync(refused)).Code.Should().Be(ApiErrorCodes.TotpInvalid);
        using (var db = Db()) (await db.UserTotp.AsNoTracking().SingleAsync()).ConfirmedAtUtc.Should().BeNull("un mauvais code ne confirme rien");

        var ok = await ConfirmAsync(fresh, Current(secret));
        ok.StatusCode.Should().Be(HttpStatusCode.OK);
        var body = (await ok.Content.ReadFromJsonAsync<TotpEnrollConfirmResponse>())!;
        body.RecoveryCodes.Should().HaveCount(RecoveryCodes.Count);
        using (var bearer = Client(bearer: body.Login.Token))
            (await bearer.GetAsync("/api/auth/me")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await UserAsync("julie")).LastLoginUtc.Should().NotBeNull();
        (await AuditAsync("totp.enroll")).Should().ContainSingle().Which.Details.Should().Contain("poste-test");
    }

    [Fact]
    public async Task Secret_is_encrypted_at_rest_recovery_codes_hashed_and_the_secret_never_comes_back()
    {
        var (secret, recovery, _) = await EnrollAsync();
        string key = Totp.ToBase32(secret);
        using (var db = Db())
        {
            var row = await db.UserTotp.AsNoTracking().SingleAsync();
            row.SecretProtected.Should().StartWith("v1.").And.NotContain(key);
            _secrets.TryUnprotect(row.SecretProtected, "totp|" + row.UserId, out string read).Should().BeTrue("chiffre avec la cle hors de la base");
            read.Should().Be(key);
            _secrets.TryUnprotect(row.SecretProtected, "totp|" + (row.UserId + 1), out _).Should().BeFalse("le but porte le compte");
            string.Join("\n", (await db.ServerSettings.AsNoTracking().ToListAsync()).Select(s => s.Value)).Should().NotContain(key);
            row.EnrollNonce.Should().BeNull();
            var codes = await db.UserRecoveryCodes.AsNoTracking().ToListAsync();
            codes.Should().HaveCount(recovery.Count);
            foreach (var code in recovery)
            {
                codes.Should().NotContain(c => c.CodeHash.Contains(RecoveryCodes.Normalize(code)));
                codes.Should().Contain(c => c.CodeHash == RecoveryCodes.Hash(row.UserId, RecoveryCodes.Normalize(code)));
            }
        }

        // Compte confirme : aucune route ne rend la cle, ni avec un jeton de verification, ni avec un ancien jeton d'enrolement.
        string verify = await ChallengeAsync(ApiErrorCodes.TotpRequired);
        using var http = Client();
        (await http.PostAsJsonAsync("/api/auth/totp/enroll", new TotpEnrollRequest(verify))).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await http.PostAsJsonAsync("/api/auth/totp/enroll/confirm", new TotpEnrollConfirmRequest(verify, Current(secret), null))).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
    }

    // ------------------------------------------------------------------ connexions suivantes

    [Fact]
    public async Task Later_logins_take_the_password_then_the_code()
    {
        var (secret, _, _) = await EnrollAsync();
        string challenge = await ChallengeAsync(ApiErrorCodes.TotpRequired);
        // Le jeton de verification ne sert pas d'enrolement, et l'inverse.
        var r = await VerifyAsync(challenge, Current(secret));
        r.StatusCode.Should().Be(HttpStatusCode.OK);
        var login = (await r.Content.ReadFromJsonAsync<LoginResponse>())!;
        login.RecoveryCodesLeft.Should().BeNull();
        login.ServerContract.Should().Be(ContractVersion.Full);
        using (var bearer = Client(bearer: login.Token))
            (await bearer.GetAsync("/api/stations")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await AuditAsync("login")).Should().HaveCount(2, "l'enrolement et cette connexion ; le mot de passe seul n'est pas une connexion").And.OnlyContain(a => a.Success);
    }

    [Fact]
    public async Task A_code_accepts_spaces_and_a_step_each_side_but_not_two()
    {
        var (secret, _, _) = await EnrollAsync();
        NextStep();
        string spaced = Current(secret).Insert(3, " ");
        (await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), spaced)).StatusCode.Should().Be(HttpStatusCode.OK);
        NextStep(); NextStep();
        (await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), Current(secret, -1))).StatusCode.Should().Be(HttpStatusCode.OK, "pas precedent tolere");
        NextStep(); NextStep();
        (await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), Current(secret, 1))).StatusCode.Should().Be(HttpStatusCode.OK, "pas suivant tolere");
        NextStep(); NextStep(); NextStep(); NextStep();
        var early = await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), Current(secret, 2));
        early.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await ErrorAsync(early)).Code.Should().Be(ApiErrorCodes.TotpInvalid);
        var late = await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), Current(secret, -2));
        (await ErrorAsync(late)).Code.Should().Be(ApiErrorCodes.TotpInvalid);
    }

    [Fact]
    public async Task A_code_already_used_for_this_account_is_refused()
    {
        var (secret, _, _) = await EnrollAsync();
        string code = Current(secret);
        (await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), code)).StatusCode.Should().Be(HttpStatusCode.OK);

        var replay = await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), code);
        replay.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        var error = await ErrorAsync(replay);
        error.Code.Should().Be(ApiErrorCodes.TotpReplayed);
        error.Detail.Should().Be(TotpGuide.CodeReplayed);

        // Un code plus ancien que le dernier accepte, encore dans la fenetre : refuse aussi.
        NextStep();
        string previous = Current(secret, -2);
        (await ErrorAsync(await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), previous))).Code.Should().Be(ApiErrorCodes.TotpInvalid, "hors de la fenetre");
        (await ErrorAsync(await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), Current(secret, -1)))).Code.Should().Be(ApiErrorCodes.TotpReplayed, "ce pas est deja passe");

        // Le suivant passe.
        (await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), Current(secret))).StatusCode.Should().Be(HttpStatusCode.OK);
    }

    [Fact]
    public async Task The_code_that_confirmed_the_enrollment_cannot_open_a_second_session()
    {
        string challenge = await ChallengeAsync(ApiErrorCodes.TotpEnrollmentRequired);
        var secret = Totp.FromBase32((await BeginAsync(challenge)).Secret);
        string code = Current(secret);
        (await ConfirmAsync(challenge, code)).StatusCode.Should().Be(HttpStatusCode.OK);
        (await ErrorAsync(await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), code))).Code.Should().Be(ApiErrorCodes.TotpReplayed);
    }

    [Fact]
    public async Task Simultaneous_requests_with_the_same_code_open_one_session_only()
    {
        var (secret, recovery, _) = await EnrollAsync();
        string code = Current(secret);
        var challenges = new List<string>();
        for (int i = 0; i < 4; i++) challenges.Add(await ChallengeAsync(ApiErrorCodes.TotpRequired));
        var results = await Task.WhenAll(challenges.Select(c => VerifyAsync(c, code)));
        results.Count(r => r.StatusCode == HttpStatusCode.OK).Should().Be(1);

        NextStep();
        var again = new List<string>();
        for (int i = 0; i < 4; i++) again.Add(await ChallengeAsync(ApiErrorCodes.TotpRequired));
        var withRecovery = await Task.WhenAll(again.Select(c => VerifyAsync(c, recovery[0])));
        withRecovery.Count(r => r.StatusCode == HttpStatusCode.OK).Should().Be(1, "un code de secours ne sert qu'une fois");
    }

    // ------------------------------------------------------------------ codes de secours

    [Fact]
    public async Task A_recovery_code_works_once_however_it_was_typed_and_says_what_is_left()
    {
        var (_, recovery, _) = await EnrollAsync();
        var first = await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), recovery[0]);
        first.StatusCode.Should().Be(HttpStatusCode.OK);
        (await first.Content.ReadFromJsonAsync<LoginResponse>())!.RecoveryCodesLeft.Should().Be(RecoveryCodes.Count - 1);

        var again = await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), recovery[0]);
        again.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await ErrorAsync(again)).Code.Should().Be(ApiErrorCodes.TotpInvalid);

        string sloppy = recovery[1].ToLowerInvariant().Replace('-', ' ');
        var second = await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), sloppy);
        second.StatusCode.Should().Be(HttpStatusCode.OK);
        (await second.Content.ReadFromJsonAsync<LoginResponse>())!.RecoveryCodesLeft.Should().Be(RecoveryCodes.Count - 2);

        var audit = await AuditAsync("login.recovery");
        audit.Should().HaveCount(2);
        audit.Should().OnlyContain(a => recovery.All(code => !a.Details!.Contains(code)));
    }

    // ------------------------------------------------------------------ limitation

    [Fact]
    public async Task Code_failures_go_through_the_login_throttle_and_the_right_password_does_not_clear_them()
    {
        var (secret, _, _) = await EnrollAsync();
        string wrong = Current(secret) == "111111" ? "222222" : "111111";
        for (int i = 0; i < 4; i++)
            (await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), wrong)).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        // Le mot de passe est bon a chaque tour : s'il remettait le compteur a zero, un voleur de mot de passe essaierait des codes sans limite.
        string last = await ChallengeAsync(ApiErrorCodes.TotpRequired);
        (await VerifyAsync(last, wrong)).StatusCode.Should().Be(HttpStatusCode.Unauthorized);

        var blocked = await VerifyAsync(last, Current(secret));
        blocked.StatusCode.Should().Be(HttpStatusCode.TooManyRequests, "meme le bon code attend, l'adresse est bloquee");
        blocked.Headers.RetryAfter.Should().NotBeNull();
        (await LoginAsync()).StatusCode.Should().Be(HttpStatusCode.TooManyRequests, "le mot de passe aussi : un seul limiteur");

        var audit = await AuditAsync("login.totp");
        audit.Should().OnlyContain(a => !a.Success);
        audit.Should().Contain(a => a.Details!.Contains("trop d'échecs"), "l'echec repete se voit au journal");
        string right = Current(secret);
        audit.Should().OnlyContain(a => !a.Details!.Contains(wrong) && !a.Details!.Contains(right));
    }

    [Fact]
    public async Task A_successful_code_clears_the_failures()
    {
        var (secret, _, _) = await EnrollAsync();
        string wrong = Current(secret) == "111111" ? "222222" : "111111";
        for (int i = 0; i < 4; i++) await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), wrong);
        (await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), Current(secret))).StatusCode.Should().Be(HttpStatusCode.OK);
        NextStep();
        for (int i = 0; i < 4; i++)
            (await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), wrong)).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
    }

    // ------------------------------------------------------------------ jeton de deuxieme etape

    [Fact]
    public async Task A_challenge_expires_and_dies_with_the_password_or_the_account()
    {
        var (secret, _, _) = await EnrollAsync();
        var users = new UserService(Db);

        string challenge = await ChallengeAsync(ApiErrorCodes.TotpRequired);
        _now += TotpService.VerifyLifetime + TimeSpan.FromSeconds(1);
        (await ErrorAsync(await VerifyAsync(challenge, Current(secret)))).Code.Should().Be(ApiErrorCodes.TotpChallengeExpired);

        challenge = await ChallengeAsync(ApiErrorCodes.TotpRequired);
        await users.ChangePasswordAsync((await UserAsync("julie")).Id, "motdepasse1", "motdepasse-neuf");
        (await ErrorAsync(await VerifyAsync(challenge, Current(secret)))).Code.Should().Be(ApiErrorCodes.TotpChallengeExpired, "mot de passe change depuis");

        challenge = await ChallengeAsync(ApiErrorCodes.TotpRequired, password: "motdepasse-neuf");
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", null, UserRole.Host, false, new[] { "DEMO" }));
        (await ErrorAsync(await VerifyAsync(challenge, Current(secret)))).Code.Should().Be(ApiErrorCodes.TotpChallengeExpired, "compte desactive depuis");
    }

    [Fact]
    public async Task An_enrollment_challenge_lives_long_enough_to_install_an_app_then_expires()
    {
        string challenge = await ChallengeAsync(ApiErrorCodes.TotpEnrollmentRequired);
        var secret = Totp.FromBase32((await BeginAsync(challenge)).Secret);
        _now += TotpService.EnrollLifetime - TimeSpan.FromSeconds(30);
        (await ConfirmAsync(challenge, Current(secret))).StatusCode.Should().Be(HttpStatusCode.OK);

        await new UserService(Db).ResetTotpAsync("julie");
        challenge = await ChallengeAsync(ApiErrorCodes.TotpEnrollmentRequired);
        secret = Totp.FromBase32((await BeginAsync(challenge)).Secret);
        _now += TotpService.EnrollLifetime + TimeSpan.FromSeconds(1);
        (await ErrorAsync(await ConfirmAsync(challenge, Current(secret)))).Code.Should().Be(ApiErrorCodes.TotpChallengeExpired);
    }

    [Theory]
    [InlineData("")]
    [InlineData("n-importe-quoi")]
    [InlineData("eyJwIjoidmVyaWZ5In0.AAAA")]
    public async Task A_forged_challenge_is_refused(string challenge)
    {
        await EnrollAsync();
        (await ErrorAsync(await VerifyAsync(challenge, "123456"))).Code.Should().Be(ApiErrorCodes.TotpChallengeExpired);
    }

    [Fact]
    public async Task A_session_token_is_not_a_challenge_and_a_challenge_of_another_kind_is_refused()
    {
        var (secret, _, login) = await EnrollAsync();
        (await ErrorAsync(await VerifyAsync(login.Token, Current(secret)))).Code.Should().Be(ApiErrorCodes.TotpChallengeExpired);
    }

    // ------------------------------------------------------------------ poste trop ancien

    [Theory]
    [InlineData("1.19")]
    [InlineData("1")]
    public async Task An_older_client_gets_an_upgrade_required_after_the_right_password_only(string contract)
    {
        // Compte sans appli, et compte avec appli : meme reponse, ni jeton ni jeton court.
        foreach (bool enrolled in new[] { false, true })
        {
            if (enrolled) await EnrollAsync();
            var refused = await LoginAsync(contract: contract);
            refused.StatusCode.Should().Be(HttpStatusCode.UpgradeRequired, "c'est le statut que les postes anciens lisent comme une version a mettre a jour");
            var error = await ErrorAsync(refused);
            error.Detail.Should().Contain("mettez à jour");
            error.Challenge.Should().BeNull();
            (await refused.Content.ReadAsStringAsync()).Should().NotContain("\"token\"");

            (await LoginAsync(password: "faux-mot-de-passe", contract: contract)).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        }
    }

    [Fact]
    public async Task An_older_client_still_logs_in_when_the_requirement_is_off()
    {
        await _api!.DisposeAsync();
        _api = await StartAsync(totp: false);
        (await LoginAsync(contract: "1.19")).StatusCode.Should().Be(HttpStatusCode.OK);
    }

    // ------------------------------------------------------------------ un poste a l'antenne n'est jamais coupe

    [Fact]
    public async Task Existing_sessions_keep_working_without_any_code()
    {
        // Le poste a ouvert sa session avant que le serveur n'exige la double authentification.
        await _api!.DisposeAsync();
        _api = await StartAsync(totp: false);
        using var post = new ApiClient(_api.BaseAddress);
        await post.LoginAsync("julie", "motdepasse1", "poste-test");
        string token = post.Token!;

        await _api.DisposeAsync();
        _api = await StartAsync(totp: true);

        // Reprise au demarrage du poste, renouvellement glissant : sans code, y compris pour un jeton d'un autre processus.
        using var resumed = new ApiClient(_api.BaseAddress);
        (await resumed.ResumeAsync(token)).Should().BeTrue();
        var renewed = await resumed.RefreshAsync();
        renewed.Token.Should().NotBeNullOrEmpty();
        resumed.Stations.Should().NotBeEmpty();

        // Compte enrole entre-temps : le jeton continue de vivre et de se renouveler.
        await EnrollAsync();
        (await resumed.RefreshAsync()).Token.Should().NotBeNullOrEmpty();
        using var bearer = Client(bearer: resumed.Token);
        (await bearer.GetAsync("/api/auth/me")).StatusCode.Should().Be(HttpStatusCode.OK);

        // Reinitialisation par un administrateur : pas de coupure non plus.
        await new UserService(Db).ResetTotpAsync("julie");
        (await resumed.RefreshAsync()).Token.Should().NotBeNullOrEmpty();
    }

    // ------------------------------------------------------------------ issue de secours et cas d'exploitation

    [Fact]
    public async Task Radio_totp_off_skips_the_code_for_the_whole_server_and_on_brings_it_back()
    {
        var (secret, _, _) = await EnrollAsync();
        await _api!.DisposeAsync();
        _api = await StartAsync(totp: false);
        (await LoginAsync()).StatusCode.Should().Be(HttpStatusCode.OK, "compte enrole");
        (await LoginAsync("admin", "motdepasse2")).StatusCode.Should().Be(HttpStatusCode.OK, "compte jamais enrole");

        await _api.DisposeAsync();
        _api = await StartAsync(totp: true);
        string challenge = await ChallengeAsync(ApiErrorCodes.TotpRequired);
        (await VerifyAsync(challenge, Current(secret))).StatusCode.Should().Be(HttpStatusCode.OK, "l'enrolement a ete garde");
    }

    [Fact]
    public async Task A_new_api_secret_leaves_the_phones_alone()
    {
        var (secret, _, _) = await EnrollAsync();
        string before = await ChallengeAsync(ApiErrorCodes.TotpRequired);
        await _api!.DisposeAsync();
        _api = await StartAsync(secret: "un-autre-secret-de-test-assez-long-lui-aussi");
        (await ErrorAsync(await VerifyAsync(before, Current(secret)))).Code.Should().Be(ApiErrorCodes.TotpChallengeExpired, "les jetons courts sont signes avec lui");
        (await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), Current(secret))).StatusCode.Should().Be(HttpStatusCode.OK, "le secret du telephone n'en depend pas");
    }

    [Fact]
    public async Task A_lost_key_makes_codes_unreadable_never_accepted_recovery_still_works_and_reset_repairs()
    {
        var (secret, recovery, _) = await EnrollAsync();
        await _api!.DisposeAsync();
        var newKey = ServerSecretBox.FromKey(System.Security.Cryptography.RandomNumberGenerator.GetBytes(32));
        _api = await StartAsync(secrets: newKey);

        string challenge = await ChallengeAsync(ApiErrorCodes.TotpRequired);
        var r = await VerifyAsync(challenge, Current(secret));
        r.StatusCode.Should().Be(HttpStatusCode.Conflict);
        var error = await ErrorAsync(r);
        error.Code.Should().Be(ApiErrorCodes.TotpUnreadable);
        (await AuditAsync("login.totp")).Should().Contain(a => !a.Success && a.Details!.Contains("illisible"));
        _logs.Text.Should().Contain("illisible");

        (await VerifyAsync(challenge, recovery[0])).StatusCode.Should().Be(HttpStatusCode.OK, "les codes de secours ne dependent pas du secret de l'API");

        // Reinitialisation, sans la cle : le compte relie de nouveau son telephone, sous la nouvelle cle.
        (await new UserService(Db).ResetTotpAsync("julie")).Should().BeTrue();
        string fresh = await ChallengeAsync(ApiErrorCodes.TotpEnrollmentRequired);
        var again = Totp.FromBase32((await BeginAsync(fresh)).Secret);
        (await ConfirmAsync(fresh, Current(again))).StatusCode.Should().Be(HttpStatusCode.OK);
        using var db = Db();
        newKey.TryUnprotect((await db.UserTotp.AsNoTracking().SingleAsync()).SecretProtected, "totp|" + (await UserAsync("julie")).Id, out _).Should().BeTrue();
    }

    [Fact]
    public async Task Two_processes_on_one_base_need_the_same_key()
    {
        var (secret, _, _) = await EnrollAsync();
        string challenge = await ChallengeAsync(ApiErrorCodes.TotpRequired);
        await using var other = await StartAsync(secrets: ServerSecretBox.FromKey(System.Security.Cryptography.RandomNumberGenerator.GetBytes(32)));
        using var http = new HttpClient { BaseAddress = other.BaseAddress };
        http.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        (await ErrorAsync(await http.PostAsJsonAsync("/api/auth/totp/verify", new TotpVerifyRequest(challenge, Current(secret), "poste-test")))).Code.Should().Be(ApiErrorCodes.TotpUnreadable, "chacun son fichier secrets.key : RADIO_SECRETS_KEY doit etre partagee");
        await using var same = await StartAsync();
        using var http2 = new HttpClient { BaseAddress = same.BaseAddress };
        http2.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        (await http2.PostAsJsonAsync("/api/auth/totp/verify", new TotpVerifyRequest(challenge, Current(secret), "poste-test"))).StatusCode.Should().Be(HttpStatusCode.OK, "meme cle, meme secret de l'API");
    }

    [Fact]
    public async Task Without_any_key_nothing_is_written_in_clear_and_everyone_is_told()
    {
        var (secret, recovery, _) = await EnrollAsync();
        await _api!.DisposeAsync();
        _api = await StartAsync(secrets: ServerSecretBox.Unavailable("Aucune clé de chiffrement : définissez RADIO_SECRETS_KEY."));
        _logs.Text.Should().Contain("aucune cle de chiffrement").And.Contain("RADIO_TOTP=off");

        // Compte sans telephone : pas d'enrolement, pas de ligne, ni acces ni secret en clair.
        string challenge = await ChallengeAsync(ApiErrorCodes.TotpEnrollmentRequired, "admin", "motdepasse2");
        using (var http = Client())
        {
            var refused = await http.PostAsJsonAsync("/api/auth/totp/enroll", new TotpEnrollRequest(challenge));
            refused.StatusCode.Should().Be(HttpStatusCode.ServiceUnavailable);
            var error = await ErrorAsync(refused);
            error.Code.Should().Be(ApiErrorCodes.TotpKeyUnavailable);
            error.Detail.Should().Be(TotpGuide.KeyUnavailable).And.NotContain("RADIO_", "le detail de l'exploitant reste au journal");
        }
        int adminId = (await UserAsync("admin")).Id;
        using (var db = Db()) (await db.UserTotp.AnyAsync(t => t.UserId == adminId)).Should().BeFalse();
        (await AuditAsync("totp.enroll")).Should().Contain(a => !a.Success && a.Details!.Contains("clé de chiffrement"));

        // Compte relie : le code est refuse, jamais accepte sans verification ; le code de secours passe.
        (await ErrorAsync(await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), Current(secret)))).Code.Should().Be(ApiErrorCodes.TotpUnreadable);
        (await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), recovery[0])).StatusCode.Should().Be(HttpStatusCode.OK);

        // L'issue de secours reste ouverte.
        await _api.DisposeAsync();
        _api = await StartAsync(totp: false, secrets: ServerSecretBox.Unavailable("Aucune clé."));
        (await LoginAsync("admin", "motdepasse2")).StatusCode.Should().Be(HttpStatusCode.OK);
    }

    [Fact]
    public async Task A_row_copied_onto_another_account_does_not_decrypt()
    {
        var (secret, _, _) = await EnrollAsync();
        var (_, _, _) = await EnrollAsync("admin", "motdepasse2");
        int admin = (await UserAsync("admin")).Id;
        int julie = (await UserAsync("julie")).Id;
        using (var db = Db())
        {
            var fromJulie = await db.UserTotp.AsNoTracking().SingleAsync(t => t.UserId == julie);
            await db.UserTotp.Where(t => t.UserId == admin).ExecuteUpdateAsync(s => s.SetProperty(t => t.SecretProtected, fromJulie.SecretProtected));
        }
        (await ErrorAsync(await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired, "admin", "motdepasse2"), Current(secret)))).Code.Should().Be(ApiErrorCodes.TotpUnreadable);
    }

    [Fact]
    public async Task Reset_sends_the_account_back_to_enrollment_and_deleting_it_removes_everything()
    {
        var (secret, recovery, _) = await EnrollAsync();
        var users = new UserService(Db);
        (await users.ResetTotpAsync("julie")).Should().BeTrue();
        (await users.ResetTotpAsync("julie")).Should().BeFalse("plus rien a effacer");
        string challenge = await ChallengeAsync(ApiErrorCodes.TotpEnrollmentRequired);
        var enrollment = await BeginAsync(challenge);
        Totp.FromBase32(enrollment.Secret).Should().NotEqual(secret);
        (await ErrorAsync(await VerifyAsync(challenge, recovery[0]))).Code.Should().Be(ApiErrorCodes.TotpChallengeExpired);

        var (_, _, _) = await EnrollAgainAsync(challenge, enrollment);
        (await users.DeleteAsync("julie")).Should().BeTrue();
        using var db = Db();
        (await db.UserTotp.CountAsync()).Should().Be(0, "supprimees avec le compte");
        (await db.UserRecoveryCodes.CountAsync()).Should().Be(0);

        async Task<(byte[], IReadOnlyList<string>, LoginResponse)> EnrollAgainAsync(string c, TotpEnrollmentDto e)
        {
            var s = Totp.FromBase32(e.Secret);
            var r = await ConfirmAsync(c, Current(s));
            r.StatusCode.Should().Be(HttpStatusCode.OK);
            var body = (await r.Content.ReadFromJsonAsync<TotpEnrollConfirmResponse>())!;
            return (s, body.RecoveryCodes, body.Login);
        }
    }

    [Fact]
    public async Task Reset_of_an_unknown_account_says_so()
    {
        var act = () => new UserService(Db).ResetTotpAsync("personne");
        await act.Should().ThrowAsync<InvalidOperationException>().WithMessage("*personne*");
    }

    [Fact]
    public async Task No_secret_code_challenge_or_recovery_code_reaches_the_logs_the_audit_or_the_error_replies()
    {
        string challenge = await ChallengeAsync(ApiErrorCodes.TotpEnrollmentRequired);
        var enrollment = await BeginAsync(challenge);
        var secret = Totp.FromBase32(enrollment.Secret);
        string firstCode = Current(secret);
        var wrongReply = await ConfirmAsync(challenge, firstCode == "123123" ? "321321" : "123123");
        string wrongBody = await wrongReply.Content.ReadAsStringAsync();
        var ok = await ConfirmAsync(challenge, firstCode);
        var body = (await ok.Content.ReadFromJsonAsync<TotpEnrollConfirmResponse>())!;
        NextStep();
        string verifyChallenge = await ChallengeAsync(ApiErrorCodes.TotpRequired);
        string secondCode = Current(secret);
        await VerifyAsync(verifyChallenge, secondCode);
        NextStep();
        await VerifyAsync(await ChallengeAsync(ApiErrorCodes.TotpRequired), body.RecoveryCodes[0]);

        var forbidden = new List<string> { enrollment.Secret, Totp.GroupKey(enrollment.Secret), enrollment.OtpAuthUri, challenge, verifyChallenge, firstCode, secondCode };
        forbidden.AddRange(body.RecoveryCodes);
        forbidden.AddRange(body.RecoveryCodes.Select(RecoveryCodes.Normalize));
        wrongBody.Should().NotContainAny(forbidden.Where(f => f != firstCode));

        string logs = _logs.Text;
        logs.Should().NotBeEmpty();
        logs.Should().NotContainAny(forbidden);
        using var db = Db();
        var audit = await db.Audit.AsNoTracking().ToListAsync();
        audit.Should().NotBeEmpty();
        string.Join("\n", audit.Select(a => a.Details)).Should().NotContainAny(forbidden);
    }

    /// <summary>Tout ce qui s'ecrit au journal pendant le test.</summary>
    private sealed class CapturingLogs : ILoggerProvider
    {
        private readonly ConcurrentQueue<string> _lines = new();
        public string Text => string.Join("\n", _lines);
        public ILogger CreateLogger(string categoryName) => new Sink(_lines);
        public void Dispose() { }

        private sealed class Sink(ConcurrentQueue<string> lines) : ILogger
        {
            public IDisposable? BeginScope<TState>(TState state) where TState : notnull => null;
            public bool IsEnabled(LogLevel logLevel) => true;
            public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter) => lines.Enqueue(formatter(state, exception));
        }
    }
}
