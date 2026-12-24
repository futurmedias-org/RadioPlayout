using System.Collections.ObjectModel;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Media.Imaging;
using Avalonia.VisualTree;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Barre de titre d'un poste relie, rendu headless : une coquille sur la session de demonstration presentee comme reliee (stations du compte, mode du poste,
/// « Se déconnecter »), et des captures de la barre seule, agrandie, pour en juger. Stations neutres (la station de demonstration et des stations d'exemple).
/// </summary>
internal static class TitleBarRig
{
    /// <summary>Dossier des captures de la barre de titre (avant / apres) ; RADIO_SHOTS_DIR_TITLEBAR sinon le dossier temporaire.</summary>
    public static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_TITLEBAR")
        ?? Path.Combine(Path.GetTempPath(), "radio-shots", "barre-de-titre");

    public static StationSummaryDto Station(string code, string name, string state = StationHostingStates.OnAir)
        => new(code.GetHashCode(StringComparison.Ordinal) & 0xFFFF, code, name, "Europe/Paris", true, 10, true, state);

    /// <summary>Une station (la demonstration), trois, et beaucoup : les cas de la barre.</summary>
    public static readonly StationSummaryDto[] One = { Station("DEMO", "Radio Démo") };
    public static readonly StationSummaryDto[] Three = { Station("DEMO", "Radio Démo"), Station("ROCK", "Radio Rock"), Station("JAZZ", "Radio Jazz", StationHostingStates.Stopped) };
    /// <summary>Trois stations aux codes longs (le cas qui remplit la barre le plus vite).</summary>
    public static readonly StationSummaryDto[] ThreeLong = { Station("DEMO", "Radio Démo"), Station("CLASSIQUE", "Radio Classique"), Station("ELECTRO-NUIT", "Radio Electro Nuit") };
    public static readonly StationSummaryDto[] Many =
    {
        Station("DEMO", "Radio Démo"), Station("ROCK", "Radio Rock"), Station("JAZZ", "Radio Jazz", StationHostingStates.Stopped), Station("CLASSIQUE", "Radio Classique"),
        Station("NEWS", "Radio Info", StationHostingStates.Error), Station("KIDS", "Radio Kids", StationHostingStates.Starting), Station("LOUNGE", "Radio Lounge"),
        Station("ELECTRO", "Radio Electro") with { State = null }, Station("FOLK", "Radio Folk"),
    };

    public sealed class Rig
    {
        public required ShellViewModel Shell { get; init; }
        public required StationSession Session { get; init; }
        public required ObservableCollection<StationSummaryDto> Stations { get; init; }
        public required List<(string Code, bool StudioLocal)> Calls { get; init; }
        public AntennaSwitcherViewModel Antenna => Shell.Antenna!;
    }

    /// <summary>Coquille reliee sur la station <paramref name="code"/> (compte « admin », super administrateur : la ligne d'identite la plus longue).</summary>
    public static Rig Live(DemoPost post, IEnumerable<StationSummaryDto> stations, string code = "DEMO", UserRole role = UserRole.Admin, string user = "admin")
    {
        var demo = post.Session;
        var live = new StationSession(demo.Main, demo.Cartwall, demo.Cues, demo.Media, demo.Log, demo.VoiceTracks, demo.Airchecks, isDemo: false, demo.StationId, code, user,
            LegacyRoles.Access(role, null), new Uri("https://serveur.exemple:8443"))
        { MediaCues = demo.MediaCues, MediaPfl = demo.MediaPfl };
        var list = new ObservableCollection<StationSummaryDto>(stations);
        demo.Main.StationName = list.FirstOrDefault(s => s.Code == code)?.Name ?? code;
        demo.Main.ServerEncrypted = true;
        var calls = new List<(string, bool)>();
        var shell = new ShellViewModel(live, post.Clock, post.Toasts, post.Dialogs, new DemoPost.RecordingBrowser(), null,
            new ShellOptions(post.DialogService, post.Files, post.Clipboard, post.DataDir)
            {
                Folders = post.Folders,
                Config = post.Config,
                Devices = new DemoPost.FakeDevices(),
                SystemReducesMotion = () => true,
                Antenna = new AntennaSwitchOptions(list, (s, local) => { calls.Add((s.Code, local)); return Task.FromResult<string?>(null); }, () => Task.CompletedTask),
            });
        post.Root.Page = shell;
        post.Tick(5);
        return new Rig { Shell = shell, Session = live, Stations = list, Calls = calls };
    }

    /// <summary>Capture de la fenetre et, a cote, la barre de titre seule agrandie deux fois (« -barre ») : rend le chemin de la barre.</summary>
    public static string Shot(DemoPost post, string name)
    {
        string full = post.Shot(name, ShotsDir);
        var bar = post.Find<Border>("TitleBar") ?? throw new InvalidOperationException("barre de titre introuvable");
        using var frame = post.Window.CaptureRenderedFrame() ?? throw new InvalidOperationException("aucune image rendue");
        double scale = frame.PixelSize.Width / post.Window.Bounds.Width;
        int w = frame.PixelSize.Width, h = (int)Math.Ceiling((bar.Bounds.Height + 6) * scale);
        using var crop = new RenderTargetBitmap(new PixelSize(w * 2, h * 2));
        using (var ctx = crop.CreateDrawingContext())
            ctx.DrawImage(frame, new Rect(0, 0, w, h), new Rect(0, 0, w * 2, h * 2));
        string path = Path.Combine(ShotsDir, name + "-barre.png");
        crop.Save(path);
        _ = full;
        return path;
    }

    /// <summary>Bord droit de chaque controle nomme de la barre, et ce qui en depasse (texte pour le journal des captures).</summary>
    public static string Measure(DemoPost post)
    {
        var bar = post.Find<Border>("TitleBar")!;
        var lines = new List<string> { $"barre {bar.Bounds.Width:0}x{bar.Bounds.Height:0}" };
        foreach (var c in bar.GetVisualDescendants().OfType<Control>().Where(c => !string.IsNullOrEmpty(c.Name) && c.IsEffectivelyVisible))
        {
            var p = c.TranslatePoint(default, bar);
            if (p is null) continue;
            lines.Add($"{c.Name,-22} x={p.Value.X,7:0.0} w={c.Bounds.Width,6:0.0} droite={p.Value.X + c.Bounds.Width,7:0.0}{(p.Value.X + c.Bounds.Width > bar.Bounds.Width + 0.5 ? "  DEPASSE" : "")}");
        }
        return string.Join(Environment.NewLine, lines);
    }
}

/// <summary>Captures de la barre de titre (1, 3 et beaucoup de stations ; 1280 × 720 et 1600 × 900), et le releve des bords droits.</summary>
public sealed class TitleBarShots
{
    [Avalonia.Headless.XUnit.AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    [InlineData(1920, 1080)]
    public async Task Title_bar_shots(int width, int height)
    {
        var report = new List<string>();
        foreach (var (label, stations) in new[] { ("1", TitleBarRig.One), ("3", TitleBarRig.Three), ("3-longs", TitleBarRig.ThreeLong), ("9", TitleBarRig.Many) })
        {
            await using var post = new DemoPost(width, height, UserRole.Admin);
            var rig = TitleBarRig.Live(post, stations);
            TitleBarRig.Shot(post, $"barre-{label}-stations-{width}");
            report.Add($"== {label} station(s), {width}x{height}");
            report.Add(TitleBarRig.Measure(post));
            // Hors de l'ecran Antenne : le rappel de l'antenne prend sa place au milieu.
            rig.Shell.Navigate("mediatheque");
            post.Tick(3);
            TitleBarRig.Shot(post, $"barre-{label}-stations-{width}-mediatheque");
            report.Add($"-- mediatheque");
            report.Add(TitleBarRig.Measure(post));
        }
        Directory.CreateDirectory(TitleBarRig.ShotsDir);
        File.WriteAllLines(Path.Combine(TitleBarRig.ShotsDir, $"releve-{width}.txt"), report);
    }

    /// <summary>
    /// Les themes du poste (ADR-0050) : la barre ne tient que par les pinceaux du theme. Le texte de la station ouverte (en relief) et celui des autres (dans la piste
    /// creusee) restent lisibles, et chaque theme laisse sa capture.
    /// </summary>
    [Avalonia.Headless.XUnit.AvaloniaFact]
    public async Task Title_bar_follows_every_theme()
    {
        await using var post = new DemoPost(1600, 900, UserRole.Admin);
        TitleBarRig.Live(post, TitleBarRig.Many);
        static IReadOnlyDictionary<string, string> Themed(string description) => ThemeGuard.Expand(ThemeGuard.Repair(Radio.Client.Core.ThemeComposer.Compose(description)!.Colors).Colors);
        var themes = new[]
        {
            ("origine", ThemeGuard.OriginPalette),
            ("nuit-orange", Themed("bleu nuit avec des accents orange")),
            ("sapin-dore", Themed("sapin avec des accents dore")),
            ("gris-cyan", Themed("gris avec des accents cyan")),
        };
        var problems = new List<string>();
        try
        {
            foreach (var (name, palette) in themes)
            {
                Radio.Client.Desktop.Design.ThemeApplier.Apply(palette);
                Radio.Client.Desktop.Design.ThemeApplier.Redraw(post.Window);
                post.Tick(3);
                TitleBarRig.Shot(post, $"barre-theme-{name}");
                ThemeColor C(string key) => ThemeColor.TryParse(palette[key], out var c) ? c : throw new Xunit.Sdk.XunitException(key);
                foreach (var (text, back, what) in new[] { ("Brush.Text.Primary", "Brush.Layer4", "station ouverte"), ("Brush.Text.Secondary", "Brush.Bg", "autres stations"), ("Brush.Text.Primary", "Brush.Layer2", "outils") })
                {
                    double ratio = ThemeColor.Contrast(C(text), C(back));
                    if (ratio < 4.5) problems.Add($"{name} : {what}, contraste {ratio:0.0}:1");
                }
            }
        }
        finally
        {
            Radio.Client.Desktop.Design.ThemeApplier.Apply(ThemeGuard.OriginPalette);
            Radio.Client.Desktop.Design.ThemeApplier.Redraw(post.Window);
        }
        Assert.Empty(problems);
    }
}
