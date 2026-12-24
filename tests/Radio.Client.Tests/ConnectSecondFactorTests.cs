using System.IO;
using System.Net;
using System.Net.Http;
using System.Text;
using System.Text.Json;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Le second facteur a l'ecran de connexion (contrat 1.20, ADR-0056 du serveur), sur un serveur simule : mot de passe puis code, enrolement a la premiere connexion, code de secours, etape
/// expiree, reconnexion avec l'antenne ouverte, reprise de session sans code. Le mot de passe est oublie des le passage au code ; rien n'est conserve avant la session.
/// </summary>
public class ConnectSecondFactorTests
{
    private const string Challenge = "jeton-court";
    private const string GoodCode = "123456";
    private const string Recovery = "7KQ2-M9XA-4TPF-H3ZC";

    /// <summary>Serveur 1.20 simule : ce qu'il attend apres le mot de passe (<see cref="Next"/>), les codes acceptes, l'etape expiree.</summary>
    private sealed class FakeServer : HttpMessageHandler
    {
        public string? Next;
        public bool ChallengeExpired;
        public bool RefuseAll429;
        public bool AlreadyUsed;
        public bool NoKey;
        public int TokenSerial;
        public List<string> Requests { get; } = new();
        public List<string?> Bearers { get; } = new();

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            string path = request.RequestUri!.AbsolutePath;
            Requests.Add(path);
            Bearers.Add(request.Headers.Authorization?.Parameter);
            if (path == "/api/health") return Json(HttpStatusCode.OK, new ServerHealthDto("Ok", 120, "RADIO", "OnAir", null));
            if (path == "/api/version") return Json(HttpStatusCode.OK, new ServerInfoDto("1.0-test", ContractVersion.Full, DateTime.UtcNow, new[] { "RADIO" }));
            string body = request.Content is null ? "" : await request.Content.ReadAsStringAsync(ct);
            switch (path)
            {
                case "/api/auth/login":
                    var login = JsonSerializer.Deserialize<LoginRequest>(body, ApiClient.Json)!;
                    if (login.Password != "secret") return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("identifiants refusés"));
                    return Next is null
                        ? Json(HttpStatusCode.OK, Session())
                        : Json(HttpStatusCode.Forbidden, new ApiErrorDto(Next == ApiErrorCodes.TotpRequired ? "code requis" : "enrôlement requis", "détail", ContractVersion.Full, Next, Challenge));
                case "/api/auth/totp/enroll":
                    JsonSerializer.Deserialize<TotpEnrollRequest>(body, ApiClient.Json)!.Challenge.Should().Be(Challenge);
                    if (NoKey) return Json(HttpStatusCode.ServiceUnavailable, new ApiErrorDto("enrôlement impossible", TotpGuide.KeyUnavailable, null, ApiErrorCodes.TotpKeyUnavailable));
                    return Json(HttpStatusCode.OK, new TotpEnrollmentDto(TotpGuide.Issuer, "julie", "ABCDEFGHIJKLMNOPQRST", "otpauth://totp/x", new[] { "101", "010", "101" }, 6, 30));
                case "/api/auth/totp/enroll/confirm":
                    var confirm = JsonSerializer.Deserialize<TotpEnrollConfirmRequest>(body, ApiClient.Json)!;
                    if (Refusal(confirm.Challenge, confirm.Code) is { } refusedEnroll) return refusedEnroll;
                    return Json(HttpStatusCode.OK, new TotpEnrollConfirmResponse(Session(), new[] { Recovery, "AAAA-BBBB-CCCC-DDDD" }));
                case "/api/auth/totp/verify":
                    var verify = JsonSerializer.Deserialize<TotpVerifyRequest>(body, ApiClient.Json)!;
                    if (Refusal(verify.Challenge, verify.Code) is { } refused) return refused;
                    return Json(HttpStatusCode.OK, verify.Code == Recovery ? Session() with { RecoveryCodesLeft = 9 } : Session());
                case "/api/auth/me":
                    return request.Headers.Authorization?.Parameter is { Length: > 0 } t && t.StartsWith("jeton-", StringComparison.Ordinal)
                        ? Json(HttpStatusCode.OK, new { user = User(), stations = Stations() })
                        : Json(HttpStatusCode.Unauthorized, new ApiErrorDto("jeton refusé"));
                case "/api/auth/refresh":
                    return request.Headers.Authorization?.Parameter is { Length: > 0 } ? Json(HttpStatusCode.OK, Session()) : Json(HttpStatusCode.Unauthorized, new ApiErrorDto("jeton refusé"));
                default:
                    return Json(HttpStatusCode.NotFound, new ApiErrorDto("inconnu"));
            }
        }

        private HttpResponseMessage? Refusal(string challenge, string code)
        {
            if (ChallengeExpired || challenge != Challenge) return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("étape expirée", TotpGuide.ChallengeExpired, null, ApiErrorCodes.TotpChallengeExpired));
            if (RefuseAll429) return Json(HttpStatusCode.TooManyRequests, new ApiErrorDto("trop de tentatives", "réessayez dans 15 min"));
            if (AlreadyUsed) return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("code déjà utilisé", TotpGuide.CodeReplayed, null, ApiErrorCodes.TotpReplayed));
            return code is GoodCode or Recovery ? null : Json(HttpStatusCode.Unauthorized, new ApiErrorDto("code refusé", TotpGuide.CodeInvalid, null, ApiErrorCodes.TotpInvalid));
        }

        private static UserDto User() => new(1, "julie", "Julie", UserRole.Host, true, new[] { "RADIO" }, null);
        private static StationSummaryDto[] Stations() => new[] { new StationSummaryDto(1, "RADIO", "Ma radio", "Europe/Paris", true, 10) };
        private LoginResponse Session() => new("jeton-" + ++TokenSerial, DateTime.UtcNow.AddHours(12), User(), Stations(), ContractVersion.Full, "1.0-test");

        private static HttpResponseMessage Json(HttpStatusCode code, object body)
            => new(code) { Content = new StringContent(JsonSerializer.Serialize(body, ApiClient.Json), Encoding.UTF8, "application/json") };
    }

    private static (ConnectViewModel Vm, FakeServer Server, ClientConfig Config) Create(string? next, bool supports = true)
    {
        var server = new FakeServer { Next = next };
        var config = new ClientConfig { ServerUrl = "https://serveur:8443", StoragePath = Path.Combine(Path.GetTempPath(), "radio-connect-tests", Guid.NewGuid().ToString("N"), "client.json"), ClientName = "ESSAI" };
        var vm = new ConnectViewModel(config, u => new ApiClient(u, handler: server)) { Username = "julie", Password = "secret", SupportsSecondFactor = supports };
        return (vm, server, config);
    }

    [Fact]
    public async Task A_server_without_second_factor_logs_in_as_before()
    {
        var (vm, server, config) = Create(next: null);
        await vm.LoginCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        vm.Step.Should().Be(ConnectStep.Credentials);
        vm.IsAuthenticated.Should().BeTrue();
        config.SessionToken.Should().NotBeNullOrEmpty();
        server.Requests.Should().NotContain(r => r.Contains("/totp/"));
    }

    [Fact]
    public async Task Password_then_code_opens_the_session_and_nothing_is_kept_before()
    {
        var (vm, server, config) = Create(ApiErrorCodes.TotpRequired);
        await vm.LoginCommand.ExecuteAsync(null);

        vm.HasError.Should().BeFalse(vm.Status);
        vm.Step.Should().Be(ConnectStep.Code);
        vm.Password.Should().BeEmpty("le mot de passe est oublie des le passage au code");
        vm.IsAuthenticated.Should().BeFalse();
        config.SessionToken.Should().BeNull();
        vm.ShowCredentials.Should().BeFalse();
        vm.IsSecondFactorStep.Should().BeTrue();
        vm.ShowCodeEntry.Should().BeTrue();
        vm.Heading.Should().Be(TotpGuide.CodeTitle);
        vm.SecondFactorAccount.Should().Contain("julie");
        vm.SubmitCodeCommand.CanExecute(null).Should().BeFalse("pas de code saisi");

        vm.TotpCode = "000000";
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.ShowCodeError.Should().BeTrue();
        vm.Status.Should().Be(TotpGuide.CodeInvalid);
        vm.TotpCode.Should().BeEmpty("on ressaisit un code frais");
        vm.IsAuthenticated.Should().BeFalse();
        vm.Step.Should().Be(ConnectStep.Code);

        vm.TotpCode = GoodCode;
        vm.SubmitCodeCommand.CanExecute(null).Should().BeTrue();
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        vm.Step.Should().Be(ConnectStep.Credentials);
        vm.IsAuthenticated.Should().BeTrue();
        vm.TotpCode.Should().BeEmpty();
        config.SessionToken.Should().StartWith("jeton-");
        vm.Stations.Should().ContainSingle();
        server.Bearers[server.Requests.IndexOf("/api/auth/totp/verify")].Should().BeNull("le jeton court va dans le corps, jamais comme jeton porteur");
    }

    [Fact]
    public async Task First_connection_shows_the_instructions_then_the_recovery_codes_then_enters()
    {
        var (vm, _, config) = Create(ApiErrorCodes.TotpEnrollmentRequired);
        await vm.LoginCommand.ExecuteAsync(null);

        vm.Step.Should().Be(ConnectStep.Enroll);
        vm.Password.Should().BeEmpty();
        vm.IsAuthenticated.Should().BeFalse();
        vm.Heading.Should().Be(TotpGuide.EnrollTitle);
        vm.QrRows.Should().Equal("101", "010", "101");
        vm.EnrollmentKey.Should().Be("ABCD EFGH IJKL MNOP QRST");
        vm.EnrollmentAccount.Should().Contain("julie");
        config.SessionToken.Should().BeNull();

        vm.TotpCode = "000000";
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.Status.Should().Be(TotpGuide.EnrollInvalid, "le conseil parle de l'heure du telephone");
        vm.ShowCodeError.Should().BeTrue();
        vm.Step.Should().Be(ConnectStep.Enroll);
        vm.QrRows.Should().NotBeNull("le QR code reste a l'ecran");

        vm.TotpCode = GoodCode;
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        vm.Step.Should().Be(ConnectStep.RecoveryCodes);
        vm.RecoveryCodesText.Should().Contain(Recovery);
        vm.Heading.Should().Be(TotpGuide.RecoveryTitle);
        vm.Enrollment.Should().BeNull("la cle ne reste pas en memoire");
        vm.IsAuthenticated.Should().BeFalse("on n'entre qu'apres avoir vu les codes");
        config.SessionToken.Should().BeNull();

        vm.FinishRecoveryCodesCommand.Execute(null);
        vm.Step.Should().Be(ConnectStep.Credentials);
        vm.IsAuthenticated.Should().BeTrue();
        vm.RecoveryCodesText.Should().BeEmpty("les codes de secours ne restent pas en memoire");
        config.SessionToken.Should().StartWith("jeton-");
    }

    [Fact]
    public async Task A_server_without_encryption_key_says_so_under_the_password_and_opens_nothing()
    {
        var (vm, server, config) = Create(ApiErrorCodes.TotpEnrollmentRequired);
        server.NoKey = true;
        await vm.LoginCommand.ExecuteAsync(null);
        vm.Step.Should().Be(ConnectStep.Credentials);
        vm.ShowLoginError.Should().BeTrue();
        vm.Status.Should().Be(TotpGuide.KeyUnavailable);
        vm.IsAuthenticated.Should().BeFalse();
        config.SessionToken.Should().BeNull();
    }

    [Fact]
    public async Task A_recovery_code_enters_and_says_what_is_left()
    {
        var (vm, _, _) = Create(ApiErrorCodes.TotpRequired);
        await vm.LoginCommand.ExecuteAsync(null);
        vm.TotpCode = Recovery.ToLowerInvariant().ToUpperInvariant();
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.IsAuthenticated.Should().BeTrue();
        vm.InfoText.Should().Contain("Il vous en reste 9");
    }

    [Fact]
    public async Task Replay_and_throttling_are_written_under_the_code()
    {
        var (vm, server, _) = Create(ApiErrorCodes.TotpRequired);
        await vm.LoginCommand.ExecuteAsync(null);

        server.AlreadyUsed = true;
        vm.TotpCode = GoodCode;
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.Status.Should().Be(TotpGuide.CodeReplayed);
        vm.ShowCodeError.Should().BeTrue();
        server.AlreadyUsed = false;

        server.RefuseAll429 = true;
        vm.TotpCode = GoodCode;
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.ShowCodeError.Should().BeTrue();
        vm.Status.Should().Contain("réessayez dans 15 min");
        vm.Step.Should().Be(ConnectStep.Code);
    }

    [Fact]
    public async Task An_expired_step_goes_back_to_the_password_and_says_why()
    {
        var (vm, server, _) = Create(ApiErrorCodes.TotpRequired);
        await vm.LoginCommand.ExecuteAsync(null);
        server.ChallengeExpired = true;
        vm.TotpCode = GoodCode;
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.Step.Should().Be(ConnectStep.Credentials);
        vm.ShowCredentials.Should().BeTrue();
        vm.ShowLoginError.Should().BeTrue();
        vm.Status.Should().Be(TotpGuide.ChallengeExpired);
        vm.TotpCode.Should().BeEmpty();
    }

    [Fact]
    public async Task Back_returns_to_the_password_and_forgets_the_step()
    {
        var (vm, server, _) = Create(ApiErrorCodes.TotpEnrollmentRequired);
        await vm.LoginCommand.ExecuteAsync(null);
        vm.CancelSecondFactorCommand.Execute(null);
        vm.Step.Should().Be(ConnectStep.Credentials);
        vm.Enrollment.Should().BeNull();
        vm.HasError.Should().BeFalse();
        vm.Password = "secret";
        server.Next = ApiErrorCodes.TotpRequired;
        await vm.LoginCommand.ExecuteAsync(null);
        vm.Step.Should().Be(ConnectStep.Code, "on repart proprement");
    }

    [Fact]
    public async Task A_client_that_cannot_show_the_second_factor_says_what_to_do()
    {
        var (vm, _, _) = Create(ApiErrorCodes.TotpRequired, supports: false);
        await vm.LoginCommand.ExecuteAsync(null);
        vm.Step.Should().Be(ConnectStep.Credentials);
        vm.ShowLoginError.Should().BeTrue();
        vm.Status.Should().Contain("code à 6 chiffres");
        vm.IsAuthenticated.Should().BeFalse();
    }

    [Fact]
    public async Task Session_resume_and_renewal_never_ask_a_code()
    {
        var (vm, server, config) = Create(ApiErrorCodes.TotpRequired);
        KeptSessions.Keep(config, "jeton-conserve");
        await vm.TryResumeAsync();
        vm.HasError.Should().BeFalse(vm.Status);
        vm.IsAuthenticated.Should().BeTrue("le jeton conserve suffit");
        vm.Step.Should().Be(ConnectStep.Credentials);
        server.Requests.Should().NotContain("/api/auth/login").And.NotContain(r => r.Contains("/totp/"));
    }

    // ------------------------------------------------------------------ reconnexion, antenne ouverte

    private static async Task<(ApiClient Live, FakeServer Server, ClientConfig Config)> LiveClientAsync()
    {
        var server = new FakeServer();
        var config = new ClientConfig { ServerUrl = "https://serveur:8443", StoragePath = Path.Combine(Path.GetTempPath(), "radio-connect-tests", Guid.NewGuid().ToString("N"), "client.json"), ClientName = "ESSAI" };
        var live = new ApiClient(new Uri("https://serveur:8443"), handler: server);
        await live.LoginAsync("julie", "secret", "ESSAI");
        return (live, server, config);
    }

    [Fact]
    public async Task Reconnecting_with_the_antenna_open_takes_the_code_on_the_live_client()
    {
        var (live, server, config) = await LiveClientAsync();
        server.Next = ApiErrorCodes.TotpRequired;
        var vm = ConnectViewModel.ForReconnect(config, live);
        int restored = 0, reconnected = 0;
        vm.Reconnected += () => reconnected++;
        vm.Password = "secret";
        await vm.LoginCommand.ExecuteAsync(null);

        vm.Step.Should().Be(ConnectStep.Code);
        vm.Heading.Should().Be(TotpGuide.CodeTitle);
        vm.Password.Should().BeEmpty();
        reconnected.Should().Be(0);
        string before = live.Token!;

        vm.TotpCode = "000000";
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.ShowCodeError.Should().BeTrue();
        reconnected.Should().Be(0, "pas de reprise sans le bon code");
        live.Token.Should().Be(before);

        vm.TotpCode = GoodCode;
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        reconnected.Should().Be(1);
        vm.HasError.Should().BeFalse(vm.Status);
        vm.Step.Should().Be(ConnectStep.Credentials);
        live.Token.Should().NotBe(before, "le jeton neuf remplace l'ancien sur le client de l'antenne");
        config.SessionToken.Should().Be(live.Token);
        server.Requests.Last().Should().Be("/api/auth/totp/verify");
        _ = restored;
    }

    [Fact]
    public async Task Going_back_during_a_reconnection_leaves_the_live_client_usable()
    {
        var (live, server, config) = await LiveClientAsync();
        server.Next = ApiErrorCodes.TotpRequired;
        var vm = ConnectViewModel.ForReconnect(config, live);
        vm.Password = "secret";
        await vm.LoginCommand.ExecuteAsync(null);
        vm.CancelSecondFactorCommand.Execute(null);
        vm.Step.Should().Be(ConnectStep.Credentials);
        vm.IsReconnect.Should().BeTrue();
        // Le client de l'antenne n'est pas libere par le retour : il repart avec un nouvel essai.
        vm.Password = "secret";
        await vm.LoginCommand.ExecuteAsync(null);
        vm.TotpCode = GoodCode;
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        config.SessionToken.Should().Be(live.Token);
    }

    [Fact]
    public async Task Reconnecting_an_account_that_was_reset_goes_through_the_enrollment_on_the_live_client()
    {
        var (live, server, config) = await LiveClientAsync();
        server.Next = ApiErrorCodes.TotpEnrollmentRequired;
        var vm = ConnectViewModel.ForReconnect(config, live);
        int reconnected = 0;
        vm.Reconnected += () => reconnected++;
        vm.Password = "secret";
        await vm.LoginCommand.ExecuteAsync(null);
        vm.Step.Should().Be(ConnectStep.Enroll);
        vm.TotpCode = GoodCode;
        await vm.SubmitCodeCommand.ExecuteAsync(null);
        vm.Step.Should().Be(ConnectStep.RecoveryCodes);
        reconnected.Should().Be(0, "on voit d'abord les codes de secours");
        vm.FinishRecoveryCodesCommand.Execute(null);
        reconnected.Should().Be(1);
        config.SessionToken.Should().Be(live.Token);
    }

    [Fact]
    public async Task A_refresh_keeps_working_on_a_session_opened_with_a_code()
    {
        var (vm, server, _) = Create(ApiErrorCodes.TotpRequired);
        await vm.LoginCommand.ExecuteAsync(null);
        vm.TotpCode = GoodCode;
        await vm.SubmitCodeCommand.ExecuteAsync(null);

        using var api = new ApiClient(new Uri("https://serveur:8443"), handler: server);
        (await api.ResumeAsync("jeton-1")).Should().BeTrue();
        (await api.RefreshAsync()).Token.Should().StartWith("jeton-");
    }

    [Fact]
    public void The_second_factor_is_recognised_only_with_its_code_and_its_challenge()
    {
        new ApiException(HttpStatusCode.Forbidden, new ApiErrorDto("x", null, null, ApiErrorCodes.TotpRequired, "c"), null).IsSecondFactorRequired.Should().BeTrue();
        new ApiException(HttpStatusCode.Forbidden, new ApiErrorDto("x", null, null, ApiErrorCodes.TotpEnrollmentRequired, "c"), null).IsSecondFactorRequired.Should().BeTrue();
        new ApiException(HttpStatusCode.Forbidden, new ApiErrorDto("x", null, null, ApiErrorCodes.TotpRequired), null).IsSecondFactorRequired.Should().BeFalse();
        new ApiException(HttpStatusCode.Forbidden, new ApiErrorDto("accès refusé"), null).IsSecondFactorRequired.Should().BeFalse();
        new ApiException(HttpStatusCode.Unauthorized, new ApiErrorDto("x", null, null, ApiErrorCodes.TotpRequired, "c"), null).IsSecondFactorRequired.Should().BeFalse();
    }
}
