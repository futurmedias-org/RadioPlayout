using System.Runtime.InteropServices;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Media;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Desktop.Design;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Le bouton du mode en cours : un aplat de la couleur du mode, son texte lisible dessus, sur chaque theme et aux deux tailles de reference. Un style de la barre de titre visait tous les
/// « Button.segment » de l'application et remplacait cet aplat par un fond sombre, sous un texte sombre. Lu sur les pixels rendus, pas seulement sur les proprietes. Captures dans RADIO_SHOTS_DIR_MODES.
/// </summary>
public sealed class AirModeSegmentTests
{
    private static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_MODES") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "modes");

    private static IReadOnlyDictionary<string, string> Themed(string description)
    {
        var guarded = ThemeGuard.Repair(ThemeComposer.Compose(description)!.Colors);
        guarded.IsAccepted.Should().BeTrue();
        return ThemeGuard.Expand(guarded.Colors);
    }

    private static (string Name, IReadOnlyDictionary<string, string> Palette)[] Themes() => new[]
    {
        ("origine", ThemeGuard.OriginPalette),
        ("nuit-orange", Themed("bleu nuit avec des accents orange")),
        ("sapin-dore", Themed("sapin avec des accents dore")),
        ("gris-cyan", Themed("gris avec des accents cyan")),
    };

    private static readonly (PlayoutMode Mode, string Class, string Label, string Fill, string OnFill)[] Modes =
    {
        (PlayoutMode.Auto, "auto", "AUTO", "Brush.Mode.Auto", "Brush.Mode.Auto.OnFill"),
        (PlayoutMode.Assist, "assist", "ASSIST", "Brush.Mode.Assist", "Brush.Mode.Assist.OnFill"),
        (PlayoutMode.Live, "live", "LIVE", "Brush.Mode.Live", "Brush.Mode.Live.OnFill"),
    };

    private static Button ModeButton(DemoPost post, string modeClass)
        => post.Window.GetVisualDescendants().OfType<Button>().Single(b => b.Classes.Contains("segment") && b.Classes.Contains(modeClass));

    private static Color Live(string key) => ((ISolidColorBrush)(Application.Current!.TryFindResource(key, out var r) ? r! : throw new Xunit.Sdk.XunitException(key))).Color;

    private static double Contrast(Color a, Color b) => ThemeColor.Contrast(new ThemeColor(255, a.R, a.G, a.B), new ThemeColor(255, b.R, b.G, b.B));

    /// <summary>La couleur la plus presente dans le rectangle du controle, sur l'image rendue : son fond tel qu'on le voit.</summary>
    private static Color DominantPixel(DemoPost post, Control control)
    {
        var origin = control.TranslatePoint(new Point(0, 0), post.Window)!.Value;
        using var frame = post.Window.CaptureRenderedFrame()!;
        using var fb = frame.Lock();
        bool bgra = fb.Format == Avalonia.Platform.PixelFormat.Bgra8888;
        var row = new int[fb.Size.Width];
        var counts = new Dictionary<int, int>();
        for (int y = (int)origin.Y + 2; y < (int)(origin.Y + control.Bounds.Height) - 2; y++)
        {
            Marshal.Copy(fb.Address + y * fb.RowBytes, row, 0, row.Length);
            for (int x = (int)origin.X + 3; x < (int)(origin.X + control.Bounds.Width) - 3; x++)
                counts[row[x]] = counts.GetValueOrDefault(row[x]) + 1;
        }
        int v = counts.MaxBy(kv => kv.Value).Key;
        byte b0 = (byte)v, g = (byte)(v >> 8), b2 = (byte)(v >> 16);
        return bgra ? Color.FromRgb(b2, g, b0) : Color.FromRgb(b0, g, b2);
    }

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task The_current_mode_is_a_solid_block_readable_on_every_theme(int width, int height)
    {
        await using var post = new DemoPost(width, height);
        var problems = new List<string>();
        try
        {
            foreach (var (name, palette) in Themes())
            {
                ThemeApplier.Apply(palette);
                ThemeApplier.Redraw(post.Window);
                foreach (var (mode, cls, label, fill, onFill) in Modes)
                {
                    post.Main.SetModeCommand.Execute(mode);
                    post.Tick(4);
                    // La capture d'abord : c'est elle qu'on regarde quand une verification echoue.
                    post.Shot($"{name}-{label}-{width}", ShotsDir);
                    var button = ModeButton(post, cls);
                    string where = $"{name}, {label}, {width} px";
                    button.Classes.Should().Contain("selected", where);
                    Color seen = DominantPixel(post, button), expected = Live(fill), text = Live(onFill);
                    if (seen != expected) problems.Add($"{where} : fond vu {seen}, attendu {expected}");
                    if (!button.Foreground!.Equals(Application.Current!.TryFindResource(onFill, out var f) ? f : null)) problems.Add($"{where} : texte {button.Foreground}, attendu {onFill}");
                    if (Contrast(seen, text) < 4.5) problems.Add($"{where} : contraste {Contrast(seen, text):0.0}:1 entre le fond vu et le texte");
                    // Les deux autres restent en retrait : le mode en cours ne se confond pas avec eux.
                    foreach (var other in Modes.Where(m => m.Mode != mode))
                    {
                        var dim = ModeButton(post, other.Class);
                        dim.Classes.Should().NotContain("selected", where);
                        if (dim.Foreground!.Equals(Application.Current!.TryFindResource(other.OnFill, out var d) ? d : null)) problems.Add($"{where} : {other.Label} garde le texte de l'aplat sans son aplat");
                        double ratio = Contrast(((ISolidColorBrush)dim.Foreground!).Color, DominantPixel(post, dim));
                        if (ratio < 4.5) problems.Add($"{where} : {other.Label} non choisi, contraste {ratio:0.0}:1");
                    }
                    // Le bouton entier est dans la fenetre, a toutes les tailles.
                    var right = button.TranslatePoint(new Point(button.Bounds.Width, 0), post.Window)!.Value.X;
                    if (right > post.Window.Bounds.Width) problems.Add($"{where} : bouton coupe");
                }
            }
        }
        finally
        {
            ThemeApplier.Apply(ThemeGuard.OriginPalette);
            ThemeApplier.Redraw(post.Window);
        }
        problems.Should().BeEmpty();
    }

    /// <summary>Les autres controles segmentes de l'application ne recoivent pas le style de la barre de titre : le segment choisi garde son fond.</summary>
    [AvaloniaFact]
    public async Task A_selected_segment_elsewhere_keeps_its_own_background()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("cartoucheur");
        post.Tick(4);
        var chosen = post.Window.GetVisualDescendants().OfType<Button>().First(b => b.Classes.Contains("segment") && b.Classes.Contains("selected") && b.IsEffectivelyVisible);
        chosen.Background.Should().BeSameAs(Application.Current!.TryFindResource("Brush.Layer4", out var layer4) ? layer4 : null, "le fond du segment choisi, pas celui de la barre de titre");
        double.IsNaN(chosen.Height).Should().BeTrue("la hauteur fixe de la barre de titre ne s'applique pas ici");
    }
}
