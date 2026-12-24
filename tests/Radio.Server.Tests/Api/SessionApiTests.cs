using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Security;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Sessions des postes (contrat 1.23, complement ADR-0056 du 2026-11-07) sur l'API reelle : « Rester connecté » (jeton de renouvellement, reprise sans mot de passe), « Se déconnecter », code du
/// telephone redemande toutes les 2 heures. Passe l'echeance, une session lit et garde l'antenne qu'elle tient, rien d'autre, jusqu'au code ; jamais le mot de passe. L'horloge des sessions et
/// de la double authentification est celle du test. Sans FFmpeg, le test du poste a l'antenne est saute.
/// </summary>
public sealed class SessionApiTests : IAsyncLifetime
{
    private const string ApiSecret = "secret-de-test-sessions-suffisamment-long";
    private static readonly TimeSpan Reverify = TimeSpan.FromHours(2);
    private readonly TestDatabase _database = new();
    private readonly ServerSecretBox _secrets = ServerSecretBox.FromKey(System.Security.Cryptography.RandomNumberGenerator.GetBytes(32));
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly string _mediaDir = Path.Combine(Path.GetTempPath(), "radio-sessions-" + Guid.NewGuid().ToString("N"));
    private int _stationId;
    private long _mediaId;
    private AudioEngine? _audio;
    private DurableWriter? _writer;
    private StationPlayoutService? _service;
    private ApiServer? _api;
    private DateTime _now = DateTime.UtcNow;

    private RadioDbContext Db() => new(_database.Options);

    public async Task InitializeAsync()
    {
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            _stationId = st.Id;
            Directory.CreateDirectory(_mediaDir);
            string path = Path.Combine(_mediaDir, "titre.bin");
            await File.WriteAllBytesAsync(path, new byte[4096]);
            var item = new MediaItem { StationId = st.Id, Title = "Titre", Artist = "Artiste", FilePath = path, FilePathHash = RadioDbContext.HashPath(path), DurationMs = 180_000 };
            db.MediaItems.Add(item);
            await db.SaveChangesAsync();
            _mediaId = item.Id;
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse1", UserRole.Host, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse2", UserRole.Admin, true, null));
        if (_ffmpeg is not null)
        {
            var fmt = new AudioFormat(48000, 2);
            _audio = new AudioEngine(fmt, new NullAudioBackend(), new FfmpegDecoderFactory(_ffmpeg), new AudioEngineOptions(PlayerRingSeconds: 1));
            var bus = _audio.CreateBus("ON AIR");
            _audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, fmt, 20));
            _writer = new DurableWriter(Db);
            _service = new StationPlayoutService(_stationId, "RADIO", Db, _audio, bus, new AirLockService(Db), _writer);
            await _service.StartAsync();
            _service.Engine.Stop();
        }
        _api = await StartAsync();
    }

    private Task<ApiServer> StartAsync(bool totp = true, TimeSpan? reverify = null, bool reverifyOff = false, TimeSpan? remember = null)
    {
        var context = _service is null
            ? new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_mediaDir, "vt"), ServerVersion = "test", MediaRoot = _mediaDir, Secrets = _secrets }
            : new ApiContext { Db = Db, Runtime = new StationRuntime { Service = _service, ActionHost = new ServerActionHost(_service, Db) }, VoiceTrackRoot = Path.Combine(_mediaDir, "vt"), ServerVersion = "test", MediaRoot = _mediaDir, Secrets = _secrets };
        return ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, ApiSecret, Totp: totp, TotpClockForTests: () => _now, TotpReverify: reverifyOff ? null : reverify ?? Reverify, SessionRemember: remember,
            LoginThrottle: new LoginThrottleOptions(MaxFailuresPerAccount: 50, MaxFailuresPerAddress: 200), AccessCacheTtl: TimeSpan.FromMilliseconds(200)), context);
    }

    private async Task RestartAsync(bool totp = true, TimeSpan? reverify = null, bool reverifyOff = false, TimeSpan? remember = null)
    {
        await _api!.DisposeAsync();
        _api = await StartAsync(totp, reverify, reverifyOff, remember);
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        if (_service is not null) await _service.DisposeAsync();
        if (_writer is not null) await _writer.DisposeAsync();
        _audio?.Dispose();
        _database.Dispose();
        try { Directory.Delete(_mediaDir, true); } catch (Exception) { }
    }

    private HttpClient Client(string? bearer = null, string? contract = null)
    {
        var http = new HttpClient { BaseAddress = _api!.BaseAddress };
        http.DefaultRequestHeaders.Add("X-Radio-Contract", contract ?? ContractVersion.Full);
        if (bearer is not null) http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", bearer);
        return http;
    }

    private static async Task<ApiErrorDto> ErrorAsync(HttpResponseMessage r) => (await r.Content.ReadFromJsonAsync<ApiErrorDto>())!;

    private static async Task<LoginResponse> LoginOf(HttpResponseMessage r)
    {
        r.StatusCode.Should().Be(HttpStatusCode.OK, await r.Content.ReadAsStringAsync());
        return (await r.Content.ReadFromJsonAsync<LoginResponse>())!;
    }

    private string Current(byte[] secret) => Totp.Code(secret, Totp.StepAt(_now));

    private void NextStep() => _now = _now.AddSeconds(Totp.PeriodSeconds);

    /// <summary>Premiere connexion : mot de passe, enrolement, premier code ; rend le secret de l'appli et la session ouverte.</summary>
    private async Task<(byte[] Secret, LoginResponse Login)> EnrollAsync(string user, string password, bool remember)
    {
        using var http = Client();
        var first = await http.PostAsJsonAsync("/api/auth/login", new LoginRequest(user, password, "poste-test", remember));
        var challenge = (await ErrorAsync(first)).Challenge!;
        var enrollment = (await (await http.PostAsJsonAsync("/api/auth/totp/enroll", new TotpEnrollRequest(challenge))).Content.ReadFromJsonAsync<TotpEnrollmentDto>())!;
        var secret = Totp.FromBase32(enrollment.Secret);
        var confirmed = await http.PostAsJsonAsync("/api/auth/totp/enroll/confirm", new TotpEnrollConfirmRequest(challenge, Current(secret), "poste-test", remember));
        confirmed.StatusCode.Should().Be(HttpStatusCode.OK);
        var body = (await confirmed.Content.ReadFromJsonAsync<TotpEnrollConfirmResponse>())!;
        NextStep();
        return (secret, body.Login);
    }

    /// <summary>Connexion suivante : mot de passe puis code.</summary>
    private async Task<LoginResponse> LoginAsync(string user, string password, byte[] secret, bool remember)
    {
        using var http = Client();
        var first = await ErrorAsync(await http.PostAsJsonAsync("/api/auth/login", new LoginRequest(user, password, "poste-test", remember)));
        first.Code.Should().Be(ApiErrorCodes.TotpRequired);
        var login = await LoginOf(await http.PostAsJsonAsync("/api/auth/totp/verify", new TotpVerifyRequest(first.Challenge!, Current(secret), "poste-test", remember)));
        NextStep();
        return login;
    }

    private async Task<HttpResponseMessage> ResumeAsync(string renewal, string? code = null)
    {
        using var http = Client();
        return await http.PostAsJsonAsync("/api/auth/resume", new SessionResumeRequest(renewal, "poste-test", code));
    }

    private async Task<List<AuditRow>> AuditAsync(string action)
    {
        using var db = Db();
        return await db.Audit.AsNoTracking().Where(a => a.Action == action).OrderBy(a => a.Id).ToListAsync();
    }

    private static Task<HttpResponseMessage> CreateCategoryAsync(HttpClient http, string code) => http.PostAsJsonAsync("/api/stations/RADIO/categories", new CategoryCreateRequest(code, code));

    // ------------------------------------------------------------------ rester connecte

    [Fact]
    public async Task Remember_me_returns_a_renewal_token_kept_only_as_its_hash_and_resuming_needs_no_password()
    {
        var (_, login) = await EnrollAsync("julie", "motdepasse1", remember: true);
        login.RenewalToken.Should().StartWith("rs1.");
        login.SecondFactorMinutes.Should().Be(120);
        login.SecondFactorDueUtc.Should().BeCloseTo(_now - TimeSpan.FromSeconds(Totp.PeriodSeconds) + Reverify, TimeSpan.FromSeconds(1));
        string secretPart = login.RenewalToken!.Split('.')[2];
        using (var db = Db())
        {
            var row = await db.ApiSessions.AsNoTracking().SingleAsync();
            row.RenewalHash.Should().HaveLength(64).And.NotContain(secretPart, "seule l'empreinte est gardée");
            row.ClientName.Should().Be("poste-test");
            row.SecondFactorAtUtc.Should().NotBeNull();
        }

        // Le poste redemarre : reprise sans mot de passe, sans code (dans les 2 heures), meme session.
        _now = _now.AddMinutes(40);
        var resumed = await LoginOf(await ResumeAsync(login.RenewalToken));
        resumed.RenewalToken.Should().BeNull("le jeton de renouvellement n'est rendu qu'une fois");
        resumed.SecondFactorDueUtc.Should().Be(login.SecondFactorDueUtc, "la reprise ne repousse pas le code");
        using (var bearer = Client(resumed.Token))
            (await bearer.GetAsync("/api/stations/RADIO/categories")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await AuditAsync("resume")).Should().ContainSingle().Which.Success.Should().BeTrue();
        using (var db = Db()) (await db.ApiSessions.AsNoTracking().CountAsync()).Should().Be(1);

        // Un jeton faux, ou la bonne session avec un autre secret, ne reprend rien.
        foreach (string forged in new[] { "rs1.x.y", login.RenewalToken[..^4] + "AAAA", "n'importe quoi", "" })
        {
            var refused = await ResumeAsync(forged);
            refused.StatusCode.Should().Be(HttpStatusCode.Unauthorized, forged);
            (await ErrorAsync(refused)).Code.Should().Be(ApiErrorCodes.SessionEnded);
        }
    }

    [Fact]
    public async Task Without_remember_me_there_is_no_renewal_token()
    {
        var (secret, enrolled) = await EnrollAsync("julie", "motdepasse1", remember: false);
        enrolled.RenewalToken.Should().BeNull();
        (await LoginAsync("julie", "motdepasse1", secret, remember: false)).RenewalToken.Should().BeNull();
        using var db = Db();
        (await db.ApiSessions.AsNoTracking().Where(s => s.RenewalHash != null).CountAsync()).Should().Be(0);
    }

    [Fact]
    public async Task Resuming_once_the_code_is_due_asks_for_the_code_never_for_the_password()
    {
        var (secret, login) = await EnrollAsync("julie", "motdepasse1", remember: true);
        _now = _now + Reverify + TimeSpan.FromMinutes(1);

        var asked = await ResumeAsync(login.RenewalToken!);
        asked.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        (await ErrorAsync(asked)).Code.Should().Be(ApiErrorCodes.TotpSessionRequired);
        (await asked.Content.ReadAsStringAsync()).Should().NotContain("\"token\"");

        var wrong = await ResumeAsync(login.RenewalToken!, Current(secret) == "000000" ? "000001" : "000000");
        wrong.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await ErrorAsync(wrong)).Code.Should().Be(ApiErrorCodes.TotpInvalid);

        var resumed = await LoginOf(await ResumeAsync(login.RenewalToken!, Current(secret)));
        resumed.SecondFactorDueUtc.Should().BeCloseTo(_now + Reverify, TimeSpan.FromSeconds(1), "le code repousse l'échéance de 2 heures");
        resumed.SecondFactorDueUtc!.Value.Kind.Should().Be(DateTimeKind.Utc, "une échéance relue de la base reste en UTC pour le poste");
        (await ResumeAsync(login.RenewalToken!)).StatusCode.Should().Be(HttpStatusCode.OK, "code donné : la reprise suivante n'en demande pas");

        // Anti-rejeu, comme a la connexion : le meme code ne sert pas deux fois.
        _now = _now + Reverify + TimeSpan.FromMinutes(1);
        string code = Current(secret);
        (await ResumeAsync(login.RenewalToken!, code)).StatusCode.Should().Be(HttpStatusCode.OK);
        _now = _now + Reverify + TimeSpan.FromSeconds(5);
        var replayed = await ResumeAsync(login.RenewalToken!, code);
        replayed.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await ErrorAsync(replayed)).Code.Should().BeOneOf(ApiErrorCodes.TotpReplayed, ApiErrorCodes.TotpInvalid);
    }

    // ------------------------------------------------------------------ code redemande sur une session ouverte

    [Fact]
    public async Task A_session_whose_code_is_due_reads_and_renews_but_changes_nothing_until_the_code()
    {
        var (secret, login) = await EnrollAsync("admin", "motdepasse2", remember: false);
        using var http = Client(login.Token);
        (await CreateCategoryAsync(http, "AVANT")).StatusCode.Should().Be(HttpStatusCode.OK);

        _now = _now + Reverify + TimeSpan.FromSeconds(1);
        (await http.GetAsync("/api/stations/RADIO/categories")).StatusCode.Should().Be(HttpStatusCode.OK, "regarder reste possible");
        (await http.GetAsync($"/api/media/{_mediaId}")).StatusCode.Should().Be(HttpStatusCode.OK);
        var refused = await CreateCategoryAsync(http, "PENDANT");
        refused.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        var error = await ErrorAsync(refused);
        error.Code.Should().Be(ApiErrorCodes.TotpSessionRequired, "le droit n'est pas retiré, il attend le code");
        error.Permission.Should().Be(Perm.MediathequeClasser);
        error.Detail.Should().Be(TotpGuide.ReverifyRefused);
        (await http.GetAsync("/api/users")).StatusCode.Should().Be(HttpStatusCode.Forbidden, "l'administration non plus");
        using (var older = Client(login.Token, contract: "1.22"))
            (await ErrorAsync(await CreateCategoryAsync(older, "ANCIEN"))).Code.Should().Be(ApiErrorCodes.TotpSessionRequired, "un poste 1.22 lit le même refus, en clair");
        // le refus laisse une trace dans le journal, une seule par session et par période (trois refus ci-dessus, même session).
        using (var journalDb = Db())
        {
            var journal = await journalDb.Audit.AsNoTracking().Where(a => a.Action == "session.code_due").ToListAsync();
            journal.Should().ContainSingle("une ligne au plus par session toutes les 5 minutes").Which.Success.Should().BeFalse();
            journal[0].User.Should().Be("admin");
            journal[0].Details.Should().Contain("code du téléphone attendu").And.Contain(PermissionCatalog.LabelOf(Perm.MediathequeClasser)).And.Contain("POST /api/stations/RADIO/categories");
        }

        // Le renouvellement continue : jamais une session coupee parce que le telephone n'est pas la.
        var renewed = await LoginOf(await http.PostAsync("/api/auth/refresh", null));
        renewed.SecondFactorDueUtc.Should().BeBefore(_now);
        renewed.User.Rules.Should().NotBeNull();
        using var fresh = Client(renewed.Token);
        (await CreateCategoryAsync(fresh, "TOUJOURS")).StatusCode.Should().Be(HttpStatusCode.Forbidden, "un jeton neuf ne vaut pas un code");

        var wrong = await fresh.PostAsJsonAsync("/api/auth/totp/session", new TotpSessionRequest(Current(secret) == "000000" ? "000001" : "000000"));
        wrong.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await ErrorAsync(wrong)).Code.Should().Be(ApiErrorCodes.TotpInvalid);
        var coded = await LoginOf(await fresh.PostAsJsonAsync("/api/auth/totp/session", new TotpSessionRequest(Current(secret))));
        coded.SecondFactorDueUtc.Should().BeCloseTo(_now + Reverify, TimeSpan.FromSeconds(1));
        (await CreateCategoryAsync(fresh, "APRES")).StatusCode.Should().Be(HttpStatusCode.OK, "dans ce processus, tout de suite");
        using (var coded2 = Client(coded.Token)) (await CreateCategoryAsync(coded2, "APRES2")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await AuditAsync("session.totp")).Should().ContainSingle().Which.Success.Should().BeTrue();
        using var db = Db();
        (await db.ApiSessions.AsNoTracking().CountAsync()).Should().Be(1, "le code et le renouvellement gardent la même session");
    }

    [Fact]
    public async Task Without_a_phone_any_more_the_code_cannot_come_and_the_password_is_asked()
    {
        var (_, login) = await EnrollAsync("julie", "motdepasse1", remember: true);
        await new UserService(Db).ResetTotpAsync("julie");
        _now = _now + Reverify + TimeSpan.FromMinutes(1);
        using var http = Client(login.Token);
        var refused = await http.PostAsJsonAsync("/api/auth/totp/session", new TotpSessionRequest("123456"));
        refused.StatusCode.Should().Be(HttpStatusCode.Conflict);
        (await ErrorAsync(refused)).Code.Should().Be(ApiErrorCodes.TotpEnrollmentRequired);
        (await ErrorAsync(await ResumeAsync(login.RenewalToken!, "123456"))).Code.Should().Be(ApiErrorCodes.SessionEnded, "reprise : le mot de passe, qui mènera à relier le téléphone");
    }

    [Fact]
    public async Task With_the_reverify_off_or_the_second_factor_off_nothing_is_asked_again()
    {
        await RestartAsync(reverifyOff: true);
        var (_, login) = await EnrollAsync("admin", "motdepasse2", remember: true);
        login.SecondFactorDueUtc.Should().BeNull();
        login.SecondFactorMinutes.Should().BeNull();
        _now = _now.AddHours(30);
        using (var http = Client(login.Token)) (await CreateCategoryAsync(http, "LIBRE")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await ResumeAsync(login.RenewalToken!)).StatusCode.Should().Be(HttpStatusCode.OK);

        await RestartAsync(totp: false);
        using (var http = Client(login.Token)) (await CreateCategoryAsync(http, "SANSCODE")).StatusCode.Should().Be(HttpStatusCode.OK, "RADIO_TOTP=off : rien n'est redemandé");
        (await LoginOf(await ResumeAsync(login.RenewalToken!))).SecondFactorDueUtc.Should().BeNull();
    }

    [Fact]
    public async Task A_token_from_before_the_update_counts_its_code_from_its_issue()
    {
        // Jeton porteur sans session : ce qu'un serveur 1.22 a donne au poste ouvert pendant la mise a jour.
        using var db0 = Db();
        var admin = await db0.Users.AsNoTracking().SingleAsync(u => u.Username == "admin");
        var tokens = await TokenService.CreateAsync(Db, ApiSecret);
        string legacy = tokens.Issue(admin, out _);
        using var http = Client(legacy);
        (await CreateCategoryAsync(http, "TRANSITION")).StatusCode.Should().Be(HttpStatusCode.OK, "dans les 2 heures de son émission");
        var renewed = await LoginOf(await http.PostAsync("/api/auth/refresh", null));
        renewed.SecondFactorDueUtc.Should().BeCloseTo(DateTime.UtcNow + Reverify, TimeSpan.FromMinutes(1), "l'échéance part de l'émission du jeton, pas du renouvellement");
        _now = _now + Reverify + TimeSpan.FromMinutes(1);
        (await ErrorAsync(await CreateCategoryAsync(http, "TARD"))).Code.Should().Be(ApiErrorCodes.TotpSessionRequired);
        using var renewedHttp = Client(renewed.Token);
        (await ErrorAsync(await CreateCategoryAsync(renewedHttp, "TARD2"))).Code.Should().Be(ApiErrorCodes.TotpSessionRequired);
    }

    // ------------------------------------------------------------------ se deconnecter

    [Fact]
    public async Task Logging_out_ends_the_session_its_renewal_token_and_its_rights()
    {
        var (secret, login) = await EnrollAsync("admin", "motdepasse2", remember: true);
        using (var http = Client(login.Token))
        {
            (await http.PostAsync("/api/auth/logout", null)).StatusCode.Should().Be(HttpStatusCode.NoContent);
            (await http.GetAsync("/api/stations/RADIO/categories")).StatusCode.Should().Be(HttpStatusCode.Forbidden, "la session terminée n'a plus aucun droit");
            var refresh = await http.PostAsync("/api/auth/refresh", null);
            refresh.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
            (await ErrorAsync(refresh)).Code.Should().Be(ApiErrorCodes.SessionEnded);
            (await http.PostAsync("/api/auth/logout", null)).StatusCode.Should().Be(HttpStatusCode.NoContent, "deux fois : sans erreur");
        }
        var resume = await ResumeAsync(login.RenewalToken!);
        resume.StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await ErrorAsync(resume)).Code.Should().Be(ApiErrorCodes.SessionEnded);
        using (var db = Db())
        {
            var row = await db.ApiSessions.AsNoTracking().SingleAsync();
            row.EndedAtUtc.Should().NotBeNull();
            row.RenewalHash.Should().BeNull();
        }

        // Jeton porteur deja expire : le jeton de renouvellement suffit a terminer la session ; sans lui, rien.
        var second = await LoginAsync("admin", "motdepasse2", secret, remember: true);
        using (var anonymous = Client())
        {
            (await anonymous.PostAsJsonAsync("/api/auth/logout", new LogoutRequest("rs1.inconnu.AAAA"))).StatusCode.Should().Be(HttpStatusCode.NoContent);
            (await ResumeAsync(second.RenewalToken!)).StatusCode.Should().Be(HttpStatusCode.OK, "un jeton faux ne termine rien");
            (await anonymous.PostAsJsonAsync("/api/auth/logout", new LogoutRequest(second.RenewalToken))).StatusCode.Should().Be(HttpStatusCode.NoContent);
        }
        (await ResumeAsync(second.RenewalToken!)).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await AuditAsync("logout")).Should().HaveCount(2).And.OnlyContain(a => a.User == "admin");
    }

    [Fact]
    public async Task A_new_password_a_disabled_account_or_remember_me_turned_off_end_the_renewal()
    {
        var (secret, login) = await EnrollAsync("julie", "motdepasse1", remember: true);
        int id;
        using (var db = Db()) id = await db.Users.Where(u => u.Username == "julie").Select(u => u.Id).SingleAsync();
        await new UserService(Db).ChangePasswordAsync(id, "motdepasse1", "nouveaumotdepasse");
        (await ErrorAsync(await ResumeAsync(login.RenewalToken!))).Detail.Should().Contain("mot de passe changé");

        var again = await LoginAsync("julie", "nouveaumotdepasse", secret, remember: true);
        await new UserService(Db).ChangeAsync(new UserUpsertRequest("julie", "Julie", null, UserRole.Host, false, new[] { "RADIO" }));
        (await ErrorAsync(await ResumeAsync(again.RenewalToken!))).Detail.Should().Contain("compte désactivé");
        await new UserService(Db).ChangeAsync(new UserUpsertRequest("julie", "Julie", null, UserRole.Host, true, new[] { "RADIO" }));

        var kept = await LoginAsync("julie", "nouveaumotdepasse", secret, remember: true);
        await RestartAsync(remember: TimeSpan.Zero);
        (await ErrorAsync(await ResumeAsync(kept.RenewalToken!))).Code.Should().Be(ApiErrorCodes.SessionEnded, "RADIO_SESSION_REMEMBER=off : les jetons existants ne valent plus");
        (await LoginAsync("julie", "nouveaumotdepasse", secret, remember: true)).RenewalToken.Should().BeNull("aucun jeton de renouvellement n'est tiré");
    }

    [Fact]
    public async Task A_renewal_token_expires_after_the_remember_delay_without_resume()
    {
        await RestartAsync(remember: TimeSpan.FromDays(3));
        var (secret, login) = await EnrollAsync("julie", "motdepasse1", remember: true);
        _now = _now.AddDays(2);
        (await ResumeAsync(login.RenewalToken!, Current(secret))).StatusCode.Should().Be(HttpStatusCode.OK, "chaque reprise repousse l'échéance");
        NextStep();
        _now = _now.AddDays(2.5);
        (await ResumeAsync(login.RenewalToken!, Current(secret))).StatusCode.Should().Be(HttpStatusCode.OK);
        _now = _now.AddDays(3.1);
        (await ErrorAsync(await ResumeAsync(login.RenewalToken!, Current(secret)))).Detail.Should().Contain("expiré");
    }

    // ------------------------------------------------------------------ un poste a l'antenne n'est jamais coupe

    /// <summary>
    /// Le coeur de la demande : un poste qui tient l'antenne en studio local, personne devant a 3 h du matin, le code est du. Le bail se renouvelle, les fichiers viennent, ce qui a ete joue
    /// se note ; les commandes et la prise d'antenne attendent le code. Le code rend tout, sans mot de passe.
    /// </summary>
    [SkippableFact]
    public async Task A_post_on_air_keeps_its_air_while_its_code_is_due()
    {
        Skip.If(_service is null, "ffmpeg introuvable");
        var (secret, login) = await EnrollAsync("julie", "motdepasse1", remember: true);
        using var http = Client(login.Token);
        var granted = await (await http.PostAsJsonAsync("/api/stations/RADIO/control/request", new Endpoints.ControlRequest("poste-1", "Studio 1", false))).Content.ReadFromJsonAsync<LockResult>(ApiClient.Json);
        granted!.Granted.Should().BeTrue();
        var heartbeat = new HeartbeatRequest(_stationId, "poste-1", "Studio 1", true, granted.Token, ContractVersion.Major);
        (await http.PostAsJsonAsync("/api/stations/RADIO/heartbeat", heartbeat)).StatusCode.Should().Be(HttpStatusCode.OK);

        _now = _now + Reverify + TimeSpan.FromMinutes(5);
        for (int i = 0; i < 3; i++)
        {
            var answer = await (await http.PostAsJsonAsync("/api/stations/RADIO/heartbeat", heartbeat)).Content.ReadFromJsonAsync<HeartbeatResponse>(ApiClient.Json);
            answer!.LeaseRenewed.Should().BeTrue("le code attendu ne coupe pas l'antenne");
            await Task.Delay(50);
        }
        (await http.GetAsync($"/api/media/{_mediaId}/file")).StatusCode.Should().Be(HttpStatusCode.OK, "le prochain titre se télécharge");
        (await http.GetAsync("/api/stations/RADIO/state")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await http.PostAsJsonAsync("/api/stations/RADIO/asrun", new List<AsRunDto>())).StatusCode.Should().Be(HttpStatusCode.OK, "ce qui a été joué se note toujours");
        var command = await http.PostAsJsonAsync("/api/stations/RADIO/air/commands", new AirCommandDto("ClearPlayed"));
        command.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        (await ErrorAsync(command)).Code.Should().Be(ApiErrorCodes.TotpSessionRequired);
        (await http.PostAsJsonAsync("/api/stations/RADIO/control/request", new Endpoints.ControlRequest("poste-2", "Studio 2", false))).StatusCode.Should().Be(HttpStatusCode.Forbidden, "prendre l'antenne attend le code");
        (await LoginOf(await http.PostAsync("/api/auth/refresh", null))).Token.Should().NotBeNullOrEmpty("la session se renouvelle sans téléphone");
        (await _service!.Locks.GetAsync(_stationId)).HolderId.Should().Be("poste-1", "il tient toujours l'antenne");

        // Le code, sans mot de passe : les gestes reviennent.
        (await LoginOf(await http.PostAsJsonAsync("/api/auth/totp/session", new TotpSessionRequest(Current(secret))))).SecondFactorDueUtc.Should().BeAfter(_now);
        (await http.PostAsJsonAsync("/api/stations/RADIO/air/commands", new AirCommandDto("ClearPlayed"))).StatusCode.Should().Be(HttpStatusCode.OK);
        (await http.PostAsJsonAsync("/api/stations/RADIO/control/release", new Endpoints.ControlRelease("poste-1", granted.Token!.Value))).StatusCode.Should().Be(HttpStatusCode.OK);
    }
}
