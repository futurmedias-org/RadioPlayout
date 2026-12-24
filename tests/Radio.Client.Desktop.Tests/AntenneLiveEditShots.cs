using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using FluentAssertions;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>Captures hors ecran de l'edition en direct de l'Antenne, en 1280×720 et 1600×900 : RADIO_SHOTS_DIR_LIVEEDIT, sinon un dossier temporaire.</summary>
public sealed class AntenneLiveEditShots
{
    private static readonly string Dir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_LIVEEDIT")
        ?? Path.Combine(Path.GetTempPath(), "radio-shots", "antenne-edition-directe");

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task Shots(int width, int height)
    {
        await using var post = new DemoPost(width, height);
        string size = $"{width}x{height}";
        var anchor = post.Main.Playlist.Where(p => p.Status == ItemStatus.Queued).Skip(1).First();
        post.Main.SelectedItem = anchor;
        post.Tick(5);
        post.Shot($"antenne-{size}", Dir);

        post.Window.KeyPress(Key.Insert, RawInputModifiers.None, PhysicalKey.Insert, null);
        post.Tick(3);
        var picker = post.Shell.Antenne.AddPicker!;
        post.Wait(picker.SearchTask);
        post.Window.KeyPress(Key.Down, RawInputModifiers.None, PhysicalKey.ArrowDown, null);
        post.Tick(3);
        post.Shot($"ajouter-{size}", Dir);
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        post.Tick(3);

        var page = await post.Session.Media.PageAsync(new Radio.Contracts.MediaQueryDto(Kind: Radio.Contracts.ItemKind.Music, Take: 3));
        (await post.Main.InsertMediaAfterAsync(page.Items[0].Id, anchor)).Refusal.Should().BeNull();
        post.Main.SelectedItem = post.Main.Playlist[post.Main.Playlist.IndexOf(anchor) + 1];
        post.Tick(3);
        post.Window.KeyPress(Key.E, RawInputModifiers.Control, PhysicalKey.E, "e");
        for (int i = 0; i < 200 && post.Shell.CueEditor.Editor?.Item is null; i++) post.Tick();
        post.Tick(5);
        post.Shot($"cue-ligne-{size}", Dir);
    }

    /// <summary>Relie, en AUTO, la ligne suivante part dans 10 s : puce PART, Retirer grise ; la ligne a heure fixe choisie ensuite.</summary>
    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task Guard_shots(int width, int height)
    {
        await using var post = new DemoPost(width, height);
        string size = $"{width}x{height}";
        post.Main.Air = new AntenneEditGuardTests.RecordingAir();
        post.Main.HoldsAirProbe = () => true; // studio local : « PRÊT » est connu
        post.Main.Remaining = TimeSpan.FromSeconds(10);
        post.Tick(26);
        var next = post.Main.Playlist.First(p => p.Status == ItemStatus.Queued);
        next.AirStateLabel.Should().Be("PART");
        post.Main.SelectedItem = next;
        post.Tick(3);
        post.Shot($"part-{size}", Dir);
        post.Main.Remaining = TimeSpan.FromMinutes(2);
        post.Main.SelectedItem = post.Main.Playlist.First(p => p.Status == ItemStatus.Queued && p.Timing == ItemTiming.Hard);
        post.Tick(26);
        post.Main.Playlist.First(p => p.Status == ItemStatus.Queued).AirStateLabel.Should().Be("PRÊT");
        post.Window.KeyPress(Key.Up, RawInputModifiers.Control, PhysicalKey.ArrowUp, null);
        post.Tick(3);
        post.Shot($"heure-fixe-refus-{size}", Dir);
    }
}
