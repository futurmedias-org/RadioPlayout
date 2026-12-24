using System.Runtime.InteropServices;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using Avalonia.Threading;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Desktop.Design;
using Radio.Client.Presentation.Settings;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// L'application a chaud d'un theme, sur de vrais rendus Skia (ADR-0050) : changer la couleur des pinceaux en place suffit, l'ecran suit sans rien recharger ; le thème
/// d'origine rend les memes pixels. Captures dans RADIO_SHOTS_DIR_THEME, a regarder avec le thème d'origine et avec un theme propose.
/// </summary>
public sealed class ThemeApplyTests
{
    internal static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_THEME") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "theme");

    internal static IReadOnlyDictionary<string, string> NightOrange()
    {
        var guarded = ThemeGuard.Repair(ThemeComposer.Compose("bleu nuit avec des accents orange")!.Colors);
        guarded.IsAccepted.Should().BeTrue();
        return ThemeGuard.Expand(guarded.Colors);
    }

    /// <summary>Nombre de pixels de chaque couleur d'une image rendue.</summary>
    private static Dictionary<Color, int> Histogram(WriteableBitmap frame)
    {
        using var fb = frame.Lock();
        var counts = new Dictionary<Color, int>();
        var row = new int[fb.Size.Width];
        bool bgra = fb.Format == Avalonia.Platform.PixelFormat.Bgra8888;
        for (int y = 0; y < fb.Size.Height; y++)
        {
            Marshal.Copy(fb.Address + y * fb.RowBytes, row, 0, row.Length);
            foreach (int v in row)
            {
                byte b0 = (byte)v, g = (byte)(v >> 8), b2 = (byte)(v >> 16);
                var c = bgra ? Color.FromRgb(b2, g, b0) : Color.FromRgb(b0, g, b2);
                counts[c] = counts.GetValueOrDefault(c) + 1;
            }
        }
        return counts;
    }

    private static Dictionary<Color, int> Render(DemoPost post)
    {
        post.Tick(4);
        using var frame = post.Window.CaptureRenderedFrame();
        frame.Should().NotBeNull();
        return Histogram(frame!);
    }

    private static Color Parse(string hex) => Color.Parse(hex);

    [AvaloniaFact]
    public async Task Changing_the_brushes_in_place_recolors_the_open_screen_and_the_origin_gives_the_same_pixels_back()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("mediatheque");
        ProgrammingTests.Settle(post, 3);
        var before = Render(post);
        post.Shot("00-mediatheque-origine", ShotsDir);
        Color originLayer1 = Parse(ThemeManifest.Find("Brush.Layer1")!.Origin), originBg = Parse(ThemeManifest.Find("Brush.Bg")!.Origin);
        before.GetValueOrDefault(originLayer1).Should().BeGreaterThan(1000, "des panneaux à l'écran");
        var palette = NightOrange();

        ThemeApplier.Apply(palette);
        var themed = Render(post);
        post.Shot("01-mediatheque-theme-a-chaud", ShotsDir);
        themed.GetValueOrDefault(originLayer1).Should().BeLessThan(20, "aucun panneau n'est resté à l'ancienne couleur");
        themed.GetValueOrDefault(originBg).Should().BeLessThan(20);
        themed.GetValueOrDefault(Parse(palette["Brush.Layer1"])).Should().BeGreaterThan(1000);

        ThemeApplier.Apply(ThemeGuard.OriginPalette);
        var restored = Render(post);
        int moved = before.Keys.Union(restored.Keys).Sum(k => Math.Abs(before.GetValueOrDefault(k) - restored.GetValueOrDefault(k)));
        moved.Should().BeLessThan(600, "le thème d'origine rend les mêmes couleurs, seule l'horloge a pu bouger");
    }

    /// <summary>Tous les ecrans, thème d'origine puis theme propose, pour le controle a l'oeil, et aucun fond d'origine ne reste en place.</summary>
    [AvaloniaFact]
    public async Task Every_screen_follows_the_theme()
    {
        await using var post = new DemoPost(1600, 900);
        var palette = NightOrange();
        string[] screens = { "antenne", "programmation", "mediatheque", "piges", "cue", "mix", "voicetrack", "parametres", "aide" };
        var keys = post.Shell.Navigation.Concat(post.Shell.UtilityNavigation).Select(n => n.Key).ToHashSet();
        Color[] originSurfaces = ThemeManifest.TextSurfaces.Select(k => Parse(ThemeManifest.Find(k)!.Origin)).ToArray();
        foreach (var screen in screens.Where(keys.Contains))
        {
            post.Shell.Navigate(screen);
            ProgrammingTests.Settle(post, 3);
            post.Shot($"10-{screen}-origine", ShotsDir);
            ThemeApplier.Apply(palette);
            ThemeApplier.Redraw(post.Window);
            ProgrammingTests.Settle(post, 1);
            var themed = Render(post);
            post.Shot($"11-{screen}-theme", ShotsDir);
            foreach (var surface in originSurfaces)
                themed.GetValueOrDefault(surface).Should().BeLessThan(150, $"écran {screen} : un fond d'origine resté en place en {surface}");
            ThemeApplier.Apply(ThemeGuard.OriginPalette);
            ThemeApplier.Redraw(post.Window);
        }
    }

    /// <summary>Les controles dessines a la main (formes d'onde, timelines) : le theme les atteint aussi, ouverts avec un element.</summary>
    [AvaloniaFact]
    public async Task Drawn_editors_follow_the_theme()
    {
        await using var post = new DemoPost(1600, 900);
        var queued = post.Main.Playlist.First(p => p.Status == Radio.Client.Presentation.ViewModels.ItemStatus.Queued && p.Duration > TimeSpan.FromSeconds(60));
        post.Main.SelectedItem = queued;
        void Capture(string name)
        {
            post.Wait(Task.Delay(30));
            post.Tick(6);
            post.Shot($"12-{name}-origine", ShotsDir);
            ThemeApplier.Apply(NightOrange());
            ThemeApplier.Redraw(post.Window);
            post.Tick(4);
            post.Shot($"13-{name}-theme", ShotsDir);
            ThemeApplier.Apply(ThemeGuard.OriginPalette);
            ThemeApplier.Redraw(post.Window);
        }
        post.Main.OpenCueEditorCommand.Execute(null);
        Capture("cue");
        post.Shell.Navigate("antenne");
        post.Main.SelectedItem = queued;
        post.Main.OpenMixEditorCommand.Execute(null);
        Capture("mix");
        post.Shell.Navigate("antenne");
        post.Main.SelectedItem = queued;
        post.Main.OpenVoiceTrackCommand.Execute(null);
        Capture("voicetrack");
    }

    [AvaloniaFact]
    public async Task Fluent_controls_take_the_accent()
    {
        await using var post = new DemoPost(800, 600);
        var panel = new StackPanel { Spacing = 8, Margin = new Thickness(20) };
        panel.Children.Add(new CheckBox { IsChecked = true, Content = "coché" });
        panel.Children.Add(new RadioButton { IsChecked = true, Content = "radio" });
        panel.Children.Add(new ToggleSwitch { IsChecked = true });
        panel.Children.Add(new ProgressBar { Minimum = 0, Maximum = 1, Value = 0.7, Width = 400, Height = 8 });
        panel.Children.Add(new Slider { Minimum = 0, Maximum = 1, Value = 0.6, Width = 400 });
        var window = new Window { Width = 600, Height = 400, Content = panel, Background = Brushes.Black };
        window.Show();
        Dispatcher.UIThread.RunJobs();

        Dictionary<Color, int> Frame()
        {
            for (int i = 0; i < 3; i++) { AvaloniaHeadlessPlatform.ForceRenderTimerTick(); Dispatcher.UIThread.RunJobs(); }
            using var f = window.CaptureRenderedFrame();
            f.Should().NotBeNull();
            return Histogram(f!);
        }
        Color accent = Parse(ThemeManifest.Find("SystemAccentColor")!.Origin), fill = Parse(ThemeManifest.Find("Brush.Cue.Fill")!.Origin);
        var origin = Frame();
        (origin.GetValueOrDefault(accent) + origin.GetValueOrDefault(fill)).Should().BeGreaterThan(50, "l'accent d'origine est à l'écran");

        var palette = NightOrange();
        ThemeApplier.Apply(palette);
        ThemeApplier.Redraw(window);
        var themed = Frame();
        Directory.CreateDirectory(ShotsDir);
        using (var f = window.CaptureRenderedFrame()) f!.Save(Path.Combine(ShotsDir, "20-controles-fluent-theme.png"));
        themed.GetValueOrDefault(accent).Should().BeLessThan(20, "plus d'accent d'origine");
        themed.GetValueOrDefault(fill).Should().BeLessThan(20);
        (themed.GetValueOrDefault(Parse(palette["SystemAccentColor"])) + themed.GetValueOrDefault(Parse(palette["Brush.Cue.Fill"]))).Should().BeGreaterThan(50);

        ThemeApplier.Apply(ThemeGuard.OriginPalette);
        window.Close();
    }

    [AvaloniaFact]
    public void Startup_applies_the_active_theme_before_any_window()
    {
        var config = Saved(out var colors);
        ThemeApplier.ApplyAtStartup(config, Array.Empty<string>());
        Live("Brush.Layer1").Should().Be(Parse(ThemeGuard.Expand(colors)["Brush.Layer1"]));
        ThemeApplier.Apply(ThemeGuard.OriginPalette);
    }

    [AvaloniaFact]
    public void An_unreadable_preset_at_startup_falls_back_on_the_origin_and_says_why()
    {
        var config = Saved(out var colors);
        colors["Brush.Text.Primary"] = colors["Brush.Bg"];
        var logged = new List<string>();
        ThemeApplier.ApplyAtStartup(config, Array.Empty<string>(), logged.Add);
        Live("Brush.Layer1").Should().Be(Parse(ThemeManifest.Find("Brush.Layer1")!.Origin), "le poste démarre sur le thème d'origine");
        logged.Should().ContainSingle().Which.Should().Contain("n'est pas lisible").And.Contain("thème d'origine");

        var missing = Saved(out _);
        missing.ActiveThemeId = "disparu";
        ThemeApplier.ApplyAtStartup(missing, Array.Empty<string>(), logged.Add);
        Live("Brush.Layer1").Should().Be(Parse(ThemeManifest.Find("Brush.Layer1")!.Origin));
        logged.Should().HaveCount(2);

        var corrupt = Saved(out var noise);
        noise.Clear();
        noise["Brush.Bg"] = "n'importe quoi";
        ThemeApplier.ApplyAtStartup(corrupt, Array.Empty<string>(), logged.Add);
        Live("Brush.Layer1").Should().Be(Parse(ThemeManifest.Find("Brush.Layer1")!.Origin));
    }

    [AvaloniaFact]
    public void The_origin_argument_leaves_the_theme_and_stays_there()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-theme-tests", Guid.NewGuid().ToString("N"));
        var config = Saved(out _);
        config.StoragePath = Path.Combine(dir, "client.json");
        ThemeApplier.ApplyAtStartup(config, new[] { "--demo", ThemeApplier.OriginArgument });
        config.ActiveThemeId.Should().BeNull();
        Live("Brush.Layer1").Should().Be(Parse(ThemeManifest.Find("Brush.Layer1")!.Origin));
        ClientConfig.Load(config.StoragePath).ActiveThemeId.Should().BeNull();
        config.ThemePresets.Should().HaveCount(1, "le thème reste dans la liste");
        Directory.Delete(dir, recursive: true);
    }

    private static Color Live(string key) => ((SolidColorBrush)Resource(key)).Color;

    private static object Resource(string key) => Application.Current!.TryFindResource(key, out var r) ? r! : throw new Xunit.Sdk.XunitException(key);

    private static ClientConfig Saved(out Dictionary<string, string> colors)
    {
        colors = new Dictionary<string, string>(ThemeGuard.Repair(ThemeComposer.Compose("bleu nuit avec des accents orange")!.Colors).Colors, StringComparer.Ordinal);
        var preset = new ThemePresetConfig { Id = "a", Name = "Nuit orange", Colors = colors };
        return new ClientConfig { ThemePresets = { preset }, ActiveThemeId = preset.Id };
    }
}
