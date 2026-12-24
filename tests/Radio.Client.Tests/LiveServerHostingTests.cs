using System.Diagnostics;
using System.IO;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Antenne;
using Radio.Client.Presentation.Shell;
using Radio.Contracts;
using Xunit;
using Xunit.Abstractions;

namespace Radio.Client.Tests;

/// <summary>
/// Hebergement multi-stations (contrat 1.15, ADR-0049 du serveur) de bout en bout contre un radio-server lance a part en mode plusieurs
/// stations (ignore sans RADIO_LIVE_SERVER, comme <see cref="LiveServerSyncTests"/>). La station d'essai (RADIO_LIVE_STOPPED_STATION, « TEST »)
/// est desactivee par PUT /api/stations/{code} ; le poste s'ouvre dessus avec son vrai graphe (liaison HTTP + WebSocket, session, liaison
/// fenetre, suivi de l'hebergement aux periodes du poste, flux de synchronisation relaye comme StationLauncher) : « ANTENNE ARRÊTÉE », base OK,
/// aucune alerte « serveur injoignable », magasins de donnees servis. La station est activee par PUT : le poste voit le demarrage puis se
/// branche tout seul sur l'antenne (WebSocket, etat, heartbeat), sans relancer. Desactivee pendant la connexion : fermeture 1001, etat arrete,
/// pas de boucle de reconnexion. Elle est reactivee a la fin.
/// <code>
/// radio-server migrate ; radio-server station add RADIO "Radio" ; radio-server station add TEST "Radio Test" ; radio-server run --all
/// $env:RADIO_LIVE_SERVER = "http://127.0.0.1:18080"; $env:RADIO_LIVE_ADMIN = "admin"; $env:RADIO_LIVE_ADMIN_PASSWORD = "…"
/// $env:RADIO_LIVE_STOPPED_STATION = "TEST"   # facultatif
/// dotnet test tests/Radio.Client.Tests --filter FullyQualifiedName~LiveServerHostingTests
/// </code>
/// </summary>
public sealed class LiveServerHostingTests
{
    private readonly ITestOutputHelper _out;
    public LiveServerHostingTests(ITestOutputHelper output) => _out = output;

    private static string Env(string name, string? fallback = null)
        => Environment.GetEnvironmentVariable(name) is { Length: > 0 } v ? v : fallback ?? throw new InvalidOperationException($"{name} manquant");

    private static async Task<bool> Until(Func<bool> done, int ms)
    {
        var sw = Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < ms) { if (done()) return true; await Task.Delay(50); }
        return done();
    }

    private static async Task<StationHostingDto> HostingOf(ApiClient api, string code)
        => (await api.GetAsync<HostingDto>("/api/hosting")).Stations.Single(s => s.Code == code);

    [LiveServerFact]
    public async Task A_station_enabled_in_the_administration_goes_from_stopped_to_on_air_on_the_post_without_restarting()
    {
        var server = new Uri(Env("RADIO_LIVE_SERVER"));
        string code = Env("RADIO_LIVE_STOPPED_STATION", "TEST"), user = Env("RADIO_LIVE_ADMIN"), password = Env("RADIO_LIVE_ADMIN_PASSWORD");
        using var api = new ApiClient(server, TimeSpan.FromSeconds(30));
        var login = await api.LoginAsync(user, password, "essai-poste-hebergement");
        Version.Parse(login.ServerContract).Should().BeGreaterThanOrEqualTo(new Version(1, 15), "hebergement multi-stations : contrat 1.15");
        var hosting = await api.GetAsync<HostingDto>("/api/hosting");
        hosting.Mode.Should().BeOneOf("all", "list");
        _out.WriteLine($"Serveur : mode {hosting.Mode}, {hosting.HostedCount}/{hosting.MaxStations} station(s) : "
            + string.Join(", ", hosting.Stations.Select(s => $"{s.Code}={s.State}{(s.StateReason is null ? "" : " (" + s.StateReason + ")")}")));
        login.Stations.Should().Contain(s => s.State == StationHostingStates.OnAir && s.Hosted == true, "l'autre station tourne : liste des stations avec leur etat");

        // 1. Desactivee par l'API d'administration : arretee (« station désactivée »), absente de la liste des stations du poste.
        await api.PutAsync<StationHostingDto>($"/api/stations/{code}", new StationUpdateRequest(IsEnabled: false));
        (await Until(() => HostingOf(api, code).Result.State == StationHostingStates.Stopped, 20_000)).Should().BeTrue("la station s'arrete");
        var stopped = await HostingOf(api, code);
        stopped.StateReason.Should().Be("station désactivée");
        (await api.StationsAsync()).Should().NotContain(s => s.Code == code, "une station desactivee n'est pas proposee a la connexion");

        // 2. Le poste s'ouvre sur la station arretee (comme StationLauncher : liaison, session, liaison fenetre, flux de synchronisation).
        var station = new StationSummaryDto(stopped.Id, stopped.Code, stopped.Name, stopped.TimeZone, stopped.IsEnabled, stopped.MediaCount, stopped.Hosted, stopped.State, stopped.StateReason, stopped.StreamUrl);
        await using var link = new HttpStationLink(api, code);
        var dir = Path.Combine(Path.GetTempPath(), "radio-live-hosting", Guid.NewGuid().ToString("N"));
        await using var session = new ClientSession(link, new ClientSessionOptions("essai-hebergement", "Essai hébergement", station.Id, Path.Combine(dir, "cache"), Path.Combine(dir, "asrun.jsonl")));
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: station.Id);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new SingleSkinManager(), cartwall);
        var infos = new List<string>();
        vm.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(MainViewModel.LastInfo) && vm.LastInfo is { } i) lock (infos) infos.Add(i); };
        using var binder = new LiveStationBinder(vm, link, session, station, login.User, clock, a => { lock (vm) a(); });
        vm.Air = new SessionAirController(session, new RemoteAirController(link), new LocalAirController(session));
        var status = new StatusBandViewModel(vm, isDemo: false);
        var antenne = new AntenneScreenViewModel(vm, clock) { StationCode = code };
        // Synchronisation (contrat 1.14) : le WebSocket refuse, le secours GET S/sync est lu chaque seconde ici (30 s dans le poste).
        await using var sync = new StationSyncFeed(link, fallbackInterval: TimeSpan.FromSeconds(1));
        var settingsSeen = new List<DateTime>();
        sync.Changed += domains =>
        {
            if (!domains.Contains(SyncDomains.Settings)) return;
            lock (settingsSeen) settingsSeen.Add(DateTime.UtcNow);
            binder.Hosting.CheckNow();
        };
        link.StartWebSocket();
        sync.Start();
        await session.StartAsync();

        (await Until(() => session.IsAirNotHosted && link.IsAirSuspended && vm.AirHostingState == StationHostingStates.Stopped, 10_000)).Should().BeTrue("antenne arretee vue par la session et le WebSocket");
        vm.ServerLabel.Should().Be("ANTENNE ARRÊTÉE");
        vm.AirHostingReason.Should().Be("station désactivée");
        vm.ServerConnected.Should().BeTrue();
        vm.DatabaseConnected.Should().BeTrue();
        status.Chips.Select(c => c.Label).Should().NotContain(new[] { "SERVEUR PERDU", "BASE PERDUE" });
        antenne.AirNotHostedMessage.Should().Be($"L'antenne de {code} ne tourne pas sur le serveur : station désactivée. Elle démarre depuis l'administration (Stations).");
        // Médiathèque et Programmation : servies pour une station arretee.
        var media = new ApiMediaStore(api, code);
        var log = new ApiLogStore(api, code);
        _out.WriteLine($"Station arretee : {(await media.CategoriesAsync()).Count} categorie(s), {(await log.GetClocksAsync(station.Id)).Count} horloge(s) lues");
        (await Until(() => sync.Known.Count > 0, 5_000)).Should().BeTrue("versions de reference lues par GET S/sync malgre l'antenne arretee");

        // 3. Activee par l'API : le poste voit le demarrage puis se branche tout seul, sans relancer.
        var enabledAt = Stopwatch.StartNew();
        var enabled = await api.PutAsync<StationHostingDto>($"/api/stations/{code}", new StationUpdateRequest(IsEnabled: true));
        _out.WriteLine($"PUT isEnabled=true : {enabled.State}");
        var seenStates = new List<string>();
        binder.Hosting.Changed += s => { lock (seenStates) seenStates.Add(s.State); };
        (await Until(() => vm.AirHostingState is null && link.IsWebSocketConnected && session.ServerState is not null && !session.IsAirNotHosted, 30_000))
            .Should().BeTrue("le poste se branche sur l'antenne des qu'elle tourne");
        var latency = enabledAt.Elapsed;
        binder.Hosting.Current!.State.Should().Be(StationHostingStates.OnAir);
        binder.Hosting.Current.StreamUrl.Should().BeNull("pas d'Icecast maison dans cet essai");
        vm.ServerLabel.Should().StartWith("SERVEUR OK");
        vm.IsServerChipAlert.Should().BeFalse();
        antenne.ShowAirNotHosted.Should().BeFalse();
        (await Until(() => !status.Chips.Any(c => c.Label.StartsWith("ANTENNE")), 5_000)).Should().BeTrue();
        lock (settingsSeen) _out.WriteLine($"À l'antenne {latency.TotalSeconds:F1} s après l'activation ; états vus : {string.Join(" → ", seenStates)} ; « settings » reçu {settingsSeen.Count} fois");
        lock (infos) infos.Should().Contain($"L'antenne de {code} tourne sur le serveur : ce poste s'y est branché.");
        session.ServerState!.StationCode.Should().Be(code);

        // 4. Desactivee pendant la connexion : fermeture 1001 « station_not_hosted », etat arrete, pas de reconnexion en boucle.
        var disabledAt = Stopwatch.StartNew();
        await api.PutAsync<StationHostingDto>($"/api/stations/{code}", new StationUpdateRequest(IsEnabled: false));
        (await Until(() => vm.AirHostingState == StationHostingStates.Stopped && link.IsAirSuspended, 20_000)).Should().BeTrue("fermeture 1001 puis etat arrete");
        _out.WriteLine($"Arrêtée vue par le poste {disabledAt.Elapsed.TotalSeconds:F1} s après la désactivation");
        vm.ServerLabel.Should().Be("ANTENNE ARRÊTÉE");
        vm.DatabaseConnected.Should().BeTrue();
        lock (infos) infos.Should().NotContain(i => i.Contains("injoignable", StringComparison.OrdinalIgnoreCase));

        // 5. Remise en etat : la station est reactivee, le poste s'y rebranche.
        await api.PutAsync<StationHostingDto>($"/api/stations/{code}", new StationUpdateRequest(IsEnabled: true));
        (await Until(() => vm.AirHostingState is null && link.IsWebSocketConnected, 30_000)).Should().BeTrue("rebranche apres la reactivation");
        lock (infos) _out.WriteLine("Bandeaux : " + string.Join(" · ", infos));
    }
}
