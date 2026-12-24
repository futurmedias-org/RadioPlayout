using System.Net;
using System.Net.Http.Json;
using System.Net.WebSockets;
using System.Security.Cryptography.X509Certificates;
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
/// API reelle en HTTPS auto-signe (ADR-0039) devant une station reelle : /api/health annonce le port et l'empreinte du certificat servi, le
/// WebSocket se connecte en wss://, le flux /updates/ repond en https ; RADIO_API_HTTP=off ne lie pas le HTTP, local le lie sur 127.0.0.1.
/// Bout en bout : le vrai ApiClient du poste avec la politique TOFU se connecte (login, appel authentifie, WebSocket) et un second poste avec une
/// empreinte epinglee fausse est refuse avec le message ecrit pour l'operateur.
/// </summary>
public sealed class TlsApiServerTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-tls-api-" + Guid.NewGuid().ToString("N"));
    private int _stationId;
    private AudioEngine? _audio;
    private DurableWriter? _writer;
    private StationPlayoutService? _service;
    private ApiServer? _api;

    public TlsApiServerTests()
    {
        _options = _database.Options;
    }

    private RadioDbContext Db() => new(_options);
    private string TlsDir => Path.Combine(_root, "tls");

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
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        Directory.CreateDirectory(Path.Combine(_root, "updates"));
        await File.WriteAllTextAsync(Path.Combine(_root, "updates", "releases.win.json"), """{"Assets":[{"PackageId":"RadioPlayoutClient","Version":"0.2.7","Type":"Full","FileName":"RadioPlayoutClient-0.2.7-full.nupkg"}]}""");

        if (_ffmpeg is not null)
        {
            var fmt = new AudioFormat(48000, 2);
            _audio = new AudioEngine(fmt, new NullAudioBackend(), new FfmpegDecoderFactory(_ffmpeg), new AudioEngineOptions(PlayerRingSeconds: 1));
            var bus = _audio.CreateBus("ON AIR");
            _audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, fmt, 20));
            _writer = new DurableWriter(Db);
            _service = new StationPlayoutService(_stationId, "RADIO", Db, _audio, bus, new AirLockService(Db), _writer, options: new StationPlayoutOptions(Automation: new AutomationOptions(CheckFilesExist: false)));
            await _service.StartAsync();
            _service.Engine.Stop();
            var runtime = new StationRuntime { Service = _service, ActionHost = new ServerActionHost(_service, Db) };
            // HTTP en clair sur la boucle locale et HTTPS auto-signe, tous deux sur un port libre.
            _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", WsPeriod: TimeSpan.FromMilliseconds(100), Tls: "auto", TlsPort: 0, TlsDirectory: TlsDir, Http: "public"),
                new ApiContext { Db = Db, Runtime = runtime, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test", UpdatesRoot = Path.Combine(_root, "updates") });
        }
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        if (_service is not null) await _service.DisposeAsync();
        if (_writer is not null) await _writer.DisposeAsync();
        _audio?.Dispose();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private string FileFingerprint()
    {
        using var cert = X509Certificate2.CreateFromPem(File.ReadAllText(ServerCertificates.CertificatePath(TlsDir)));
        return ServerCertificates.Fingerprint(cert);
    }

    /// <summary>Client HTTP qui n'accepte que le certificat du fichier server.crt (validation personnalisee, comme le ferait un outil de supervision).</summary>
    private HttpClient PinnedHttp(string expected)
    {
        var handler = new HttpClientHandler { ServerCertificateCustomValidationCallback = (_, cert, _, _) => cert is not null && ServerCertificates.Fingerprint(cert) == expected };
        return new HttpClient(handler) { BaseAddress = _api!.HttpsAddress };
    }

    [SkippableFact]
    public async Task Https_listener_serves_health_with_the_file_fingerprint_the_websocket_in_wss_and_the_update_feed()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        _api!.HttpsAddress.Should().NotBeNull();
        _api.HttpsAddress!.Scheme.Should().Be("https");
        _api.BaseAddress.Scheme.Should().Be("http", "le HTTP en clair reste public pendant la transition");
        string expected = FileFingerprint();
        _api.TlsFingerprint.Should().Be(expected, "l'empreinte du journal est celle du fichier");

        using var http = PinnedHttp(expected);
        var health = await http.GetFromJsonAsync<ServerHealthDto>("/api/health", ApiClient.Json);
        health!.Tls.Should().NotBeNull();
        health.Tls!.FingerprintSha256.Should().Be(expected);
        health.Tls.Port.Should().Be(_api.HttpsAddress.Port);
        health.Tls.SelfSigned.Should().BeTrue();
        health.Station.Should().Be("RADIO");

        // Le meme bloc est annonce en clair : c'est ce que lit un poste encore en http avant de basculer.
        using var plain = new HttpClient { BaseAddress = _api.BaseAddress };
        var announced = await plain.GetFromJsonAsync<ServerHealthDto>("/api/health", ApiClient.Json);
        announced!.Tls.Should().BeEquivalentTo(health.Tls);

        // Flux de mise a jour en https, sans jeton ni contrat.
        var feed = await http.GetAsync("/updates/releases.win.json");
        feed.StatusCode.Should().Be(HttpStatusCode.OK);
        (await feed.Content.ReadAsStringAsync()).Should().Contain("0.2.7");

        // WebSocket en wss:// avec le meme rappel de validation.
        http.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        var login = await http.PostAsJsonAsync("/api/auth/login", new LoginRequest("julie", "motdepasse2", "tls"), ApiClient.Json);
        login.StatusCode.Should().Be(HttpStatusCode.OK);
        string token = (await login.Content.ReadFromJsonAsync<LoginResponse>(ApiClient.Json))!.Token;
        using var socket = new ClientWebSocket();
        socket.Options.RemoteCertificateValidationCallback = (_, cert, _, _) => cert is not null && ServerCertificates.Fingerprint(cert) == expected;
        var wss = new UriBuilder(_api.HttpsAddress) { Scheme = "wss", Path = "/ws/stations/RADIO", Query = $"access_token={token}&contract={ContractVersion.Full}" }.Uri;
        await socket.ConnectAsync(wss, CancellationToken.None);
        socket.State.Should().Be(WebSocketState.Open);
        var buffer = new byte[64 * 1024];
        var result = await socket.ReceiveAsync(buffer, new CancellationTokenSource(TimeSpan.FromSeconds(10)).Token);
        System.Text.Encoding.UTF8.GetString(buffer, 0, result.Count).Should().Contain("\"type\":\"state\"");
    }

    [SkippableFact]
    public async Task Real_api_client_with_tofu_policy_connects_over_https_and_a_wrong_pin_is_refused_with_the_operator_message()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var address = _api!.HttpsAddress!;
        string expected = FileFingerprint();

        // Premier poste : aucune empreinte connue, le premier contact l'enregistre ; login, appel authentifie, WebSocket.
        var config = new ClientConfig { StoragePath = Path.Combine(_root, "poste-1", "client.json") };
        var notices = new List<string>();
        var policy = new ServerCertificatePolicy(config);
        policy.Notice += notices.Add;
        using (var client = new ApiClient(address, certificates: policy))
        {
            client.IsEncrypted.Should().BeTrue();
            var login = await client.LoginAsync("julie", "motdepasse2", "poste-1");
            login.User.Username.Should().Be("julie");
            var state = await client.GetAsync<StationStateDto>("/api/stations/RADIO/state");
            state.StationCode.Should().Be("RADIO");
            config.TrustedServers.Should().ContainSingle(t => t.Host == address.Host && t.Port == address.Port && t.FingerprintSha256 == expected);
            notices.Should().ContainSingle(n => n.StartsWith("Nouveau serveur : empreinte " + expected));
            File.Exists(config.StoragePath).Should().BeTrue("l'empreinte est ecrite dans client.json des le premier contact");
            ClientConfig.Load(config.StoragePath).TrustedServers.Should().ContainSingle(t => t.FingerprintSha256 == expected);

            await using var link = new HttpStationLink(client, "RADIO");
            client.WebSocketUri("RADIO").Scheme.Should().Be("wss");
            var first = new TaskCompletionSource<StationStateDto>();
            link.StateReceived += s => first.TrySetResult(s);
            link.StartWebSocket();
            (await first.Task.WaitAsync(TimeSpan.FromSeconds(10))).StationCode.Should().Be("RADIO");
            link.IsWebSocketConnected.Should().BeTrue();
        }

        // Second poste : une empreinte epinglee qui n'est pas celle du serveur -> refus avec le message exact, rien n'est reecrit.
        var stale = new ClientConfig { StoragePath = Path.Combine(_root, "poste-2", "client.json") };
        string wrong = string.Join(':', Enumerable.Repeat("00", 32));
        stale.Trust(address.Host, address.Port, wrong, DateTime.UtcNow);
        var stalePolicy = new ServerCertificatePolicy(stale);
        using var refused = new ApiClient(address, certificates: stalePolicy);
        var act = () => refused.VersionAsync();
        (await act.Should().ThrowAsync<CertificateRejectedException>()).WithMessage($"Le certificat du serveur a changé (empreinte SHA-256 reçue {expected}, attendue {wrong}). Si le serveur a été réinstallé ou son certificat renouvelé, oubliez l'empreinte dans Paramètres › Serveur.");
        stale.TrustedServers.Single().FingerprintSha256.Should().Be(wrong, "un refus n'ecrase jamais l'empreinte");
        stalePolicy.LastRefusal(address.Host, address.Port).Should().StartWith("Le certificat du serveur a changé");

        // « Oublier l'empreinte » debloque le poste : premier contact a nouveau.
        stale.ForgetTrustedServer(address.Host, address.Port).Should().BeTrue();
        using var again = new ApiClient(address, certificates: stalePolicy);
        (await again.VersionAsync()).Contract.Should().Be(ContractVersion.Full);
        stale.TrustedServers.Single().FingerprintSha256.Should().Be(expected);
    }

    [Fact]
    public async Task Http_off_binds_only_https_and_local_binds_the_loopback_whatever_the_bind_address()
    {
        // Mode « donnees seules » (aucune station tenue) : suffisant pour les ecouteurs. 127.0.0.2 est une adresse de boucle locale distincte de 127.0.0.1.
        string dir = Path.Combine(_root, "tls-listeners");
        await using (var off = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", Tls: "auto", TlsPort: 0, TlsDirectory: dir, Http: "off"),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test" }))
        {
            off.BaseAddress.Scheme.Should().Be("https", "aucun ecouteur HTTP");
            off.HttpsAddress.Should().Be(off.BaseAddress);
            using var plainAttempt = new HttpClient { Timeout = TimeSpan.FromSeconds(5) };
            var act = () => plainAttempt.GetAsync(new UriBuilder(off.HttpsAddress!) { Scheme = "http", Path = "/api/health" }.Uri);
            await act.Should().ThrowAsync<HttpRequestException>("le port https ne parle pas HTTP en clair");
        }
        await using (var local = await ApiServer.StartAsync(new ApiOptions("127.0.0.2", 0, "secret-de-test-suffisamment-long", Tls: "auto", TlsPort: 0, TlsDirectory: dir, Http: "local"),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test" }))
        {
            local.BaseAddress.Host.Should().Be("127.0.0.1", "local = boucle locale, pas l'adresse de liaison");
            local.HttpsAddress!.Host.Should().Be("127.0.0.2", "le HTTPS reste sur l'adresse de liaison");
            using var plain = new HttpClient { BaseAddress = local.BaseAddress };
            var health = await plain.GetFromJsonAsync<ServerHealthDto>("/api/health", ApiClient.Json);
            health!.Tls!.Port.Should().Be(local.HttpsAddress.Port);
        }
        var nothing = () => ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", Tls: "off", Http: "off"), new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test" });
        await nothing.Should().ThrowAsync<InvalidOperationException>().WithMessage("*rien a ecouter*");
        var unknown = () => ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", Http: "partout"), new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test" });
        await unknown.Should().ThrowAsync<ArgumentException>().WithMessage("*RADIO_API_HTTP*");
    }
}
