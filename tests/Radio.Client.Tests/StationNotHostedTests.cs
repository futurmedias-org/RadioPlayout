using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.WebSockets;
using System.Text;
using System.Text.Json;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Antenne;
using Radio.Client.Presentation.Shell;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Station dont l'antenne ne tourne pas sur le serveur (contrat 1.15, ADR-0049 du serveur) : le 404 « station_not_hosted » est un etat de la
/// station, pas une panne du serveur. Code d'erreur lu par l'ApiClient, liste des stations avec leur etat a la connexion, poste ouvert sur une
/// station arretee (bande d'etat, ecran Antenne, aucune alerte « serveur injoignable », pas de boucle de requetes), passage tout seul a
/// l'antenne quand elle tourne, fermeture 1001 du WebSocket. Le WebSocket et le REST passent par un vrai port local (<see cref="HostingTestServer"/>).
/// </summary>
public sealed class StationNotHostedTests
{
    private static readonly TimeSpan Fast = TimeSpan.FromMilliseconds(200);

    private static async Task<bool> Until(Func<bool> done, int ms = 8000)
    {
        var sw = Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < ms) { if (done()) return true; await Task.Delay(20); }
        return done();
    }

    private sealed class StubHandler : HttpMessageHandler
    {
        private readonly Func<HttpRequestMessage, HttpResponseMessage> _route;
        public StubHandler(Func<HttpRequestMessage, HttpResponseMessage> route) => _route = route;
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct) => Task.FromResult(_route(request));
    }

    private static HttpResponseMessage Raw(HttpStatusCode code, string json) => new(code) { Content = new StringContent(json, Encoding.UTF8, "application/json") };
    private static HttpResponseMessage Json(HttpStatusCode code, object body) => Raw(code, JsonSerializer.Serialize(body, body.GetType(), ApiClient.Json));

    // ------------------------------------------------------------------ code d'erreur

    [Fact]
    public async Task The_api_client_reads_the_error_code_and_tells_a_station_not_hosted_apart()
    {
        using var api = new ApiClient(new Uri("http://serveur:8080"), handler: new StubHandler(r => r.RequestUri!.AbsolutePath switch
        {
            "/api/stations/TEST-1/state" => Raw(HttpStatusCode.NotFound,
                "{\"error\":\"station non tenue par ce serveur\",\"detail\":\"TEST-1 : arrêtée — station désactivée\",\"serverContract\":\"1.15\",\"code\":\"station_not_hosted\"}"),
            "/api/stations/AUTRE/state" => Raw(HttpStatusCode.NotFound, "{\"error\":\"station inconnue\",\"detail\":\"AUTRE\"}"),
            "/api/stations/RADIO/state" => Raw(HttpStatusCode.NotFound, "{\"error\":\"station non tenue par ce serveur\",\"detail\":\"ce processus tient RADIO, pas TEST\",\"code\":\"station_not_hosted\"}"),
            _ => Raw(HttpStatusCode.ServiceUnavailable, "panne"),
        }));

        var notHosted = (await FluentActions.Awaiting(() => api.GetAsync<StationStateDto>("/api/stations/TEST-1/state")).Should().ThrowAsync<ApiException>()).Which;
        notHosted.Code.Should().Be(ApiErrorCodes.StationNotHosted);
        notHosted.IsStationNotHosted.Should().BeTrue();
        notHosted.NotHostedReason.Should().Be("station désactivée", "le rappel du code et de l'etat est retire");
        notHosted.Message.Should().Be("station non tenue par ce serveur : TEST-1 : arrêtée — station désactivée");

        var unknown = (await FluentActions.Awaiting(() => api.GetAsync<StationStateDto>("/api/stations/AUTRE/state")).Should().ThrowAsync<ApiException>()).Which;
        unknown.Code.Should().BeNull("une station inconnue reste un 404 sans code");
        unknown.IsStationNotHosted.Should().BeFalse();
        unknown.NotHostedReason.Should().BeNull();

        var single = (await FluentActions.Awaiting(() => api.GetAsync<StationStateDto>("/api/stations/RADIO/state")).Should().ThrowAsync<ApiException>()).Which;
        single.IsStationNotHosted.Should().BeTrue();
        single.NotHostedReason.Should().Be("ce processus tient RADIO, pas TEST", "mode une station : le detail tel quel");

        var outage = (await FluentActions.Awaiting(() => api.GetAsync<StationStateDto>("/api/stations/TEST-1/heartbeat")).Should().ThrowAsync<ApiException>()).Which;
        outage.Code.Should().BeNull();
        outage.IsStationNotHosted.Should().BeFalse("une panne n'est pas une station arretee");
    }

    [Fact]
    public void The_websocket_close_1001_station_not_hosted_is_told_apart_from_the_server_shutdown()
    {
        HttpStationLink.IsNotHostedClose(WebSocketCloseStatus.EndpointUnavailable, "station_not_hosted").Should().BeTrue();
        HttpStationLink.IsNotHostedClose(WebSocketCloseStatus.NormalClosure, "bye").Should().BeFalse("arret du serveur : reconnexion habituelle");
        HttpStationLink.IsNotHostedClose(WebSocketCloseStatus.EndpointUnavailable, null).Should().BeFalse();
        HttpStationLink.IsNotHostedClose(null, null).Should().BeFalse();
    }

    // ------------------------------------------------------------------ ecran de connexion

    [Fact]
    public async Task The_connect_screen_lists_each_station_with_its_state_and_any_station_can_be_opened()
    {
        var states = new Dictionary<string, (string State, string? Reason)>
        {
            ["RADIO"] = (StationHostingStates.OnAir, null),
            ["AUTRE"] = (StationHostingStates.Starting, null),
            ["TEST-1"] = (StationHostingStates.Stopped, "hors de la liste des stations de ce serveur"),
            ["TEST-2"] = (StationHostingStates.Error, "démarrage en échec : carte son introuvable"),
            ["TEST-3"] = (StationHostingStates.Pending, "limite de 3 station(s) hébergée(s) atteinte (RADIO_MAX_STATIONS)"),
        };
        StationSummaryDto[] Stations() => states.Select((kv, i) => new StationSummaryDto(i + 1, kv.Key, "Station " + kv.Key, "Europe/Paris", true, 10,
            kv.Value.State == StationHostingStates.OnAir, kv.Value.State, kv.Value.Reason, null)).ToArray();
        var handler = new StubHandler(r => r.RequestUri!.AbsolutePath switch
        {
            "/api/version" => Json(HttpStatusCode.OK, new ServerInfoDto("test", ContractVersion.Full, DateTime.UtcNow, states.Keys.ToArray())),
            "/api/auth/login" => Json(HttpStatusCode.OK, new LoginResponse("jeton", DateTime.UtcNow.AddHours(12), new UserDto(1, "admin", "Admin", UserRole.Admin, true, Array.Empty<string>(), null),
                Stations(), ContractVersion.Full, "test")),
            "/api/stations" => Json(HttpStatusCode.OK, Stations()),
            _ => Json(HttpStatusCode.NotFound, new ApiErrorDto("inconnu")),
        });
        var config = new ClientConfig { StoragePath = Path.Combine(Path.GetTempPath(), "radio-hosting-tests", Guid.NewGuid().ToString("N"), "client.json"), ServerUrl = "https://serveur.exemple:8443", LastStation = "TEST-1" };
        var vm = new ConnectViewModel(config, u => new ApiClient(u, handler: handler)) { Username = "admin", Password = "secret" };
        await vm.LoginCommand.ExecuteAsync(null);

        vm.HasError.Should().BeFalse(vm.Status);
        vm.Stations.Select(s => (s.Code, StationHostingText.Pill(s.State))).Should().Equal(
            ("RADIO", "À L'ANTENNE"), ("AUTRE", "DÉMARRAGE"), ("TEST-1", "ARRÊTÉE"), ("TEST-2", "EN ERREUR"), ("TEST-3", "EN ATTENTE"));
        vm.Stations.Single(s => s.Code == "TEST-2").StateReason.Should().Be("démarrage en échec : carte son introuvable");
        vm.SelectedStation!.Code.Should().Be("TEST-1", "la derniere station ouverte, meme arretee");
        vm.ShowSelectedHosting.Should().BeTrue();
        vm.SelectedHostingText.Should().Be("L'antenne de TEST-1 est arrêtée sur le serveur. "
            + "Vous pouvez l'ouvrir : la Médiathèque, la Programmation et la préparation des voix fonctionnent ; l'écran Antenne dira quand elle tourne.");
        vm.ConnectCommand.CanExecute(null).Should().BeTrue("une station arretee s'ouvre quand meme");
        vm.SelectedStation = vm.Stations.Single(s => s.Code == "RADIO");
        vm.ShowSelectedHosting.Should().BeFalse("a l'antenne : rien a dire");

        // L'antenne qui demarrait tourne : « Actualiser » relit les etats sans changer de station.
        states["AUTRE"] = (StationHostingStates.OnAir, null);
        vm.SelectedStation = vm.Stations.Single(s => s.Code == "AUTRE");
        vm.ShowSelectedHosting.Should().BeTrue();
        await vm.RefreshStationsCommand.ExecuteAsync(null);
        vm.SelectedStation!.Code.Should().Be("AUTRE");
        vm.SelectedStation.State.Should().Be(StationHostingStates.OnAir);
        vm.ShowSelectedHosting.Should().BeFalse();

        ConnectionResult? opened = null;
        vm.Connected += r => opened = r;
        vm.SelectedStation = vm.Stations.Single(s => s.Code == "TEST-2");
        vm.ConnectCommand.Execute(null);
        opened!.Station.Code.Should().Be("TEST-2");

        // Serveur 1.14 : aucun etat, aucune puce.
        StationHostingText.Pill(null).Should().BeEmpty();
    }

    // ------------------------------------------------------------------ poste ouvert sur une station arretee

    private sealed class Post : IAsyncDisposable
    {
        public required ApiClient Api;
        public required HttpStationLink Link;
        public required ClientSession Session;
        public required MainViewModel Vm;
        public required LiveStationBinder Binder;
        public required StationHostingMonitor Hosting;
        public required StatusBandViewModel Status;
        public required AntenneScreenViewModel Antenne;
        public readonly List<string> Infos = new();

        public async ValueTask DisposeAsync()
        {
            Binder.Dispose();
            Hosting.Dispose();
            await Session.DisposeAsync();
            await Link.DisposeAsync();
            Api.Dispose();
        }
    }

    /// <summary>Le graphe du poste relie (comme StationLauncher) : liaison, session (heartbeat 50 ms), liaison fenetre et suivi aux periodes courtes.</summary>
    private static async Task<Post> OpenAsync(HostingTestServer server, StationSummaryDto? station = null)
    {
        var api = new ApiClient(server.BaseAddress, TimeSpan.FromSeconds(5));
        var login = await api.LoginAsync("julie", "secret");
        station ??= login.Stations.Single();
        var link = new HttpStationLink(api, station.Code);
        var dir = Path.Combine(Path.GetTempPath(), "radio-hosting-tests", Guid.NewGuid().ToString("N"));
        var session = new ClientSession(link, new ClientSessionOptions("poste-test", "Poste test", station.Id, Path.Combine(dir, "cache"), Path.Combine(dir, "asrun.jsonl"),
            HeartbeatInterval: TimeSpan.FromMilliseconds(50)));
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new SingleSkinManager(), cartwall);
        var hosting = new StationHostingMonitor(api, station.Code, link, session, station, startingInterval: Fast, idleInterval: TimeSpan.FromMilliseconds(600));
        var binder = new LiveStationBinder(vm, link, session, station, login.User, clock, a => a(), TimeSpan.FromMilliseconds(100), hosting);
        var remote = new RemoteAirController(link);
        vm.Air = new SessionAirController(session, remote, new LocalAirController(session));
        var post = new Post
        {
            Api = api,
            Link = link,
            Session = session,
            Vm = vm,
            Binder = binder,
            Hosting = hosting,
            Status = new StatusBandViewModel(vm, isDemo: false),
            Antenne = new AntenneScreenViewModel(vm, clock) { StationCode = station.Code },
        };
        vm.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(MainViewModel.LastInfo) && vm.LastInfo is { } i) lock (post.Infos) post.Infos.Add(i); };
        link.StartWebSocket();
        await session.StartAsync(); // comme StationLauncher : une antenne absente n'est pas une erreur
        return post;
    }

    [Fact]
    public async Task A_post_opened_on_a_stopped_station_says_so_without_server_lost_alerts_and_without_hammering_the_server()
    {
        await using var server = new HostingTestServer();
        await using var post = await OpenAsync(server);
        var vm = post.Vm;

        (await Until(() => post.Session.IsAirNotHosted && post.Link.IsAirSuspended)).Should().BeTrue("la session et le WebSocket ont vu le 404 « station_not_hosted »");
        await Task.Delay(600); // une douzaine de periodes de heartbeat et de sondage

        // Barre d'etat : l'etat de la station, jamais une panne du serveur.
        vm.AirHostingState.Should().Be(StationHostingStates.Stopped);
        vm.AirHostingReason.Should().Be("station désactivée");
        vm.ServerConnected.Should().BeTrue();
        vm.DatabaseConnected.Should().BeTrue();
        vm.ServerLabel.Should().Be("ANTENNE ARRÊTÉE");
        vm.IsServerChipAlert.Should().BeTrue();
        vm.ActiveAlerts.Should().NotContain("BASE PERDUE");
        vm.TechnicalDetail.Should().StartWith("Serveur : OK ; antenne arrêtée — station désactivée");
        var chip = post.Status.Chips.Single(c => c.Key == "server");
        chip.Label.Should().Be("ANTENNE ARRÊTÉE");
        chip.Severity.Should().Be(Severity.Warning);
        chip.Detail.Should().Contain("station désactivée").And.Contain("ce n'est pas une panne");
        post.Status.Chips.Single(c => c.Key == "base").Label.Should().Be("BASE OK");
        post.Status.Chips.Select(c => c.Label).Should().NotContain(new[] { "SERVEUR PERDU", "BASE PERDUE", "PIGES OK" });
        vm.HasControl.Should().BeFalse("aucune commande n'a de destinataire");
        vm.ControlLabel.Should().Be("ANTENNE : ARRÊTÉE SUR LE SERVEUR");

        // Ecran Antenne : un etat vide qui dit quoi faire, sans alerte d'antenne.
        post.Antenne.ShowAirNotHosted.Should().BeTrue();
        post.Antenne.AirNotHostedTitle.Should().Be("Antenne arrêtée sur le serveur");
        post.Antenne.AirNotHostedMessage.Should().Be("L'antenne de TEST-1 ne tourne pas sur le serveur : station désactivée. Elle démarre depuis l'administration (Stations).");
        post.Antenne.AirNotHostedPill.Should().Be("ARRÊTÉE");
        post.Antenne.HasAlerts.Should().BeFalse();
        vm.Playlist.Should().BeEmpty();

        // Aucune alerte « Serveur injoignable » ; pas de boucle : quelques requetes d'antenne, puis le seul suivi de la liste.
        lock (post.Infos) post.Infos.Should().NotContain(i => i.Contains("injoignable", StringComparison.OrdinalIgnoreCase));
        server.Count("/heartbeat").Should().BeLessThanOrEqualTo(1, "le heartbeat s'arrete au premier refus (il tourne toutes les 50 ms)");
        server.Count("/encoders/status").Should().BeLessThanOrEqualTo(1);
        server.WebSocketRefused.Should().Be(1, "le WebSocket refuse ne se rouvre pas en boucle");
        server.Count("/api/stations").Should().BeLessThanOrEqualTo(3, "arretee : la liste n'est relue qu'a la periode lente (600 ms ici, 30 s dans le poste)");

        // Les donnees de la station restent servies (Médiathèque, Programmation).
        (await new ApiLogStore(post.Api, "TEST-1").GetCategoriesAsync(1)).Should().BeEmpty();
    }

    [Fact]
    public async Task The_post_plugs_itself_into_the_air_as_soon_as_it_runs_and_a_1001_close_brings_the_stopped_state_back_without_a_reconnect_loop()
    {
        await using var server = new HostingTestServer();
        await using var post = await OpenAsync(server);
        var vm = post.Vm;
        (await Until(() => vm.AirHostingState == StationHostingStates.Stopped && post.Link.IsAirSuspended)).Should().BeTrue();

        // Activee dans l'administration : demarrage (suivi toutes les 200 ms ici, 5 s dans le poste), puis a l'antenne.
        server.State = StationHostingStates.Starting;
        server.Reason = null;
        post.Hosting.CheckNow(); // synchronisation « settings »
        (await Until(() => vm.AirHostingState == StationHostingStates.Starting)).Should().BeTrue();
        vm.ServerLabel.Should().Be("ANTENNE EN DÉMARRAGE");
        post.Antenne.AirNotHostedMessage.Should().StartWith("L'antenne de TEST-1 démarre sur le serveur.");
        server.State = StationHostingStates.OnAir;

        (await Until(() => vm.AirHostingState is null && post.Link.IsWebSocketConnected && vm.Playlist.Count == 1)).Should().BeTrue("le poste se branche tout seul");
        (await Until(() => !post.Session.IsAirNotHosted && post.Session.ServerState is not null)).Should().BeTrue("heartbeat et etat repris");
        vm.ServerLabel.Should().Be("SERVEUR OK");
        vm.IsServerChipAlert.Should().BeFalse();
        vm.HasControl.Should().BeTrue("animateur en telecommande");
        vm.Current!.Title.Should().Be("Titre d'essai");
        post.Antenne.ShowAirNotHosted.Should().BeFalse();
        server.WebSocketAccepted.Should().Be(1);
        lock (post.Infos) post.Infos.Should().Contain("L'antenne de TEST-1 tourne sur le serveur : ce poste s'y est branché.");
        (await Until(() => server.Count("/heartbeat") >= 3)).Should().BeTrue("le heartbeat tourne de nouveau");

        // Desactivee pendant la connexion : fermeture 1001 « station_not_hosted » ; la station redevient arretee, sans boucle de reconnexion.
        await server.StopStationAsync();
        (await Until(() => vm.AirHostingState == StationHostingStates.Stopped && post.Link.IsAirSuspended && post.Session.IsAirNotHosted)).Should().BeTrue("la fermeture 1001 donne le meme etat");
        vm.ServerLabel.Should().Be("ANTENNE ARRÊTÉE");
        vm.DatabaseConnected.Should().BeTrue();
        vm.Playlist.Should().BeEmpty();
        var settled = DateTime.UtcNow;
        await Task.Delay(1500);
        server.WebSocketRefused.Should().Be(1, "aucune reouverture du WebSocket tant que l'antenne ne tourne pas (seulement l'ouverture refusee du depart)");
        server.CountSince(settled, "/heartbeat").Should().Be(0, "plus de heartbeat vers une antenne arretee");
        lock (post.Infos)
        {
            post.Infos.Should().NotContain(i => i.Contains("injoignable", StringComparison.OrdinalIgnoreCase));
            post.Infos.Should().Contain("Antenne de TEST-1 arrêtée sur le serveur : station désactivée");
        }

        // Et de nouveau a l'antenne : le meme WebSocket se rouvre.
        server.State = StationHostingStates.OnAir;
        (await Until(() => vm.AirHostingState is null && post.Link.IsWebSocketConnected)).Should().BeTrue();
        server.WebSocketAccepted.Should().Be(2);
    }

    [Fact]
    public async Task A_disabled_station_missing_from_the_list_is_read_from_its_air_state_and_the_real_server_loss_keeps_its_display()
    {
        await using var server = new HostingTestServer();
        await using var post = await OpenAsync(server);
        var vm = post.Vm;
        server.Listed = false; // desactivee : GET /api/stations ne la donne plus
        server.Reason = "station désactivée";
        post.Hosting.CheckNow();
        (await Until(() => vm.AirHostingState == StationHostingStates.Stopped && post.Hosting.Checks >= 1)).Should().BeTrue();
        (await post.Hosting.CheckAsync())!.Reason.Should().Be("station désactivée", "lue dans le 404 de S/state");

        // Serveur arrete pour de bon : la vraie perte du serveur reste « SERVEUR PERDU ».
        await server.DisposeAsync();
        (await Until(() => !vm.ServerConnected, 5000)).Should().BeTrue();
        vm.ServerLabel.Should().Be("SERVEUR PERDU");
        vm.DatabaseConnected.Should().BeFalse();
    }
}
