using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Controls;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Micro a l'antenne sur l'ecran Antenne (demonstration : micro simule), rendu headless en 1600 × 900 et 1280 × 720 : bouton MICRO a cote des
/// modes, PAUSE en LIVE qui l'ouvre (voyant rouge « MICRO OUVERT » et son vumetre, « simulé » ecrit), REPRENDRE qui le referme, la touche
/// Ctrl+Maj+M, le refus en AUTO. La disposition de l'ecran ne bouge pas : la barre d'antenne garde sa place et tout y tient.
/// Captures dans RADIO_SHOTS_DIR_MIC.
/// </summary>
public sealed class AntenneMicrophoneTests
{
    public static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_MIC")
        ?? Path.Combine(Path.GetTempPath(), "radio-shots", "micro-antenne");

    /// <summary>Capture sans les bandeaux de la derniere information (ils couvriraient le bas de la playlist).</summary>
    private static string Shot(DemoPost post, string name, string dir)
    {
        post.Toasts.Items.Clear();
        return post.Shot(name, dir);
    }

    private static Rect BoundsIn(Visual v, Visual root) => v.TranslatePoint(new Point(0, 0), root) is { } p ? new Rect(p, v.Bounds.Size) : default;

    private static void ShouldFitIn(Visual inner, Visual outer, Visual root, string what)
    {
        var a = BoundsIn(inner, root);
        var b = BoundsIn(outer, root);
        (a.X >= b.X - 0.5 && a.Y >= b.Y - 0.5 && a.Right <= b.Right + 0.5 && a.Bottom <= b.Bottom + 0.5).Should().BeTrue($"{what} : {a} doit tenir dans {b}");
    }

    [AvaloniaTheory]
    [InlineData(1600, 900)]
    [InlineData(1280, 720)]
    public async Task Pause_in_live_lights_the_red_mic_on_air_with_its_meter_and_resume_turns_it_off(double width, double height)
    {
        await using var post = new DemoPost(width, height);
        post.Tick(10);
        var root = post.Window;
        var main = post.Main;
        var button = post.Find<Button>("MicButton")!;
        button.Should().NotBeNull();
        var transport = button.FindAncestorOfType<Border>()!;
        var pause = transport.GetVisualDescendants().OfType<Button>().Single(b => ReferenceEquals(b.Command, main.TogglePauseCommand));
        var modes = transport.GetVisualDescendants().OfType<Border>().First(b => b.Classes.Contains("segmented"));

        // A cote des modes, avant PAUSE, sur la meme ligne ; rien ne deborde de la barre d'antenne.
        var (m, b, p) = (BoundsIn(modes, root), BoundsIn(button, root), BoundsIn(pause, root));
        b.X.Should().BeGreaterThan(m.Right, "le bouton MICRO suit les modes");
        b.Right.Should().BeLessThan(p.X, "et ne touche pas PAUSE");
        Math.Abs(b.Center.Y - m.Center.Y).Should().BeLessThan(4, "meme ligne que les modes");
        ShouldFitIn(button, transport, root, "bouton MICRO");

        // AUTO : bouton verrouille, la touche ecrit la phrase du verrou.
        main.Mode = PlayoutMode.Auto;
        post.Tick(2);
        button.IsEffectivelyEnabled.Should().BeFalse("refusé en AUTO, comme le transport");
        post.Window.KeyPress(Key.M, RawInputModifiers.Control | RawInputModifiers.Shift, PhysicalKey.M, null);
        post.Tick(2);
        main.LastInfo.Should().Be(TransportLock.Hint);
        main.IsMicOpen.Should().BeFalse();

        // LIVE puis PAUSE : la musique s'arrete, seul le micro est a l'antenne.
        main.Mode = PlayoutMode.Live;
        post.Tick(2);
        button.IsEffectivelyEnabled.Should().BeTrue();
        post.Find<TextBlock>("MicHint")!.Text.Should().Be("micro simulé", "en demonstration, l'ecran le dit");
        new FileInfo(Shot(post, $"antenne-micro-ferme-live-{width}x{height}", ShotsDir)).Length.Should().BeGreaterThan(20_000);
        pause.Command!.Execute(null);
        post.Tick(12);
        main.IsPaused.Should().BeTrue();
        main.IsMicOpen.Should().BeTrue();
        button.Classes.Should().Contain("open", "voyant rouge");
        post.Find<TextBlock>("MicLabel")!.Text.Should().Be("MICRO OUVERT");
        var meter = post.Find<LevelMeter>("MicMeter")!;
        meter.IsEffectivelyVisible.Should().BeTrue("petit vumetre du voyant");
        meter.PeakLeftDb.Should().BeGreaterThan(-40, "le niveau du micro (simule) s'affiche");
        ShouldFitIn(button, transport, root, "voyant MICRO OUVERT");
        b = BoundsIn(button, root);
        b.Right.Should().BeLessThan(BoundsIn(pause, root).X, "ouvert, il tient toujours entre les modes et REPRENDRE");
        root.GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible).Select(t => t.Text).Should().Contain("simulé");
        new FileInfo(Shot(post, $"antenne-micro-ouvert-pause-live-{width}x{height}", ShotsDir)).Length.Should().BeGreaterThan(20_000);

        // REPRENDRE : la musique repart, le micro ouvert par la pause se referme.
        pause.Command!.Execute(null);
        post.Tick(2);
        main.IsPaused.Should().BeFalse();
        main.IsMicOpen.Should().BeFalse();
        button.Classes.Should().NotContain("open");

        // Ctrl+Maj+M ouvre le micro a la main ; REPRENDRE ne le referme pas.
        post.Window.KeyPress(Key.M, RawInputModifiers.Control | RawInputModifiers.Shift, PhysicalKey.M, null);
        post.Tick(2);
        main.IsMicOpen.Should().BeTrue();
        pause.Command!.Execute(null);
        pause.Command!.Execute(null);
        post.Tick(2);
        main.IsMicOpen.Should().BeTrue("ouvert a la main, il reste ouvert");
        new FileInfo(Shot(post, $"antenne-micro-ouvert-main-{width}x{height}", ShotsDir)).Length.Should().BeGreaterThan(20_000);
    }

    [AvaloniaFact]
    public async Task Linked_to_a_server_playing_the_air_the_mic_button_is_greyed_with_the_reason_written()
    {
        await using var post = new DemoPost(1600, 900);
        var main = post.Main;
        main.Microphone = null;
        main.Air = new ServerAir();
        main.Mode = PlayoutMode.Live;
        post.Tick(4);
        var button = post.Find<Button>("MicButton")!;
        button.IsEffectivelyEnabled.Should().BeFalse("antenne générée par le serveur");
        post.Find<TextBlock>("MicHint")!.Text.Should().Be("par la console");
        var hint = post.Find<Border>("MicServerHint")!;
        hint.IsEffectivelyVisible.Should().BeTrue();
        hint.GetVisualDescendants().OfType<TextBlock>().Single().Text.Should().Be("Antenne sur le serveur : le micro passe par la console");
        new FileInfo(Shot(post, "antenne-micro-serveur-1600x900", ShotsDir)).Length.Should().BeGreaterThan(20_000);
    }

    /// <summary>Le serveur joue l'antenne (telecommande) : aucune commande n'aboutit ici.</summary>
    private sealed class ServerAir : Radio.Client.Presentation.Services.IAirController
    {
        private static Task<string?> No() => Task.FromResult<string?>(null);
        public Task<string?> PlayNextAsync() => No();
        public Task<string?> FadeAsync() => No();
        public Task<string?> StopAsync() => No();
        public Task<string?> StopEntryAsync(long entryId) => No();
        public Task<string?> FadeEntryAsync(long entryId) => No();
        public Task<string?> SetModeAsync(PlayoutMode mode) => No();
        public Task<string?> MakeNextAsync(long entryId) => No();
        public Task<string?> MoveAsync(long entryId, int newIndex) => No();
        public Task<string?> PlayNowAsync(long entryId) => No();
        public Task<string?> RecycleAsync(long entryId) => No();
        public Task<string?> RemoveAsync(long entryId) => No();
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd) => No();
        public Task<string?> PauseAsync() => No();
        public Task<string?> UnpauseAsync() => No();
        public Task<string?> SetCuesAsync(long entryId, Radio.Contracts.CuePointsDto cues) => No();
        public bool CanSetGain => false;
        public Task<string?> SetGainAsync(long entryId, double gainDb) => No();
        public Task<string?> ClearPlayedAsync() => No();
        public Task<string?> ClearPendingAsync() => No();
        public Task<string?> LoadNextHourAsync() => No();
    }
}
