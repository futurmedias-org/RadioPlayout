using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Controls;
using Radio.Client.Desktop.Views.Antenne;
using Avalonia.Headless;
using Radio.Client.Presentation.Antenne;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// L'ecran Antenne sans le cartoucheur : les lignes de playlist gagnees, mesurees (lignes entieres visibles, en-tetes d'heure et d'ecran compris dans la hauteur), et ce qui devait rester.
/// Avant le retrait du cartoucheur : 8 lignes en 1280 × 720, 13 en 1600 × 900, 16 en 1920 × 1080, 23 en 2560 × 1440.
/// </summary>
public sealed class AntenneRowsMeasure
{
    public static readonly string Dir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_CARTS") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "cartoucheur");

    /// <summary>Lignes entieres visibles dans la playlist : les lignes rendues dont tout le rectangle tient dans la zone qui defile.</summary>
    private static (int Rows, double Viewport, double RowHeight) Measure(Window window)
    {
        var view = window.GetVisualDescendants().OfType<AntenneScreenView>().First();
        var list = view.GetVisualDescendants().OfType<ListBox>().First(l => l.Name == "PlaylistList");
        var scroll = list.GetVisualDescendants().OfType<ScrollViewer>().First();
        var clip = new Rect(scroll.TranslatePoint(default, window)!.Value, scroll.Viewport);
        var rows = list.GetVisualDescendants().OfType<Grid>().Where(g => g.Classes.Contains("row") && g.IsEffectivelyVisible).ToList();
        int whole = rows.Count(r => r.TranslatePoint(default, window) is { } p && clip.Contains(new Rect(p, r.Bounds.Size).Deflate(0.5)));
        return (whole, scroll.Viewport.Height, rows.FirstOrDefault()?.Bounds.Height ?? 0);
    }

    /// <summary>Assez de lignes pour remplir un grand ecran, quelle que soit la taille de la demonstration.</summary>
    private static void FillPlaylist(DemoPost post)
    {
        var sample = post.Main.Playlist.Last(p => p.Status == ItemStatus.Queued);
        for (int i = 0; i < 40; i++) post.Main.InsertLocal(new PlaylistItemViewModel(post.Main.NextLocalId(), sample.Type, "Essai", "Ligne " + i, sample.Duration, sample.Intro, sample.Outro, sample.Category), atEnd: true);
        post.Tick(25);
        post.Toasts.Items.Clear();
        post.Tick(5);
    }

    [AvaloniaTheory]
    [InlineData(1280, 720, 15)]
    [InlineData(1600, 900, 21)]
    [InlineData(1920, 1080, 25)]
    [InlineData(2560, 1440, 32)]
    public async Task The_playlist_shows_many_more_rows_at_each_size(double width, double height, int atLeast)
    {
        await using var post = new DemoPost(width, height);
        FillPlaylist(post);
        var (rows, viewport, rowHeight) = Measure(post.Window);
        string label = Environment.GetEnvironmentVariable("RADIO_MEASURE_LABEL") ?? "mesure";
        Directory.CreateDirectory(Dir);
        File.AppendAllText(Path.Combine(Dir, "lignes-" + label + ".txt"), $"{width}x{height} : {rows} lignes entieres, zone {viewport:0} px, ligne {rowHeight:0} px{Environment.NewLine}");
        post.Shot("antenne-" + label + "-" + width + "x" + height, Dir);
        rows.Should().BeGreaterThanOrEqualTo(atLeast, $"la place du cartoucheur revient a la playlist en {width} × {height}");

        // Les tailles restent fluides : la ligne suit toujours AntenneMetrics.
        var view = post.Window.GetVisualDescendants().OfType<AntenneScreenView>().First();
        rowHeight.Should().Be(AntenneMetrics.RowHeight(AntenneMetrics.Factor(view.Bounds.Width, view.Bounds.Height)));
    }

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task Several_alerts_leave_the_decks_and_the_transport_in_place(double width, double height)
    {
        await using var post = new DemoPost(width, height);
        post.Tick(5);
        var view = post.Window.GetVisualDescendants().OfType<AntenneScreenView>().First();
        var transport = view.GetVisualDescendants().OfType<Border>().Single(b => b.Classes.Contains("transport"));
        double Y(Visual v) => v.TranslatePoint(default, post.Window)!.Value.Y;
        double transportTop = Y(transport);

        foreach (var p in post.Main.Playlist.Where(p => p.Status == ItemStatus.Queued).Take(3)) p.Status = ItemStatus.Missing;
        post.Main.SetAlert(Radio.Client.Presentation.Messaging.AlertKind.ControlLost, "ANTENNE PERDUE", true);
        post.Shell.Antenne.RefreshGlance();
        post.Tick(5);
        post.Toasts.Items.Clear();
        post.Tick(3);
        post.Shell.Antenne.Alerts.Count.Should().BeGreaterThanOrEqualTo(3);
        Y(transport).Should().BeApproximately(transportTop, 1, "le transport ne bouge pas quand une alerte arrive");

        var scroll = view.GetVisualDescendants().OfType<ScrollViewer>().Single(s => s.Name == "AlertsScroll");
        scroll.IsEffectivelyVisible.Should().BeTrue();
        var primary = view.GetVisualDescendants().OfType<DeckCard>().Single(d => d.Name == "PrimaryDeckCard");
        var hero = primary.GetVisualDescendants().OfType<BigTime>().Single(b => b.IsEffectivelyVisible);
        var card = primary.GetVisualDescendants().OfType<Border>().First(b => b.Name == "Card");
        (Y(hero) + hero.Bounds.Height).Should().BeLessThanOrEqualTo(Y(card) + card.Bounds.Height + 1, "le grand reste tient dans son deck");
        (Y(card) + card.Bounds.Height).Should().BeLessThanOrEqualTo(Y(transport), "les decks restent au-dessus du transport");
        new FileInfo(post.Shot($"antenne-alertes-{width}x{height}", Dir)).Length.Should().BeGreaterThan(20_000);
    }

    [AvaloniaFact]
    public async Task The_detached_antenna_keeps_its_actions_its_transport_and_the_cart_keys()
    {
        await using var post = new DemoPost(1600, 900);
        post.Tick(3);
        post.Shell.Detach("antenne").Should().BeTrue();
        post.Tick(5);
        var window = post.Window.Detached.Windows.Should().ContainSingle().Subject;
        window.Width = 1600;
        window.Height = 900;
        post.Tick(5);
        var view = window.GetVisualDescendants().OfType<AntenneScreenView>().Single();
        view.GetVisualDescendants().OfType<Button>().Single(b => b.Name == "NextHourButton").IsEffectivelyVisible.Should().BeTrue();
        view.GetVisualDescendants().OfType<Button>().Single(b => b.Name == "PlayNextButton").IsEffectivelyVisible.Should().BeTrue();
        view.GetVisualDescendants().OfType<Border>().Single(b => b.Classes.Contains("hardtime")).IsEffectivelyVisible.Should().BeTrue();

        // F1 depuis la fenetre de l'Antenne detachee.
        view.Focusable = true;
        view.Focus();
        post.Tick(2);
        window.KeyPress(Avalonia.Input.Key.F1, Avalonia.Input.RawInputModifiers.None, Avalonia.Input.PhysicalKey.F1, null);
        post.Tick(3);
        post.Main.Cartwall.Left.SelectedPage!.Cells[0].IsPlaying.Should().BeTrue("F1 dans la fenetre de l'Antenne detachee");
        post.Main.Cartwall.StopAllCommand.Execute(null);
        post.Tick(2);
        post.Shell.CurrentScreen.Should().NotBeOfType<AntenneScreenViewModel>();
        using var frame = window.CaptureRenderedFrame();
        frame?.Save(Path.Combine(Directory.CreateDirectory(Dir).FullName, "antenne-detachee-1600x900.png"));
    }
}
