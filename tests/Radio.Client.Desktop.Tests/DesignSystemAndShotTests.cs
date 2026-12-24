using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.Media;
using FluentAssertions;
using Radio.Client.Desktop.Controls;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>Systeme de design (jetons, contrastes AA, icones) et captures de reference (1600 × 900, 2560 × 1440, 1280 × 720, palette).</summary>
public sealed class DesignSystemAndShotTests
{
    private static Color C(string key) => Application.Current!.TryFindResource(key, out var v) && v is Color c ? c : throw new Xunit.Sdk.XunitException("jeton manquant : " + key);

    private static double Luminance(Color c)
    {
        static double Ch(byte v) { double s = v / 255.0; return s <= 0.03928 ? s / 12.92 : Math.Pow((s + 0.055) / 1.055, 2.4); }
        return 0.2126 * Ch(c.R) + 0.7152 * Ch(c.G) + 0.0722 * Ch(c.B);
    }

    private static double Contrast(Color a, Color b)
    {
        double la = Luminance(a), lb = Luminance(b);
        return (Math.Max(la, lb) + 0.05) / (Math.Min(la, lb) + 0.05);
    }

    [AvaloniaFact]
    public void Text_tokens_meet_wcag_aa_on_every_surface()
    {
        string[] surfaces = { "Color.Bg", "Color.Layer1", "Color.Layer2", "Color.Layer3" };
        string[] texts = { "Color.Text.Primary", "Color.Text.Secondary", "Color.Text.Muted", "Color.OnAir", "Color.Ready", "Color.Cue", "Color.Warning", "Color.Error", "Color.Info",
            "Color.Mode.Auto", "Color.Mode.Assist", "Color.Mode.Live" };
        foreach (var s in surfaces)
            foreach (var t in texts)
                Contrast(C(t), C(s)).Should().BeGreaterThanOrEqualTo(4.5, $"{t} sur {s}");
        foreach (var tone in new[] { "OnAir", "Ready", "Cue", "Warning", "Error" })
            Contrast(C($"Color.{tone}.OnFill"), C($"Color.{tone}.Fill")).Should().BeGreaterThanOrEqualTo(4.5, $"libelle sur l'aplat {tone}");
        foreach (var mode in new[] { "Auto", "Assist", "Live" })
            Contrast(C($"Color.Mode.{mode}.OnFill"), C($"Color.Mode.{mode}")).Should().BeGreaterThanOrEqualTo(4.5, $"libelle sur le mode {mode}");
    }

    [AvaloniaFact]
    public void Every_icon_geometry_parses_and_spacing_and_radii_follow_the_grid()
    {
        var icons = Application.Current!.Resources.MergedDictionaries.OfType<IResourceProvider>().ToList();
        Application.Current.TryFindResource("Icon.play", out var play).Should().BeTrue();
        play.Should().BeOfType<StreamGeometry>();
        foreach (var key in new[] { "Icon.radio-tower", "Icon.skip-forward", "Icon.headphones", "Icon.lock", "Icon.triangle-alert", "Icon.calendar-clock", "Icon.library-big", "Icon.archive", "Icon.shield-check" })
            Application.Current.TryFindResource(key, out var g).Should().BeTrue(key);
        foreach (var k in new[] { "Space.1", "Space.2", "Space.3", "Space.4", "Space.5", "Space.6", "Space.8" })
            (((double)Application.Current.FindResource(k)!) % 4.0).Should().Be(0, k);
        ((CornerRadius)Application.Current.FindResource("Radius.Sm")!).TopLeft.Should().Be(6);
        ((CornerRadius)Application.Current.FindResource("Radius.Md")!).TopLeft.Should().Be(10);
        ((CornerRadius)Application.Current.FindResource("Radius.Lg")!).TopLeft.Should().Be(14);
        foreach (var k in new[] { "Motion.Fast", "Motion.Base", "Motion.Slow" })
            ((TimeSpan)Application.Current.FindResource(k)!).TotalMilliseconds.Should().BeInRange(120, 180, k);
        icons.Should().NotBeEmpty();
    }

    [AvaloniaFact]
    public void Level_meter_deflection_is_monotonic_and_bounded()
    {
        LevelMeter.Deflection(-90).Should().Be(0);
        LevelMeter.Deflection(0).Should().Be(1);
        double last = -1;
        for (double db = -60; db <= 0; db += 0.5)
        {
            double d = LevelMeter.Deflection(db);
            d.Should().BeGreaterThanOrEqualTo(last);
            last = d;
        }
        LevelMeter.Deflection(-20).Should().BeApproximately(0.5, 0.001);
    }

    [AvaloniaFact]
    public async Task Antenna_1600x900_renders()
    {
        await using var post = new DemoPost(1600, 900);
        post.Tick(25);
        var path = post.Shot("antenne-1600x900");
        new FileInfo(path).Length.Should().BeGreaterThan(20_000);
    }

    [AvaloniaFact]
    public async Task Antenna_2560x1440_renders_in_assist()
    {
        await using var post = new DemoPost(2560, 1440);
        post.Main.SetModeCommand.Execute(PlayoutMode.Assist);
        post.Main.SelectedItem = post.Main.Playlist.FirstOrDefault(p => p.Status == ItemStatus.Queued);
        post.Tick(25);
        new FileInfo(post.Shot("antenne-2560x1440")).Length.Should().BeGreaterThan(20_000);
    }

    [AvaloniaFact]
    public async Task Antenna_1280x720_renders()
    {
        await using var post = new DemoPost(1280, 720);
        post.Tick(25);
        new FileInfo(post.Shot("antenne-1280x720")).Length.Should().BeGreaterThan(20_000);
    }

    [AvaloniaFact]
    public async Task Command_palette_renders_open()
    {
        await using var post = new DemoPost(1600, 900);
        post.Tick(10);
        post.Shell.Palette.Open();
        post.Shell.Palette.Query = "";
        post.Tick(3);
        new FileInfo(post.Shot("palette-1600x900")).Length.Should().BeGreaterThan(20_000);
    }

    [AvaloniaFact]
    public async Task Coming_soon_and_dialog_render()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("piges");
        post.Tick(5);
        post.Shot("piges-a-venir-1600x900");
        post.Shell.Navigate("antenne");
        _ = post.Dialogs.ConfirmAsync(new Radio.Client.Presentation.Services.ConfirmRequest("Vider la playlist ?",
            "Les 14 éléments à venir quittent la playlist ; l'élément à l'antenne va jusqu'au bout.", "Vider la playlist", Radio.Client.Presentation.Services.ConfirmSeverity.Destructive));
        post.Tick(3);
        new FileInfo(post.Shot("dialogue-1600x900")).Length.Should().BeGreaterThan(20_000);
        post.Dialogs.Current!.CancelCommand.Execute(null);
    }

    [AvaloniaFact]
    public async Task Connect_screen_renders()
    {
        await using var post = new DemoPost(1600, 900);
        post.Root.Page = post.Root.Connect;
        post.Tick(3);
        new FileInfo(post.Shot("connexion-1600x900")).Length.Should().BeGreaterThan(20_000);
    }
}
