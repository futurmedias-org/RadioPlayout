using System.IO;
using System.Net;
using System.Net.Http;
using FluentAssertions;
using Radio.Automation;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Jeton d'API cote poste (ADR-0016, complement du 2026-09-26) sur un serveur simule : expiration conservee, renouvellement qui remplace
/// jeton, utilisateur, stations et en-tetes (transferts longs compris), rejeu unique apres un 401, jamais de boucle, SessionExpired leve une
/// seule fois puis plus rien ne part, dates lues dans un jeton repris.
/// </summary>
public class ApiClientTokenTests
{
    private static readonly Uri Server = new("http://serveur:8080");

    private static (ApiClient Api, TokenTestServer Server) Create()
    {
        var server = new TokenTestServer();
        return (new ApiClient(Server, handler: server), server);
    }

    private static ClientConfig TempConfig() => new() { StoragePath = Path.Combine(Path.GetTempPath(), "radio-token-tests", Guid.NewGuid().ToString("N"), "client.json") };

    [Fact]
    public async Task Login_keeps_the_expiry_and_refresh_replaces_token_user_stations_and_every_header()
    {
        var (api, server) = Create();
        await api.LoginAsync("julie", "secret");
        string first = api.Token!;
        api.ExpiresUtc.Should().BeCloseTo(DateTime.UtcNow.AddHours(12), TimeSpan.FromMinutes(1));
        api.IssuedUtc.Should().BeCloseTo(DateTime.UtcNow, TimeSpan.FromMinutes(1));
        server.Role = UserRole.Programmer;
        server.StationCodes = new[] { "RADIO1", "RADIO2" };
        var renewed = new List<(string Token, DateTime Expires)>();
        api.TokenRenewed += (t, e) => renewed.Add((t, e));

        var response = await api.RefreshAsync();

        api.Token.Should().Be(response.Token).And.NotBe(first);
        api.User!.Role.Should().Be(UserRole.Programmer);
        api.Stations.Select(s => s.Code).Should().Equal("RADIO1", "RADIO2");
        api.ExpiresUtc.Should().Be(response.ExpiresUtc);
        renewed.Should().Equal((response.Token, response.ExpiresUtc));
        server.Log.Should().Contain(l => l.Request == "POST /api/auth/refresh" && l.Bearer == first, "le renouvellement presente le jeton courant");

        // Appels ordinaires, transferts longs (client sans delai) et WebSocket : tous prennent le jeton neuf.
        await api.GetAsync<List<StationSummaryDto>>("/api/stations");
        string file = Path.Combine(Path.GetTempPath(), "radio-token-tests", Guid.NewGuid().ToString("N"), "pige.mp3");
        await api.DownloadFileAsync("/api/files/pige", file);
        File.ReadAllBytes(file).Should().Equal(1, 2, 3, 4);
        using (var body = new MemoryStream(new byte[] { 9, 8, 7 })) (await api.PostStreamAsync<int>("/api/stations/RADIO1/media/upload", body, 3)).Should().Be(3);
        server.Log.Where(l => l.Request is "GET /api/stations" or "GET /api/files/pige" or "POST /api/stations/RADIO1/media/upload").Should().HaveCount(3).And.OnlyContain(l => l.Bearer == response.Token);
        api.WebSocketUri("RADIO1").Query.Should().Contain("access_token=" + response.Token);
    }

    [Fact]
    public async Task A_401_triggers_one_refresh_and_one_replay_and_the_new_token_reaches_the_config()
    {
        var server = new TokenTestServer();
        var refuse = new RefuseToken(server);
        using var api = new ApiClient(Server, handler: refuse);
        await api.LoginAsync("julie", "secret");
        string first = api.Token!;
        var config = TempConfig();
        await using var renewer = new TokenRenewer(api, config); // pas demarre : il ne fait ici que reecrire la configuration
        (await api.GetAsync<List<StationSummaryDto>>("/api/stations")).Should().ContainSingle();
        server.Count("/api/auth/refresh").Should().Be(0, "rien a renouveler quand l'appel passe");

        // La route refuse le jeton courant (expire en vol) mais le renouvellement l'accepte : un renouvellement, un rejeu.
        refuse.Token = first;
        server.Log.Clear();
        var stations = await api.GetAsync<List<StationSummaryDto>>("/api/stations");

        stations.Should().ContainSingle();
        server.Log.Select(l => (l.Request, l.Status)).Should().Equal(
            ("GET /api/stations", HttpStatusCode.Unauthorized), ("POST /api/auth/refresh", HttpStatusCode.OK), ("GET /api/stations", HttpStatusCode.OK));
        api.Token.Should().NotBe(first);
        server.Log.Last().Bearer.Should().Be(api.Token, "le rejeu part avec le jeton neuf");
        api.IsSessionExpired.Should().BeFalse();
        config.SessionToken.Should().Be(api.Token, "un jeton renouvele apres un 401 est conserve comme les autres");
        File.Exists(config.StoragePath!).Should().BeFalse("le jeton ne s'écrit pas en clair dans les réglages");
    }

    /// <summary>Refuse en 401 les appels (hors /api/auth) portant un jeton donne, puis delegue au serveur simule.</summary>
    private sealed class RefuseToken : DelegatingHandler
    {
        private readonly TokenTestServer _server;
        public string? Token;

        public RefuseToken(TokenTestServer server) : base(server) => _server = server;

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            string path = request.RequestUri!.AbsolutePath;
            if (Token is not null && request.Headers.Authorization?.Parameter == Token && !path.StartsWith("/api/auth/"))
            {
                _server.Log.Enqueue((DateTime.UtcNow, request.Method + " " + path, Token, HttpStatusCode.Unauthorized));
                return new HttpResponseMessage(HttpStatusCode.Unauthorized) { Content = new StringContent("{\"error\":\"non authentifié\"}") };
            }
            return await base.SendAsync(request, ct);
        }
    }

    [Fact]
    public async Task A_replay_refused_again_is_not_retried_no_loop()
    {
        var (api, server) = Create();
        await api.LoginAsync("julie", "secret");
        server.AlwaysRefused = "/api/stations";
        server.Log.Clear();

        var act = () => api.GetAsync<List<StationSummaryDto>>("/api/stations");
        var ex = (await act.Should().ThrowAsync<ApiException>()).Which;

        ex.IsUnauthorized.Should().BeTrue();
        server.Log.Select(l => l.Request).Should().Equal("GET /api/stations", "POST /api/auth/refresh", "GET /api/stations");
        api.IsSessionExpired.Should().BeFalse("le renouvellement a reussi : la session n'est pas expiree");
    }

    [Fact]
    public async Task A_refused_renewal_expires_the_session_once_and_nothing_leaves_until_the_next_login()
    {
        var (api, server) = Create();
        await api.LoginAsync("julie", "secret");
        int expired = 0, restored = 0;
        api.SessionExpired += () => Interlocked.Increment(ref expired);
        api.SessionRestored += () => Interlocked.Increment(ref restored);
        server.RejectAll = true;
        server.Log.Clear();

        // Cinq appels en meme temps : un seul renouvellement tente, un seul evenement.
        var calls = Enumerable.Range(0, 5).Select(_ => Task.Run(async () =>
        {
            try { await api.GetAsync<List<StationSummaryDto>>("/api/stations"); return (ApiException?)null; }
            catch (ApiException ex) { return ex; }
        })).ToArray();
        var errors = await Task.WhenAll(calls);

        errors.Should().OnlyContain(e => e != null && e.IsUnauthorized && e.IsSessionExpired);
        expired.Should().Be(1);
        api.IsSessionExpired.Should().BeTrue();
        server.Count("/api/auth/refresh").Should().Be(1, "un seul renouvellement, serialise");
        server.Refused.Should().BeLessThanOrEqualTo(6);

        // Session expiree : plus rien ne part vers les routes authentifiees ; la sante et la version restent lisibles.
        int sent = server.Log.Count;
        var more = () => api.PostAsync("/api/stations/RADIO1/heartbeat", new { });
        (await more.Should().ThrowAsync<ApiException>()).Which.IsSessionExpired.Should().BeTrue();
        var refresh = () => api.RefreshAsync();
        (await refresh.Should().ThrowAsync<ApiException>()).Which.IsSessionExpired.Should().BeTrue();
        server.Log.Count.Should().Be(sent);
        (await api.VersionAsync()).Contract.Should().Be(ContractVersion.Full);
        expired.Should().Be(1);

        // Nouvelle connexion : la session repart, un evenement de reprise.
        server.RejectAll = false;
        await api.LoginAsync("julie", "secret");
        api.IsSessionExpired.Should().BeFalse();
        restored.Should().Be(1);
        (await api.GetAsync<List<StationSummaryDto>>("/api/stations")).Should().ContainSingle();
    }

    [Fact]
    public async Task Authentication_routes_are_never_renewed_nor_replayed()
    {
        var (api, server) = Create();
        var login = () => api.LoginAsync("julie", "mauvais");
        (await login.Should().ThrowAsync<ApiException>()).Which.IsUnauthorized.Should().BeTrue();
        (await api.ResumeAsync("jeton-perime")).Should().BeFalse();
        server.Log.Select(l => l.Request).Should().Equal("POST /api/auth/login", "GET /api/auth/me");
        api.IsSessionExpired.Should().BeFalse();
        server.Log.First().Bearer.Should().BeNull("la connexion ne presente aucun jeton");
    }

    [Fact]
    public async Task A_server_without_the_refresh_endpoint_ends_the_session_on_the_first_refused_call()
    {
        var (api, server) = Create();
        await api.LoginAsync("julie", "secret");
        int expired = 0;
        api.SessionExpired += () => expired++;
        server.RefreshStatus = HttpStatusCode.NotFound;

        // Renouvellement proactif : 404 rendu tel quel, la session continue (le jeton est encore bon).
        var proactive = () => api.RefreshAsync();
        (await proactive.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.NotFound);
        api.IsSessionExpired.Should().BeFalse();
        (await api.GetAsync<List<StationSummaryDto>>("/api/stations")).Should().ContainSingle();

        // Le jeton finit par expirer : 401, renouvellement impossible (404) = session expiree.
        server.RejectAll = true;
        var call = () => api.GetAsync<List<StationSummaryDto>>("/api/stations");
        (await call.Should().ThrowAsync<ApiException>()).Which.IsSessionExpired.Should().BeTrue();
        expired.Should().Be(1);
    }

    [Fact]
    public async Task A_network_failure_of_the_renewal_keeps_the_session_and_is_not_retried_during_the_cooldown()
    {
        var (api, server) = Create();
        await api.LoginAsync("julie", "secret");
        server.RejectAll = true;
        server.RefreshThrows = new HttpRequestException("réseau coupé");
        server.Log.Clear();

        var call = () => api.GetAsync<List<StationSummaryDto>>("/api/stations");
        (await call.Should().ThrowAsync<ApiException>()).Which.IsSessionExpired.Should().BeFalse();
        await call.Should().ThrowAsync<ApiException>();

        api.IsSessionExpired.Should().BeFalse("on ne conclut pas sur une panne reseau");
        server.Log.Select(l => l.Request).Should().Equal("GET /api/stations", "POST /api/auth/refresh", "GET /api/stations");
        server.Log.Single(l => l.Request == "POST /api/auth/refresh").Status.Should().Be((HttpStatusCode)0, "exception reseau");
    }

    [Fact]
    public async Task Resume_reads_iat_and_exp_from_the_stored_token_without_checking_its_signature()
    {
        var issued = new DateTime(2026, 9, 26, 6, 0, 0, DateTimeKind.Utc);
        var expires = issued.AddHours(12);
        string token = TestJwt.Make(issued, expires);
        TokenTimes.Read(token).Should().Be(((DateTime?)issued, (DateTime?)expires));
        TokenTimes.Read("pas.un.jeton").Should().Be(((DateTime?)null, (DateTime?)null));
        TokenTimes.Read("jeton-julie").Should().Be(((DateTime?)null, (DateTime?)null));
        TokenTimes.Read(null).Should().Be(((DateTime?)null, (DateTime?)null));

        var (api, server) = Create();
        server.Valid[token] = true;
        (await api.ResumeAsync(token)).Should().BeTrue();
        api.Token.Should().Be(token);
        api.IssuedUtc.Should().Be(issued);
        api.ExpiresUtc.Should().Be(expires);
        api.User!.Username.Should().Be("julie");
    }
}

/// <summary>
/// Renouvellement proactif sur horloge manuelle (<see cref="TokenRenewer.StepAsync"/> pilote a la main, aucune attente reelle) : seuils,
/// reprise d'une session presque expiree, recul 30 s → 5 min tant que le jeton est valide, 401 = session expiree, serveur sans l'endpoint.
/// </summary>
public class TokenRenewerTests
{
    private static readonly DateTime T0 = new(2026, 9, 26, 8, 0, 0, DateTimeKind.Utc);

    private static async Task<(ApiClient Api, TokenTestServer Server, ManualClock Clock)> LoggedInAsync()
    {
        var clock = new ManualClock(T0);
        var server = new TokenTestServer { Now = () => clock.UtcNow };
        var api = new ApiClient(new Uri("http://serveur:8080"), handler: server);
        await api.LoginAsync("julie", "secret");
        return (api, server, clock);
    }

    [Theory]
    [InlineData(12 * 3600, 4 * 3600)]   // 12 h : le tiers (4 h) arrive avant les 30 min
    [InlineData(3600, 30 * 60)]         // 1 h : les 30 min arrivent avant le tiers (20 min)
    [InlineData(75 * 60, 30 * 60)]      // 1 h 15 : 30 min (tiers 25 min)
    [InlineData(40 * 60, 20 * 60)]      // 40 min : jamais avant la moitie de la vie (20 min), pas 30
    [InlineData(6, 3)]                  // 6 s (tests) : la moitie, pas de boucle
    public void Threshold_is_a_third_or_thirty_minutes_whichever_comes_first_but_never_before_half_life(int lifetimeSeconds, int expectedSeconds)
        => TokenRenewer.Threshold(TimeSpan.FromSeconds(lifetimeSeconds)).Should().Be(TimeSpan.FromSeconds(expectedSeconds));

    [Fact]
    public void Retry_delays_double_from_30_s_up_to_5_min()
        => Enumerable.Range(1, 7).Select(TokenRenewer.RetryDelay).Select(t => (int)t.TotalSeconds).Should().Equal(30, 60, 120, 240, 300, 300, 300);

    [Fact]
    public async Task Waits_until_the_threshold_then_renews_and_gives_the_new_session_token_to_the_config()
    {
        var (api, server, clock) = await LoggedInAsync();
        var config = new ClientConfig { StoragePath = Path.Combine(Path.GetTempPath(), "radio-token-tests", Guid.NewGuid().ToString("N"), "client.json"), SessionToken = api.Token };
        await using var renewer = new TokenRenewer(api, config, clock);
        string first = api.Token!;

        (await renewer.StepAsync()).Should().Be(TokenRenewer.MaxWait, "8 h avant l'echeance, on repasse seulement voir");
        clock.Advance(TimeSpan.FromHours(7) + TimeSpan.FromMinutes(59));
        (await renewer.StepAsync()).Should().Be(TimeSpan.FromMinutes(1), "renouvellement a 4 h de la fin d'un jeton de 12 h");
        server.Count("/api/auth/refresh").Should().Be(0);

        clock.Advance(TimeSpan.FromMinutes(1));
        var next = await renewer.StepAsync();

        renewer.Renewals.Should().Be(1);
        api.Token.Should().NotBe(first);
        api.ExpiresUtc.Should().Be(clock.UtcNow.AddHours(12));
        next.Should().Be(TokenRenewer.MaxWait);
        config.SessionToken.Should().Be(api.Token);
        File.Exists(config.StoragePath!).Should().BeFalse("le jeton ne s'écrit pas en clair dans les réglages");
        renewer.LastMessage.Should().StartWith("jeton renouvelé jusqu'au ");
    }

    [Fact]
    public async Task A_resumed_session_whose_token_is_nearly_expired_is_renewed_at_once()
    {
        var clock = new ManualClock(T0);
        var server = new TokenTestServer { Now = () => clock.UtcNow };
        using var api = new ApiClient(new Uri("http://serveur:8080"), handler: server);
        string stored = TestJwt.Make(T0.AddHours(-11).AddMinutes(-55), T0.AddMinutes(5));
        server.Valid[stored] = true;
        (await api.ResumeAsync(stored)).Should().BeTrue();
        api.ExpiresUtc.Should().Be(T0.AddMinutes(5));
        TokenRenewer.IsDue(api, clock.UtcNow).Should().BeTrue("5 minutes a vivre sur 12 h");

        await using var renewer = new TokenRenewer(api, clock: clock);
        await renewer.StepAsync();

        renewer.Renewals.Should().Be(1);
        api.Token.Should().NotBe(stored);
        api.ExpiresUtc.Should().Be(T0.AddHours(12));

        // Un jeton repris confortable (5 h sur 12) n'est pas renouvele.
        string comfy = TestJwt.Make(T0.AddHours(-7), T0.AddHours(5));
        server.Valid[comfy] = true;
        using var api2 = new ApiClient(new Uri("http://serveur:8080"), handler: server);
        (await api2.ResumeAsync(comfy)).Should().BeTrue();
        TokenRenewer.IsDue(api2, clock.UtcNow).Should().BeFalse();
        (await TokenRenewer.RenewIfDueAsync(api2, clock.UtcNow)).Should().BeTrue();
        api2.Token.Should().Be(comfy);
    }

    [Fact]
    public async Task Network_failures_back_off_from_30_s_to_5_min_while_the_token_is_valid_then_stop()
    {
        var (api, server, clock) = await LoggedInAsync();
        await using var renewer = new TokenRenewer(api, clock: clock);
        var expires = api.ExpiresUtc!.Value;
        clock.Set(expires - TimeSpan.FromHours(4));
        server.RefreshThrows = new HttpRequestException("réseau coupé");

        var waits = new List<int>();
        for (int i = 0; i < 6; i++) waits.Add((int)(await renewer.StepAsync())!.Value.TotalSeconds);

        waits.Should().Equal(30, 60, 120, 240, 300, 300);
        renewer.ConsecutiveFailures.Should().Be(6);
        renewer.LastMessage.Should().Contain("nouvel essai dans 300 s");
        api.IsSessionExpired.Should().BeFalse();

        // Jamais d'attente au-dela de la fin du jeton : le dernier essai tombe juste avant.
        clock.Set(expires - TimeSpan.FromSeconds(20));
        (await renewer.StepAsync()).Should().Be(TimeSpan.FromSeconds(20));
        // Jeton arrive a sa fin sans renouvellement : arret (l'appel refuse suivant expirera la session).
        clock.Set(expires + TimeSpan.FromSeconds(1));
        (await renewer.StepAsync()).Should().BeNull();
        renewer.LastMessage.Should().Contain("expiration");

        // Le reseau revient mais le jeton est mort : rien ne part.
        server.RefreshThrows = null;
        int sent = server.Log.Count;
        (await renewer.StepAsync()).Should().BeNull();
        server.Log.Count.Should().Be(sent);
    }

    [Fact]
    public async Task A_401_on_renewal_raises_SessionExpired_and_stops_the_renewer()
    {
        var (api, server, clock) = await LoggedInAsync();
        int expired = 0;
        api.SessionExpired += () => expired++;
        await using var renewer = new TokenRenewer(api, clock: clock);
        clock.Advance(TimeSpan.FromHours(9));
        server.RejectAll = true;

        (await renewer.StepAsync()).Should().BeNull();

        api.IsSessionExpired.Should().BeTrue();
        expired.Should().Be(1);
        renewer.LastMessage.Should().Contain("session expirée");
        (await renewer.StepAsync()).Should().BeNull();
        server.Count("/api/auth/refresh").Should().Be(1, "pas de nouvel essai une fois la session expiree");
    }

    [Fact]
    public async Task A_server_without_the_endpoint_stops_the_renewer_but_keeps_the_session()
    {
        var (api, server, clock) = await LoggedInAsync();
        await using var renewer = new TokenRenewer(api, clock: clock);
        clock.Advance(TimeSpan.FromHours(9));
        server.RefreshStatus = HttpStatusCode.MethodNotAllowed;

        (await renewer.StepAsync()).Should().BeNull();

        api.IsSessionExpired.Should().BeFalse("le jeton ira jusqu'a sa fin");
        renewer.LastMessage.Should().Contain("sans renouvellement");
        (await api.GetAsync<List<StationSummaryDto>>("/api/stations")).Should().ContainSingle();
    }

    [Fact]
    public async Task The_renewal_loop_restarts_after_a_reconnection()
    {
        var (api, server, clock) = await LoggedInAsync();
        var waits = new System.Collections.Concurrent.ConcurrentQueue<TimeSpan>();
        var gate = new SemaphoreSlim(0);
        // Attente pilotee : chaque attente est notee puis bloque jusqu'a ce que le test la libere.
        await using var renewer = new TokenRenewer(api, clock: clock, delay: async (t, ct) => { waits.Enqueue(t); await gate.WaitAsync(ct); });
        renewer.Start();
        await WaitAsync(() => waits.Count == 1);

        server.RejectAll = true;
        clock.Advance(TimeSpan.FromHours(9));
        gate.Release();
        await WaitAsync(() => api.IsSessionExpired);
        await Task.Delay(100);
        waits.Should().HaveCount(1, "session expiree : la boucle attend une reconnexion, sans rien planifier");

        server.RejectAll = false;
        await api.LoginAsync("julie", "secret");
        await WaitAsync(() => waits.Count == 2);
        waits.Last().Should().Be(TokenRenewer.MaxWait, "jeton neuf : on repasse voir plus tard");
        server.Count("/api/auth/refresh").Should().Be(1);
    }

    private static async Task WaitAsync(Func<bool> condition)
    {
        var sw = System.Diagnostics.Stopwatch.StartNew();
        while (!condition() && sw.Elapsed < TimeSpan.FromSeconds(5)) await Task.Delay(10);
        condition().Should().BeTrue();
    }
}
