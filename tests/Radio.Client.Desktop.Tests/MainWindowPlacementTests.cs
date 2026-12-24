using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Desktop.Views.Shell;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>Place de la fenetre principale : plein ecran disponible a la premiere ouverture, puis celle de la derniere fermeture si l'ecran est encore la.</summary>
public sealed class MainWindowPlacementTests
{
    private static readonly (PixelRect, double)[] FullHd = { (new PixelRect(0, 0, 1920, 1040), 1.0) };

    [Fact]
    public void The_first_opening_fills_the_screen_and_keeps_a_normal_size_that_fits_it()
    {
        var big = MainWindowPlacement.Decide(null, FullHd);
        big.Maximized.Should().BeTrue();
        big.Position.Should().BeNull("centrée par le système");
        (big.Width, big.Height).Should().Be((1600, 900));

        // 1920 × 1080 a 150 % : 1280 × 693 utiles ; la taille normale ne descend pas sous le minimum de la fenetre.
        var scaled = MainWindowPlacement.Decide(null, new[] { (new PixelRect(0, 0, 1920, 1040), 1.5) });
        scaled.Maximized.Should().BeTrue();
        (scaled.Width, scaled.Height).Should().Be((1280, 720));
    }

    [Fact]
    public void The_saved_place_comes_back_when_its_title_bar_is_on_a_connected_screen()
    {
        var saved = new WindowPlacementConfig { X = 100, Y = 50, Width = 1400, Height = 800 };
        MainWindowPlacement.Decide(saved, FullHd).Should().Be(new WindowOpening(false, new PixelPoint(100, 50), 1400, 800));
        saved.Maximized = true;
        MainWindowPlacement.Decide(saved, FullHd).Maximized.Should().BeTrue("plein écran gardé, sur le bon écran");

        var second = new[] { (new PixelRect(0, 0, 1920, 1040), 1.0), (new PixelRect(1920, 0, 2560, 1400), 1.0) };
        var there = new WindowPlacementConfig { X = 2000, Y = 20, Width = 1600, Height = 900 };
        MainWindowPlacement.Decide(there, second).Position.Should().Be(new PixelPoint(2000, 20));
    }

    [Fact]
    public void An_unplugged_screen_or_an_impossible_size_falls_back_to_the_first_opening()
    {
        var there = new WindowPlacementConfig { X = 2000, Y = 20, Width = 1600, Height = 900 };
        var opening = MainWindowPlacement.Decide(there, FullHd);
        opening.Maximized.Should().BeTrue("l'écran n'est plus branché : la fenêtre ne s'ouvre pas hors de vue");
        opening.Position.Should().BeNull();

        MainWindowPlacement.Decide(new WindowPlacementConfig { X = 0, Y = 0, Width = 300, Height = 200 }, FullHd).Maximized.Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task Maximized_content_stays_inside_the_part_of_the_window_that_is_on_screen()
    {
        await using var post = new DemoPost(1920, 1040);
        post.Tick(5);
        var content = (Control)post.Window.Content!;
        content.TranslatePoint(new Point(0, 0), post.Window).Should().Be(new Point(0, 0), "fenêtre normale : rien ne déborde");

        // Plein ecran sous Windows : la fenetre deborde de 8 px de chaque cote, annonce par OffScreenMargin (le poste de test sans ecran ne le simule pas).
        typeof(Window).GetProperty(nameof(Window.OffScreenMargin))!.GetSetMethod(nonPublic: true)!.Invoke(post.Window, new object[] { new Thickness(8) });
        post.Tick(5);
        content.TranslatePoint(new Point(0, 0), post.Window).Should().Be(new Point(8, 8), "ni le logo ni le rail ne sont coupés");
        content.Bounds.Size.Should().Be(new Size(1904, 1024), "ni la bande d'état ni le bord droit");
    }

    [Fact]
    public void The_place_survives_a_round_trip_in_the_settings_file_and_old_files_have_none()
    {
        ClientConfig.Parse("{}").MainWindow.Should().BeNull();
        var config = new ClientConfig { MainWindow = new WindowPlacementConfig { X = -8, Y = 12, Width = 1500, Height = 850, Maximized = true } };
        var back = ClientConfig.Parse(config.ToJson());
        back.MainWindow.Should().BeEquivalentTo(config.MainWindow);
    }
}
