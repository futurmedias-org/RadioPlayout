using System.Collections.Concurrent;
using System.Diagnostics;
using System.Net;
using System.Net.WebSockets;
using System.Text;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// De bout en bout (ADR-0016, complement du 2026-09-26) : API reelle avec des jetons de 4 s devant une station reelle, le vrai ApiClient,
/// le TokenRenewer, la liaison de station (heartbeat toutes les 250 ms, WebSocket). Tant que le renouvellement marche, les appels passent
/// bien au-dela de la duree de vie du premier jeton, et un WebSocket rouvert apres renouvellement est accepte avec le jeton neuf. Quand le
/// serveur ne sait plus renouveler (endpoint absent, comme un serveur 1.2), le jeton expire, le poste constate la fin de session et
/// s'arrete proprement : quelques requetes refusees au plus, puis plus rien (production : 714 requetes refusees en 10 minutes).
/// </summary>
public sealed class TokenRenewalEndToEndTests : IAsyncLifetime
{
    private static readonly TimeSpan Lifetime = TimeSpan.FromSeconds(4);
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-token-e2e-" + Guid.NewGuid().ToString("N"));
    private int _stationId;
    private AudioEngine? _audio;
    private DurableWriter? _writer;
    private StationPlayoutService? _service;
    private ApiServer? _api;

    /// <summary>Compte chaque reponse vue par le poste ; peut simuler un serveur sans renouvellement (404 sur /api/auth/refresh, sans l'envoyer).</summary>
    private sealed class CountingHandler : DelegatingHandler
    {
        public readonly ConcurrentQueue<(DateTime AtUtc, string Request, HttpStatusCode Status)> Log = new();
        public volatile bool RefreshMissing;

        public CountingHandler() : base(new HttpClientHandler()) { }

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            string what = request.Method + " " + request.RequestUri!.AbsolutePath;
            HttpResponseMessage response = RefreshMissing && request.RequestUri.AbsolutePath == "/api/auth/refresh"
                ? new HttpResponseMessage(HttpStatusCode.NotFound) { Content = new StringContent("", Encoding.UTF8, "text/plain") }
                : await base.SendAsync(request, ct);
            Log.Enqueue((DateTime.UtcNow, what, response.StatusCode));
            return response;
        }

        public List<(DateTime AtUtc, string Request, HttpStatusCode Status)> Since(DateTime utc) => Log.Where(l => l.AtUtc >= utc).ToList();
    }

    public TokenRenewalEndToEndTests()
    {
        _options = _database.Options;
    }

    private RadioDbContext Db() => new(_options);

    public async Task InitializeAsync()
    {
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            _stationId = st.Id;
        }
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        if (_ffmpeg is null) return;
        Directory.CreateDirectory(_dir);
        var fmt = new AudioFormat(48000, 2);
        _audio = new AudioEngine(fmt, new NullAudioBackend(), new FfmpegDecoderFactory(_ffmpeg), new AudioEngineOptions(PlayerRingSeconds: 1));
        var bus = _audio.CreateBus("ON AIR");
        _audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, fmt, 20));
        _writer = new DurableWriter(Db);
        _service = new StationPlayoutService(_stationId, "RADIO", Db, _audio, bus, new AirLockService(Db), _writer, options: new StationPlayoutOptions(Automation: new AutomationOptions(CheckFilesExist: false)));
        await _service.StartAsync();
        _service.Engine.Stop();
        var runtime = new StationRuntime { Service = _service, ActionHost = new ServerActionHost(_service, Db) };
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-bout-en-bout-assez-long", TokenLifetime: Lifetime, WsPeriod: TimeSpan.FromMilliseconds(200)),
            new ApiContext { Db = Db, Runtime = runtime, VoiceTrackRoot = Path.Combine(_dir, "vt"), ServerVersion = "test" });
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        if (_service is not null) await _service.DisposeAsync();
        if (_writer is not null) await _writer.DisposeAsync();
        _audio?.Dispose();
        _database.Dispose();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private static async Task WaitUntilAsync(Func<bool> condition, TimeSpan timeout)
    {
        var sw = Stopwatch.StartNew();
        while (!condition() && sw.Elapsed < timeout) await Task.Delay(50);
    }

    [SkippableFact]
    public async Task Renewal_keeps_the_station_link_alive_then_a_server_without_renewal_ends_the_session_cleanly()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var http = new CountingHandler();
        using var api = new ApiClient(_api!.BaseAddress, handler: http);
        await api.LoginAsync("julie", "motdepasse2", "studio-e2e");
        string firstToken = api.Token!;
        int expiredEvents = 0;
        api.SessionExpired += () => Interlocked.Increment(ref expiredEvents);

        await using var renewer = new TokenRenewer(api);
        renewer.Start();
        await using var link = new HttpStationLink(api, "RADIO");
        var dir = Path.Combine(_dir, "poste");
        await using var session = new ClientSession(link, new ClientSessionOptions("studio-e2e", "Studio E2E", _stationId, Path.Combine(dir, "cache"), Path.Combine(dir, "asrun.jsonl"), HeartbeatInterval: TimeSpan.FromMilliseconds(250)));
        await session.StartAsync();
        link.StartWebSocket();
        await WaitUntilAsync(() => link.IsWebSocketConnected, TimeSpan.FromSeconds(10));
        link.IsWebSocketConnected.Should().BeTrue();

        // ---- 1. Renouvellement glissant : 10 s = deux fois et demie la duree de vie du premier jeton.
        var start = DateTime.UtcNow;
        await Task.Delay(TimeSpan.FromSeconds(10));
        var phase1 = http.Since(start);
        renewer.Renewals.Should().BeGreaterThanOrEqualTo(3, renewer.LastMessage);
        phase1.Should().NotContain(l => l.Status == HttpStatusCode.Unauthorized, "le jeton est renouvele avant sa fin : aucun appel refuse");
        phase1.Count(l => l.Request.EndsWith("/heartbeat") && l.Status == HttpStatusCode.OK).Should().BeGreaterThan(20, "le heartbeat a continue");
        phase1.Count(l => l.Request == "POST /api/auth/refresh" && l.Status == HttpStatusCode.OK).Should().Be(renewer.Renewals);
        session.Link.Should().Be(LinkState.Connected);
        api.IsSessionExpired.Should().BeFalse();
        api.Token.Should().NotBe(firstToken);

        // Le premier jeton est bien mort : sans renouvellement, tout serait refuse depuis longtemps.
        using (var raw = new HttpClient { BaseAddress = _api.BaseAddress })
        {
            raw.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
            raw.DefaultRequestHeaders.Authorization = new System.Net.Http.Headers.AuthenticationHeaderValue("Bearer", firstToken);
            (await raw.GetAsync("/api/stations")).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        }
        // Un WebSocket rouvert maintenant prend le jeton neuf (celui de l'adresse) et il est accepte ; l'ancien serait refuse.
        link.Api.WebSocketUri("RADIO").Query.Should().Contain(Uri.EscapeDataString(api.Token!)).And.NotContain(Uri.EscapeDataString(firstToken));
        using (var socket = link.CreateSocket())
        {
            await socket.ConnectAsync(api.WebSocketUri("RADIO"), CancellationToken.None);
            socket.State.Should().Be(WebSocketState.Open);
            socket.Abort();
        }
        using (var stale = link.CreateSocket())
        {
            var staleUri = new UriBuilder(api.WebSocketUri("RADIO")) { Query = $"access_token={Uri.EscapeDataString(firstToken)}&contract={ContractVersion.Full}" }.Uri;
            var refused = () => stale.ConnectAsync(staleUri, CancellationToken.None);
            await refused.Should().ThrowAsync<WebSocketException>();
            stale.HttpStatusCode.Should().Be(HttpStatusCode.Unauthorized);
        }

        // ---- 2. Serveur sans renouvellement (endpoint absent) : le jeton courant va a sa fin, puis le poste s'arrete.
        http.RefreshMissing = true;
        var stop = DateTime.UtcNow;
        await WaitUntilAsync(() => api.IsSessionExpired, Lifetime * 3);
        api.IsSessionExpired.Should().BeTrue("le premier appel refuse, suivi d'un renouvellement impossible, expire la session");
        await WaitUntilAsync(() => session.IsServerLinkSuspended && !link.IsWebSocketConnected, TimeSpan.FromSeconds(5));
        session.IsServerLinkSuspended.Should().BeTrue("le heartbeat s'arrete de lui-meme sur un 401 de session expiree");
        link.IsWebSocketConnected.Should().BeFalse("le socket est ferme et ne se rouvre plus");
        var settled = DateTime.UtcNow;
        await Task.Delay(TimeSpan.FromSeconds(3));

        var phase2 = http.Since(stop);
        var refusedCount = phase2.Count(l => l.Status is HttpStatusCode.Unauthorized or HttpStatusCode.NotFound);
        refusedCount.Should().BeLessThanOrEqualTo(3, string.Join(" | ", phase2.Where(l => (int)l.Status >= 400).Select(l => $"{l.Request} {(int)l.Status}")));
        http.Since(settled).Should().BeEmpty("plus aucune requete ne part une fois la session expiree");
        expiredEvents.Should().Be(1);
        renewer.LastMessage.Should().NotBeNull();

        // Un appel de l'interface apres coup echoue sur place, sans partir.
        int before = http.Log.Count;
        var late = () => link.GetStateAsync();
        (await late.Should().ThrowAsync<ApiException>()).Which.IsSessionExpired.Should().BeTrue();
        http.Log.Count.Should().Be(before);
    }
}
