using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Automation.Remote;
using Radio.Client.Core;
using Radio.Client.Desktop.Views.Help;
using Radio.Client.Desktop.Views.Settings;
using Radio.Client.Presentation.Help;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Settings;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Lot 4 : Paramètres du poste (sections, capture d'une touche, garde des modifications, console de studio, apparence), Aide (touches par
/// ecran, recherche, à propos) et leur place dans la coquille (bas du rail, Ctrl+, Ctrl+F1, palette). Tout s'ecrit dans le dossier
/// temporaire du test.
/// </summary>
public sealed class SettingsAndHelpTests
{
    private static void Press(DemoPost post, Avalonia.Input.Key key, RawInputModifiers mods = RawInputModifiers.None)
    {
        post.Window.KeyPress(key, mods, PhysicalKey.None, null);
        post.Tick(2);
    }

    private static PosteSettingsScreenViewModel OpenSettings(DemoPost post, PosteSettingsPage page = PosteSettingsPage.Connection)
    {
        post.Shell.Navigate("parametres");
        var s = post.Shell.Settings;
        s.SelectedPage = page;
        ProgrammingTests.Settle(post, 2);
        return s;
    }

    private static string Slug(string label) => new string(label.ToLowerInvariant().Replace('é', 'e').Replace('è', 'e').Replace('à', 'a').Replace(' ', '-').Where(ch => char.IsLetterOrDigit(ch) || ch == '-').ToArray());

    // ================================================================== coquille

    [AvaloniaFact]
    public async Task Settings_and_help_sit_at_the_bottom_of_the_rail_and_answer_ctrl_comma_and_ctrl_f1()
    {
        await using var post = new DemoPost(1280, 720);
        post.Shell.UtilityNavigation.Select(n => n.Label).Should().Equal("Paramètres", "Aide");
        post.Shell.UtilityNavigation[0].Gesture.Should().Be(ShortcutCatalog.Display("Ctrl+OemComma"));
        post.Shell.Navigation.Select(n => n.Key).Should().NotContain(new[] { "parametres", "aide" }, "le haut du rail reste aux ecrans d'exploitation");
        foreach (var n in post.Shell.UtilityNavigation)
            ViewLocator.KnownViewModels.Should().Contain(n.Screen!.GetType());
        // Le rail tient en 1280 × 720 : aucune entree ne deborde.
        var rail = post.Window.GetVisualDescendants().OfType<Button>().Where(b => b.Classes.Contains("rail")).ToList();
        rail.Should().HaveCount(11, "dont le Cartoucheur");
        double bottom = post.Window.Bounds.Height - 30; // bande d'etat
        foreach (var b in rail)
            (b.TranslatePoint(new Point(0, b.Bounds.Height), post.Window)!.Value.Y).Should().BeLessThanOrEqualTo(bottom, $"l'entree {b.Tag} tient dans le rail");

        Press(post, Avalonia.Input.Key.OemComma, RawInputModifiers.Control);
        post.Shell.CurrentScreen.Should().BeSameAs(post.Shell.Settings, "Ctrl+, ouvre les Paramètres du poste");
        post.Shell.UtilityNavigation[0].IsSelected.Should().BeTrue();
        post.Shell.Navigate("programmation");
        Press(post, Avalonia.Input.Key.F1, RawInputModifiers.Control);
        post.Shell.CurrentScreen.Should().BeSameAs(post.Shell.Help, "Ctrl+F1 : l'Aide");
        post.Shell.Help.Selected.Key.Should().Be("programmation", "ouverte sur les touches de l'ecran courant");
        Press(post, Avalonia.Input.Key.Escape);
        post.Shell.CurrentScreen!.Key.Should().Be("programmation", "Échap revient a l'ecran d'origine");
        post.Shell.Palette.All.Select(c => c.Title).Should().Contain(new[] { "Aller à : Paramètres", "Aller à : Aide", "Paramètres : Console de studio", "Piges : exporter l'extrait…", "Aide : à propos (version, licences)" });
        post.Shot4("rail-antenne-1280x720");
    }

    // ================================================================== Paramètres

    [AvaloniaFact]
    public async Task Every_settings_page_renders_at_both_sizes_and_holds_only_this_poste()
    {
        foreach (var (w, h) in new[] { (1600, 900), (1280, 720) })
        {
            await using var post = new DemoPost(w, h);
            var s = OpenSettings(post);
            s.Pages.Select(p => p.Label).Should().Equal("Connexion au serveur", "Mises à jour", "Sorties audio", "Micro et voice tracking", "Raccourcis",
                "Console de studio", "Apparence et accessibilité", "Fichiers et diagnostic");
            s.Pages.Select(p => p.Label).Should().NotContain(new[] { "Comptes", "Administration", "Diffusion", "Stereo Tool" }, "les reglages du serveur sont dans son administration web");
            s.ServerAdminHint.Should().Contain("administration du serveur");
            foreach (var page in s.Pages)
            {
                s.SelectedPage = page.Page;
                ProgrammingTests.Settle(post, 1);
                new FileInfo(post.Shot4($"parametres-{(int)page.Page + 1}-{Slug(page.Label)}-{w}x{h}")).Length.Should().BeGreaterThan(20_000);
            }
            s.Settings.OutputDevices.Select(d => d.Label).Should().Contain(new[] { "Périphérique par défaut du système", "Sortie studio 1-2 · défaut", "Casque régie" });
            s.Settings.InputDevices.Select(d => d.Label).Should().Contain(x => x.StartsWith("Micro studio"));
            s.ShortcutLines.Select(l => l.Row.Definition.Key).Should().NotContain("CycleSkin", "un seul theme : Ctrl+K est la palette");
        }
    }

    [AvaloniaFact]
    public async Task A_shortcut_is_captured_at_the_keypress_saved_in_the_isolated_folder_and_followed_at_once()
    {
        await using var post = new DemoPost(1600, 900);
        var s = OpenSettings(post, PosteSettingsPage.Shortcuts);
        var line = s.ShortcutLines.Single(l => l.Row.Definition.Key == "MediaBrowser");
        s.SelectedShortcut = line;
        Press(post, Avalonia.Input.Key.Enter);
        s.IsCapturing.Should().BeTrue("Entrée sur la ligne choisie : la prochaine touche est retenue");
        s.CaptureText.Should().Contain("Médiathèque");
        post.Shot4("parametres-raccourcis-capture-1600x900");
        Press(post, Avalonia.Input.Key.LeftCtrl, RawInputModifiers.Control);
        s.IsCapturing.Should().BeTrue("un modificateur seul : on attend la touche");
        Press(post, Avalonia.Input.Key.B, RawInputModifiers.Control | RawInputModifiers.Shift);
        s.IsCapturing.Should().BeFalse();
        line.Row.Gesture.Should().Be("Ctrl+Shift+B");
        line.Row.DefaultText.Should().Be("par défaut : " + ShortcutCatalog.Display("Ctrl+M"));
        s.RefreshDirty();
        s.IsDirty.Should().BeTrue();
        s.Badge.Should().Be("●", "le rail signale les reglages non enregistres");

        // Une touche de cart ou de la palette est reservee : ecrite sur la ligne, l'enregistrement refuse.
        var pfl = s.ShortcutLines.Single(l => l.Row.Definition.Key == "Pfl");
        s.StartCaptureCommand.Execute(pfl.Row);
        Press(post, Avalonia.Input.Key.F3);
        pfl.Row.Conflict.Should().Be("Réservée aux carts : F3 déclenche un cart à l'antenne");
        pfl.Row.IsBlocking.Should().BeTrue();
        Press(post, Avalonia.Input.Key.S, RawInputModifiers.Control);
        ProgrammingTests.Settle(post, 2);
        s.Settings.FooterIsError.Should().BeTrue();
        s.StatusText.Should().Contain("Réservée aux carts");
        post.Config.Shortcuts.Should().NotContainKey("MediaBrowser", "rien n'est ecrit tant que la validation echoue");
        pfl.Row.RestoreDefaultCommand.Execute(null);
        PosteSettingsScreenViewModel.Reserved(pfl.Row.Definition, "Ctrl+K").Should().StartWith("Réservée au poste");

        Press(post, Avalonia.Input.Key.S, RawInputModifiers.Control);
        ProgrammingTests.Settle(post, 2);
        s.Settings.FooterIsError.Should().BeFalse(s.StatusText);
        s.StatusText.Should().Contain("Raccourcis appliqués");
        post.Config.Shortcuts["MediaBrowser"].Should().Be("Ctrl+Shift+B");
        ClientConfig.Load(Path.Combine(post.DataDir, "client.json")).Shortcuts["MediaBrowser"].Should().Be("Ctrl+Shift+B", "client.json du dossier isole du poste");
        s.IsDirty.Should().BeFalse();
        s.Badge.Should().BeEmpty();
        // Le poste suit tout de suite : clavier, rail, palette, aide.
        post.Shell.Navigation.Single(n => n.Key == "mediatheque").Gesture.Should().Be(ShortcutCatalog.Display("Ctrl+Shift+B"));
        post.Shell.Palette.All.Should().Contain(c => c.Title == "Aller à : Médiathèque" && c.Gesture == ShortcutCatalog.Display("Ctrl+Shift+B"));
        post.Shell.Navigate("antenne");
        Press(post, Avalonia.Input.Key.B, RawInputModifiers.Control | RawInputModifiers.Shift);
        post.Shell.CurrentScreen!.Key.Should().Be("mediatheque", "le nouveau geste marche sans relancer le poste");
        post.Shell.OpenHelp();
        post.Shell.Help.Selected.Key.Should().Be("mediatheque");
        post.Shell.Help.SelectCommand.Execute(post.Shell.Help.Sections.Single(x => x.Key == "antenne"));
        post.Shell.Help.Selected.Rows.Should().Contain(r => r.Gesture == ShortcutCatalog.Display("Ctrl+Shift+B") && r.Note == "par défaut : " + ShortcutCatalog.Display("Ctrl+M"));
    }

    [AvaloniaFact]
    public async Task Unsaved_settings_are_named_at_close_and_revert_asks_in_the_window()
    {
        await using var post = new DemoPost(1600, 900);
        var s = OpenSettings(post);
        s.Settings.ClientName = "STUDIO-2";
        post.Shell.Navigate("antenne");
        s.Badge.Should().Be("●");
        post.Window.Close();
        post.Tick(2);
        post.Dialogs.Current.Should().NotBeNull("la fermeture demande confirmation");
        post.Dialogs.Current!.Question.Should().Be("Quitter sans enregistrer les paramètres ?");
        post.Dialogs.Current.SafeChoice.Should().Be("Continuer l'édition");
        post.Dialogs.Current.CancelCommand.Execute(null);
        ProgrammingTests.Settle(post, 2);
        post.Window.IsVisible.Should().BeTrue();
        post.Shell.CurrentScreen.Should().BeSameAs(s, "« Continuer l'édition » ramene aux Paramètres");

        var revert = s.RevertCommand.ExecuteAsync(null);
        post.Tick(2);
        post.Dialogs.Current!.Question.Should().Be("Abandonner les modifications de ce poste ?");
        post.Shot4("parametres-annuler-1600x900");
        post.Dialogs.Current.ConfirmCommand.Execute(null);
        post.Wait(revert);
        s.Settings.ClientName.Should().Be("STUDIO-1");
        s.IsDirty.Should().BeFalse();
        File.Exists(Path.Combine(post.DataDir, "client.json")).Should().BeFalse("rien n'a ete enregistre");
    }

    [AvaloniaFact]
    public async Task Console_rules_are_assigned_tested_and_saved_in_the_isolated_folder()
    {
        foreach (var (w, h) in new[] { (1600, 900), (1280, 720) })
        {
            await using var post = new DemoPost(w, h);
            var s = OpenSettings(post, PosteSettingsPage.Console);
            var console = s.Console;
            console.HasService.Should().BeTrue();
            console.SelectedDriver = ConsoleSettingsViewModel.Drivers.Single(d => d.Driver == ConsoleDriver.DhdRm2200d);
            console.Host = "192.0.2.50";
            console.ConnectCommand.Execute(null);
            ProgrammingTests.Settle(post, 1);
            post.Links.Should().ContainSingle();
            console.IsConnected.Should().BeTrue();
            console.ConnectionText.Should().StartWith("Connectée");

            console.AddRuleCommand.Execute(null);
            var rule = console.SelectedRule!;
            rule.Label.Should().Be("Fader 1 ouvert");
            rule.Action = ConsoleSettingsViewModel.Actions.Single(a => a.Action == ConsoleActionKind.DeckAPlay);
            console.TestCommand.Execute(rule);
            console.Status.Should().StartWith("Console (test) : « Fader 1 ouvert »", "la règle s'exécute comme si la console avait envoyé le geste")
                .And.Contain("ignoré en AUTO", "mêmes gardes qu'à l'antenne : la demonstration est en AUTO").And.Contain("Deck A : PLAY");
            console.AddRuleCommand.Execute(null);
            console.SelectedRule!.Channel.Should().Be(2, "le premier fader libre");
            ProgrammingTests.Settle(post, 1);
            post.Shot4($"parametres-console-regles-{w}x{h}");

            await s.SaveCommand.ExecuteAsync(null);
            ProgrammingTests.Settle(post, 1);
            s.Settings.FooterIsError.Should().BeFalse(s.StatusText);
            string saved = File.ReadAllText(Path.Combine(post.DataDir, "console.json"));
            saved.Should().Contain("192.0.2.50").And.Contain("Fader 1 ouvert");
            post.Main.ConsoleLabel.Should().Be("CONSOLE OK", "la bande d'etat suit la console");
            post.Console.Mapping.Rules.Should().HaveCount(2);

            // Supprimer une regle : confirmation dans la fenetre qui la nomme.
            var remove = console.RemoveRuleCommand.ExecuteAsync(null);
            post.Tick(2);
            post.Dialogs.Current!.Question.Should().Be("Supprimer la règle « Fader 2 ouvert » ?");
            post.Dialogs.Current.CancelCommand.Execute(null);
            post.Wait(remove);
            console.Rules.Should().HaveCount(2);
        }
    }

    [AvaloniaFact]
    public async Task Audio_test_and_motion_preference_say_what_happens_on_this_poste()
    {
        await using var post = new DemoPost(1600, 900);
        var s = OpenSettings(post, PosteSettingsPage.Audio);
        var pfl = s.Settings.Buses.Single(b => b.Kind == Radio.Client.Core.Settings.BusKind.Pfl);
        await pfl.TestCommand.ExecuteAsync(null);
        pfl.TestStatus.Should().StartWith("Échec : aucune sortie audio pilotable", "les tests n'ouvrent aucune carte son : c'est ecrit, rien n'est cache");
        pfl.Device = pfl.Devices.Single(d => d.Id == "out-2");

        s.SelectedPage = PosteSettingsPage.Appearance;
        s.SystemMotionText.Should().StartWith("Le système demande déjà de réduire");
        s.Settings.ReduceMotion = true;
        await s.SaveCommand.ExecuteAsync(null);
        ProgrammingTests.Settle(post, 1);
        s.Settings.FooterIsError.Should().BeFalse(s.StatusText);
        post.MotionApplied.Should().Equal(true);
        s.StatusText.Should().Contain("Animations réduites").And.Contain("Pré-écoute (PFL) : prise en compte au prochain lancement");
        post.Config.ReduceMotion.Should().BeTrue();
        post.Config.Pfl.DeviceId.Should().Be("out-2");
        post.Shot4("parametres-apparence-enregistre-1600x900");
    }

    // ================================================================== Aide

    [AvaloniaFact]
    public async Task Help_lists_each_screen_searches_every_screen_and_renders_at_both_sizes()
    {
        foreach (var (w, h) in new[] { (1600, 900), (1280, 720) })
        {
            await using var post = new DemoPost(w, h);
            post.Shell.Navigate("piges");
            Press(post, Avalonia.Input.Key.F1, RawInputModifiers.Control);
            var help = post.Shell.Help;
            post.Shell.CurrentScreen.Should().BeSameAs(help);
            post.Window.GetVisualDescendants().OfType<HelpScreenView>().Should().ContainSingle();
            help.Selected.Key.Should().Be("piges");
            help.Selected.Rows.Where(r => r.IsKey).Select(r => r.Action).Should().Equal(ShortcutCatalog.UsesIn(ShortcutScope.AircheckScreen).Select(u => u.Action));
            help.Sections.Select(x => x.Title).Should().Contain(new[] { "Antenne", "Programmation", "Médiathèque", "Cue · Mix · Voice track", "Piges", "Paramètres", "Sens des touches", "À propos" });
            ProgrammingTests.Settle(post, 1);
            post.Shot4($"aide-piges-{w}x{h}");

            help.SelectCommand.Execute(help.Sections.Single(x => x.Key == "antenne"));
            help.Selected.Rows.Should().Contain(r => r.Gesture == ShortcutCatalog.Display("Ctrl+K") && r.Action.StartsWith("Palette de commandes"), "dans ce poste Ctrl+K ouvre la palette");
            help.Selected.Rows.Should().Contain(r => r.Gesture == "F1 à F9, F11");
            post.Shot4($"aide-antenne-{w}x{h}");

            help.Query = "telecharger";
            help.IsSearching.Should().BeTrue();
            help.Results.Select(g => g.Title).Should().Contain("Piges", "la recherche ignore accents et casse");
            help.ResultText.Should().MatchRegex(@"^\d+ touches$");
            ProgrammingTests.Settle(post, 1);
            post.Shot4($"aide-recherche-{w}x{h}");
            help.Query = "zzzz introuvable";
            help.HasNoResult.Should().BeTrue();
            Press(post, Avalonia.Input.Key.Escape);
            help.Query.Should().BeEmpty("Échap efface d'abord la recherche");

            help.SelectCommand.Execute(help.Sections.Single(x => x.IsAbout));
            ProgrammingTests.Settle(post, 2);
            help.IsAboutShown.Should().BeTrue();
            help.AppVersion.Should().Be(ClientVersion.Current);
            help.ContractText.Should().EndWith(ContractVersion.Full);
            help.ServerText.Should().Be("Démonstration : aucun serveur relié.");
            HelpScreenViewModel.Licenses.Select(l => l.Name).Should().Contain(new[] { "Avalonia", "Inter", "JetBrains Mono", "Lucide", "FFmpeg" });
            HelpScreenViewModel.Licenses.Single(l => l.Name == "Lucide").License.Should().Be("ISC");
            HelpScreenViewModel.Licenses.Single(l => l.Name == "Inter").License.Should().Be("SIL OFL 1.1");
            help.OpenLicensesFolderCommand.Execute(null);
            post.Folders.Opened.Should().Contain(AppContext.BaseDirectory);
            post.Shot4($"aide-a-propos-{w}x{h}");
        }
    }

    [Fact]
    public void Licenses_are_next_to_the_executable_except_in_a_signed_macos_bundle_where_they_live_in_resources()
    {
        var bundle = Path.Combine(Path.GetTempPath(), "licences-" + Guid.NewGuid().ToString("N"), "Radio Playout.app", "Contents");
        var macOs = Path.Combine(bundle, "MacOS");
        Directory.CreateDirectory(macOs);
        try
        {
            HelpScreenViewModel.LicensesFolderFor(macOs).Should().Be(macOs, "sans Resources/Licences, les textes restent a cote de l'executable (Windows, archive ad hoc)");
            var licences = Path.Combine(bundle, "Resources", "Licences");
            Directory.CreateDirectory(licences);
            HelpScreenViewModel.LicensesFolderFor(macOs + Path.DirectorySeparatorChar).Should().Be(Path.GetFullPath(licences));
        }
        finally { Directory.Delete(Path.GetDirectoryName(Path.GetDirectoryName(bundle))!, recursive: true); }
    }

    [AvaloniaFact]
    public async Task The_catalog_stays_without_contradiction_and_every_new_screen_has_its_keys()
    {
        await using var post = new DemoPost();
        ShortcutCatalog.Contradictions().Should().BeEmpty();
        foreach (var scope in new[] { ShortcutScope.AircheckScreen, ShortcutScope.PosteSettings, ShortcutScope.Help })
        {
            ShortcutCatalog.UsesIn(scope).Should().NotBeEmpty();
            ShortcutCatalog.UsesIn(scope).Should().OnlyContain(u => ShortcutCatalog.ParseKeys(u.Gesture) != null && Wording.FindBanned(u.Action).Count == 0, $"{scope} : gestes lisibles, vocabulaire du glossaire");
        }
        // Les pas des fleches des piges suivent la regle commune (Maj ×10, Ctrl ÷10).
        ShortcutCatalog.UsesIn(ShortcutScope.AircheckScreen).Single(u => u.Gesture == "Shift+Left").Action.Should().Contain("5 min");
        ShortcutCatalog.UsesIn(ShortcutScope.AircheckScreen).Single(u => u.Gesture == "Ctrl+Left").Action.Should().Contain("3 s");
        ShortcutCatalog.MeaningOf("Space")!.Meaning.Should().Contain("piges");
        post.Shell.Settings.Keys.Should().BeEquivalentTo(ShortcutCatalog.UsesIn(ShortcutScope.PosteSettings));
    }
}
