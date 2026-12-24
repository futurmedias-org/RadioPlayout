using System.Text.RegularExpressions;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Views.Editors;
using Radio.Client.Desktop.Views.Programming;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Programmation › VOICE TRACK et l'ecran Voice track en suite, rendus en conventions macOS (« ⌘↩ », « ⌥7 », « ⌘P ») : aucun « Ctrl »,
/// « Alt+ » ni « Maj+ » a l'ecran ni dans les infobulles ; captures « -mac » dans <see cref="DemoPost.VoiceTracksShotsDir"/>. Dans la
/// collection qui pose la plateforme (aucun test parallele ne voit les gestes du Mac).
/// </summary>
[Collection(ShortcutPlatformCollection.Name)]
public sealed class VoiceTrackMacTests
{
    private static readonly Regex WrittenGesture = new(@"(?<![\p{L}\p{N}])(Ctrl|Alt|Maj)\+", RegexOptions.CultureInvariant);

    private static void NoWindowsGesture(Visual root, string where)
    {
        var bad = new List<string>();
        foreach (var v in root.GetVisualDescendants().Prepend(root))
        {
            if (v is not Control c || !c.IsEffectivelyVisible || c.Bounds.Width <= 0 || c.Bounds.Height <= 0) continue;
            if (ToolTip.GetTip(c) is string tip && (tip.Contains("Ctrl", StringComparison.Ordinal) || WrittenGesture.IsMatch(tip))) bad.Add("infobulle : " + tip);
            string? text = c switch
            {
                TextBlock tb => tb.Inlines is { Count: > 0 } inlines ? string.Concat(inlines.OfType<Run>().Select(r => r.Text)) : tb.Text,
                TextBox box => box.Text + " " + box.Watermark,
                _ => null,
            };
            if (text is not null && (text.Contains("Ctrl", StringComparison.Ordinal) || WrittenGesture.IsMatch(text))) bad.Add(text);
        }
        bad.Should().BeEmpty($"{where} : les gestes suivent les conventions du Mac");
    }

    [AvaloniaFact]
    public async Task The_voice_track_tab_and_the_chain_write_macos_gestures()
    {
        ShortcutCatalog.Platform = ShortcutPlatform.MacOS;
        try
        {
            foreach (var (w, h) in new[] { (1600, 900), (1280, 720) })
            {
                await using var post = new DemoPost(w, h);
                var prog = ProgrammingTests.Open(post, ProgrammingTab.VoiceTracks);
                post.Wait(prog.VoicePage.GoTomorrowCommand.ExecuteAsync(null));
                ProgrammingTests.Settle(post);
                prog.Tabs.Single(t => t.Tab == ProgrammingTab.VoiceTracks).Gesture.Should().Be("⌥7");
                var page = post.Window.GetVisualDescendants().OfType<VoiceTrackPage>().Single();
                NoWindowsGesture(page, $"VOICE TRACK {w}×{h}");
                post.ShotVt($"voice-track-mac-{w}x{h}");

                post.Wait(prog.VoicePage.RecordNextCommand.ExecuteAsync(null));
                ProgrammingTests.Settle(post);
                post.Shell.VoiceTrack.HasChain.Should().BeTrue();
                var screen = post.Window.GetVisualDescendants().OfType<VoiceTrackScreenView>().Single();
                NoWindowsGesture(screen, $"Voice track en suite {w}×{h}");
                post.ShotVt($"voice-track-suite-mac-{w}x{h}");
            }
        }
        finally { ShortcutCatalog.Platform = ShortcutPlatform.Windows; }
    }
}
