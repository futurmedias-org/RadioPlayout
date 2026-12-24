using System.IO;
using System.Net.Http;
using System.Net;
using System.Net.Security;
using System.Security.Cryptography.X509Certificates;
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
/// Ecran de connexion sur un serveur simule (handler HTTP bouchon) : connexion, roles, station memorisee, contrat refuse, reprise de session,
/// bascule http → https (ADR-0039 : sante annoncant TLS, empreinte concordante ou non, port https injoignable).
/// </summary>
public class ConnectViewModelTests
{
    private sealed class FakeServer : HttpMessageHandler
    {
        public string ExpectedPassword = "secret";
        public string ServerContract = ContractVersion.Full;
        public List<string> Requests { get; } = new();
        public List<string> Urls { get; } = new();
        public string? LastContractHeader;
        /// <summary>Bloc tls annonce par /api/health ; null = serveur sans TLS (ou ancien).</summary>
        public HealthTlsDto? Tls;
        /// <summary>Certificat « presente » par la couche TLS simulee sur les requetes https, soumis a la politique du poste comme le ferait SslStream.</summary>
        public X509Certificate2? Certificate;
        public ServerCertificatePolicy? Policy;
        public bool HttpsReachable = true;

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            Requests.Add(request.Method + " " + request.RequestUri!.AbsolutePath);
            Urls.Add(request.RequestUri.GetLeftPart(UriPartial.Authority));
            if (request.RequestUri.Scheme == Uri.UriSchemeHttps)
            {
                if (!HttpsReachable) throw new HttpRequestException($"Connexion refusée par {request.RequestUri.Authority}");
                if (Policy is not null && Certificate is not null && !Policy.Validate(request.RequestUri.Host, request.RequestUri.Port, Certificate, null, SslPolicyErrors.RemoteCertificateChainErrors))
                    throw new CertificateRejectedException(Policy.LastRefusal(request.RequestUri.Host, request.RequestUri.Port)!);
            }
            string path = request.RequestUri.AbsolutePath;
            if (path == "/api/health") return Json(HttpStatusCode.OK, new ServerHealthDto("Ok", 120, "RADIO1", "OnAir", Tls));
            LastContractHeader = request.Headers.TryGetValues("X-Radio-Contract", out var v) ? v.First() : null;
            if (LastContractHeader is null) return Json(HttpStatusCode.BadRequest, new ApiErrorDto("En-tete X-Radio-Contract manquant"));
            if (LastContractHeader.Split('.')[0] != ServerContract.Split('.')[0]) return Json(HttpStatusCode.UpgradeRequired, new ApiErrorDto("Version de contrat incompatible", null, ServerContract));
            var stations = new[] { new StationSummaryDto(1, "RADIO1", "Ma Radio", "Europe/Paris", true, 1200), new StationSummaryDto(2, "RADIO2", "Radio 2", "Europe/Paris", true, 800) };
            if (path == "/api/version") return Json(HttpStatusCode.OK, new ServerInfoDto("1.0-test", ServerContract, DateTime.UtcNow, new[] { "RADIO1", "RADIO2" }));
            if (path == "/api/auth/login")
            {
                var body = JsonSerializer.Deserialize<LoginRequest>(await request.Content!.ReadAsStringAsync(ct), ApiClient.Json)!;
                if (body.Password != ExpectedPassword) return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("Identifiants invalides"));
                var user = new UserDto(1, body.Username, "Julie", UserRole.Host, true, new[] { "RADIO1", "RADIO2" }, null);
                return Json(HttpStatusCode.OK, new LoginResponse("jeton-" + body.Username, DateTime.UtcNow.AddHours(12), user, stations, ServerContract, "1.0-test"));
            }
            if (path == "/api/auth/me")
            {
                string? auth = request.Headers.Authorization?.Parameter;
                if (auth != "jeton-julie") return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("Session expiree"));
                return Json(HttpStatusCode.OK, new { user = new UserDto(1, "julie", "Julie", UserRole.Host, true, new[] { "RADIO1" }, null), stations = stations.Take(1) });
            }
            return Json(HttpStatusCode.NotFound, new ApiErrorDto("Inconnu"));
        }

        private static HttpResponseMessage Json(HttpStatusCode code, object body)
            => new(code) { Content = new StringContent(JsonSerializer.Serialize(body, ApiClient.Json), Encoding.UTF8, "application/json") };
    }

    /// <param name="tls">Serveur qui annonce TLS sur 8443 avec un certificat auto-signe, et poste dote de la politique TOFU (les deux partagent la meme instance).</param>
    private static (ConnectViewModel vm, FakeServer server, ClientConfig config) Create(ClientConfig? config = null, bool tls = false)
    {
        var server = new FakeServer();
        config ??= new ClientConfig();
        config.StoragePath ??= Path.Combine(Path.GetTempPath(), "radio-connect-tests", Guid.NewGuid().ToString("N"), "client.json");
        ServerCertificatePolicy? policy = null;
        if (tls)
        {
            policy = new ServerCertificatePolicy(config, () => { });
            server.Policy = policy;
            server.Certificate = TestCertificates.Create("serveur");
            server.Tls = new HealthTlsDto(8443, ServerCertificatePolicy.Fingerprint(server.Certificate), true);
        }
        var vm = new ConnectViewModel(config, u => new ApiClient(u, handler: server, certificates: policy), policy);
        return (vm, server, config);
    }

    // ------------------------------------------------------------------ bascule http -> https (ADR-0039)

    [Fact]
    public async Task Http_address_switches_to_https_when_health_announces_tls_and_the_presented_fingerprint_matches()
    {
        var (vm, server, config) = Create(tls: true);
        vm.ServerUrl = "http://serveur:8080"; vm.Username = "julie"; vm.Password = "secret";
        vm.IsEncrypted.Should().BeFalse();
        vm.TransportLabel.Should().Be("Non chiffré");

        await vm.LoginCommand.ExecuteAsync(null);

        vm.HasError.Should().BeFalse(vm.Status);
        vm.IsAuthenticated.Should().BeTrue();
        config.ServerUrl.Should().Be("https://serveur:8443", "l'adresse enregistree suit la bascule");
        vm.ServerUrl.Should().Be("https://serveur:8443");
        vm.IsEncrypted.Should().BeTrue();
        vm.TransportLabel.Should().Be("Chiffré");
        vm.TransportNotice.Should().Be("Connexion chiffrée activée (https://serveur:8443)");
        vm.HasTransportWarning.Should().BeFalse();
        vm.CertificateNotice.Should().StartWith("Nouveau serveur : empreinte " + server.Tls!.FingerprintSha256);
        config.TrustedServers.Should().ContainSingle(t => t.Host == "serveur" && t.Port == 8443 && t.FingerprintSha256 == server.Tls.FingerprintSha256);
        config.EffectiveUpdateUrl.Should().Be("https://serveur:8443/updates/", "le flux de mise a jour derive suit");
        server.Urls.Should().Contain("http://serveur:8080").And.Contain("https://serveur:8443");
        server.Urls.Last().Should().Be("https://serveur:8443", "la connexion se fait sur la nouvelle adresse");
        vm.TransportDetail.Should().StartWith("https : certificat du serveur enregistré le ");

        // La session suivante part directement en https : plus de bascule, le certificat epingle est accepte tel quel.
        var (again, server2, _) = Create(config, tls: true);
        server2.Certificate = server.Certificate;
        again.ServerUrl.Should().Be("https://serveur:8443");
        again.Username = "julie"; again.Password = "secret";
        await again.LoginCommand.ExecuteAsync(null);
        again.HasError.Should().BeFalse(again.Status);
        server2.Urls.Should().OnlyContain(u => u == "https://serveur:8443");
        again.TransportNotice.Should().BeEmpty();
    }

    [Fact]
    public async Task Announced_fingerprint_that_does_not_match_the_presented_certificate_refuses_the_switch()
    {
        var (vm, server, config) = Create(tls: true);
        using var other = TestCertificates.Create("intrus");
        server.Tls = server.Tls! with { FingerprintSha256 = ServerCertificatePolicy.Fingerprint(other) };
        vm.ServerUrl = "http://serveur:8080"; vm.Username = "julie"; vm.Password = "secret";

        await vm.LoginCommand.ExecuteAsync(null);

        vm.IsAuthenticated.Should().BeFalse();
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("n'est pas celui que le serveur annonce").And.Contain("connexion refusée");
        config.ServerUrl.Should().Be("", "rien n'est enregistre");
        vm.ServerUrl.Should().Be("http://serveur:8080");
        config.TrustedServers.Should().BeEmpty("rien n'est epingle sur un refus");
        vm.TransportNotice.Should().BeEmpty();
    }

    [Fact]
    public async Task Unreachable_https_port_keeps_http_and_says_so()
    {
        var (vm, server, config) = Create(tls: true);
        server.HttpsReachable = false;
        vm.ServerUrl = "http://serveur:8080"; vm.Username = "julie"; vm.Password = "secret";

        await vm.LoginCommand.ExecuteAsync(null);

        vm.HasError.Should().BeFalse(vm.Status);
        vm.IsAuthenticated.Should().BeTrue("la connexion en clair aboutit");
        config.ServerUrl.Should().Be("http://serveur:8080");
        vm.IsEncrypted.Should().BeFalse();
        vm.TransportLabel.Should().Be("Non chiffré");
        vm.TransportNotice.Should().Be("Connexion NON chiffrée : le serveur annonce TLS sur le port 8443 mais il est injoignable (pare-feu ?)");
        vm.HasTransportWarning.Should().BeTrue();
        config.TrustedServers.Should().BeEmpty();
        server.Urls.Last().Should().Be("http://serveur:8080");
    }

    [Fact]
    public async Task Changed_certificate_on_a_pinned_https_server_is_refused_with_the_operator_message()
    {
        var config = new ClientConfig { ServerUrl = "https://serveur:8443" };
        string stale = string.Join(':', Enumerable.Repeat("11", 32));
        config.Trust("serveur", 8443, stale, DateTime.UtcNow);
        var (vm, server, _) = Create(config, tls: true);
        vm.Username = "julie"; vm.Password = "secret";

        await vm.LoginCommand.ExecuteAsync(null);

        vm.IsAuthenticated.Should().BeFalse();
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Be($"Le certificat du serveur a changé (empreinte SHA-256 reçue {server.Tls!.FingerprintSha256}, attendue {stale}). Si le serveur a été réinstallé ou son certificat renouvelé, oubliez l'empreinte dans Paramètres › Serveur.");
        config.TrustedServers.Single().FingerprintSha256.Should().Be(stale);
    }

    [Fact]
    public async Task Station_link_socket_is_wss_with_the_certificate_callback_in_https_and_plain_ws_in_http()
    {
        var config = new ClientConfig();
        var policy = new ServerCertificatePolicy(config, () => { });
        using var secure = new ApiClient(new Uri("https://serveur:8443"), handler: new FakeServer(), certificates: policy);
        secure.IsEncrypted.Should().BeTrue();
        var uri = secure.WebSocketUri("RADIO1");
        uri.Scheme.Should().Be("wss");
        uri.Host.Should().Be("serveur");
        uri.Port.Should().Be(8443);
        await using (var link = new HttpStationLink(secure, "RADIO1"))
        {
            using var socket = link.CreateSocket();
            socket.Options.RemoteCertificateValidationCallback.Should().NotBeNull("la politique TOFU s'applique au WebSocket");
        }

        using var plain = new ApiClient(new Uri("http://serveur:8080"), handler: new FakeServer());
        plain.IsEncrypted.Should().BeFalse();
        plain.WebSocketUri("RADIO1").Scheme.Should().Be("ws");
        await using (var link = new HttpStationLink(plain, "RADIO1"))
        {
            using var socket = link.CreateSocket();
            socket.Options.RemoteCertificateValidationCallback.Should().BeNull();
        }
    }

    [Fact]
    public async Task Login_lists_allowed_stations_and_remembers_server_user_and_token_but_never_the_password()
    {
        string path = Path.Combine(Path.GetTempPath(), "radio-connect-tests", Guid.NewGuid().ToString("N"), "client.json");
        var config = new ClientConfig();
        var (vm, server, _) = Create(config);
        vm.LoginCommand.CanExecute(null).Should().BeFalse("rien de saisi");
        vm.ServerUrl = "http://serveur:8080";
        vm.Username = "julie";
        vm.Password = "secret";
        vm.LoginCommand.CanExecute(null).Should().BeTrue();

        await vm.LoginCommand.ExecuteAsync(null);

        vm.HasError.Should().BeFalse(vm.Status);
        vm.IsAuthenticated.Should().BeTrue();
        vm.Stations.Select(s => s.Code).Should().Equal(new[] { "RADIO1", "RADIO2" });
        vm.SelectedStation!.Code.Should().Be("RADIO1");
        vm.UserLabel.Should().Contain("Julie").And.NotContain("animateur");
        vm.ServerInfo.Should().Contain("1.0-test");
        vm.Password.Should().BeEmpty("le mot de passe est oublie des la reponse");
        config.SessionToken.Should().Be("jeton-julie");
        config.LastUser.Should().Be("julie");
        config.ServerUrl.Should().Be("http://serveur:8080");
        config.Save(path);
        File.ReadAllText(path).Should().NotContain("secret").And.NotContain("jeton-julie", "le jeton ne s'écrit plus jamais en clair (contrat 1.23 : « Rester connecté » le garde protégé)");
        server.LastContractHeader.Should().Be(ContractVersion.Full);
    }

    [Fact]
    public async Task Wrong_password_is_reported_in_french_and_keeps_the_form()
    {
        var (vm, _, _) = Create();
        vm.ServerUrl = "http://serveur:8080"; vm.Username = "julie"; vm.Password = "faux";
        await vm.LoginCommand.ExecuteAsync(null);
        vm.IsAuthenticated.Should().BeFalse();
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("Identifiants invalides");
    }

    [Fact]
    public async Task Contract_mismatch_tells_the_operator_to_update_the_client()
    {
        var (vm, server, _) = Create();
        server.ServerContract = (ContractVersion.Major + 1) + ".0";
        vm.ServerUrl = "http://serveur:8080"; vm.Username = "julie"; vm.Password = "secret";
        await vm.LoginCommand.ExecuteAsync(null);
        vm.IsAuthenticated.Should().BeFalse();
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("pas compatible").And.Contain("Mettez à jour");
    }

    [Fact]
    public async Task Connect_picks_the_remembered_station_and_refuses_studio_local_to_observers_only()
    {
        var config = new ClientConfig { LastStation = "RADIO2", AirMode = "StudioLocal" };
        var (vm, _, _) = Create(config);
        vm.ServerUrl = "http://serveur:8080"; vm.Username = "julie"; vm.Password = "secret";
        await vm.LoginCommand.ExecuteAsync(null);
        vm.SelectedStation!.Code.Should().Be("RADIO2", "la derniere antenne est proposee par defaut");
        vm.StudioLocal.Should().BeTrue();

        ConnectionResult? result = null;
        vm.Connected += r => result = r;
        vm.ConnectCommand.CanExecute(null).Should().BeTrue();
        vm.ConnectCommand.Execute(null);
        result.Should().NotBeNull();
        result!.Station.Code.Should().Be("RADIO2");
        result.StudioLocal.Should().BeTrue("julie est animatrice");
        config.LastStation.Should().Be("RADIO2");
    }

    [Fact]
    public async Task Resume_uses_the_stored_token_and_falls_back_to_the_password_when_expired()
    {
        var config = new ClientConfig { ServerUrl = "http://serveur:8080", LastUser = "julie" };
        KeptSessions.Keep(config, "jeton-julie");
        var (vm, server, _) = Create(config);
        await vm.TryResumeAsync();
        vm.IsAuthenticated.Should().BeTrue();
        vm.Stations.Select(s => s.Code).Should().Equal(new[] { "RADIO1" });
        server.Requests.Should().Contain("GET /api/auth/me").And.NotContain(r => r.Contains("login"));

        var stale = new ClientConfig { ServerUrl = "http://serveur:8080", LastUser = "julie" };
        KeptSessions.Keep(stale, "perime");
        var (vm2, _, _) = Create(stale);
        await vm2.TryResumeAsync();
        vm2.IsAuthenticated.Should().BeFalse();
        vm2.HasError.Should().BeFalse("une session expiree n'est pas une erreur");
        vm2.Status.Should().Contain("expirée");
        vm2.Username.Should().Be("julie", "le compte est pre-rempli");
    }

    // ------------------------------------------------------------------ refonte 2026-10 (lot E) : un parcours, des erreurs utiles sous leur champ

    [Fact]
    public async Task Errors_say_what_to_do_and_go_under_the_field_they_concern()
    {
        var (vm, server, _) = Create();
        vm.ServerUrl = "http://serveur:8080"; vm.Username = "julie"; vm.Password = "faux";
        await vm.LoginCommand.ExecuteAsync(null);
        vm.ErrorPlace.Should().Be(ConnectErrorPlace.Credentials);
        vm.ShowLoginError.Should().BeTrue();
        vm.ShowServerError.Should().BeFalse();
        vm.Status.Should().Be("Identifiants invalides : vérifiez le compte et le mot de passe (un compte désactivé est refusé aussi).");
        vm.InfoText.Should().BeEmpty("une erreur n'est pas une information");

        server.ServerContract = (ContractVersion.Major + 1) + ".0";
        vm.Password = "secret";
        await vm.LoginCommand.ExecuteAsync(null);
        vm.ErrorPlace.Should().Be(ConnectErrorPlace.Server, "une version incompatible concerne le serveur");
        vm.ShowServerError.Should().BeTrue();
        vm.Status.Should().NotContain("contrat", "regle T1 : jamais de numero de contrat a l'ecran");
        vm.Status.Should().Contain("téléchargez sa dernière version");

        var offline = new ConnectViewModel(new ClientConfig { StoragePath = Path.Combine(Path.GetTempPath(), "radio-connect-tests", Guid.NewGuid().ToString("N"), "client.json") },
            u => new ApiClient(u, handler: new Unreachable()));
        offline.ServerUrl = "http://studio:8080"; offline.Username = "julie"; offline.Password = "secret";
        await offline.LoginCommand.ExecuteAsync(null);
        offline.ErrorPlace.Should().Be(ConnectErrorPlace.Server);
        offline.Status.Should().StartWith("Serveur injoignable : studio:8080 ne répond pas").And.EndWith("Vérifiez l'adresse, le réseau ou le pare-feu.");
    }

    private sealed class Unreachable : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct) => throw new HttpRequestException("connexion refusée");
    }

    [Fact]
    public async Task One_green_action_changes_its_label_and_the_mode_is_written_in_full()
    {
        var (vm, _, _) = Create();
        vm.ServerInfo.Should().BeEmpty();
        vm.VersionLine.Should().Be($"Ce poste : version {Radio.Client.Presentation.Services.ClientVersion.Current}");
        vm.ServerUrl = "http://serveur:8080"; vm.Username = "julie"; vm.Password = "secret";
        await vm.LoginCommand.ExecuteAsync(null);
        vm.IsAuthenticated.Should().BeTrue();
        vm.VersionLine.Should().Be($"Ce poste : version {Radio.Client.Presentation.Services.ClientVersion.Current} · serveur 1.0-test").And.NotContain("contrat");
        vm.ConnectLabel.Should().Be("Ouvrir l'antenne RADIO1");
        vm.SelectedStation = vm.Stations.Single(s => s.Code == "RADIO2");
        vm.ConnectLabel.Should().Be("Ouvrir l'antenne RADIO2");
        vm.InfoText.Should().StartWith("Connecté.");

        ConnectViewModel.Modes.Select(m => m.Title).Should().Equal("Télécommande", "Studio local");
        vm.SelectedMode.StudioLocal.Should().BeFalse();
        vm.SelectedMode = ConnectViewModel.Modes[1];
        vm.StudioLocal.Should().BeTrue("la carte « Studio local » pilote le mode");
        vm.StudioLocal = false;
        vm.SelectedMode.Should().BeSameAs(ConnectViewModel.Modes[0]);
    }
}
