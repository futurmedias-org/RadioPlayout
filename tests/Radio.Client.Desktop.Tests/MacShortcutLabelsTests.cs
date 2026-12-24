using System.Text;
using System.Text.RegularExpressions;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Desktop.Controls;
using Radio.Client.Presentation.Settings;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Les tests qui posent les conventions macOS dans le catalogue (etat statique du processus) passent seuls, apres les autres : aucun test
/// lance en parallele ne voit « ⌘S » a la place de « Ctrl+S ».
/// </summary>
[CollectionDefinition(Name, DisableParallelization = true)]
public sealed class ShortcutPlatformCollection
{
    public const string Name = "Conventions des gestes (macOS)";
}

/// <summary>
/// Gestes ecrits selon le systeme : sous macOS, les conventions d'Apple (« ⌘S », « ⇧⌘G », « ⌥1 », « ⌘↩ »), sous Windows rien ne change
/// (« Ctrl+S », « Ctrl+Maj+G ») ; le format du fichier de reglages (« Ctrl+Return ») est le meme partout. Garde statique : plus aucun geste
/// ecrit en dur dans les vues et les chaines affichees ; rendu headless en mode macOS : aucun « Ctrl » a l'ecran (captures dans
/// <see cref="DemoPost.MacShotsDir"/>).
/// </summary>
[Collection(ShortcutPlatformCollection.Name)]
public sealed class MacShortcutLabelsTests
{
    /// <summary>Pose les conventions d'un systeme le temps d'un test, puis remet celles de Windows (defaut).</summary>
    private sealed class PlatformScope : IDisposable
    {
        public PlatformScope(ShortcutPlatform platform) => ShortcutCatalog.Platform = platform;
        public void Dispose() => ShortcutCatalog.Platform = ShortcutPlatform.Windows;
    }

    // ================================================================== rendu des gestes

    [Theory]
    [InlineData("Ctrl+S", "⌘S", "Ctrl+S")]
    [InlineData("Alt+D1", "⌥1", "Alt+1")]
    [InlineData("Ctrl+Shift+G", "⇧⌘G", "Ctrl+Maj+G")]
    [InlineData("Ctrl+Maj+G", "⇧⌘G", "Ctrl+Maj+G")]
    [InlineData("Ctrl+Up", "⌘↑", "Ctrl+↑")]
    [InlineData("Ctrl+Return", "⌘↩", "Ctrl+Entrée")]
    [InlineData("Shift+Return", "⇧↩", "Maj+Entrée")]
    [InlineData("Back", "⌫", "Retour arrière")]
    [InlineData("Delete", "⌦", "Suppr")]
    [InlineData("Escape", "⎋", "Échap")]
    [InlineData("Space", "Espace", "Espace")]
    [InlineData("F1", "F1", "F1")]
    [InlineData("Shift+F1", "⇧F1", "Maj+F1")]
    [InlineData("Ctrl+F1", "⌘F1", "Ctrl+F1")]
    [InlineData("Ctrl+OemComma", "⌘,", "Ctrl+,")]
    [InlineData("Ctrl+Shift+M", "⇧⌘M", "Ctrl+Maj+M")] // MICRO à l'antenne
    [InlineData("Ctrl+PageDown", "⌘⇟", "Ctrl+Page suiv.")]
    [InlineData("Alt+Home", "⌥↖", "Alt+Origine")]
    [InlineData("Win+X", "⌃X", "Windows+X")]
    [InlineData("Ctrl+Shift+Alt+Win+K", "⌃⌥⇧⌘K", "Ctrl+Maj+Alt+Windows+K")]
    [InlineData("F1 à F9", "F1 à F9", "F1 à F9")]
    public void Gestures_follow_the_platform_conventions(string gesture, string mac, string windows)
    {
        using (new PlatformScope(ShortcutPlatform.MacOS))
            ShortcutCatalog.Display(gesture).Should().Be(mac, "sous macOS : symboles d'Apple sans « + », dans l'ordre ⌃ ⌥ ⇧ ⌘");
        ShortcutCatalog.Display(gesture).Should().Be(windows, "sous Windows, rien ne change");
    }

    [Theory]
    [InlineData("Jour précédent (Alt+←)", "Jour précédent (⌥←)")]
    [InlineData("Aller à l'heure en cours (Ctrl+Maj+N)", "Aller à l'heure en cours (⇧⌘N)")]
    [InlineData("les carts gardent F1 à F9, F11 et Maj+F1 à Maj+F12.", "les carts gardent F1 à F9, F11 et ⇧F1 à ⇧F12.")]
    [InlineData("carts F1–F9 / F11 / Maj+F1–F12", "carts F1–F9 / F11 / ⇧F1–F12")]
    [InlineData("glisser ⋮⋮ ou Ctrl+↑ / ↓ pour réordonner", "glisser ⋮⋮ ou ⌘↑ / ↓ pour réordonner")]
    [InlineData("Curseur −10 ms (Ctrl+→ : +10 ms)", "Curseur −10 ms (⌘→ : +10 ms)")]
    [InlineData("Clic : une case · Ctrl+clic : en ajouter · Maj+clic ou glisser", "Clic : une case · ⌘-clic : en ajouter · ⇧-clic ou glisser")]
    [InlineData("molette = zoom · Maj+molette = défiler", "molette = zoom · ⇧-molette = défiler")]
    [InlineData("← (Maj ×10, Ctrl ÷10)", "← (⇧ ×10, ⌘ ÷10)")]
    [InlineData("Mode d'antenne (Ctrl+1 AUTO, Ctrl+2 ASSIST, Ctrl+3 LIVE)", "Mode d'antenne (⌘1 AUTO, ⌘2 ASSIST, ⌘3 LIVE)")]
    [InlineData("Fermer (Échap) · Entrée : en suivant · Retour arrière : nouvelle prise · Suppr", "Fermer (⎋) · ↩ : en suivant · ⌫ : nouvelle prise · ⌦")]
    [InlineData("Supprimer l'entrée ; Entrées et Échappement", "Supprimer l'entrée ; Entrées et Échappement")]
    [InlineData("Aide, Ctrl+F1).", "Aide, ⌘F1).")]
    public void Gestures_quoted_in_a_sentence_follow_the_platform(string text, string mac)
    {
        using (new PlatformScope(ShortcutPlatform.MacOS))
        {
            ShortcutCatalog.DisplayText(text).Should().Be(mac);
            ShortcutCatalog.DisplayText(mac).Should().Be(mac, "un texte deja ecrit pour macOS ne change plus");
        }
        ShortcutCatalog.DisplayText(text).Should().Be(text, "sous Windows, la phrase reste telle quelle");
    }

    [Fact]
    public void Markup_extensions_render_a_gesture_a_key_or_a_sentence()
    {
        using (new PlatformScope(ShortcutPlatform.MacOS))
        {
            new KeyExtension("Ctrl+S").ProvideValue(null!).Should().Be("⌘S");
            new KeyExtension("Échap").ProvideValue(null!).Should().Be("⎋", "une touche dessinee seule suit aussi les conventions");
            new KeyExtension("Insérer en fin d'heure (Maj+Entrée)").ProvideValue(null!).Should().Be("Insérer en fin d'heure (⇧↩)");
            var gesture = new GestureExtension("Ctrl+Shift+X").ProvideValue(null!);
            gesture.Should().NotBeNull();
            MenuGestures.Text(gesture).Should().Be("⇧⌘X", "les menus ecrivent leurs gestes comme le reste du poste");
            ShortcutCatalog.CommandKeyName.Should().Be("⌘");
            Radio.Client.Desktop.Platform.PlatformChrome.CommandKeyName.Should().Be("⌘");
        }
        new KeyExtension("Ctrl+Maj+G").ProvideValue(null!).Should().Be("Ctrl+Maj+G");
        MenuGestures.Text(new GestureExtension("Ctrl+Shift+X").ProvideValue(null!)).Should().Be("Ctrl+Maj+X", "et non « Ctrl+Shift+X » du theme");
        ShortcutCatalog.CommandKeyName.Should().Be("Ctrl");
    }

    [AvaloniaFact]
    public async Task The_settings_file_format_does_not_change_under_macos()
    {
        using var _ = new PlatformScope(ShortcutPlatform.MacOS);
        PosteSettingsScreenViewModel.GestureOf(new KeyChord("D4", KeyModifiers.Control | KeyModifiers.Shift)).Should().Be("Ctrl+Shift+D4");
        ShortcutCatalog.Canonical("⇧⌘G").Should().BeNull("un geste ecrit a l'ecran n'est jamais relu comme reglage");
        ShortcutCatalog.Canonical("Ctrl+Maj+G").Should().Be("Ctrl+Shift+G");
        ShortcutCatalog.All.Single(d => d.Key == "PlaySelectedNow").DefaultGesture.Should().Be("Ctrl+Return");
        await using var post = new DemoPost(1280, 720);
        post.Shell.Navigate("parametres");
        post.Tick(3);
        var settings = post.Shell.Settings.Settings;
        var moveUp = settings.Shortcuts.Single(s => s.Definition.Key == "MoveUp");
        moveUp.Gesture = "Ctrl+Shift+Up";
        moveUp.Display.Should().Be("⇧⌘↑");
        moveUp.DefaultText.Should().Be("par défaut : ⌘↑");
        var saved = System.Text.Json.JsonDocument.Parse(settings.ExportShortcutsJson()).RootElement;
        saved.GetProperty("MoveUp").GetString().Should().Be("Ctrl+Shift+Up", "le fichier de reglages garde son format");
        saved.GetProperty("PlaySelectedNow").GetString().Should().Be("Ctrl+Return");
        saved.EnumerateObject().Select(p => p.Value.GetString()).Should().NotContain(g => g!.Contains('⌘') || g.Contains('⇧'));
    }

    // ================================================================== garde statique

    private static string Root([System.Runtime.CompilerServices.CallerFilePath] string here = "")
        => Path.GetFullPath(Path.Combine(Path.GetDirectoryName(here)!, "..", ".."));

    private static string Desktop => Path.Combine(Root(), "src", "Client", "Radio.Client.Desktop");
    private static string Presentation => Path.Combine(Root(), "src", "Client", "Radio.Client.Presentation");

    private static IEnumerable<string> Sources(string dir, string pattern)
        => Directory.EnumerateFiles(dir, pattern, SearchOption.AllDirectories)
            .Where(f => !f.Contains(Path.DirectorySeparatorChar + "obj" + Path.DirectorySeparatorChar) && !f.Contains(Path.DirectorySeparatorChar + "bin" + Path.DirectorySeparatorChar));

    /// <summary>Un geste ecrit a la Windows : « Ctrl+ », « Alt+ », « Maj+ » (pas au milieu d'un mot).</summary>
    private static readonly Regex WrittenGesture = new(@"(?<![\p{L}\p{N}])(Ctrl|Alt|Maj)\+", RegexOptions.CultureInvariant);

    private static int LineOf(string text, int index) => text.AsSpan(0, index).Count('\n') + 1;

    [Fact]
    public void No_gesture_is_written_by_hand_in_the_views()
    {
        var offenders = new List<string>();
        int rendered = 0;
        foreach (var file in Sources(Desktop, "*.axaml"))
        {
            string text = File.ReadAllText(file);
            // Commentaires masques (meme longueur, numeros de ligne gardes) ; {c:Key …} et {c:Gesture …} passent par ShortcutCatalog.
            string masked = Regex.Replace(text, "<!--.*?-->", m => Regex.Replace(m.Value, "[^\n]", " "), RegexOptions.Singleline);
            masked = Regex.Replace(masked, @"\{c:(Key|Gesture)\s[^}]*\}", m => { rendered++; return new string(' ', m.Length); });
            foreach (Match m in WrittenGesture.Matches(masked))
                offenders.Add($"{Path.GetRelativePath(Root(), file)}:{LineOf(masked, m.Index)}");
        }
        rendered.Should().BeGreaterThan(150, "les libelles des vues passent par {c:Key …} et {c:Gesture …}");
        offenders.Should().BeEmpty("un geste se lit sous Windows comme sous macOS : {c:Key Ctrl+S}, {c:Key 'phrase (Ctrl+S)'}, InputGesture=\"{c:Gesture Ctrl+P}\"");
    }

    /// <summary>
    /// Fichiers ou un geste ecrit est legitime : le catalogue (definitions, inventaire, rendu) et l'analyseur des gestes des editeurs (il
    /// fabrique le geste texte « Ctrl+S » d'une touche appuyee).
    /// </summary>
    private static readonly string[] GestureSources =
    {
        Path.Combine("Shortcuts", "ShortcutCatalog.cs"),
        Path.Combine("Shell", "ScreenKeys.cs"),
    };

    [Fact]
    public void No_gesture_is_written_by_hand_in_displayed_strings()
    {
        var offenders = new List<string>();
        int checkedLiterals = 0;
        foreach (var file in Sources(Presentation, "*.cs").Concat(Sources(Desktop, "*.cs")))
        {
            if (GestureSources.Any(g => file.EndsWith(Path.DirectorySeparatorChar + g, StringComparison.Ordinal))) continue;
            string src = File.ReadAllText(file);
            foreach (var lit in CSharpLiterals.Read(src))
            {
                if (!WrittenGesture.IsMatch(lit.Text)) continue;
                checkedLiterals++;
                if (Allowed(src, lit)) continue;
                offenders.Add($"{Path.GetRelativePath(Root(), file)}:{LineOf(src, lit.Start)} « {lit.Text} »");
            }
        }
        checkedLiterals.Should().BeGreaterThan(30);
        offenders.Should().BeEmpty("une chaine affichee ecrit ses gestes par ShortcutCatalog.Display(\"Ctrl+2\") (ou DisplayText pour « Maj+clic ») ; "
            + "seuls restent les gestes au format des reglages passes a une methode, un case ou une cle de dictionnaire");
    }

    /// <summary>
    /// Un litteral qui cite un geste est permis : en argument de ShortcutCatalog.Display / DisplayText ; ou au format du fichier de reglages
    /// (« Ctrl+Shift+G », relu tel quel par le catalogue) quand il n'est pas lui-meme la valeur affichee (argument, case, cle, comparaison).
    /// </summary>
    private static bool Allowed(string src, CSharpLiterals.Literal lit)
    {
        string before = src[..lit.Start].TrimEnd();
        if (before.EndsWith("Display(", StringComparison.Ordinal) || before.EndsWith("DisplayText(", StringComparison.Ordinal)) return true;
        if (ShortcutCatalog.Canonical(lit.Text) != lit.Text) return false;
        return !(before.EndsWith('=') || before.EndsWith("=>", StringComparison.Ordinal) || before.EndsWith("return", StringComparison.Ordinal)
            || before.EndsWith('?') || before.EndsWith(':') || before.EndsWith('+'));
    }

    // ================================================================== rendu headless en mode macOS

    /// <summary>Textes visibles d'un arbre (blocs de texte, champs, filigranes) et infobulles des controles visibles.</summary>
    private static (List<string> Visible, List<string> Tips) Texts(Visual root)
    {
        var visible = new List<string>();
        var tips = new List<string>();
        foreach (var v in root.GetVisualDescendants().Prepend(root))
        {
            if (v is not Control c || !c.IsEffectivelyVisible || c.Bounds.Width <= 0 || c.Bounds.Height <= 0) continue;
            if (ToolTip.GetTip(c) is string tip && tip.Length > 0) tips.Add(tip);
            switch (c)
            {
                case TextBlock tb:
                    string? t = tb.Inlines is { Count: > 0 } inlines ? string.Concat(inlines.OfType<Run>().Select(r => r.Text)) : tb.Text;
                    if (!string.IsNullOrEmpty(t)) visible.Add(t);
                    break;
                case TextBox box:
                    if (!string.IsNullOrEmpty(box.Text)) visible.Add(box.Text);
                    if (!string.IsNullOrEmpty(box.Watermark)) visible.Add(box.Watermark);
                    break;
            }
        }
        return (visible, tips);
    }

    private static void NoWindowsGesture(DemoPost post, string where, List<string> seen)
    {
        var (visible, tips) = Texts(post.Window);
        visible.Should().NotBeEmpty(where);
        seen.AddRange(visible);
        visible.Where(t => t.Contains("Ctrl", StringComparison.Ordinal) || WrittenGesture.IsMatch(t)).Should().BeEmpty($"{where} : aucun texte visible n'ecrit « Ctrl » sous macOS");
        tips.Where(t => t.Contains("Ctrl", StringComparison.Ordinal) || WrittenGesture.IsMatch(t)).Should().BeEmpty($"{where} : les infobulles non plus");
    }

    [AvaloniaFact]
    public async Task Antenna_settings_help_and_palette_write_macos_gestures()
    {
        using var _ = new PlatformScope(ShortcutPlatform.MacOS);
        var seen = new List<string>();
        await using (var post = new DemoPost(1600, 900))
        {
            post.Tick(25);
            // Antenne : touches dessinees, infobulles, palette en bas a droite
            NoWindowsGesture(post, "Antenne", seen);
            post.ShotMac("antenne-mac-1600x900");
            seen.Should().Contain("⌘", "la touche Commande de la palette (⌘ K)");
            post.Main.Cartwall.Right.SelectedPage!.Cells[11].KeyLabel.Should().Be("⇧F12");

            // Cartoucheur : chaque case ecrit sa touche a la mac.
            post.Shell.Navigate("cartoucheur");
            post.Tick(5);
            NoWindowsGesture(post, "Cartoucheur", seen);
            post.ShotMac("cartoucheur-mac-1600x900");
            seen.Should().Contain(new[] { "⇧F1", "⇧F5" }, "les cases du volet de droite ecrivent leur touche a la mac");

            // Paramètres : chaque section, puis Raccourcis en capture
            post.Shell.Navigate("parametres");
            var s = post.Shell.Settings;
            foreach (var page in Enum.GetValues<PosteSettingsPage>())
            {
                s.SelectedPage = page;
                ProgrammingTests.Settle(post, 2);
                NoWindowsGesture(post, $"Paramètres › {page}", seen);
            }
            s.SelectedPage = PosteSettingsPage.Shortcuts;
            ProgrammingTests.Settle(post, 2);
            post.ShotMac("parametres-raccourcis-mac-1600x900");
            s.Pages.Select(p => p.Gesture).Should().StartWith(new[] { "⌥1", "⌥2" });
            s.ShortcutLines.Select(l => l.Row.Display).Should().Contain(new[] { "⌘1", "⌘↩", "⌘↑", "⇧⌘X", "⌘," });

            // Aide : chaque section (catalogue des raccourcis, phrases comprises)
            post.Shell.Navigate("aide");
            var help = post.Shell.Help;
            foreach (var section in help.Sections)
            {
                help.SelectCommand.Execute(section);
                ProgrammingTests.Settle(post, 2);
                NoWindowsGesture(post, $"Aide › {section.Title}", seen);
                if (!section.IsAbout)
                    section.Rows.Where(r => r.IsKey).SelectMany(r => new[] { r.Gesture, r.Action, r.Note })
                        .Where(t => t.Contains("Ctrl", StringComparison.Ordinal) || WrittenGesture.IsMatch(t)).Should().BeEmpty($"Aide › {section.Title}, lignes hors ecran comprises");
            }
            help.SelectCommand.Execute(help.Sections.Single(x => x.Key == "antenne"));
            ProgrammingTests.Settle(post, 2);
            post.ShotMac("aide-antenne-mac-1600x900");
            help.SelectCommand.Execute(help.Sections.Single(x => x.Key == "editeurs"));
            ProgrammingTests.Settle(post, 2);
            post.ShotMac("aide-editeurs-mac-1600x900");
            // Sur Mac, on cherche « cmd s » : les symboles se lisent comme des mots.
            help.Query = "cmd s";
            post.Tick(3);
            help.Results.SelectMany(g => g.Rows).Should().Contain(r => r.Gesture == "⌘S");
            help.Query = "";

            // Palette (⌘K) : toutes les actions et leurs gestes
            post.Shell.Navigate("antenne");
            post.Tick(5);
            post.Shell.Palette.Open();
            post.Shell.Palette.Query = "";
            post.Tick(3);
            NoWindowsGesture(post, "Palette", seen);
            post.ShotMac("palette-mac-1600x900");
            post.Shell.Palette.All.Where(c => c.Gesture.Contains("Ctrl", StringComparison.Ordinal) || WrittenGesture.IsMatch(c.Gesture) || WrittenGesture.IsMatch(c.Title))
                .Select(c => $"{c.Title} {c.Gesture}").Should().BeEmpty();
            post.Shell.Palette.All.Should().Contain(c => c.Gesture == "⇧⌘G").And.Contain(c => c.Gesture == "⌘F1");
            post.Shell.Palette.Query = "cmd";
            post.Tick(2);
            post.Shell.Palette.Results.Should().NotBeEmpty("« cmd » trouve les actions ecrites « ⌘… »");
            post.Shell.Palette.Close();
        }

        // 1280 × 720 : les libelles Mac plus courts gardent leurs alignements
        await using (var small = new DemoPost(1280, 720))
        {
            small.Tick(25);
            NoWindowsGesture(small, "Antenne 1280 × 720", seen);
            small.ShotMac("antenne-mac-1280x720");
            small.Shell.Navigate("parametres");
            small.Shell.Settings.SelectedPage = PosteSettingsPage.Shortcuts;
            ProgrammingTests.Settle(small, 2);
            small.ShotMac("parametres-raccourcis-mac-1280x720");
        }
        seen.Should().Contain(t => t.Contains('⌘'));
    }

    [AvaloniaFact]
    public async Task Context_menus_write_their_gestures_like_the_rest_of_the_post()
    {
        await using var post = new DemoPost(1600, 900);
        post.Tick(10);
        var owner = post.Window.GetVisualDescendants().OfType<Control>().First(c => c.ContextMenu is { } m && m.Items.OfType<MenuItem>().Any(i => i.InputGesture is not null));
        var menu = owner.ContextMenu!;
        menu.Open(owner);
        post.Tick(3);
        string Gesture(string header) => menu.Items.OfType<MenuItem>().Single(i => (i.Header as string) == header)
            .GetVisualDescendants().OfType<TextBlock>().Single(t => t.Name == MenuGestures.PartName).Text ?? "";
        try
        {
            Gesture("Pré-écoute (PFL)").Should().Be("Ctrl+P");
            Gesture("Enchaînement avec la suivante (éditeur de mix)…").Should().Be("Ctrl+Maj+X", "en francais, comme dans l'aide");
        }
        finally { menu.Close(); }
    }
}

/// <summary>Litteraux de chaine d'un source C# (hors commentaires), sans le contenu de leurs trous d'interpolation (lus a part).</summary>
internal static class CSharpLiterals
{
    public sealed record Literal(string Text, int Start);

    public static List<Literal> Read(string src)
    {
        var found = new List<Literal>();
        int i = 0;
        while (i < src.Length)
        {
            char c = src[i];
            if (c == '/' && i + 1 < src.Length && src[i + 1] == '/') { while (i < src.Length && src[i] != '\n') i++; continue; }
            if (c == '/' && i + 1 < src.Length && src[i + 1] == '*') { int e = src.IndexOf("*/", i + 2, StringComparison.Ordinal); i = e < 0 ? src.Length : e + 2; continue; }
            if (c == '\'')
            {
                int j = i + 1;
                j += j < src.Length && src[j] == '\\' ? 2 : 1;
                if (j < src.Length && src[j] == '\'') { i = j + 1; continue; }
            }
            if (StartsLiteral(src, i)) { i = ReadLiteral(src, i, found); continue; }
            i++;
        }
        return found;
    }

    private static bool StartsLiteral(string s, int i)
    {
        if (s[i] == '"') return true;
        if (s[i] is not ('$' or '@')) return false;
        int j = i;
        while (j < s.Length && s[j] is '$' or '@') j++;
        return j < s.Length && s[j] == '"' && j - i <= 3;
    }

    private static int ReadLiteral(string s, int i, List<Literal> found)
    {
        int start = i;
        bool interp = false, verbatim = false;
        while (s[i] is '$' or '@') { if (s[i] == '$') interp = true; else verbatim = true; i++; }
        int quotes = 0;
        while (i < s.Length && s[i] == '"' && quotes < 3) { quotes++; i++; }
        bool raw = quotes == 3;
        if (!raw && quotes == 2) { found.Add(new Literal("", start)); return i; } // ""
        var text = new StringBuilder();
        while (i < s.Length)
        {
            char c = s[i];
            if (raw) { if (string.CompareOrdinal(s, i, "\"\"\"", 0, 3) == 0) { i += 3; break; } }
            else if (verbatim) { if (c == '"') { if (i + 1 < s.Length && s[i + 1] == '"') { text.Append('"'); i += 2; continue; } i++; break; } }
            else
            {
                if (c == '\\' && i + 1 < s.Length) { text.Append(s[i + 1]); i += 2; continue; }
                if (c == '"') { i++; break; }
                if (c == '\n') break;
            }
            if (interp && c == '{')
            {
                if (!raw && i + 1 < s.Length && s[i + 1] == '{') { text.Append('{'); i += 2; continue; }
                // trou d'interpolation : du code (avec ses propres litteraux) jusqu'a l'accolade fermante
                int depth = 1;
                i++;
                text.Append('\u0001');
                while (i < s.Length && depth > 0)
                {
                    if (StartsLiteral(s, i)) { i = ReadLiteral(s, i, found); continue; }
                    if (s[i] == '{') depth++;
                    else if (s[i] == '}') depth--;
                    i++;
                }
                continue;
            }
            if (interp && c == '}' && !raw && i + 1 < s.Length && s[i + 1] == '}') { text.Append('}'); i += 2; continue; }
            text.Append(c);
            i++;
        }
        found.Add(new Literal(text.ToString(), start));
        return i;
    }
}
