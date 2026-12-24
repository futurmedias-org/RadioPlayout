using Avalonia;
using Avalonia.Headless.XUnit;
using FluentAssertions;
using Radio.Client.Desktop.Controls;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Le curseur de volume d'ecoute est visible et entier sur chaque ecran qui ecoute, en 1600 × 900 et 1280 × 720 ; captures dans
/// RADIO_SHOTS_DIR_VOLUME (sinon le dossier temporaire).
/// </summary>
public sealed class ListenVolumeShots
{
    private static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_VOLUME")
        ?? Path.Combine(Path.GetTempPath(), "radio-shots", "volume-ecoute");

    private static PlaylistItemViewModel FirstQueued(DemoPost post)
        => post.Main.Playlist.First(p => p.Status == ItemStatus.Queued && p.Duration > TimeSpan.FromSeconds(60));

    /// <summary>Le curseur de l'ecran : dans la fenetre, de taille utile, non coupe par son conteneur.</summary>
    private static void ShouldShow(DemoPost post, string name, string screen)
    {
        var slider = post.Find<ListenVolumeSlider>(name);
        slider.Should().NotBeNull(screen);
        slider!.IsEffectivelyVisible.Should().BeTrue(screen);
        var level = post.Find<Avalonia.Controls.Slider>("Level");
        level.Should().NotBeNull(screen);
        slider.Bounds.Width.Should().BeGreaterThan(100, screen + " : icone, curseur et pourcentage");
        var origin = slider.TranslatePoint(new Avalonia.Point(0, 0), post.Window);
        origin.Should().NotBeNull(screen);
        origin!.Value.X.Should().BeGreaterThanOrEqualTo(0, screen);
        (origin.Value.X + slider.Bounds.Width).Should().BeLessThanOrEqualTo(post.Window.Bounds.Width, screen + " : le curseur tient dans la fenetre");
        (origin.Value.Y + slider.Bounds.Height).Should().BeLessThanOrEqualTo(post.Window.Bounds.Height, screen);
        Avalonia.VisualTree.VisualExtensions.GetVisualAncestors(slider).OfType<Avalonia.Controls.Control>().Where(c => c.ClipToBounds).ToList()
            .ForEach(clip =>
            {
                var at = slider.TranslatePoint(new Avalonia.Point(slider.Bounds.Width, 0), clip);
                if (at is { } p) p.X.Should().BeLessThanOrEqualTo(clip.Bounds.Width + 0.5, $"{screen} : le curseur n'est pas coupe par {clip.GetType().Name}");
            });
    }

    public static IEnumerable<object[]> Sizes() => new[] { new object[] { 1920, 1080 }, new object[] { 1600, 900 }, new object[] { 1280, 720 } };

    [AvaloniaTheory]
    [MemberData(nameof(Sizes))]
    public async Task The_slider_shows_on_every_screen_that_listens(int w, int h)
    {
        await using var post = new DemoPost(w, h);
        string size = $"{w}x{h}";

        // Antenne : PFL de la playlist et des decks.
        post.Main.SelectedItem = FirstQueued(post);
        post.Shell.Antenne.PflVolume!.Percent = 70;
        post.Tick(3);
        ShouldShow(post, "PflVolume", "Antenne");
        post.Shot("antenne-" + size, ShotsDir);
        post.Main.PflSelectedCommand.Execute(null);
        post.Tick(3);
        ShouldShow(post, "PflVolume", "Antenne, pendant la PFL");
        post.Shot("antenne-pfl-" + size, ShotsDir);
        post.Main.PflSelectedCommand.Execute(null);

        // Mediatheque.
        post.Shell.Navigate("mediatheque");
        post.Wait(post.Shell.Library.EnsureLoadedAsync());
        ProgrammingTests.Settle(post, 3);
        post.Shell.Library.Browser.SelectedItem = post.Shell.Library.Browser.Items.FirstOrDefault();
        post.Tick(3);
        ShouldShow(post, "PflVolume", "Médiathèque");
        post.Shot("mediatheque-" + size, ShotsDir);

        // Editeur de cue.
        post.Shell.Navigate("antenne");
        post.Main.SelectedItem = FirstQueued(post);
        post.Main.OpenCueEditorCommand.Execute(null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(5);
        ShouldShow(post, "ListenVolume", "Éditeur de cue");
        post.Shot("cue-" + size, ShotsDir);
        await post.Shell.CueEditor.CloseAsync();

        // Editeur de mix.
        post.Shell.Navigate("antenne");
        post.Main.SelectedItem = FirstQueued(post);
        post.Main.OpenMixEditorCommand.Execute(null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(5);
        ShouldShow(post, "ListenVolume", "Éditeur de mix");
        post.Shot("mix-" + size, ShotsDir);
        await post.Shell.MixEditor.CloseAsync();

        // Piges.
        var piges = AircheckScreenTests.Open(post);
        ShouldShow(post, "ListenVolume", "Piges");
        post.Shot("piges-" + size, ShotsDir);

        // Programmation : volet Mediatheque du LOG, puis voix enregistrees.
        var prog = ProgrammingTests.Open(post);
        prog.Log.IsMediaOpen = true;
        ProgrammingTests.Settle(post, 3);
        ShouldShow(post, "PflVolume", "LOG, volet Médiathèque");
        post.Shot("log-mediatheque-" + size, ShotsDir);
        prog.SelectedTab = ProgrammingTab.VoiceTracks;
        ProgrammingTests.Settle(post, 3);
        ShouldShow(post, "ListenVolume", "Programmation › VOICE TRACK");
        post.Shot("voix-" + size, ShotsDir);
    }
}
