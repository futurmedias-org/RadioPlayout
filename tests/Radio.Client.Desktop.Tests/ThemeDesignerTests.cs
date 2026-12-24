using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Media;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.Settings;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Theme sur mesure dans Parametres › Apparence (ADR-0050), sur le poste de demonstration : description, apercu, Garder et Annuler, themes enregistres,
/// retour au thème d'origine, et chaque echec ecrit sans rien casser. Tout s'ecrit dans le dossier temporaire du test.
/// </summary>
public sealed class ThemeDesignerTests
{
    private static ThemeDesignerViewModel Open(DemoPost post)
    {
        post.Shell.Navigate("parametres");
        post.Shell.Settings.SelectedPage = PosteSettingsPage.Appearance;
        ProgrammingTests.Settle(post, 2);
        return post.Shell.Settings.ThemeDesigner;
    }

    private static void Ask(DemoPost post, ThemeDesignerViewModel theme, string description = "bleu nuit avec des accents orange")
    {
        theme.Description = description;
        theme.CreateCommand.Execute(null);
        ProgrammingTests.Settle(post, 1);
    }

    private static Color Current(string key) => Application.Current!.TryFindResource(key, out var r) && r is SolidColorBrush b ? b.Color : throw new Xunit.Sdk.XunitException(key);

    private static Color Origin(string key) => Color.Parse(ThemeManifest.Find(key)!.Origin);

    [AvaloniaFact]
    public async Task Preview_applies_to_the_whole_post_keep_saves_it_under_a_name_and_it_comes_back_after_a_restart()
    {
        await using var post = new DemoPost(1600, 900);
        var theme = Open(post);
        theme.IsOriginActive.Should().BeTrue();
        post.Shot("30-parametres-apparence-origine", ThemeApplyTests.ShotsDir);

        Ask(post, theme);
        theme.HasPreview.Should().BeTrue();
        theme.PreviewName.Should().NotBeNullOrWhiteSpace();
        Current("Brush.Layer1").Should().NotBe(Origin("Brush.Layer1"), "l'aperçu s'applique à tout le poste");
        Current("Brush.OnAir").Should().Be(Origin("Brush.OnAir"), "ON AIR ne change pas");
        post.Config.ThemePresets.Should().BeEmpty("rien n'est gardé sans accord");
        File.Exists(post.Config.StoragePath!).Should().BeFalse();
        post.Find<Border>("ThemePreview")!.IsVisible.Should().BeTrue();
        post.Shot("31-parametres-apercu", ThemeApplyTests.ShotsDir);

        var previewed = Current("Brush.Layer1");
        theme.PreviewName = "Nuit orange";
        post.Find<Button>("ThemeKeep")!.Command.Should().BeSameAs(theme.KeepCommand);
        theme.KeepCommand.Execute(null);
        ProgrammingTests.Settle(post, 1);
        theme.HasPreview.Should().BeFalse();
        theme.Presets.Should().ContainSingle().Which.IsActive.Should().BeTrue();
        theme.IsOriginActive.Should().BeFalse();
        theme.StatusText.Should().Contain("Nuit orange");
        Current("Brush.Layer1").Should().Be(previewed);
        post.Shell.Settings.RefreshDirty();
        post.Shell.Settings.IsDirty.Should().BeFalse("un thème gardé est déjà enregistré : rien n'attend « Enregistrer »");
        post.Shot("32-parametres-theme-garde", ThemeApplyTests.ShotsDir);

        var reloaded = ClientConfig.Load(post.Config.StoragePath!);
        reloaded.ThemePresets.Should().ContainSingle().Which.Name.Should().Be("Nuit orange");
        reloaded.ThemePresets[0].Description.Should().Contain("bleu nuit");
        reloaded.ActiveThemeId.Should().Be(reloaded.ThemePresets[0].Id);
        var (palette, problem) = ClientThemes.Active(reloaded);
        problem.Should().BeNull();
        Color.Parse(palette!["Brush.Layer1"]).Should().Be(previewed);

        foreach (var screen in new[] { "antenne", "programmation", "mediatheque" })
        {
            post.Shell.Navigate(screen);
            ProgrammingTests.Settle(post, 3);
            post.Shot($"33-{screen}-theme-garde", ThemeApplyTests.ShotsDir);
        }

        theme.UseOriginCommand.Execute(null);
        Current("Brush.Layer1").Should().Be(Origin("Brush.Layer1"));
    }

    [AvaloniaFact]
    public async Task Cancel_restores_exactly_the_state_before_the_preview_even_a_kept_theme()
    {
        await using var post = new DemoPost(1280, 720);
        var theme = Open(post);
        Ask(post, theme);
        theme.DiscardPreviewCommand.Execute(null);
        theme.HasPreview.Should().BeFalse();
        Current("Brush.Layer1").Should().Be(Origin("Brush.Layer1"), "retour au thème d'origine");
        post.Config.ThemePresets.Should().BeEmpty();

        Ask(post, theme, "vert sapin avec des accents dorés");
        theme.PreviewName = "Sapin";
        theme.KeepCommand.Execute(null);
        var kept = Current("Brush.Layer1");
        Ask(post, theme, "violet");
        Current("Brush.Layer1").Should().NotBe(kept);
        theme.DiscardPreviewCommand.Execute(null);
        Current("Brush.Layer1").Should().Be(kept, "retour au thème gardé, pas au thème d'origine");
        theme.UseOriginCommand.Execute(null);
    }

    [AvaloniaFact]
    public async Task A_description_without_a_known_color_is_written_and_changes_nothing()
    {
        await using var post = new DemoPost(1280, 720);
        var theme = Open(post);
        Ask(post, theme, "les couleurs de ma radio");
        theme.HasPreview.Should().BeFalse();
        theme.ErrorText.Should().Contain("Aucune couleur reconnue").And.Contain("turquoise", "les couleurs comprises sont citées");
        post.Find<Border>("ThemeError")!.IsVisible.Should().BeTrue();
        Current("Brush.Layer1").Should().Be(Origin("Brush.Layer1"));

        Ask(post, theme, "turquoise");
        theme.HasError.Should().BeFalse("l'erreur précédente s'efface");
        theme.HasPreview.Should().BeTrue();
        theme.UseOriginCommand.Execute(null);
    }

    [AvaloniaFact]
    public async Task Enter_in_the_description_composes_the_theme()
    {
        await using var post = new DemoPost(1280, 720);
        var theme = Open(post);
        theme.Description = "bleu nuit";
        var box = post.Find<TextBox>("ThemeDescription")!;
        box.Focus();
        post.Tick(2);
        post.Window.KeyPress(Avalonia.Input.Key.Return, Avalonia.Input.RawInputModifiers.None, Avalonia.Input.PhysicalKey.None, null);
        ProgrammingTests.Settle(post, 2);
        theme.HasPreview.Should().BeTrue();
        theme.UseOriginCommand.Execute(null);
    }

    [AvaloniaFact]
    public async Task Saved_themes_can_be_reselected_and_deleted_and_origin_is_always_reachable()
    {
        await using var post = new DemoPost(1280, 720);
        var theme = Open(post);
        Ask(post, theme, "vert sapin avec des accents dorés");
        theme.PreviewName = "Sapin";
        theme.KeepCommand.Execute(null);
        var sapin = Current("Brush.Layer1");
        Ask(post, theme, "bleu nuit avec des accents orange");
        theme.PreviewName = "Sapin";
        theme.KeepCommand.Execute(null);
        theme.Presets.Select(p => p.Name).Should().Equal("Sapin", "Sapin (2)");
        var nuit = Current("Brush.Layer1");
        nuit.Should().NotBe(sapin);

        theme.Presets[0].UseCommand.Execute(theme.Presets[0]);
        Current("Brush.Layer1").Should().Be(sapin);
        theme.Presets[0].IsActive.Should().BeTrue();
        theme.Presets[1].IsActive.Should().BeFalse();
        post.Shot("37-parametres-deux-themes", ThemeApplyTests.ShotsDir);

        // Le retour au theme d'origine marche depuis la palette, pendant un apercu.
        var command = post.Shell.Palette.All.Should().ContainSingle(c => c.Title == "Revenir au thème d'origine").Subject;
        Ask(post, theme, "violet");
        theme.HasPreview.Should().BeTrue();
        command.Command.Execute(command.Parameter);
        theme.HasPreview.Should().BeFalse();
        theme.IsOriginActive.Should().BeTrue();
        Current("Brush.Layer1").Should().Be(Origin("Brush.Layer1"));
        post.Config.ActiveThemeId.Should().BeNull();
        ClientConfig.Load(post.Config.StoragePath!).ThemePresets.Should().HaveCount(2, "les thèmes restent enregistrés");

        // Supprimer le theme actif revient au thème d'origine, apres confirmation.
        theme.Presets[1].UseCommand.Execute(theme.Presets[1]);
        Current("Brush.Layer1").Should().Be(nuit);
        post.AnswerNextDialog(false);
        post.Wait(theme.Presets[1].DeleteCommand.ExecuteAsync(theme.Presets[1]));
        theme.Presets.Should().HaveCount(2, "refusé : rien n'est supprimé");
        post.AnswerNextDialog(true);
        post.Wait(theme.Presets[1].DeleteCommand.ExecuteAsync(theme.Presets[1]));
        theme.Presets.Should().ContainSingle();
        theme.IsOriginActive.Should().BeTrue();
        Current("Brush.Layer1").Should().Be(Origin("Brush.Layer1"));
        ClientConfig.Load(post.Config.StoragePath!).ThemePresets.Should().ContainSingle();
    }

    [AvaloniaFact]
    public async Task An_unreadable_preset_is_refused_when_chosen_and_the_screen_says_it_at_startup()
    {
        await using var post = new DemoPost(1280, 720);
        var theme = Open(post);
        Ask(post, theme);
        theme.KeepCommand.Execute(null);
        theme.UseOriginCommand.Execute(null);
        var item = theme.Presets.Single();
        item.Preset.Colors["Brush.Text.Primary"] = item.Preset.Colors["Brush.Bg"];
        item.UseCommand.Execute(item);
        theme.ErrorText.Should().Contain("n'est pas lisible");
        Current("Brush.Layer1").Should().Be(Origin("Brush.Layer1"));
        post.Config.ActiveThemeId.Should().BeNull();

        post.Config.ActiveThemeId = item.Preset.Id;
        var reopened = new ThemeDesignerViewModel(post.Config, post.DialogService, null);
        reopened.ErrorText.Should().Contain("n'est pas lisible");
        post.Config.ActiveThemeId = null;
    }

    [AvaloniaFact]
    public async Task Saving_the_settings_keeps_the_themes()
    {
        await using var post = new DemoPost(1280, 720);
        var theme = Open(post);
        Ask(post, theme);
        theme.KeepCommand.Execute(null);
        var settings = post.Shell.Settings;
        settings.Settings.ClientName = "STUDIO-2";
        post.Wait(settings.SaveCommand.ExecuteAsync(null));
        var reloaded = ClientConfig.Load(post.Config.StoragePath!);
        reloaded.ClientName.Should().Be("STUDIO-2");
        reloaded.ThemePresets.Should().ContainSingle();
        reloaded.ActiveThemeId.Should().Be(post.Config.ActiveThemeId);
        reloaded.Clone().ThemePresets.Should().ContainSingle();
        theme.UseOriginCommand.Execute(null);
    }

    [AvaloniaFact]
    public async Task Every_role_can_compose_a_theme()
    {
        await using var post = new DemoPost(1280, 720, UserRole.Observer);
        var theme = Open(post);
        Ask(post, theme);
        theme.HasPreview.Should().BeTrue();
        theme.UseOriginCommand.Execute(null);
    }

    [Fact]
    public void The_composer_reads_the_colors_named_in_the_description_and_always_passes_the_guard()
    {
        ThemeComposer.Compose("les couleurs de ma radio").Should().BeNull("aucune couleur nommée");
        foreach (var description in new[] { "bleu nuit avec des accents orange", "vert sapin et or", "rouge et noir", "tout en rose bonbon", "émeraude" })
        {
            var guarded = ThemeGuard.Repair(ThemeComposer.Compose(description)!.Colors);
            guarded.IsAccepted.Should().BeTrue(description);
            ThemeGuard.Validate(guarded.Colors).Should().BeEmpty(description);
        }
        var composed = ThemeComposer.Compose("bleu nuit avec des accents orange")!;
        ThemeColor.TryParse(composed.Colors["Brush.Bg"], out var bg);
        ThemeColor.TryParse(composed.Colors["Brush.Cue"], out var accent);
        bg.ToHsl().Hue.Should().BeInRange(200, 240, "bleu");
        accent.ToHsl().Hue.Should().BeInRange(15, 45, "orange");
    }
}
