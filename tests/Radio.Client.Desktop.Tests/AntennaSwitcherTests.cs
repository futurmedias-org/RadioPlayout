using System.Collections.ObjectModel;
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
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Changer de station et de mode depuis la barre de titre, rendu headless : un clic suffit en telecommande, tout geste qui touche l'antenne se confirme, on ne quitte jamais une antenne
/// avec le micro ouvert. Et la reouverture elle-meme : la nouvelle session se prepare avant que l'ancienne ne se ferme, un refus du serveur ne change rien.
/// </summary>
public sealed class AntennaSwitcherTests
{
    private static StationSummaryDto Station(string code, string name, string state = StationHostingStates.OnAir)
        => new(code.GetHashCode(StringComparison.Ordinal) & 0xFFFF, code, name, "Europe/Paris", true, 10, true, state);

    private sealed class Rig
    {
        public required ShellViewModel Shell { get; init; }
        public required StationSession Session { get; init; }
        public required List<(string Code, bool StudioLocal)> Calls { get; init; }
        public AntennaSwitcherViewModel Antenna => Shell.Antenna!;
        public string? Refusal { get; set; }
        public int SignedOut { get; set; }
    }

    private static Rig Live(DemoPost post, IEnumerable<StationSummaryDto> stations, UserRole role = UserRole.Host, string code = "RADIO")
    {
        var demo = post.Session;
        var live = new StationSession(demo.Main, demo.Cartwall, demo.Cues, demo.Media, demo.Log, demo.VoiceTracks, demo.Airchecks, isDemo: false, demo.StationId, code, "julie", LegacyRoles.Access(role, null),
            new Uri("https://serveur.exemple:8443"))
        { MediaCues = demo.MediaCues, MediaPfl = demo.MediaPfl };
        demo.Main.StationName = "RADIO";
        var calls = new List<(string, bool)>();
        Rig rig = null!;
        var shell = new ShellViewModel(live, post.Clock, post.Toasts, post.Dialogs, new DemoPost.RecordingBrowser(), null,
            new ShellOptions(post.DialogService, post.Files, post.Clipboard, post.DataDir)
            {
                Folders = post.Folders,
                Config = post.Config,
                Devices = new DemoPost.FakeDevices(),
                SystemReducesMotion = () => true,
                Antenna = new AntennaSwitchOptions(new ObservableCollection<StationSummaryDto>(stations), (s, local) =>
                {
                    calls.Add((s.Code, local));
                    return Task.FromResult(rig.Refusal);
                }, () => { rig.SignedOut++; return Task.CompletedTask; }),
            });
        rig = new Rig { Shell = shell, Session = live, Calls = calls };
        post.Root.Page = shell;
        post.Tick(5);
        return rig;
    }

    private static readonly StationSummaryDto[] Three = { Station("RADIO", "Radio"), Station("ROCK", "Radio Rock"), Station("JAZZ", "Radio Jazz", StationHostingStates.Stopped) };

    private static List<Button> Chips(DemoPost post)
        => post.Find<ItemsControl>("StationChips")!.GetVisualDescendants().OfType<Button>().Where(b => b.IsEffectivelyVisible).ToList();

    private static void Answer(DemoPost post, bool confirm)
    {
        post.Tick(2);
        var dialog = post.Dialogs.Current ?? throw new Xunit.Sdk.XunitException("aucune confirmation ouverte");
        if (confirm) dialog.ConfirmCommand.Execute(null);
        else dialog.CancelCommand.Execute(null);
        post.Tick(2);
    }

    [AvaloniaFact]
    public async Task In_remote_one_click_changes_station_without_any_question()
    {
        await using var post = new DemoPost(1600, 900);
        var rig = Live(post, Three);

        var chips = Chips(post);
        chips.Select(b => ((StationChip)b.DataContext!).Code).Should().Equal("RADIO", "ROCK", "JAZZ");
        chips[0].Classes.Should().Contain("current");
        chips[1].Classes.Should().NotContain("current");

        chips[0].Command!.Execute(null);
        post.Tick(2);
        rig.Calls.Should().BeEmpty("la station ouverte : rien a faire");

        chips[1].Command!.Execute(null);
        post.Tick(2);
        post.Dialogs.Current.Should().BeNull("rien ne change a l'antenne, aucune question");
        rig.Calls.Should().Equal(("ROCK", false));
        new FileInfo(post.ShotHosting("barre-stations-1600")).Length.Should().BeGreaterThan(20_000);
    }

    [AvaloniaFact]
    public async Task The_title_bar_holds_at_1280_with_stations_and_mode()
    {
        await using var post = new DemoPost(1280, 720);
        Live(post, Three);
        post.Find<ItemsControl>("StationChips")!.IsEffectivelyVisible.Should().BeTrue();
        post.Find<Button>("UseStudioButton")!.IsEffectivelyVisible.Should().BeTrue();
        post.Find<Button>("SignOutButton")!.IsEffectivelyVisible.Should().BeTrue("« Se déconnecter » reste visible à 1280 px, en icône");
        new FileInfo(post.ShotHosting("barre-stations-1280")).Length.Should().BeGreaterThan(20_000);

        var bar = post.Find<Border>("TitleBar")!;
        foreach (var name in new[] { "UseStudioButton", "SignOutButton", "PaletteButton" })
        {
            var control = post.Find<Control>(name)!;
            var right = control.TranslatePoint(new Point(control.Bounds.Width, 0), bar)!.Value.X;
            right.Should().BeLessThanOrEqualTo(bar.Bounds.Width, $"{name} reste dans la barre");
        }
    }

    [AvaloniaFact]
    public async Task A_single_station_shows_no_choice_and_the_mode_stays_available()
    {
        await using var post = new DemoPost(1600, 900);
        var rig = Live(post, new[] { Station("RADIO", "Radio") });

        post.Find<ItemsControl>("StationChips")!.IsEffectivelyVisible.Should().BeFalse();
        post.Find<Button>("UseStudioButton")!.IsEffectivelyVisible.Should().BeTrue();
        rig.Antenna.HasChoice.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Demo_has_neither_stations_nor_mode()
    {
        await using var post = new DemoPost(1600, 900);
        post.Find<StackPanel>("AirModeSwitch")!.IsEffectivelyVisible.Should().BeFalse();
        post.Find<ItemsControl>("StationChips")!.IsEffectivelyVisible.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Taking_the_air_is_confirmed_and_opens_the_same_station_in_studio_local()
    {
        await using var post = new DemoPost(1600, 900);
        var rig = Live(post, Three);

        var refuse = rig.Antenna.UseStudioCommand.ExecuteAsync(null);
        Answer(post, confirm: false);
        post.Wait(refuse);
        rig.Calls.Should().BeEmpty("« Rester en télécommande »");

        var accept = rig.Antenna.UseStudioCommand.ExecuteAsync(null);
        post.Tick(2);
        post.Dialogs.Current!.Request.Question.Should().Contain("Prendre l'antenne de RADIO");
        Answer(post, confirm: true);
        post.Wait(accept);
        rig.Calls.Should().Equal(("RADIO", true));
    }

    [AvaloniaFact]
    public async Task Giving_the_air_back_is_confirmed_and_leaving_a_held_station_always_opens_in_remote()
    {
        await using var post = new DemoPost(1600, 900);
        var rig = Live(post, Three);
        rig.Session.HoldsAir = () => true;
        post.Tick(40); // la barre relit l'etat chaque seconde
        rig.Antenna.IsStudioLocal.Should().BeTrue();
        post.Find<Button>("UseStudioButton")!.Classes.Should().Contain("current");

        var release = rig.Antenna.UseRemoteCommand.ExecuteAsync(null);
        post.Tick(2);
        post.Dialogs.Current!.Request.Verb.Should().Be("Rendre l'antenne");
        Answer(post, confirm: true);
        post.Wait(release);
        rig.Calls.Should().Equal(("RADIO", false));
        rig.Calls.Clear();

        var leave = rig.Antenna.OpenAsync(Three[1]);
        post.Tick(2);
        post.Dialogs.Current!.Request.Detail.Should().Contain("télécommande", "aucune antenne n'est jamais prise sans l'avoir demandé");
        Answer(post, confirm: false);
        post.Wait(leave);
        rig.Calls.Should().BeEmpty("« Rester à l'antenne »");

        var confirmed = rig.Antenna.OpenAsync(Three[1]);
        Answer(post, confirm: true);
        post.Wait(confirmed);
        rig.Calls.Should().Equal(("ROCK", false));
    }

    [AvaloniaFact]
    public async Task An_open_microphone_blocks_any_change_of_antenna()
    {
        await using var post = new DemoPost(1600, 900);
        var rig = Live(post, Three);
        post.Main.IsMicOpen = true;

        var move = rig.Antenna.OpenAsync(Three[1]);
        post.Tick(2);
        post.Dialogs.Current!.Request.Question.Should().Contain("Micro ouvert");
        post.Dialogs.Current!.ConfirmCommand.Execute(null);
        post.Wait(move);
        rig.Calls.Should().BeEmpty("le geste couperait ce qui part à l'antenne");
    }

    [AvaloniaFact]
    public async Task An_observer_stays_in_remote()
    {
        await using var post = new DemoPost(1600, 900);
        var rig = Live(post, Three, UserRole.Observer);

        post.Find<Button>("UseStudioButton")!.IsEffectivelyVisible.Should().BeFalse();
        rig.Antenna.CanChooseMode.Should().BeFalse();
        Chips(post).Should().HaveCount(3, "changer de station reste possible");
    }

    [AvaloniaFact]
    public async Task A_refusal_from_the_server_is_said_and_nothing_changes()
    {
        await using var post = new DemoPost(1600, 900);
        var rig = Live(post, Three);
        rig.Refusal = "La session a expiré : reconnectez-vous.";

        await rig.Antenna.OpenAsync(Three[1]);
        post.Tick(2);

        post.Toasts.Items.Should().Contain(t => t.Message == "Antenne inchangée" && t.Detail == rig.Refusal);
        post.Root.Page.Should().BeSameAs(rig.Shell);
    }

    [AvaloniaFact]
    public async Task Beyond_a_few_stations_the_open_one_stays_visible_and_a_list_gives_them_all()
    {
        await using var post = new DemoPost(1280, 720);
        var many = new[] { "A1", "B2", "C3", "D4", "E5", "F6", "G7", "H8", "I9", "RADIO" }.Select(c => Station(c, "Radio " + c)).ToArray();
        var rig = Live(post, many);

        rig.Antenna.Chips.Count.Should().BeLessThan(many.Length, "à 1280 px, toutes ne tiennent pas");
        rig.Antenna.Chips.Should().Contain(c => c.IsCurrent, "la station ouverte reste allumée");
        rig.Antenna.Chips.Count.Should().Be(Chips(post).Count);
        post.Find<Button>("StationMore")!.IsEffectivelyVisible.Should().BeTrue();
        rig.Antenna.OverflowLabel.Should().Be($"+{many.Length - rig.Antenna.Chips.Count}");

        var hidden = rig.Antenna.Overflow.First(c => !c.IsCurrent);
        hidden.Open.Execute(null);
        post.Tick(2);
        rig.Calls.Should().Equal((hidden.Code, false));
    }

    [AvaloniaFact]
    public async Task The_palette_offers_the_stations_and_the_mode()
    {
        await using var post = new DemoPost(1600, 900);
        var rig = Live(post, Three);
        rig.Shell.Palette.Query = "passer";
        rig.Shell.Palette.Results.Select(r => r.Title).Should().Contain("Passer sur la station Radio Rock").And.Contain("Passer en studio local");
        rig.Shell.Palette.Results.Select(r => r.Title).Should().NotContain("Passer sur la station Radio", "elle est déjà ouverte");
    }

    // ------------------------------------------------------------------ la reouverture

    private sealed class StubHandler(Func<HttpRequestMessage, HttpResponseMessage> route) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct) => Task.FromResult(route(request));
    }

    private static HttpResponseMessage Json(HttpStatusCode code, object body)
        => new(code) { Content = new StringContent(JsonSerializer.Serialize(body, body.GetType(), ApiClient.Json), Encoding.UTF8, "application/json") };

    private sealed class Flag : IDisposable
    {
        public int Disposed;
        public void Dispose() => Disposed++;
    }

    private static StationSession SessionOf(DemoPost post, Flag flag)
    {
        var demo = post.Session;
        var s = new StationSession(demo.Main, demo.Cartwall, demo.Cues, demo.Media, demo.Log, demo.VoiceTracks, demo.Airchecks, isDemo: false, demo.StationId, "RADIO", "julie", LegacyRoles.Access(UserRole.Host, null), new Uri("https://serveur.exemple:8443"));
        s.Own(flag);
        return s;
    }

    private static ShellViewModel ShellOn(DemoPost post, StationSession session)
        => new(session, post.Clock, post.Toasts, post.Dialogs, new DemoPost.RecordingBrowser(), null, new ShellOptions(post.DialogService, post.Files, post.Clipboard, post.DataDir)
        {
            Folders = post.Folders,
            Config = post.Config,
            Devices = new DemoPost.FakeDevices(),
            SystemReducesMotion = () => true,
        });

    private static ConnectViewModel Connect(DemoPost post, Func<HttpRequestMessage, HttpResponseMessage> route)
    {
        post.Config.ServerUrl = "https://serveur.exemple:8443";
        post.Config.SessionToken = "jeton";
        return new ConnectViewModel(post.Config, u => new ApiClient(u, handler: new StubHandler(route)));
    }

    private static HttpResponseMessage Me(HttpRequestMessage r)
        => r.RequestUri!.AbsolutePath == "/api/auth/me"
            ? Json(HttpStatusCode.OK, new { User = new UserDto(1, "julie", "Julie", UserRole.Host, true, Array.Empty<string>(), null), Stations = Three })
            : Json(HttpStatusCode.NotFound, new ApiErrorDto("inconnu"));

    [AvaloniaFact]
    public async Task The_new_session_is_prepared_first_then_the_old_one_gives_the_air_back_and_closes()
    {
        await using var post = new DemoPost(1600, 900);
        var order = new List<string>();
        var oldFlag = new Flag();
        var oldSession = SessionOf(post, oldFlag);
        oldSession.HoldsAir = () => true;
        oldSession.ReleaseAir = () => { order.Add("rendu"); return Task.CompletedTask; };
        var oldShell = ShellOn(post, oldSession);
        var newShell = ShellOn(post, SessionOf(post, new Flag()));
        ConnectionResult? opened = null;
        var root = new RootViewModel(Connect(post, r => { order.Add("preparation"); return Me(r); }), () => Task.FromResult(oldShell), r =>
        {
            order.Add("ouverture");
            oldFlag.Disposed.Should().Be(1, "l'ancienne session est fermee avant que la nouvelle s'ouvre");
            opened = r;
            return Task.FromResult(newShell);
        })
        { Page = oldShell, AirReleaseFade = TimeSpan.Zero };

        (await root.SwitchAsync(Three[1], studioLocal: false)).Should().BeNull();

        order.Distinct().Should().Equal("preparation", "rendu", "ouverture");
        root.Page.Should().BeSameAs(newShell);
        opened!.Station.Code.Should().Be("ROCK");
        opened.StudioLocal.Should().BeFalse();
        post.Config.LastStation.Should().Be("ROCK");
    }

    [AvaloniaFact]
    public async Task A_refused_session_leaves_the_open_antenna_untouched()
    {
        await using var post = new DemoPost(1600, 900);
        var flag = new Flag();
        var session = SessionOf(post, flag);
        session.HoldsAir = () => true;
        bool released = false;
        session.ReleaseAir = () => { released = true; return Task.CompletedTask; };
        var shell = ShellOn(post, session);
        var root = new RootViewModel(Connect(post, _ => Json(HttpStatusCode.Unauthorized, new ApiErrorDto("expiré"))), () => Task.FromResult(shell), _ => throw new Xunit.Sdk.XunitException("rien ne s'ouvre"))
        { Page = shell };

        string? refusal = await root.SwitchAsync(Three[1], studioLocal: false);

        refusal.Should().Contain("reconnectez-vous");
        root.Page.Should().BeSameAs(shell);
        flag.Disposed.Should().Be(0);
        released.Should().BeFalse("l'antenne de ce poste continue");
    }

    [AvaloniaFact]
    public async Task A_station_removed_from_the_account_is_refused_before_touching_anything()
    {
        await using var post = new DemoPost(1600, 900);
        var flag = new Flag();
        var shell = ShellOn(post, SessionOf(post, flag));
        var root = new RootViewModel(Connect(post, Me), () => Task.FromResult(shell), _ => throw new Xunit.Sdk.XunitException("rien ne s'ouvre")) { Page = shell };

        (await root.SwitchAsync(Station("AUTRE", "Autre"), studioLocal: false)).Should().Contain("n'est plus autorisée");
        flag.Disposed.Should().Be(0);
    }

    [AvaloniaFact]
    public async Task If_the_new_antenna_fails_to_open_the_connect_screen_says_why()
    {
        await using var post = new DemoPost(1600, 900);
        var flag = new Flag();
        var shell = ShellOn(post, SessionOf(post, flag));
        var connect = Connect(post, Me);
        var root = new RootViewModel(connect, () => Task.FromResult(shell), _ => throw new InvalidOperationException("carte son absente")) { Page = shell };

        await root.SwitchAsync(Three[1], studioLocal: true);

        root.Page.Should().BeSameAs(connect);
        connect.Status.Should().Contain("carte son absente");
        flag.Disposed.Should().Be(1);
    }

    [Fact]
    public void Closing_a_session_stops_every_screen_subscribed_to_its_clock()
    {
        var source = new ManualUiClock();
        var clock = new SessionUiClock(source);
        int ticks = 0;
        clock.Tick += (_, _) => ticks++;

        source.Advance(TimeSpan.FromMilliseconds(40));
        ticks.Should().Be(1);

        clock.Dispose();
        source.Advance(TimeSpan.FromMilliseconds(40));
        ticks.Should().Be(1, "aucun écran ne tourne plus sur une session libérée");
    }
}
