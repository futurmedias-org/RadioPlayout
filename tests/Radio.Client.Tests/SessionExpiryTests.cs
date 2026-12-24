using System.Diagnostics;
using System.IO;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Session expiree cote poste (ADR-0016, complement du 2026-09-26), sur le serveur simule et sans interface : la session relie heartbeat (50 ms) et
/// sondage (50 ms) ; des que le jeton est refuse sans renouvellement possible, tout s'arrete (quelques requetes refusees au plus, puis plus
/// rien), la fenetre ecrit SESSION EXPIREE et propose « Se reconnecter » ; la reconnexion (ecran en mode reconnexion) relance tout.
/// </summary>
public class SessionExpiryTests
{
    private static readonly Uri ServerUri = new("http://serveur:8080");

    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A" };
        public string Current => "A";
        public void Apply(string skin) { }
    }

    private static MainViewModel CreateMain()
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        return new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
    }

    private static async Task WaitUntilAsync(Func<bool> condition, int seconds = 5)
    {
        var sw = Stopwatch.StartNew();
        while (!condition() && sw.Elapsed < TimeSpan.FromSeconds(seconds)) await Task.Delay(10);
    }

    private static ClientConfig TempConfig() => new() { StoragePath = Path.Combine(Path.GetTempPath(), "radio-session-expiry", Guid.NewGuid().ToString("N"), "client.json"), ServerUrl = ServerUri.ToString().TrimEnd('/') };

    [Fact]
    public async Task After_expiry_heartbeat_and_polling_stop_the_window_says_so_and_reconnecting_restarts_them()
    {
        var server = new TokenTestServer();
        using var api = new ApiClient(ServerUri, handler: server);
        await api.LoginAsync("julie", "secret");
        int expiredEvents = 0;
        api.SessionExpired += () => Interlocked.Increment(ref expiredEvents);
        var dir = Path.Combine(Path.GetTempPath(), "radio-session-expiry", Guid.NewGuid().ToString("N"));
        await using var link = new HttpStationLink(api, "RADIO1");
        await using var session = new ClientSession(link, new ClientSessionOptions("poste-test", "Poste test", 1, Path.Combine(dir, "cache"), Path.Combine(dir, "asrun.jsonl"), HeartbeatInterval: TimeSpan.FromMilliseconds(50)));
        var vm = CreateMain();
        var user = api.User!;
        using var binder = new LiveStationBinder(vm, link, session, new StationSummaryDto(1, "RADIO1", "Ma Radio", "Europe/Paris", true, 100), user, new ManualUiClock(), a => a(), TimeSpan.FromMilliseconds(50));
        await session.StartAsync();
        await WaitUntilAsync(() => server.Count("/heartbeat") >= 3 && server.Count("/encoders/status") >= 3);
        server.Count("/heartbeat").Should().BeGreaterThanOrEqualTo(3, "le heartbeat tourne");
        server.Count("/encoders/status").Should().BeGreaterThanOrEqualTo(3, "le sondage tourne");
        vm.IsSessionExpired.Should().BeFalse();

        // Le serveur refuse desormais le jeton, renouvellement compris (jeton expire, compte desactive).
        var cut = DateTime.UtcNow;
        server.RejectAll = true;
        await WaitUntilAsync(() => vm.IsSessionExpired);
        vm.IsSessionExpired.Should().BeTrue();
        await Task.Delay(200); // les appels deja partis reviennent
        int settled = server.Log.Count;
        await Task.Delay(500); // dix periodes de heartbeat et de sondage

        server.Log.Count.Should().Be(settled, "plus aucune requete ne part : ni heartbeat, ni sondage, ni renouvellement");
        server.Log.Count(l => l.AtUtc >= cut && l.Status == System.Net.HttpStatusCode.Unauthorized)
            .Should().BeLessThanOrEqualTo(4, "heartbeat, renouvellement et au plus les sondages deja en vol, jamais un par seconde");
        server.Count("/api/auth/refresh").Should().Be(1);
        expiredEvents.Should().Be(1);
        session.IsServerLinkSuspended.Should().BeTrue();

        // La fenetre l'ecrit : puce ambre SESSION EXPIREE, lecture seule, bandeau et bouton.
        vm.ServerLabel.Should().Be("SESSION EXPIRÉE");
        vm.IsServerChipAlert.Should().BeTrue();
        vm.HasControl.Should().BeFalse();
        vm.ControlLabel.Should().Be("ANTENNE : SERVEUR (session expirée, lecture seule)");
        vm.SessionExpiredText.Should().Be("Session expirée : reconnectez-vous pour reprendre la télécommande.");
        vm.SessionExpiredWhileOnAir.Should().BeFalse();
        vm.SessionExpiredDetail.Should().Contain("l'antenne continue sur le serveur");
        vm.LastInfo.Should().StartWith("Session expirée");
        vm.ReconnectCommand.CanExecute(null).Should().BeFalse("sans ecran de reconnexion branche");
        int opened = 0;
        vm.ReconnectHandler = () => opened++;
        vm.ReconnectCommand.CanExecute(null).Should().BeTrue();
        vm.ReconnectCommand.Execute(null);
        opened.Should().Be(1);

        // « Se reconnecter » : l'ecran rouvre la session sur le client de l'antenne ; heartbeat et sondage repartent.
        server.RejectAll = false;
        var config = TempConfig();
        var connect = ConnectViewModel.ForReconnect(config, api);
        int reconnected = 0;
        connect.Reconnected += () => reconnected++;
        connect.Password = "secret";
        await connect.LoginCommand.ExecuteAsync(null);

        connect.HasError.Should().BeFalse(connect.Status);
        reconnected.Should().Be(1);
        api.IsSessionExpired.Should().BeFalse();
        config.SessionToken.Should().Be(api.Token);
        await WaitUntilAsync(() => !vm.IsSessionExpired);
        vm.IsSessionExpired.Should().BeFalse();
        vm.ServerLabel.Should().NotBe("SESSION EXPIRÉE");
        vm.HasControl.Should().BeTrue("animateur en telecommande");
        session.IsServerLinkSuspended.Should().BeFalse();
        int beforeRestart = server.Count("/heartbeat");
        int pollsBefore = server.Count("/encoders/status");
        await WaitUntilAsync(() => server.Count("/heartbeat") > beforeRestart + 2 && server.Count("/encoders/status") > pollsBefore + 2);
        server.Count("/heartbeat").Should().BeGreaterThan(beforeRestart + 2, "le heartbeat a repris");
        server.Count("/encoders/status").Should().BeGreaterThan(pollsBefore + 2, "le sondage a repris");
    }

    [Fact]
    public void The_banner_says_the_station_keeps_playing_when_the_studio_holds_the_air()
    {
        var vm = CreateMain();
        vm.IsSessionExpired = true;
        vm.SessionExpiredWhileOnAir = true;
        vm.SessionExpiredDetail.Should().Be("Ce poste continue de jouer l'antenne en studio local ; sans reconnexion, le serveur la reprendra à la fin du bail.");
        vm.ServerLabel.Should().Be("SESSION EXPIRÉE");
        vm.ServerConnected = true;
        vm.IsServerChipAlert.Should().BeTrue("la session expiree reste ecrite en ambre meme si le lien est bon");
        vm.IsSessionExpired = false;
        vm.IsServerChipAlert.Should().BeFalse();
    }

    [Fact]
    public async Task The_reconnect_screen_keeps_the_server_prefills_the_account_and_refuses_another_account()
    {
        var server = new TokenTestServer();
        using var api = new ApiClient(ServerUri, handler: server);
        await api.LoginAsync("julie", "secret");
        server.RejectAll = true;
        var call = () => api.GetAsync<List<StationSummaryDto>>("/api/stations");
        await call.Should().ThrowAsync<ApiException>();
        api.IsSessionExpired.Should().BeTrue();
        server.RejectAll = false;

        var config = TempConfig();
        config.LastUser = "paul";
        var vm = ConnectViewModel.ForReconnect(config, api);

        vm.IsReconnect.Should().BeTrue();
        vm.Heading.Should().Be("Reconnexion");
        vm.ServerUrl.Should().Be("http://serveur:8080");
        vm.CanEditServer.Should().BeFalse("le serveur de l'antenne ouverte");
        vm.Username.Should().Be("julie", "le compte de l'antenne, pas le dernier compte de l'ecran");
        vm.Status.Should().StartWith("Session expirée");
        vm.HasError.Should().BeFalse("« Session expirée » est une information, pas une erreur");
        await vm.TryResumeAsync();
        server.Log.Should().NotContain(l => l.Request == "GET /api/auth/me", "pas de reprise par jeton en reconnexion");

        int sent = server.Log.Count;
        vm.Username = "paul";
        vm.Password = "secret";
        await vm.LoginCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Be("Ce poste est ouvert avec le compte « julie » : reconnectez-vous avec ce compte, ou fermez l'antenne pour en changer.");
        server.Log.Count.Should().Be(sent, "garde ecrite avant tout appel");
        api.IsSessionExpired.Should().BeTrue();

        vm.Username = "julie";
        vm.Password = "mauvais";
        await vm.LoginCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("identifiants refusés");
        api.IsSessionExpired.Should().BeTrue();
    }

    [Fact]
    public async Task A_resumed_token_with_minutes_left_is_renewed_before_the_station_opens_and_the_new_one_is_kept()
    {
        var server = new TokenTestServer();
        var now = DateTime.UtcNow;
        string stored = TestJwt.Make(now.AddHours(-11).AddMinutes(-55), now.AddMinutes(5));
        server.Valid[stored] = true;
        var config = TempConfig();
        KeptSessions.Keep(config, stored);
        var vm = new ConnectViewModel(config, u => new ApiClient(u, handler: server));

        await vm.TryResumeAsync();

        vm.IsAuthenticated.Should().BeTrue(vm.Status);
        vm.Status.Should().Be("Session reprise.");
        server.Count("/api/auth/refresh").Should().Be(1);
        config.SessionToken.Should().Be(server.LastIssued).And.NotBe(stored);
        KeptSessions.Kept(config)!.BearerToken.Should().Be(server.LastIssued, "le coffre garde le jeton neuf");
        File.ReadAllText(config.StoragePath!).Should().NotContain(server.LastIssued!, "jamais en clair dans client.json");

        // Compte desactive entre deux lancements : le jeton repris est refuse au renouvellement, le mot de passe est redemande.
        var server2 = new TokenTestServer { RefreshStatus = System.Net.HttpStatusCode.Unauthorized };
        server2.Valid[stored] = true;
        var config2 = TempConfig();
        KeptSessions.Keep(config2, stored);
        var vm2 = new ConnectViewModel(config2, u => new ApiClient(u, handler: server2));
        await vm2.TryResumeAsync();
        vm2.IsAuthenticated.Should().BeFalse();
        vm2.Status.Should().Be("Session expirée : entrez votre mot de passe.");
    }
}
