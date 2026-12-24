using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Desktop.Views.Antenne;
using Radio.Client.Desktop.Views.Library;
using Radio.Client.Desktop.Views.Shell;
using Radio.Client.Presentation.Abstractions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shell;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>Detacher un ecran vers le second ecran : sa propre fenetre, le meme ViewModel, le clavier et les dialogues du poste, et la fenetre principale qui reste maitresse.</summary>
public sealed class DetachedScreenTests
{
    private static readonly PixelRect Main = new(0, 0, 1920, 1040);
    private static readonly PixelRect Second = new(1920, 0, 2560, 1400);
    private static readonly PixelRect Third = new(-1920, 0, 1920, 1040);

    private static ScreenViewModel Screen(DemoPost post, string key) => post.Shell.Navigation.Concat(post.Shell.UtilityNavigation).First(n => n.Key == key).Screen!;
    private static NavigationItem Nav(DemoPost post, string key) => post.Shell.Navigation.Concat(post.Shell.UtilityNavigation).First(n => n.Key == key);

    [AvaloniaFact]
    public async Task The_current_screen_goes_to_its_own_window_and_the_main_window_shows_the_antenna()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("mediatheque");
        post.Tick(3);
        var library = Screen(post, "mediatheque");

        post.Shell.DetachCurrentCommand.Execute(null);
        post.Tick(5);

        post.Shell.CurrentScreen.Should().BeSameAs(post.Shell.Antenne);
        Nav(post, "antenne").IsSelected.Should().BeTrue();
        library.IsActive.Should().BeTrue("l'écran reste visible, dans sa fenêtre");
        Nav(post, "mediatheque").IsDetached.Should().BeTrue();
        var window = post.Window.Detached.Windows.Should().ContainSingle().Subject;
        window.GetVisualDescendants().OfType<MediaLibraryScreenView>().Should().ContainSingle();
        post.Window.GetVisualDescendants().OfType<MediaLibraryScreenView>().Should().BeEmpty("une seule vue, dans la fenêtre détachée");
        post.Window.GetVisualDescendants().OfType<AntenneScreenView>().Should().ContainSingle();
    }

    [AvaloniaFact]
    public async Task When_the_antenna_itself_leaves_the_main_window_shows_the_library_and_keeps_the_on_air_reminder()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Tick(5);

        post.Shell.CurrentScreen!.Key.Should().Be("mediatheque");
        post.Shell.Antenne.IsActive.Should().BeTrue();
        post.Window.Detached.Windows.Should().ContainSingle().Which.GetVisualDescendants().OfType<AntenneScreenView>().Should().ContainSingle();
    }

    [AvaloniaFact]
    public async Task Going_to_a_detached_screen_brings_its_window_forward_and_leaves_the_main_window_alone()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("mediatheque");
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Tick(3);
        ScreenViewModel? forward = null;
        post.Shell.ScreenFocusRequested += s => forward = s;

        post.Shell.Navigate("mediatheque");

        forward.Should().BeSameAs(Screen(post, "mediatheque"));
        post.Shell.CurrentScreen.Should().BeSameAs(post.Shell.Antenne);
        Nav(post, "mediatheque").IsSelected.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Closing_the_window_never_changes_what_the_main_window_shows()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("mediatheque");
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Tick(3);
        var library = Screen(post, "mediatheque");

        post.Window.Detached.Windows.Single().Close();
        post.Tick(3);

        post.Window.Detached.Windows.Should().BeEmpty();
        post.Shell.DetachedScreens.Should().BeEmpty();
        Nav(post, "mediatheque").IsDetached.Should().BeFalse();
        post.Shell.CurrentScreen.Should().BeSameAs(post.Shell.Antenne, "fermer le second écran ne remplace pas l'Antenne");
        library.IsActive.Should().BeFalse("l'écran est de nouveau caché");

        post.Shell.Navigate("mediatheque");
        post.Tick(3);
        post.Shell.CurrentScreen.Should().BeSameAs(library);
        post.Window.GetVisualDescendants().OfType<MediaLibraryScreenView>().Should().ContainSingle();
    }

    [AvaloniaFact]
    public async Task Bringing_back_shows_the_screen_in_the_main_window_without_stopping_it()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("mediatheque");
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Tick(3);
        var library = Screen(post, "mediatheque");
        var window = post.Window.Detached.Windows.Single();
        int closed = 0;
        window.Closed += (_, _) => closed++;

        var button = window.GetVisualDescendants().OfType<Button>().Single(b => b.Name == "BringBackButton");
        button.Command!.Execute(button.CommandParameter);
        post.Tick(3);

        closed.Should().Be(1);
        post.Shell.CurrentScreen.Should().BeSameAs(library);
        library.IsActive.Should().BeTrue();
        post.Shell.Antenne.IsActive.Should().BeFalse();
        Nav(post, "mediatheque").IsSelected.Should().BeTrue();
        Nav(post, "mediatheque").IsDetached.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Editors_stay_in_the_main_window_and_so_do_the_browser_links()
    {
        await using var post = new DemoPost(1600, 900);
        Nav(post, "cue").CanDetach.Should().BeFalse();
        Nav(post, "administration").CanDetach.Should().BeFalse();
        post.Shell.Detach("cue").Should().BeFalse();
        post.Shell.Detach("administration").Should().BeFalse();

        post.Shell.Navigate("cue");
        post.Tick(2);
        post.Shell.CanDetachCurrent.Should().BeFalse();
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Tick(2);
        post.Window.Detached.Windows.Should().BeEmpty();
        post.Shell.Toasts.Items.Select(t => t.Message).Should().Contain("Les éditeurs restent dans la fenêtre principale");
    }

    [AvaloniaFact]
    public async Task Activating_a_window_brings_the_keyboard_back_to_it()
    {
        await using var post = new DemoPost(1600, 900);
        post.Window.KeyPress(Key.D2, RawInputModifiers.Control, PhysicalKey.Digit2, "2");
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Shell.Navigate("programmation");
        post.Tick(3);
        var window = post.Window.Detached.Windows.Single();
        var onAir = post.Main.Current;

        // A toute heure : le focus reste dans la fenetre principale, sur un element de la Programmation.
        post.Window.GetVisualDescendants().OfType<Button>().First(b => b.IsEffectivelyVisible && b.IsEffectivelyEnabled).Focus();
        post.Tick();
        (post.Window.FocusManager!.GetFocusedElement() as Visual)!.GetVisualRoot().Should().BeSameAs(post.Window);

        window.Activate();
        post.Tick(2);
        (window.FocusManager!.GetFocusedElement() as Visual)!.GetVisualRoot().Should().BeSameAs(window, "le clavier suit la fenêtre active");
        window.KeyPress(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        post.Tick();
        post.Main.Current.Should().NotBeSameAs(onAir, "Espace agit dans la fenêtre détachée de l'Antenne");

        post.Window.Activate();
        post.Tick(2);
        (post.Window.FocusManager!.GetFocusedElement() as Visual)!.GetVisualRoot().Should().BeSameAs(post.Window, "et revient à la fenêtre principale");
    }

    [AvaloniaFact]
    public async Task A_key_acts_on_the_screen_of_the_window_that_received_it()
    {
        await using var post = new DemoPost(1600, 900);
        post.Window.KeyPress(Key.D2, RawInputModifiers.Control, PhysicalKey.Digit2, "2"); // ASSIST : le transport repond
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Shell.Navigate("programmation");
        post.Tick(3);
        var window = post.Window.Detached.Windows.Single();
        var onAir = post.Main.Current;
        var next = post.Main.Next;
        next.Should().NotBeNull();

        post.Window.Activate();
        post.Tick(2);
        post.Window.KeyPress(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        post.Tick();
        post.Main.Current.Should().BeSameAs(onAir, "la fenêtre principale montre la Programmation : Espace ne joue rien");

        window.Activate();
        post.Tick(2);
        window.KeyPress(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        post.Tick();
        post.Main.Current.Should().BeSameAs(next, "la fenêtre détachée montre l'Antenne : PLAY NEXT");

        post.Window.Activate();
        post.Tick(2);
        post.Window.KeyPress(Key.F12, RawInputModifiers.None, PhysicalKey.F12, null);
        post.Tick();
        post.Main.Current.Should().BeNull("STOP vaut partout, y compris depuis la Programmation");
    }

    [AvaloniaFact]
    public async Task Ctrl_K_in_a_detached_window_opens_the_palette_of_the_main_window()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("piges");
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Tick(3);
        var window = post.Window.Detached.Windows.Single();

        window.KeyPress(Key.K, RawInputModifiers.Control, PhysicalKey.K, null);
        post.Tick(3);

        post.Shell.Palette.IsOpen.Should().BeTrue();
        post.Shell.Palette.Query = "détacher";
        post.Tick(2);
        post.Shell.Palette.Results.Select(c => c.Title).Should().Contain("Détacher cet écran vers le second écran");
        post.Shell.Palette.Close();
    }

    [AvaloniaFact]
    public async Task A_dialog_shows_in_both_windows_and_is_answered_from_either()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("mediatheque");
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Tick(3);
        var window = post.Window.Detached.Windows.Single();
        var layer = window.GetVisualDescendants().OfType<DialogLayer>().Single();

        var answer = post.Dialogs.ConfirmAsync(new ConfirmRequest("Retirer cette ligne ?", "", "Retirer", ConfirmSeverity.Destructive));
        post.Tick(5);

        layer.GetVisualDescendants().OfType<Button>().Single(b => b.Name == "SafeButton").IsEffectivelyVisible.Should().BeTrue("la question se voit dans la fenêtre détachée");
        post.Window.GetVisualDescendants().OfType<DialogLayer>().Single().GetVisualDescendants().OfType<Button>().Single(b => b.Name == "SafeButton").IsEffectivelyVisible.Should().BeTrue();
        KeyRouter.Route(post.Shell, Key.Space, Avalonia.Input.KeyModifiers.None, inTextInput: false, post.Shell.Antenne).Should().BeFalse("une touche d'antenne ne passe jamais sous un dialogue");

        var confirm = layer.GetVisualDescendants().OfType<Button>().Single(b => b.Name == "DangerButton");
        confirm.Command!.Execute(null);
        post.Tick(3);
        (await answer).Should().BeTrue();
        post.Dialogs.IsOpen.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Toasts_show_in_the_detached_window_too()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("mediatheque");
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Tick(3);

        post.Shell.Toasts.Show("Ajouté à la playlist", Severity.Info);
        post.Tick(3);

        var texts = post.Window.Detached.Windows.Single().GetVisualDescendants().OfType<ToastLayer>().Single().GetVisualDescendants().OfType<TextBlock>().Select(t => t.Text);
        texts.Should().Contain("Ajouté à la playlist");
    }

    [AvaloniaFact]
    public async Task Closing_the_main_window_closes_the_detached_ones_and_keeps_them_for_the_next_session()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-detach-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        string path = Path.Combine(dir, "client.json");
        try
        {
            var first = new ClientConfig { StoragePath = path };
            first.Save();
            DetachedScreenWindow window;
            await using (var post = new DemoPost(1600, 900))
            {
                post.Window.Detached.KeepIn(first);
                post.Shell.Navigate("mediatheque");
                post.Shell.DetachCurrentCommand.Execute(null);
                post.Tick(3);
                window = post.Window.Detached.Windows.Single();
            }
            window.IsVisible.Should().BeFalse("le poste ne reste pas ouvert derrière une fenêtre détachée");
            var kept = ClientConfig.Load(path).DetachedScreens.Should().ContainSingle().Subject;
            kept.Key.Should().Be("mediatheque");

            await using var next = new DemoPost(1600, 900);
            next.Window.Detached.KeepIn(new ClientConfig { StoragePath = path });
            next.Tick(3);
            next.Window.Detached.Windows.Should().ContainSingle().Which.GetVisualDescendants().OfType<MediaLibraryScreenView>().Should().ContainSingle();
            next.Shell.CurrentScreen.Should().BeSameAs(next.Shell.Antenne);
        }
        finally
        {
            try { Directory.Delete(dir, recursive: true); } catch (Exception) { }
        }
    }

    [AvaloniaFact]
    public async Task A_kept_window_on_an_unplugged_screen_stays_on_the_rail()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-detach-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        string path = Path.Combine(dir, "client.json");
        try
        {
            new ClientConfig
            {
                StoragePath = path,
                DetachedScreens = { new DetachedScreenConfig { Key = "mediatheque", Place = new WindowPlacementConfig { X = 90000, Y = 0, Width = 1400, Height = 860, Maximized = true } } },
            }.Save();
            await using var post = new DemoPost(1600, 900);
            post.Window.Detached.KeepIn(new ClientConfig { StoragePath = path });
            post.Tick(2);
            post.Window.Detached.Windows.Should().BeEmpty();
            Nav(post, "mediatheque").IsDetached.Should().BeFalse();
        }
        finally
        {
            try { Directory.Delete(dir, recursive: true); } catch (Exception) { }
        }
    }

    [AvaloniaFact]
    public async Task With_a_single_screen_the_window_opens_normally_and_says_so()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("piges");
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Tick(3);

        post.Window.Detached.Windows.Single().WindowState.Should().Be(WindowState.Normal);
        post.Shell.Toasts.Items.Select(t => t.Message).Should().Contain("Un seul écran branché");
    }

    [Fact]
    public void The_window_goes_maximized_to_a_screen_other_than_the_main_window_one()
    {
        var screens = new[] { (Main, 1.0), (Second, 1.0) };
        var (opening, onOther) = DetachedWindowPlacement.Decide(Main, screens, Array.Empty<PixelRect>());
        onOther.Should().BeTrue();
        opening.Maximized.Should().BeTrue();
        Second.Contains(opening.Position!.Value).Should().BeTrue();
        (opening.Width, opening.Height).Should().Be((1400, 860));

        // La fenetre principale est sur le second ecran : la fenetre detachee va sur l'autre.
        var (back, _) = DetachedWindowPlacement.Decide(Second, screens, Array.Empty<PixelRect>());
        Main.Contains(back.Position!.Value).Should().BeTrue();
    }

    [Fact]
    public void The_least_busy_screen_is_chosen_and_its_scaling_is_respected()
    {
        var screens = new[] { (Main, 1.0), (Second, 1.0), (Third, 1.5) };
        var (opening, _) = DetachedWindowPlacement.Decide(Main, screens, new[] { Second });
        Third.Contains(opening.Position!.Value).Should().BeTrue("le second écran a déjà une fenêtre détachée");
        // 1920 × 1040 a 150 % : 1280 × 693 utiles.
        (opening.Width, opening.Height).Should().Be((1280, 693.3333333333334));
    }

    [Fact]
    public void A_single_screen_gives_a_normal_window_centered_by_the_system()
    {
        var (opening, onOther) = DetachedWindowPlacement.Decide(Main, new[] { (Main, 1.0) }, Array.Empty<PixelRect>());
        onOther.Should().BeFalse();
        opening.Maximized.Should().BeFalse();
        opening.Position.Should().BeNull();
    }

    [Fact]
    public void Detached_screens_survive_a_round_trip_in_the_settings_file_and_old_files_have_none()
    {
        ClientConfig.Parse("{}").DetachedScreens.Should().BeEmpty();
        var config = new ClientConfig { DetachedScreens = { new DetachedScreenConfig { Key = "mediatheque", Place = new WindowPlacementConfig { X = 2000, Y = 20, Width = 1400, Height = 860, Maximized = true } } } };
        ClientConfig.Parse(config.ToJson()).DetachedScreens.Should().BeEquivalentTo(config.DetachedScreens);
    }

    /// <summary>Captures a verifier a l'oeil : la fenetre principale, la fenetre detachee, et la plus petite coquille avec le bouton.</summary>
    [AvaloniaFact]
    public async Task Shots_of_the_two_windows()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("mediatheque");
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Tick(6);
        var window = post.Window.Detached.Windows.Single();
        window.Width = 1400;
        window.Height = 860;
        post.Tick(6);
        string dir = DemoPost.ShotsDir;
        Directory.CreateDirectory(dir);
        using (var frame = window.CaptureRenderedFrame()) frame!.Save(Path.Combine(dir, "detache-mediatheque.png"));
        post.Shot("detache-principale", dir);

        await using var small = new DemoPost(1280, 720);
        small.Shell.Navigate("piges");
        small.Tick(4);
        small.Shot("detache-bouton-1280", dir);
        small.Find<Button>("DetachButton")!.IsEffectivelyVisible.Should().BeTrue();
    }
}
