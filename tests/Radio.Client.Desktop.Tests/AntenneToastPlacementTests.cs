using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Views.Shell;
using Radio.Client.Presentation.Shell;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Les bandeaux ne cachent jamais ce qui agit sur l'antenne : ni la barre de transport (PLAY NEXT, FADE, STOP), ni les decks, meme a quatre bandeaux, le maximum, en petite fenetre.
/// Capture dans RADIO_SHOTS_DIR_TOAST.
/// </summary>
public sealed class AntenneToastPlacementTests
{
    private static Rect BoundsIn(Visual v, Visual root) => v.TranslatePoint(new Point(0, 0), root) is { } p ? new Rect(p, v.Bounds.Size) : default;

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task Four_toasts_never_cover_the_transport_bar_nor_the_decks(double width, double height)
    {
        await using var post = new DemoPost(width, height);
        post.Tick(10);
        for (int i = 1; i <= ToastService.MaxVisible; i++)
            post.Toasts.Show($"Bandeau {i} : une information d'antenne assez longue pour tenir sur deux lignes dans le bandeau", i % 2 == 0 ? Severity.Warning : Severity.Error);
        post.Tick(3);

        var root = post.Window;
        var layer = root.GetVisualDescendants().OfType<ToastLayer>().Single();
        var toasts = BoundsIn(layer, root);
        toasts.Height.Should().BeGreaterThan(0, "les bandeaux sont bien affiches");

        var micro = post.Find<Button>("MicButton")!;
        var transport = micro.FindAncestorOfType<Border>()!;
        var protectedAreas = new List<Visual> { transport };
        protectedAreas.AddRange(root.GetVisualDescendants().OfType<Button>().Where(b => b.Classes.Contains("deckstop") || b.Classes.Contains("deckfade")));
        protectedAreas.Count.Should().BeGreaterThan(1);
        foreach (var area in protectedAreas)
            toasts.Intersects(BoundsIn(area, root)).Should().BeFalse($"{area.GetType().Name} {BoundsIn(area, root)} ne doit pas passer sous les bandeaux {toasts}");

        if (Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_TOAST") is { Length: > 0 } dir)
            post.Shot($"bandeaux-{width}", dir);
    }
}
