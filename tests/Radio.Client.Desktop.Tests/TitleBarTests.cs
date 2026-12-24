using System.Net;
using System.Net.Http;
using System.Text;
using System.Text.Json;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Desktop.Views.Settings;
using Radio.Client.Desktop.Views.Shell;
using Radio.Client.Presentation.Settings;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;
using static Radio.Client.Desktop.Tests.TitleBarRig;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Barre de titre (ADR-0022, complement du 2026-11-07) : les stations du compte en une piste, avec leur etat ecrit, rangees dans l'ordre de ce poste (glisser, menu,
/// Paramètres), enregistre dans client.json ; la premiere ouvre le poste quand il n'a pas de derniere station ; rien ne deborde de 1280 a 1920 px.
/// </summary>
public sealed class TitleBarTests
{
    private static string[] Codes(TitleBarRig.Rig rig) => rig.Antenna.All.Select(c => c.Code).ToArray();
    private static StationChip Chip(TitleBarRig.Rig rig, string code) => rig.Antenna.All.Single(c => c.Code == code);

    // ------------------------------------------------------------------ regles de l'ordre

    [Fact]
    public void The_poste_order_comes_first_then_unknown_stations_in_server_order()
    {
        var server = new[] { "DEMO", "ROCK", "JAZZ", "NEW", "KIDS" };
        StationOrdering.Sort(server, s => s, new[] { "jazz", "GONE", "DEMO" }).Should().Equal("JAZZ", "DEMO", "ROCK", "NEW", "KIDS");
        StationOrdering.Sort(server, s => s, null).Should().Equal(server);
        StationOrdering.Sort(server, s => s, Array.Empty<string>()).Should().Equal(server);
    }

    [Fact]
    public void Reordering_keeps_the_place_of_stations_absent_from_this_account()
    {
        StationOrdering.Merge(new[] { "ROCK", "DEMO" }, new[] { "DEMO", "OTHER", "ROCK", "rock", " " }).Should().Equal("ROCK", "DEMO", "OTHER");
        StationOrdering.Clean(new[] { " A ", "a", "", "B" }).Should().Equal("A", "B");
        StationOrdering.Merge(Enumerable.Range(0, 300).Select(i => $"S{i}"), null).Should().HaveCount(StationOrdering.MaxCodes);
    }

    [Fact]
    public void A_file_without_order_or_with_a_messy_one_reads_cleanly()
    {
        ClientConfig.Parse("{\"serverUrl\":\"https://serveur:8443\"}").StationOrder.Should().BeEmpty();
        ClientConfig.Parse("{\"stationOrder\":null}").StationOrder.Should().BeEmpty();
        ClientConfig.Parse("{\"stationOrder\":[\"JAZZ\",\"jazz\",\"\",\"DEMO\"]}").StationOrder.Should().Equal("JAZZ", "DEMO");
    }

    [Fact]
    public void The_bar_shows_what_fits_and_always_the_open_station()
    {
        double[] w = { 60, 60, 60, 60 };
        StationStripFit.Count(w, 0, 300, 40, 2).Should().Be(4, "tout tient");
        StationStripFit.Count(w, 0, 200, 40, 2).Should().Be(2, "deux stations, puis « +2 »");
        StationStripFit.Count(w, 3, 200, 40, 2).Should().Be(2, "la station ouverte prend la derniere place visible");
        StationStripFit.Count(new double[] { 60, 60, 200 }, 2, 200, 40, 2).Should().Be(1, "une station ouverte large : elle seule, et « +2 »");
        StationStripFit.Count(w, 0, 10, 40, 2).Should().Be(1, "jamais moins que la station ouverte");
    }

    // ------------------------------------------------------------------ ranger par le view model

    [AvaloniaFact]
    public async Task First_left_and_right_reorder_the_bar_and_are_saved_on_this_poste()
    {
        await using var post = new DemoPost(1600, 900, UserRole.Admin);
        var rig = Live(post, Three);
        Codes(rig).Should().Equal("DEMO", "ROCK", "JAZZ");

        Chip(rig, "JAZZ").MoveFirst.Execute(null);
        Codes(rig).Should().Equal("JAZZ", "DEMO", "ROCK");
        rig.Stations.Select(s => s.Code).Should().Equal(new[] { "JAZZ", "DEMO", "ROCK" }, "la liste partagee avec l'ecran de connexion suit");
        Chip(rig, "JAZZ").MoveFirst.CanExecute(null).Should().BeFalse("deja la premiere");
        Chip(rig, "JAZZ").MoveEarlier.CanExecute(null).Should().BeFalse();
        Chip(rig, "ROCK").MoveLater.CanExecute(null).Should().BeFalse("deja la derniere");

        Chip(rig, "DEMO").MoveLater.Execute(null);
        Codes(rig).Should().Equal("JAZZ", "ROCK", "DEMO");
        Chip(rig, "ROCK").MoveEarlier.Execute(null);
        Codes(rig).Should().Equal("ROCK", "JAZZ", "DEMO");
        rig.Antenna.All.Select(c => c.Position).Should().Equal(1, 2, 3);

        post.Config.StationOrder.Should().Equal("ROCK", "JAZZ", "DEMO");
        ClientConfig.Load(post.Config.StoragePath).StationOrder.Should().Equal(new[] { "ROCK", "JAZZ", "DEMO" }, "client.json est reecrit tout de suite");
        rig.Calls.Should().BeEmpty("ranger ne change pas d'antenne");
        rig.Shell.Settings.Settings.IsDirty.Should().BeFalse("l'ordre n'est pas un reglage en attente d'Enregistrer");
    }

    [AvaloniaFact]
    public async Task A_saved_order_applies_with_new_stations_last_and_absent_ones_kept()
    {
        await using var post = new DemoPost(1600, 900, UserRole.Admin);
        post.Config.StationOrder = new() { "JAZZ", "GONE", "DEMO" };
        var rig = Live(post, Three.Append(Station("NEW", "Radio Nouvelle")));

        Codes(rig).Should().Equal("JAZZ", "DEMO", "ROCK", "NEW");
        Chip(rig, "NEW").MoveFirst.Execute(null);
        post.Config.StationOrder.Should().Equal("NEW", "JAZZ", "DEMO", "ROCK", "GONE");
    }

    [AvaloniaFact]
    public async Task After_a_restart_the_connect_screen_lists_the_order_and_proposes_the_first_without_a_last_station()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-titlebar-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            string path = Path.Combine(dir, "client.json");
            await using (var post = new DemoPost(1600, 900, UserRole.Admin))
            {
                post.Config.StoragePath = path;
                var rig = Live(post, Three);
                Chip(rig, "JAZZ").MoveFirst.Execute(null);
            }

            // Le poste redemarre : client.json relu, connexion au serveur (qui donne toujours ses stations dans son ordre, plus une nouvelle).
            var server = Three.Append(Station("NEW", "Radio Nouvelle")).ToArray();
            var config = ClientConfig.Load(path);
            config.StationOrder.Should().Equal("JAZZ", "DEMO", "ROCK");
            var connect = await LoggedIn(config, server);
            connect.Stations.Select(s => s.Code).Should().Equal("JAZZ", "DEMO", "ROCK", "NEW");
            connect.SelectedStation!.Code.Should().Be("JAZZ", "pas de derniere station : la premiere de l'ordre");

            config.LastStation = "ROCK";
            (await LoggedIn(config, server)).SelectedStation!.Code.Should().Be("ROCK", "la derniere station ouverte d'abord");

            config.LastStation = "RETIREE";
            (await LoggedIn(config, server)).SelectedStation!.Code.Should().Be("JAZZ", "la derniere station n'est plus au compte : la premiere de l'ordre");
        }
        finally { try { Directory.Delete(dir, recursive: true); } catch (Exception) { } }
    }

    private sealed class StubHandler(Func<HttpRequestMessage, HttpResponseMessage> route) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct) => Task.FromResult(route(request));
    }

    private static HttpResponseMessage Json(HttpStatusCode code, object body)
        => new(code) { Content = new StringContent(JsonSerializer.Serialize(body, body.GetType(), ApiClient.Json), Encoding.UTF8, "application/json") };

    private static string B64(string json) => Convert.ToBase64String(Encoding.UTF8.GetBytes(json)).TrimEnd('=').Replace('+', '-').Replace('/', '_');

    /// <summary>Connexion par le mot de passe a un serveur simule qui donne ces stations.</summary>
    private static async Task<ConnectViewModel> LoggedIn(ClientConfig config, StationSummaryDto[] stations)
    {
        config.ServerUrl = "https://serveur.exemple:8443";
        var exp = DateTimeOffset.UtcNow.AddHours(12).ToUnixTimeSeconds();
        string token = B64("{\"alg\":\"HS256\",\"typ\":\"JWT\"}") + "." + B64($"{{\"sub\":\"1\",\"name\":\"julie\",\"exp\":{exp}}}") + ".c2lnbmF0dXJl";
        var user = new UserDto(1, "julie", "Julie", UserRole.Host, true, Array.Empty<string>(), null);
        var connect = new ConnectViewModel(config, u => new ApiClient(u, handler: new StubHandler(r => r.RequestUri!.AbsolutePath switch
        {
            "/api/version" => Json(HttpStatusCode.OK, new ServerInfoDto("test", ContractVersion.Full, DateTime.UtcNow, stations.Select(s => s.Code).ToArray())),
            "/api/auth/login" => Json(HttpStatusCode.OK, new LoginResponse(token, DateTime.UtcNow.AddHours(12), user, stations, ContractVersion.Full, "test")),
            _ => Json(HttpStatusCode.NotFound, new ApiErrorDto("inconnu")),
        })))
        { Username = "julie", Password = "secret" };
        await connect.LoginCommand.ExecuteAsync(null);
        connect.HasError.Should().BeFalse(connect.Status);
        return connect;
    }

    // ------------------------------------------------------------------ etat de chaque station

    [AvaloniaFact]
    public async Task Each_station_says_its_state_in_words_never_by_colour_only()
    {
        await using var post = new DemoPost(1600, 900, UserRole.Admin);
        var many = Three.Append(Station("NEWS", "Radio Info", StationHostingStates.Error) with { StateReason = "démarrage en échec" })
            .Append(Station("KIDS", "Radio Kids", StationHostingStates.Starting)).Append(Station("OLD", "Ancien serveur") with { State = null });
        var rig = Live(post, many);

        var open = Chip(rig, "DEMO");
        open.IsOk.Should().BeTrue();
        open.StateLabel.Should().Be("À L'ANTENNE · AUTO");
        open.Tip.Should().Contain("l'antenne ouverte sur ce poste").And.Contain("À l'antenne en AUTO");
        open.AccessibleName.Should().Be("DEMO, À L'ANTENNE · AUTO, ouverte sur ce poste");

        Chip(rig, "ROCK").Indicator.Should().Be(new StationIndicator(Severity.Ok, false, "À L'ANTENNE", "à l'antenne sur le serveur"));
        Chip(rig, "JAZZ").IsHollow.Should().BeTrue("arretee : un anneau, pas un point");
        Chip(rig, "JAZZ").StateLabel.Should().Be("ARRÊTÉE");
        Chip(rig, "NEWS").IsError.Should().BeTrue();
        Chip(rig, "NEWS").Tip.Should().Contain("en erreur sur le serveur : démarrage en échec");
        Chip(rig, "KIDS").IsInfo.Should().BeTrue();
        Chip(rig, "KIDS").IsHollow.Should().BeTrue();
        Chip(rig, "OLD").IsUnknown.Should().BeTrue();
        Chip(rig, "OLD").StateLabel.Should().Be("ÉTAT INCONNU");

        // La station ouverte suit le poste : pause, silence, antenne arretee, liaison perdue.
        post.Main.IsPaused = true;
        open.StateLabel.Should().Be("EN PAUSE · AUTO");
        open.IsWarning.Should().BeTrue();
        post.Main.IsPaused = false;
        post.Main.SetAlert(Radio.Client.Presentation.Messaging.AlertKind.Silence, "SILENCE", true);
        open.StateLabel.Should().Be("SILENCE");
        open.IsError.Should().BeTrue();
        post.Main.SetAlert(Radio.Client.Presentation.Messaging.AlertKind.Silence, "SILENCE", false);
        post.Main.AirHostingState = StationHostingStates.Stopped;
        open.StateLabel.Should().Be("ARRÊTÉE");
        open.IsHollow.Should().BeTrue();
        post.Main.AirHostingState = null;
        post.Main.ServerConnected = false;
        open.StateLabel.Should().Be("SERVEUR PERDU");
        post.Main.ServerConnected = true;
        open.StateLabel.Should().Be("À L'ANTENNE · AUTO");

        // A l'ecran : l'infobulle et le nom accessible de chaque station ecrivent l'etat.
        post.Tick(3);
        foreach (var button in ChipButtons(post))
        {
            var chip = (StationChip)button.DataContext!;
            ToolTip.GetTip(button).Should().Be(chip.Tip);
            Avalonia.Automation.AutomationProperties.GetName(button).Should().Contain(chip.StateLabel);
        }
    }

    [AvaloniaFact]
    public async Task The_station_list_is_read_again_and_keeps_this_poste_s_order()
    {
        await using var post = new DemoPost(1600, 900, UserRole.Admin);
        post.Config.StationOrder = new() { "JAZZ", "DEMO", "ROCK" };
        var fresh = new List<StationSummaryDto> { Station("DEMO", "Radio Démo"), Station("JAZZ", "Radio Jazz"), Station("NEW", "Radio Nouvelle", StationHostingStates.Starting) };
        int reads = 0;
        var demo = post.Session;
        var live = new Radio.Client.Presentation.Session.StationSession(demo.Main, demo.Cartwall, demo.Cues, demo.Media, demo.Log, demo.VoiceTracks, demo.Airchecks, isDemo: false, demo.StationId,
            "DEMO", "admin", LegacyRoles.Access(UserRole.Admin, null), new Uri("https://serveur.exemple:8443"))
        { MediaCues = demo.MediaCues, MediaPfl = demo.MediaPfl };
        var list = new System.Collections.ObjectModel.ObservableCollection<StationSummaryDto>(Three);
        var shell = new ShellViewModel(live, post.Clock, post.Toasts, post.Dialogs, new DemoPost.RecordingBrowser(), null,
            new ShellOptions(post.DialogService, post.Files, post.Clipboard, post.DataDir)
            {
                Folders = post.Folders,
                Config = post.Config,
                Devices = new DemoPost.FakeDevices(),
                SystemReducesMotion = () => true,
                Antenna = new AntennaSwitchOptions(list, (_, _) => Task.FromResult<string?>(null), null, _ => { reads++; return Task.FromResult<IReadOnlyList<StationSummaryDto>>(fresh); }),
            });
        post.Root.Page = shell;
        post.Tick(3);
        var antenna = shell.Antenna!;
        antenna.All.Select(c => c.Code).Should().Equal("JAZZ", "DEMO", "ROCK");
        var jazz = antenna.All[0];
        jazz.IsHollow.Should().BeTrue("arretee a la connexion");

        // Toutes les 30 s : JAZZ tourne de nouveau, ROCK a quitte le compte, NEW arrive (a la fin : elle n'est pas rangee).
        post.Clock.Advance(AntennaSwitcherViewModel.StationsRefresh);
        post.Tick(3);
        reads.Should().Be(1);
        antenna.All.Select(c => c.Code).Should().Equal("JAZZ", "DEMO", "NEW");
        antenna.All[0].Should().BeSameAs(jazz, "la meme station reste le meme objet : rien ne clignote");
        jazz.IsOk.Should().BeTrue();
        antenna.All[2].IsInfo.Should().BeTrue();
        list.Select(s => s.Code).Should().Equal("JAZZ", "DEMO", "NEW");
    }

    // ------------------------------------------------------------------ a l'ecran : glisser, cliquer, menu, Paramètres

    private static List<Button> ChipButtons(DemoPost post)
        => post.Find<ItemsControl>("StationChips")!.GetVisualDescendants().OfType<Button>().Where(b => b.IsEffectivelyVisible && b.DataContext is StationChip).ToList();

    private static Button ButtonOf(DemoPost post, string code) => ChipButtons(post).Single(b => ((StationChip)b.DataContext!).Code == code);

    private static Point At(DemoPost post, Control control, double fx) => control.TranslatePoint(new Point(control.Bounds.Width * fx, control.Bounds.Height / 2), post.Window)!.Value;

    private static ShellView ShellViewOf(DemoPost post) => post.Window.GetVisualDescendants().OfType<ShellView>().First();

    [AvaloniaFact]
    public async Task Dragging_a_station_sideways_shows_a_marker_and_drops_it_there_without_switching()
    {
        await using var post = new DemoPost(1600, 900, UserRole.Admin);
        var rig = Live(post, Three);
        var view = ShellViewOf(post);

        var jazz = ButtonOf(post, "JAZZ");
        var demo = ButtonOf(post, "DEMO");
        var from = At(post, jazz, 0.5);
        post.Window.MouseDown(from, MouseButton.Left);
        post.Window.MouseMove(from + new Point(-4, 0), RawInputModifiers.LeftMouseButton);
        view.StationDrag.IsDragging.Should().BeFalse("sous le seuil, un clic reste un clic");
        post.Window.MouseMove(from + new Point(-12, 0), RawInputModifiers.LeftMouseButton);
        view.StationDrag.IsDragging.Should().BeTrue();
        post.Window.MouseMove(At(post, demo, 0.2), RawInputModifiers.LeftMouseButton);
        post.Tick(2);
        view.StationDrag.Mark.Should().NotBeNull();
        ((StationChip)view.StationDrag.Mark!.Value.Item).Code.Should().Be("DEMO");
        view.StationDrag.Mark!.Value.After.Should().BeFalse("moitie gauche : avant");
        jazz.Classes.Should().Contain("dragging");
        Shot(post, "glisser-une-station");

        post.Window.MouseUp(At(post, demo, 0.2), MouseButton.Left);
        post.Tick(3);
        Codes(rig).Should().Equal("JAZZ", "DEMO", "ROCK");
        rig.Calls.Should().BeEmpty("un glisser ne clique pas : on reste sur l'antenne ouverte");
        view.StationDrag.Mark.Should().BeNull();
        post.Config.StationOrder.Should().Equal("JAZZ", "DEMO", "ROCK");
        ButtonOf(post, "JAZZ").Classes.Should().NotContain("dragging");

        // Apres la derniere : moitie droite de la derniere station.
        var first = ButtonOf(post, "JAZZ");
        var last = ButtonOf(post, "ROCK");
        post.Window.MouseDown(At(post, first, 0.5), MouseButton.Left);
        post.Window.MouseMove(At(post, first, 0.5) + new Point(12, 0), RawInputModifiers.LeftMouseButton);
        post.Window.MouseMove(At(post, last, 0.9), RawInputModifiers.LeftMouseButton);
        post.Window.MouseUp(At(post, last, 0.9), MouseButton.Left);
        post.Tick(3);
        Codes(rig).Should().Equal("DEMO", "ROCK", "JAZZ");
    }

    [AvaloniaFact]
    public async Task A_click_still_switches_and_a_drop_in_place_changes_nothing()
    {
        await using var post = new DemoPost(1600, 900, UserRole.Admin);
        var rig = Live(post, Three);

        var rock = ButtonOf(post, "ROCK");
        post.Window.MouseDown(At(post, rock, 0.5), MouseButton.Left);
        post.Window.MouseUp(At(post, rock, 0.5), MouseButton.Left);
        post.Tick(3);
        rig.Calls.Should().Equal(("ROCK", false));
        rig.Calls.Clear();

        // Lacher ROCK juste avant JAZZ (sa voisine de droite) : sa place ne change pas, aucun repere, rien d'enregistre.
        var jazz = ButtonOf(post, "JAZZ");
        post.Window.MouseDown(At(post, rock, 0.5), MouseButton.Left);
        post.Window.MouseMove(At(post, rock, 0.5) + new Point(12, 0), RawInputModifiers.LeftMouseButton);
        post.Window.MouseMove(At(post, jazz, 0.1), RawInputModifiers.LeftMouseButton);
        ShellViewOf(post).StationDrag.Mark.Should().BeNull();
        post.Window.MouseUp(At(post, jazz, 0.1), MouseButton.Left);
        post.Tick(3);
        Codes(rig).Should().Equal("DEMO", "ROCK", "JAZZ");
        rig.Calls.Should().BeEmpty();
        post.Config.StationOrder.Should().BeEmpty("rien n'a bouge, rien n'est range");
    }

    [AvaloniaFact]
    public async Task The_context_menu_puts_first_shifts_and_opens_the_order_in_settings()
    {
        await using var post = new DemoPost(1600, 900, UserRole.Admin);
        var rig = Live(post, Three);

        var button = ButtonOf(post, "JAZZ");
        var menu = button.ContextMenu!;
        menu.Open(button);
        post.Tick(2);
        var items = menu.Items.OfType<MenuItem>().ToList();
        items.Select(i => i.Header).Should().Equal("Mettre en premier", "Décaler à gauche", "Décaler à droite", "Ordre des stations…");
        var openSettings = items[3].Command!;
        items[0].Command!.Execute(null);
        menu.Close();
        post.Tick(2);
        Codes(rig).Should().Equal("JAZZ", "DEMO", "ROCK");

        openSettings.Execute(null);
        post.Tick(3);
        rig.Shell.CurrentScreen.Should().BeSameAs(rig.Shell.Settings);
        rig.Shell.Settings.SelectedPage.Should().Be(PosteSettingsPage.Connection);
        rig.Shell.Palette.Query = "ordre des stations";
        rig.Shell.Palette.Results.Select(r => r.Title).Should().Contain("Changer l'ordre des stations");
    }

    [AvaloniaFact]
    public async Task The_more_list_names_the_other_stations_with_their_state_and_closes_on_a_choice()
    {
        await using var post = new DemoPost(1280, 720, UserRole.Admin);
        var rig = Live(post, Many);
        rig.Antenna.HasOverflow.Should().BeTrue();
        var more = post.Find<Button>("StationMore")!;
        post.Window.MouseDown(At(post, more, 0.5), MouseButton.Left);
        post.Window.MouseUp(At(post, more, 0.5), MouseButton.Left);
        post.Tick(4);
        var flyout = (Flyout)more.Flyout!;
        flyout.IsOpen.Should().BeTrue();

        var panel = (Control)flyout.Content!;
        var popup = TopLevel.GetTopLevel(panel)!;
        var rows = panel.GetVisualDescendants().OfType<Button>().Where(b => b.DataContext is StationChip && b.Classes.Contains("stationrow")).ToList();
        rows.Select(b => ((StationChip)b.DataContext!).Code).Should().Equal(rig.Antenna.Overflow.Select(c => c.Code));
        var news = rows.Single(b => ((StationChip)b.DataContext!).Code == "NEWS");
        news.GetVisualDescendants().OfType<TextBlock>().Select(t => t.Text).Should().Contain(new[] { "NEWS", "Radio Info", "EN ERREUR" }, "l'etat s'ecrit a cote du point");
        using (var frame = popup.CaptureRenderedFrame())
        {
            Directory.CreateDirectory(TitleBarRig.ShotsDir);
            frame?.Save(Path.Combine(TitleBarRig.ShotsDir, "liste-autres-stations.png"));
        }

        var target = rows.First(b => !((StationChip)b.DataContext!).IsCurrent);
        string code = ((StationChip)target.DataContext!).Code;
        var at = target.TranslatePoint(new Point(target.Bounds.Width / 2, target.Bounds.Height / 2), popup)!.Value;
        popup.MouseDown(at, MouseButton.Left);
        popup.MouseUp(at, MouseButton.Left);
        post.Tick(4);
        rig.Calls.Should().Equal((code, false));
        flyout.IsOpen.Should().BeFalse("la liste se ferme sur un choix");
    }

    [AvaloniaFact]
    public async Task Settings_lists_the_stations_in_order_with_up_down_first_and_drag()
    {
        await using var post = new DemoPost(1600, 900, UserRole.Admin);
        var rig = Live(post, Three);
        rig.Antenna.OpenOrderSettingsCommand.Execute(null);
        post.Tick(4);

        var list = post.Find<ListBox>("StationOrderList")!;
        list.IsEffectivelyVisible.Should().BeTrue();
        var hint = post.Find<TextBlock>("StationOrderHint")!;
        hint.Text.Should().Contain("Glissez une station");
        Shot(post, "parametres-ordre-des-stations");

        rig.Shell.Settings.Stations!.All[2].MoveFirst.Execute(null);
        post.Tick(2);
        Codes(rig).Should().Equal("JAZZ", "DEMO", "ROCK");
        list.ItemsSource!.Cast<StationChip>().Select(c => c.Code).Should().Equal(new[] { "JAZZ", "DEMO", "ROCK" }, "Paramètres et la barre de titre rangent la meme liste");

        // Glisser une ligne vers le bas (aide de glisser des listes du poste).
        var rows = list.GetRealizedContainers().OfType<ListBoxItem>().ToList();
        var top = rows[0].TranslatePoint(new Point(rows[0].Bounds.Width * 0.4, rows[0].Bounds.Height / 2), post.Window)!.Value;
        var bottom = rows[2].TranslatePoint(new Point(rows[2].Bounds.Width * 0.4, rows[2].Bounds.Height - 3), post.Window)!.Value;
        post.Window.MouseDown(top, MouseButton.Left);
        post.Window.MouseMove(top + new Point(0, 12), RawInputModifiers.LeftMouseButton);
        post.Window.MouseMove(bottom, RawInputModifiers.LeftMouseButton);
        post.Window.MouseUp(bottom, MouseButton.Left);
        post.Tick(3);
        Codes(rig).Should().Equal("DEMO", "ROCK", "JAZZ");
        post.Config.StationOrder.Should().Equal("DEMO", "ROCK", "JAZZ");
        rig.Shell.Settings.Settings.IsDirty.Should().BeFalse("rien n'attend Enregistrer");
    }

    [AvaloniaFact]
    public async Task In_demonstration_settings_say_there_is_nothing_to_order()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("parametres");
        post.Tick(3);
        post.Find<ListBox>("StationOrderList")!.IsEffectivelyVisible.Should().BeFalse();
        post.Shell.Settings.StationOrderHint.Should().Contain("démonstration");
    }

    // ------------------------------------------------------------------ rien ne deborde

    public static TheoryData<int, int, string> Sizes()
    {
        var data = new TheoryData<int, int, string>();
        foreach (var (w, h) in new[] { (1280, 720), (1600, 900), (1920, 1080) })
            foreach (var set in new[] { "1", "3", "3-longs", "9" })
                data.Add(w, h, set);
        return data;
    }

    [AvaloniaTheory]
    [MemberData(nameof(Sizes))]
    public async Task Nothing_overflows_or_overlaps_and_every_station_is_reachable(int width, int height, string set)
    {
        var stations = set switch { "1" => One, "3" => Three, "3-longs" => ThreeLong, _ => Many };
        await using var post = new DemoPost(width, height, UserRole.Admin);
        var rig = Live(post, stations);
        foreach (string screen in new[] { "antenne", "mediatheque" })
        {
            rig.Shell.Navigate(screen);
            post.Tick(4);
            string where = $"{set} station(s), {width} px, {screen}";
            var grid = post.Find<Grid>("TitleGrid")!;
            var groups = new[] { "IdentityBlock", "StationSwitcher", "AntennaGroup", "OnAirStrip", "ToolsGroup", "ConnectionGroup", "ClockGroup", "SignOutButton" }
                .Select(n => post.Find<Control>(n)!).Where(c => c.IsEffectivelyVisible)
                .Select(c => (c.Name, Left: c.TranslatePoint(default, grid)!.Value.X, Right: c.TranslatePoint(new Point(c.Bounds.Width, 0), grid)!.Value.X))
                .OrderBy(g => g.Left).ToList();
            for (int i = 1; i < groups.Count; i++)
                groups[i].Left.Should().BeGreaterThanOrEqualTo(groups[i - 1].Right - 0.5, $"{where} : {groups[i].Name} chevauche {groups[i - 1].Name}");
            groups[^1].Right.Should().BeLessThanOrEqualTo(grid.Bounds.Width + 0.5, $"{where} : {groups[^1].Name} sort de la barre");
            if (screen == "mediatheque") groups.Select(g => g.Name).Should().Contain("OnAirStrip", $"{where} : le rappel de l'antenne a sa place");
            if (stations.Length == 3 && width >= 1600) rig.Antenna.HasOverflow.Should().BeFalse($"{where} : trois stations tiennent a partir de 1600 px");
            if (stations == Three && screen == "antenne") rig.Antenna.HasOverflow.Should().BeFalse($"{where} : trois codes courts tiennent des 1280 px sur l'ecran Antenne");

            if (stations.Length > 1)
            {
                rig.Antenna.Chips.Should().Contain(c => c.IsCurrent, where);
                (rig.Antenna.Chips.Count + rig.Antenna.Overflow.Count).Should().Be(stations.Length, $"{where} : chaque station est dans la barre ou derriere « +N »");
                ChipButtons(post).Should().HaveCount(rig.Antenna.Chips.Count, where);
                post.Find<Button>("StationMore")!.IsEffectivelyVisible.Should().Be(rig.Antenna.HasOverflow, where);
                // Un code de station se lit en entier.
                foreach (var code in post.Find<ItemsControl>("StationChips")!.GetVisualDescendants().OfType<TextBlock>().Where(t => t.Classes.Contains("stationcode")))
                    code.TextLayout.TextLines.Should().NotContain(l => l.HasCollapsed, $"{where} : {code.Text} coupe");
            }
        }
    }
}
