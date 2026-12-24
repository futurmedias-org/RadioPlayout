using System.IO;
using System.Text.RegularExpressions;
using System.Xml.Linq;
using FluentAssertions;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Raccourcis (regle T6, socle de la refonte 2026-10) : affichage en francais, table unique du sens d'une touche, inventaire des touches de
/// chaque fenetre tenu a jour (compare aux KeyBinding des XAML), capture d'un geste a l'appui. Dans la collection des tests de fenetre : le
/// champ de capture passe par le fil WPF partage, qui ne doit pas tourner pendant qu'un autre test y change de skin.
/// </summary>
[Collection("Test collection for Radio.Client.Tests.VoiceTrackViewModelTests")]
public sealed class ShortcutCatalogTests
{
    // ------------------------------------------------------------------ affichage

    [Theory]
    [InlineData("Ctrl+D1", "Ctrl+1")]
    [InlineData("Ctrl+Return", "Ctrl+Entrée")]
    [InlineData("Space", "Espace")]
    [InlineData("Delete", "Suppr")]
    [InlineData("Escape", "Échap")]
    [InlineData("Insert", "Inser")]
    [InlineData("Ctrl+Up", "Ctrl+↑")]
    [InlineData("Alt+Left", "Alt+←")]
    [InlineData("Ctrl+OemComma", "Ctrl+,")]
    [InlineData("Ctrl+Shift+G", "Ctrl+Maj+G")]
    [InlineData("Ctrl+Alt+G", "Ctrl+Alt+G")]
    [InlineData("Shift+F1", "Maj+F1")]
    [InlineData("Shift+Return", "Maj+Entrée")]
    [InlineData("Home", "Origine")]
    [InlineData("Back", "Retour arrière")]
    [InlineData("D0", "0")]
    [InlineData("P", "P")]
    [InlineData("1", "1")]
    [InlineData("Add", "+")]
    [InlineData("+", "+")]
    [InlineData("NumPad3", "Pavé 3")]
    [InlineData("ctrl+entrée", "Ctrl+Entrée")]
    [InlineData("F1 à F9, F11", "F1 à F9, F11")]
    public void Gestures_are_written_in_french(string gesture, string expected) => ShortcutCatalog.Display(gesture).Should().Be(expected);

    [Fact]
    public void No_shortcut_label_leaks_a_wpf_key_name()
    {
        var shown = ShortcutCatalog.All.Select(d => ShortcutCatalog.Display(d.DefaultGesture) + " " + d.Label)
            .Concat(ShortcutCatalog.Uses.Select(u => u.Display + " " + u.Action))
            .Concat(ShortcutCatalog.Meanings.Select(m => m.Display + " " + m.Meaning));
        foreach (var text in shown) Wording.FindBanned(text).Should().BeEmpty($"« {text} » est ecrit a l'ecran");
    }

    [Fact]
    public void Same_gesture_compares_written_forms()
    {
        ShortcutCatalog.SameGesture("Ctrl+Return", "ctrl+entrée").Should().BeTrue();
        ShortcutCatalog.SameGesture("Ctrl+Enter", "Ctrl+Return").Should().BeTrue();
        ShortcutCatalog.SameGesture("Shift+Ctrl+G", "Ctrl+Maj+G").Should().BeTrue();
        ShortcutCatalog.SameGesture("Ctrl+D1", "Ctrl+1").Should().BeTrue();
        ShortcutCatalog.SameGesture("Ctrl+G", "Ctrl+Shift+G").Should().BeFalse();
        ShortcutCatalog.SameGesture("Bidule", "Bidule").Should().BeFalse("un geste illisible n'egale rien");
    }

    // ------------------------------------------------------------------ sens d'une touche et inventaire

    [Fact]
    public void The_meaning_table_has_one_line_per_gesture()
    {
        ShortcutCatalog.Meanings.Select(m => ShortcutCatalog.Canonical(m.Gesture)).Should().OnlyHaveUniqueItems("une touche, un sens").And.NotContainNulls();
        ShortcutCatalog.MeaningOf("ctrl+entrée")!.Meaning.Should().StartWith("Maintenant");
        ShortcutCatalog.MeaningOf("Q").Should().BeNull("une lettre propre a une fenetre d'edition n'a pas de sens global");
    }

    [Fact]
    public void Every_remappable_default_and_every_gesture_shared_by_two_windows_has_a_meaning()
    {
        foreach (var def in ShortcutCatalog.All) ShortcutCatalog.MeaningOf(def.DefaultGesture).Should().NotBeNull($"{def.Label} ({def.DefaultGesture})");
        var shared = ShortcutCatalog.Uses.GroupBy(u => ShortcutCatalog.Canonical(u.Gesture)).Where(g => g.Select(u => u.Scope).Distinct().Count() > 1);
        foreach (var g in shared)
            if (g.Key is not ("R" or "S" or "Down")) ShortcutCatalog.MeaningOf(g.Key!).Should().NotBeNull($"« {ShortcutCatalog.Display(g.Key!)} » sert dans {string.Join(", ", g.Select(u => ShortcutCatalog.ScopeName(u.Scope)))}");
    }

    [Fact]
    public void Inventory_lines_are_readable_and_contradictions_name_the_lot_that_fixes_them()
    {
        ShortcutCatalog.Uses.Should().OnlyContain(u => ShortcutCatalog.ParseKeys(u.Gesture) != null && u.Action.Length > 0);
        ShortcutCatalog.Uses.GroupBy(u => (ShortcutCatalog.Canonical(u.Gesture), u.Scope)).Should().OnlyContain(g => g.Count() == 1, "une touche apparait une fois par fenetre");
        // Refonte 2026-10 terminee : les lots A a E ont remis d'equerre toutes les touches relevees par le socle.
        ShortcutCatalog.Contradictions().Should().BeEmpty("plus aucune touche ne change de sens d'une fenetre a l'autre");
        ShortcutCatalog.UsesIn(ShortcutScope.Log).Select(u => ShortcutCatalog.Display(u.Gesture)).Should().Contain(new[] { "Alt+Origine", "Ctrl+Maj+G", "Ctrl+Maj+E", "R" })
            .And.NotContain(new[] { "Ctrl+T", "Ctrl+G", "Ctrl+E", "Ctrl+Alt+G" }, "plus de touche du LOG qui contredit son sens ailleurs");
        ShortcutCatalog.UsesIn(ShortcutScope.Antenna).Should().Contain(u => u.Gesture == "Space" && u.Action == "PLAY NEXT (sans effet en AUTO)");
    }

    /// <summary>Familles de touches representees par une seule ligne de l'inventaire : fleches, chiffres 1 a 9, touches F de l'antenne.</summary>
    private static string Family(string canonical, ShortcutScope scope)
    {
        string mods = canonical.Contains('+') ? canonical[..(canonical.LastIndexOf('+') + 1)] : "";
        string key = canonical[(mods.Length)..];
        if (key is "Up" or "Down" or "Left" or "Right") key = "Arrow";
        else if (Regex.IsMatch(key, "^D[1-9]$")) key = "Digit";
        else if (scope == ShortcutScope.Antenna && Regex.IsMatch(key, "^F([1-9]|1[0-2])$")) key = "Fkey";
        return mods + key;
    }

    /// <summary>
    /// Lot D (refonte 2026-10) : les fenetres medias et outils n'ont plus de touche contradictoire ; la mediatheque ne prend ni Espace (rien
    /// ne joue dans une liste) ni Ctrl+Entrée (« maintenant », jamais « en fin ») ; le cue ecoute sur Maj + la lettre du marqueur, plus sur
    /// Ctrl+I / Ctrl+O / Ctrl+E ; le voice track laisse R, S et Ctrl+R a leur sens (M micro, F12 STOP, Retour arrière nouvelle prise) ; cue, mix
    /// et voice track ont les memes pas de fleche (Maj ×10, Ctrl ÷10).
    /// </summary>
    [Fact]
    public void Media_and_tool_windows_follow_the_common_meaning_of_every_key()
    {
        var lotD = new[] { ShortcutScope.MediaLibrary, ShortcutScope.MediaDetail, ShortcutScope.CueEditor, ShortcutScope.MixEditor, ShortcutScope.VoiceTrack };
        ShortcutCatalog.Contradictions().Where(u => lotD.Contains(u.Scope)).Should().BeEmpty();
        bool Uses(ShortcutScope scope, string gesture) => ShortcutCatalog.UsesIn(scope).Any(u => ShortcutCatalog.SameGesture(u.Gesture, gesture));
        Uses(ShortcutScope.MediaLibrary, "Space").Should().BeFalse();
        Uses(ShortcutScope.MediaLibrary, "Ctrl+Return").Should().BeFalse();
        Uses(ShortcutScope.MediaLibrary, "Shift+Return").Should().BeTrue("« en fin » = Maj+Entrée");
        Uses(ShortcutScope.MediaLibrary, "Ctrl+P").Should().BeTrue("la pré-écoute comme à l'antenne");
        foreach (var g in new[] { "Ctrl+I", "Ctrl+O", "Ctrl+E" }) Uses(ShortcutScope.CueEditor, g).Should().BeFalse(g);
        foreach (var g in new[] { "R", "S", "Ctrl+R" }) Uses(ShortcutScope.VoiceTrack, g).Should().BeFalse(g);
        foreach (var scope in new[] { ShortcutScope.CueEditor, ShortcutScope.MixEditor, ShortcutScope.VoiceTrack })
        {
            ShortcutCatalog.UsesIn(scope).Single(u => u.Gesture == "Shift+Left").Action.Should().MatchRegex(@"\b1 s\b", $"{scope} : Maj+← = grand pas (×10)");
            ShortcutCatalog.UsesIn(scope).Single(u => u.Gesture == "Ctrl+Left").Action.Should().MatchRegex(@"\b(10 ms|0,01 s)\b", $"{scope} : Ctrl+← = pas fin (÷10)");
        }
        ShortcutCatalog.MeaningOf("S")!.Meaning.Should().StartWith("Enchaînement", "S pose l'enchaînement dans le cue et dans le mix");
    }

    /// <summary>Le cue n'a pas de KeyBinding (sa table de gestes vit dans le ViewModel) : chacun de ses gestes est dans l'inventaire de la fenetre (aide F1).</summary>
    [Fact]
    public void Every_cue_editor_gesture_is_in_the_inventory_of_its_window()
    {
        var vm = new Radio.Client.Presentation.ViewModels.CueEditorViewModel(new DemoCueStore(), new NoAudition(), new ManualUiClock());
        var known = ShortcutCatalog.UsesIn(ShortcutScope.CueEditor).Select(u => Family(ShortcutCatalog.Canonical(u.Gesture)!, ShortcutScope.CueEditor)).ToHashSet();
        var missing = vm.Shortcuts.Select(s => s.Gesture).Where(g => !known.Contains(Family(ShortcutCatalog.Canonical(g) ?? g, ShortcutScope.CueEditor))).ToList();
        missing.Should().BeEmpty("chaque geste de l'éditeur de cue est écrit dans l'aide F1");
        vm.Shortcuts.Should().OnlyContain(s => Wording.FindBanned(s.Description).Count == 0 && !s.Description.Contains("cue-in") && !s.Description.Contains("segue"), "vocabulaire du glossaire");
    }

}
