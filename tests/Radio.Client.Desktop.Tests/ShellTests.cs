using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Views.Antenne;
using Radio.Client.Desktop.Views.Screens;
using Radio.Client.Presentation.Antenne;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>La coquille demarre en demonstration sur l'antenne, la navigation change d'ecran, l'administration suit le role et la liaison.</summary>
public sealed class ShellTests
{
    [AvaloniaFact]
    public async Task Shell_boots_in_demo_on_the_antenna_screen()
    {
        await using var post = new DemoPost();
        post.Shell.CurrentScreen.Should().BeOfType<AntenneScreenViewModel>();
        post.Window.GetVisualDescendants().OfType<AntenneScreenView>().Should().ContainSingle("l'ecran Antenne est affiche au lancement");
        post.Shell.IsDemo.Should().BeTrue();
        post.Shell.DemoLabel.Should().Be("MODE DÉMONSTRATION");
        post.Main.StationName.Should().Be("Radio Démo", "produit generique : station de demonstration neutre");
        post.Shell.Navigation.Select(n => n.Label).Should().Equal("Antenne", "Cartoucheur", "Programmation", "Médiathèque", "Piges", "Cue", "Mix", "Voice track", "Administration");
        post.Shell.Navigation[0].IsSelected.Should().BeTrue();
        post.Shell.Status.Chips.Select(c => c.Label).Should().Contain(new[] { "SERVEUR : AUCUN", "BASE OK", "CONTRIBUTION BLOQUÉ", "STEREO TOOL TRAITÉ" });
    }

    [AvaloniaFact]
    public async Task Navigation_switches_screens_and_keeps_the_antenna_running()
    {
        await using var post = new DemoPost();
        var remaining = post.Main.Remaining;
        post.Shell.Navigate("mediatheque");
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<Radio.Client.Presentation.Library.MediaLibraryScreenViewModel>().Which.Title.Should().Be("Médiathèque");
        post.Window.GetVisualDescendants().OfType<Radio.Client.Desktop.Views.Library.MediaLibraryScreenView>().Should().ContainSingle();
        post.Shell.Navigation.Single(n => n.IsSelected).Key.Should().Be("mediatheque");
        post.Main.Remaining.Should().BeLessThan(remaining, "l'antenne continue quand on change d'ecran");

        post.Main.OpenAirchecksCommand.Execute(null);
        post.Shell.CurrentScreen!.Key.Should().Be("piges", "Ctrl+G (Piges) du ViewModel d'antenne devient une navigation");

        post.Shell.Navigate("antenne");
        post.Shell.CurrentScreen.Should().BeOfType<AntenneScreenViewModel>();
    }

    [AvaloniaFact]
    public async Task Administration_needs_a_server_and_the_admin_role()
    {
        await using var post = new DemoPost();
        var admin = post.Shell.Navigation.Single(n => n.Key == "administration");
        admin.IsExternal.Should().BeTrue();
        admin.IsEnabled.Should().BeFalse("en demonstration il n'y a pas d'API a ouvrir");
        admin.ToolTip.Should().Contain("relié à un serveur");
        post.Shell.OpenAdmin();
        post.Toasts.Items.Should().Contain(t => t.Message.Contains("indisponible en démonstration"));
    }

    [AvaloniaFact]
    public async Task Every_navigation_screen_has_a_registered_view()
    {
        await using var post = new DemoPost();
        foreach (var n in post.Shell.Navigation.Where(n => n.Screen is not null))
            ViewLocator.KnownViewModels.Should().Contain(n.Screen!.GetType(), $"l'ecran {n.Label} doit avoir une vue");
        ViewLocator.KnownViewModels.Should().Contain(typeof(ConnectViewModel)).And.Contain(typeof(ShellViewModel));
    }

    [AvaloniaFact]
    public async Task Last_info_becomes_a_toast_and_confirmations_open_in_the_window()
    {
        await using var post = new DemoPost();
        post.Main.LastInfo = "Pré-écoute impossible : fichier introuvable";
        post.Toasts.Items.Should().ContainSingle(t => t.Severity == Severity.Warning);

        // Vider la playlist : la confirmation T7 s'affiche dans la fenetre ; Échap = le choix sur, rien n'est vide.
        int before = post.Main.Playlist.Count;
        var ask = post.Dialogs.ConfirmAsync(new Radio.Client.Presentation.Services.ConfirmRequest("Vider la playlist ?", "Tout part.", "Vider la playlist", Radio.Client.Presentation.Services.ConfirmSeverity.Destructive));
        post.Tick();
        post.Dialogs.IsOpen.Should().BeTrue();
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        post.Tick();
        (await ask).Should().BeFalse();
        post.Dialogs.IsOpen.Should().BeFalse();
        post.Main.Playlist.Count.Should().Be(before);
    }
}
