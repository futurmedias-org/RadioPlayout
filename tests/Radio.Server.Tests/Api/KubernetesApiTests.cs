using System.Net;
using System.Net.Http.Json;
using System.Net.Sockets;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Exploitation en cluster (ADR-0042) sur une API reelle sans station tenue : sondes /healthz/live et /healthz/ready sans jeton ni contrat,
/// ready a 503 des le debut de l'arret, port des sondes qui ne sert rien d'autre, en-tetes X-Forwarded-* crus seulement des mandataires declares.
/// </summary>
public sealed class KubernetesApiTests : IAsyncDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly List<ApiServer> _servers = new();

    public KubernetesApiTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
    }

    private RadioDbContext Db() => new(_options);

    private async Task<ApiServer> StartAsync(ApiOptions options)
    {
        var api = await ApiServer.StartAsync(options, new ApiContext { Db = Db, VoiceTrackRoot = Path.GetTempPath(), ServerVersion = "test" });
        _servers.Add(api);
        return api;
    }

    private static int FreePort()
    {
        var l = new TcpListener(IPAddress.Loopback, 0);
        l.Start();
        int port = ((IPEndPoint)l.LocalEndpoint).Port;
        l.Stop();
        return port;
    }

    public async ValueTask DisposeAsync()
    {
        foreach (var s in _servers) await s.DisposeAsync();
        _database.Dispose();
    }

    [Fact]
    public async Task Probes_answer_without_token_nor_contract_and_ready_turns_503_when_stopping()
    {
        var api = await StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-sondes-assez-long"));
        using var http = new HttpClient { BaseAddress = api.BaseAddress };

        (await http.GetAsync("/healthz/live")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await http.GetAsync("/healthz/ready")).StatusCode.Should().Be(HttpStatusCode.OK);

        api.BeginStopping();
        var ready = await http.GetAsync("/healthz/ready");
        ready.StatusCode.Should().Be(HttpStatusCode.ServiceUnavailable);
        (await ready.Content.ReadAsStringAsync()).Should().Be("stopping");
        // La vivacite ne depend pas de l'arret : le kubelet ne tue pas un processus qui finit proprement.
        (await http.GetAsync("/healthz/live")).StatusCode.Should().Be(HttpStatusCode.OK);
    }

    [Fact]
    public async Task Probe_port_serves_only_the_probes()
    {
        // Un autre test en parallele peut prendre le port entre FreePort et le demarrage : on en essaie un autre.
        int probe = 0;
        ApiServer? started = null;
        for (int attempt = 0; started is null; attempt++)
        {
            probe = FreePort();
            try { started = await StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-sondes-assez-long", Http: "local", ProbePort: probe)); }
            catch (IOException) when (attempt < 5) { }
        }
        var api = started;
        using var http = new HttpClient { BaseAddress = new Uri($"http://127.0.0.1:{probe}") };

        (await http.GetAsync("/healthz/live")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await http.GetAsync("/healthz/ready")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await http.GetAsync("/api/version")).StatusCode.Should().Be(HttpStatusCode.NotFound);
        (await http.GetAsync("/api/health")).StatusCode.Should().Be(HttpStatusCode.NotFound);
        // L'API en clair reste servie sur son propre port.
        using var main = new HttpClient { BaseAddress = api.BaseAddress };
        (await main.GetAsync("/api/version")).StatusCode.Should().Be(HttpStatusCode.OK);
    }

    [Theory]
    [InlineData("127.0.0.1", "203.0.113.7")]
    [InlineData("127.0.0.0/8, 10.42.0.0/16", "203.0.113.7")]
    [InlineData(null, "127.0.0.1")]
    [InlineData("10.42.0.0/16", "127.0.0.1")]
    public async Task Audit_records_the_forwarded_client_address_only_behind_a_declared_proxy(string? trusted, string expectedRemote)
    {
        var api = await StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-sondes-assez-long", TrustedProxies: trusted));
        using var http = new HttpClient { BaseAddress = api.BaseAddress };
        using var req = new HttpRequestMessage(HttpMethod.Post, "/api/auth/login") { Content = JsonContent.Create(new { username = "personne", password = "faux" }) };
        req.Headers.Add("X-Radio-Contract", ContractVersion.Full);
        req.Headers.Add("X-Forwarded-For", "203.0.113.7");
        req.Headers.Add("X-Forwarded-Proto", "https");

        (await http.SendAsync(req)).StatusCode.Should().Be(HttpStatusCode.Unauthorized);

        using var db = Db();
        var row = await db.Audit.AsNoTracking().SingleAsync(a => a.Action == "login");
        row.RemoteAddress.Should().Be(expectedRemote);
    }

    [Theory]
    [InlineData("pas-une-adresse")]
    [InlineData("10.0.0.0/33")]
    [InlineData("10.0.0.0/x")]
    public void An_unreadable_trusted_proxy_entry_stops_the_start(string trusted)
    {
        var act = () => ApiServer.ForwardedHeaders(trusted);
        act.Should().Throw<ArgumentException>().WithMessage("*RADIO_TRUSTED_PROXIES*");
    }
}
