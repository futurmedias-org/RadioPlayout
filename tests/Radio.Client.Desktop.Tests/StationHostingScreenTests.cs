using System.Net;
using System.Net.Http;
using System.Text;
using System.Text.Json;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Hebergement des stations (contrat 1.15, ADR-0049 du serveur) a l'ecran, rendu headless : la liste des stations de l'ecran de connexion avec
/// l'etat de chaque antenne (À L'ANTENNE, DÉMARRAGE, ARRÊTÉE, EN ERREUR) et sa raison, la phrase sous la liste pour une station arretee ; un
/// poste relie dont l'antenne est arretee sur le serveur : puce « ANTENNE ARRÊTÉE » dans la barre de titre et la bande d'etat (jamais
/// « SERVEUR PERDU » ni « BASE PERDUE »), etat vide de l'ecran Antenne avec le lien vers la page Stations de l'administration. Captures
/// 1600 × 900 dans RADIO_SHOTS_DIR_HOSTING.
/// </summary>
public sealed class StationHostingScreenTests
{
    private static IEnumerable<T> Shown<T>(Visual root) where T : Control
        => root.GetVisualDescendants().OfType<T>().Where(c => c.IsEffectivelyVisible && c.Bounds.Width > 0 && c.Bounds.Height > 0);

    private static List<string> Texts(Visual root) => Shown<TextBlock>(root).Select(t => t.Text ?? "").ToList();

    /// <summary>L'ecran Antenne affiche (les noms « Body », « Top » existent aussi dans d'autres ecrans).</summary>
    private static Radio.Client.Desktop.Views.Antenne.AntenneScreenView Antenna(DemoPost post)
        => post.Window.GetVisualDescendants().OfType<Radio.Client.Desktop.Views.Antenne.AntenneScreenView>().Single();

    private sealed class StubHandler : HttpMessageHandler
    {
        private readonly Func<HttpRequestMessage, HttpResponseMessage> _route;
        public StubHandler(Func<HttpRequestMessage, HttpResponseMessage> route) => _route = route;
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct) => Task.FromResult(_route(request));
    }

    private static HttpResponseMessage Json(HttpStatusCode code, object body)
        => new(code) { Content = new StringContent(JsonSerializer.Serialize(body, body.GetType(), ApiClient.Json), Encoding.UTF8, "application/json") };

    [AvaloniaFact]
    public async Task The_connect_screen_shows_the_state_of_each_antenna_and_explains_a_stopped_one()
    {
        await using var post = new DemoPost(1600, 900);
        var stations = new[]
        {
            new StationSummaryDto(1, "RADIO", "Radio", "Europe/Paris", true, 1200, true, StationHostingStates.OnAir, null, "https://flux.exemple/radio"),
            new StationSummaryDto(2, "AUTRE", "Autre radio", "Europe/Paris", true, 640, false, StationHostingStates.Starting, null, null),
            new StationSummaryDto(3, "TEST-1", "Radio Test", "Europe/Paris", true, 12, false, StationHostingStates.Stopped, "hors de la liste des stations de ce serveur (RADIO_STATIONS=RADIO,AUTRE)", null),
            new StationSummaryDto(4, "TEST-2", "Radio Test 2", "Europe/Paris", true, 0, false, StationHostingStates.Error, "démarrage en échec : aucune sortie audio", null),
        };
        var handler = new StubHandler(r => r.RequestUri!.AbsolutePath switch
        {
            "/api/version" => Json(HttpStatusCode.OK, new ServerInfoDto("0.1.0-test", ContractVersion.Full, DateTime.UtcNow, stations.Select(s => s.Code).ToArray())),
            "/api/auth/login" => Json(HttpStatusCode.OK, new LoginResponse("jeton", DateTime.UtcNow.AddHours(12),
                new UserDto(1, "admin", "Administrateur", UserRole.Admin, true, Array.Empty<string>(), null), stations, ContractVersion.Full, "0.1.0-test")),
            "/api/stations" => Json(HttpStatusCode.OK, stations),
            _ => Json(HttpStatusCode.NotFound, new ApiErrorDto("inconnu")),
        });
        post.Config.ServerUrl = "https://serveur.exemple:8443";
        post.Config.LastStation = "TEST-1";
        var connect = new ConnectViewModel(post.Config, u => new ApiClient(u, handler: handler)) { Username = "admin", Password = "secret" };
        var login = connect.LoginCommand.ExecuteAsync(null);
        post.Wait(login);
        connect.HasError.Should().BeFalse(connect.Status);
        post.Root.Page = connect;
        post.Tick(5);

        var texts = Texts(post.Window);
        foreach (var pill in new[] { "À L'ANTENNE", "DÉMARRAGE", "ARRÊTÉE", "EN ERREUR" }) texts.Should().Contain(pill);
        texts.Should().Contain("démarrage en échec : aucune sortie audio");
        post.Find<Border>("SelectedHostingNote")!.IsEffectivelyVisible.Should().BeTrue("TEST-1 est choisie et arretee");
        texts.Should().Contain(t => t.StartsWith("L'antenne de TEST-1 est arrêtée sur le serveur"));
        texts.Should().Contain("Ouvrir l'antenne TEST-1");
        new FileInfo(post.ShotHosting("connexion-etats-1600x900")).Length.Should().BeGreaterThan(20_000);
    }

    /// <summary>Le poste de demonstration presente comme relie (station TEST-1, administrateur, serveur) : la coquille d'un poste relie, sans reseau.</summary>
    private static ShellViewModel LiveShell(DemoPost post, string code = "TEST-1", UserRole role = UserRole.Admin, DemoPost.RecordingBrowser? browser = null)
    {
        var demo = post.Session;
        var live = new StationSession(demo.Main, demo.Cartwall, demo.Cues, demo.Media, demo.Log, demo.VoiceTracks, demo.Airchecks, isDemo: false, demo.StationId, code, "admin", LegacyRoles.Access(role, null),
            new Uri("https://serveur.exemple:8443"))
        {

            MediaCues = demo.MediaCues,
            MediaPfl = demo.MediaPfl,
        };
        demo.Main.StationName = "RADIO TEST";
        demo.Main.ServerEncrypted = true;
        return new ShellViewModel(live, post.Clock, post.Toasts, post.Dialogs, browser ?? new DemoPost.RecordingBrowser(), null,
            new ShellOptions(post.DialogService, post.Files, post.Clipboard, post.DataDir) { Folders = post.Folders, Config = post.Config, Devices = new DemoPost.FakeDevices(), SystemReducesMotion = () => true });
    }

    [AvaloniaFact]
    public async Task A_stopped_antenna_shows_its_state_in_the_bars_and_an_empty_state_on_the_antenna_screen()
    {
        await using var post = new DemoPost(1600, 900);
        var browser = new DemoPost.RecordingBrowser();
        var shell = LiveShell(post, browser: browser);
        post.Main.AirHostingReason = "station désactivée";
        post.Main.AirHostingState = StationHostingStates.Stopped;
        post.Root.Page = shell;
        post.Tick(10);

        // Barre de titre et bande d'etat : l'etat de la station, pas une panne.
        shell.ConnectionLabel.Should().Be("ANTENNE ARRÊTÉE");
        shell.ConnectionIconKey.Should().Be("Icon.circle-stop");
        shell.ConnectionDetail.Should().Contain("station désactivée");
        shell.Status.Chips.Select(c => c.Label).Should().Contain(new[] { "ANTENNE ARRÊTÉE", "BASE OK" }).And.NotContain(new[] { "SERVEUR PERDU", "BASE PERDUE" });
        shell.Status.SummaryText.Should().Be("1 ALERTE TECHNIQUE");
        var texts = Texts(post.Window);
        texts.Should().Contain("ANTENNE ARRÊTÉE");
        texts.Should().NotContain("SERVEUR PERDU").And.NotContain("BASE PERDUE");

        // Ecran Antenne : l'etat vide a la place de la playlist et des decks, avec le lien vers la page Stations.
        Antenna(post).FindControl<Border>("AirNotHosted")!.IsEffectivelyVisible.Should().BeTrue();
        Antenna(post).FindControl<Grid>("Body")!.IsEffectivelyVisible.Should().BeFalse();
        texts.Should().Contain("Antenne arrêtée sur le serveur");
        texts.Should().Contain("L'antenne de TEST-1 ne tourne pas sur le serveur : station désactivée. Elle démarre depuis l'administration (Stations).");
        var open = Antenna(post).FindControl<Button>("OpenStationsAdminButton")!;
        open.IsEffectivelyVisible.Should().BeTrue("administrateur relie");
        new FileInfo(post.ShotHosting("antenne-arretee-1600x900")).Length.Should().BeGreaterThan(20_000);
        open.Command!.Execute(null);
        browser.Opened.Should().Equal(new Uri("https://serveur.exemple:8443/admin/stations"));

        // Raison d'une erreur de demarrage, en rouge-rose ; puis l'antenne tourne : l'ecran revient tel quel.
        post.Main.AirHostingReason = "démarrage en échec : aucune sortie audio";
        post.Main.AirHostingState = StationHostingStates.Error;
        post.Tick(5);
        shell.ConnectionLabel.Should().Be("ANTENNE EN ERREUR");
        shell.ConnectionSeverity.Should().Be(Severity.Error);
        shell.Status.Chips.Single(c => c.Key == "server").Severity.Should().Be(Severity.Error);
        Texts(post.Window).Should().Contain("L'antenne de TEST-1 n'a pas pu démarrer sur le serveur : démarrage en échec : aucune sortie audio. Un nouvel essai se demande depuis l'administration (Stations).");
        new FileInfo(post.ShotHosting("antenne-en-erreur-1600x900")).Length.Should().BeGreaterThan(20_000);

        post.Main.AirHostingState = null;
        post.Main.AirHostingReason = null;
        post.Tick(5);
        Antenna(post).FindControl<Border>("AirNotHosted")!.IsEffectivelyVisible.Should().BeFalse();
        Antenna(post).FindControl<Grid>("Body")!.IsEffectivelyVisible.Should().BeTrue();
        shell.ConnectionLabel.Should().Be("SERVEUR OK · CHIFFRÉ");
    }

    [AvaloniaFact]
    public async Task An_animator_sees_the_state_without_the_administration_link()
    {
        await using var post = new DemoPost(1600, 900);
        var shell = LiveShell(post, role: UserRole.Host);
        post.Main.AirHostingState = StationHostingStates.Starting;
        post.Root.Page = shell;
        post.Tick(10);

        shell.ConnectionLabel.Should().Be("ANTENNE EN DÉMARRAGE");
        Texts(post.Window).Should().Contain("L'antenne de TEST-1 démarre sur le serveur. Ce poste s'y branche tout seul dès qu'elle tourne.");
        Antenna(post).FindControl<Button>("OpenStationsAdminButton")!.IsEffectivelyVisible.Should().BeFalse("reserve aux administrateurs");
    }
}
