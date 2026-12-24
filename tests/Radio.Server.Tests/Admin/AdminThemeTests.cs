using System.Globalization;
using System.Text.RegularExpressions;
using FluentAssertions;
using Xunit;

namespace Radio.Server.Tests.Admin;

/// <summary>
/// Feuille de style de l'administration web (complement ADR-0044, section Presentation) : les deux blocs du theme sombre (preference du systeme, theme force) restent identiques, et
/// chaque couple texte / surface atteint le contraste AA (4,5:1) dans les deux themes, pastilles teintees comprises. Rien n'est externe.
/// </summary>
public sealed class AdminThemeTests
{
    private static string Css()
    {
        using var stream = typeof(Radio.Server.Api.Admin.AdminWeb).Assembly.GetManifestResourceStream("admin-assets/admin.css")!;
        using var reader = new StreamReader(stream);
        return reader.ReadToEnd();
    }

    private static string Block(string css, string selector)
    {
        int start = css.IndexOf(selector, StringComparison.Ordinal);
        start.Should().BeGreaterThanOrEqualTo(0, selector);
        int open = css.IndexOf('{', start), close = css.IndexOf('}', open);
        return css[(open + 1)..close];
    }

    private static Dictionary<string, string> Tokens(string block)
        => Regex.Matches(block, @"--([a-z0-9-]+):\s*(#[0-9A-Fa-f]{6,8})").ToDictionary(m => m.Groups[1].Value, m => m.Groups[2].Value);

    private static Dictionary<string, string> Light => Tokens(Block(Css(), ":root {"));
    private static Dictionary<string, string> Dark => Tokens(Block(Css(), ":root[data-theme=\"dark\"] {"));

    private static (double R, double G, double B, double A) Parse(string hex)
    {
        double C(int i) => int.Parse(hex.AsSpan(i, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture) / 255.0;
        return (C(1), C(3), C(5), hex.Length == 9 ? C(7) : 1);
    }

    /// <summary>Teinte translucide posee sur une surface opaque.</summary>
    private static string Over(string top, string under)
    {
        var (r, g, b, a) = Parse(top);
        var u = Parse(under);
        int M(double t, double d) => (int)Math.Round((t * a + d * (1 - a)) * 255);
        return $"#{M(r, u.R):X2}{M(g, u.G):X2}{M(b, u.B):X2}";
    }

    private static double Luminance(string hex)
    {
        var (r, g, b, _) = Parse(hex);
        double L(double c) => c <= 0.03928 ? c / 12.92 : Math.Pow((c + 0.055) / 1.055, 2.4);
        return 0.2126 * L(r) + 0.7152 * L(g) + 0.0722 * L(b);
    }

    private static double Contrast(string a, string b)
    {
        double la = Luminance(a), lb = Luminance(b);
        return (Math.Max(la, lb) + 0.05) / (Math.Min(la, lb) + 0.05);
    }

    public static IEnumerable<object[]> Themes => new[] { new object[] { "clair" }, new object[] { "sombre" } };

    private static Dictionary<string, string> Theme(string name) => name == "clair" ? Light : Dark;

    [Fact]
    public void Dark_tokens_are_the_same_for_the_system_preference_and_the_forced_theme()
    {
        string css = Css();
        var system = Tokens(Block(css, ":root:not([data-theme=\"light\"]) {"));
        system.Should().NotBeEmpty();
        system.Should().BeEquivalentTo(Dark, "les deux blocs du sombre se recopient, faute de chaîne de build");
        Light.Keys.Should().BeEquivalentTo(Dark.Keys, "chaque couleur existe dans les deux thèmes");
    }

    [Theory]
    [MemberData(nameof(Themes))]
    public void Text_reaches_aa_on_every_surface(string theme)
    {
        var t = Theme(theme);
        foreach (var surface in new[] { "page", "rail", "panel", "panel-head", "sunken", "field", "hover", "selected" })
            foreach (var text in new[] { "text", "text-2", "muted" })
                Contrast(t[text], t[surface]).Should().BeGreaterThanOrEqualTo(4.5, $"{theme} : {text} sur {surface}");
    }

    [Theory]
    [MemberData(nameof(Themes))]
    public void State_colors_reach_aa_as_text_and_inside_their_tinted_pill(string theme)
    {
        var t = Theme(theme);
        // Texte d'etat seul (liens, messages, confirmations).
        foreach (var state in new[] { "onair", "ready", "cue", "warning", "error", "info", "auto", "assist", "live" })
            foreach (var surface in new[] { "page", "panel", "panel-head", "sunken" })
                Contrast(t[state], t[surface]).Should().BeGreaterThanOrEqualTo(4.5, $"{theme} : {state} sur {surface}");
        // Pastille teintee, posee sur un panneau, sur son en-tete ou sur une ligne selectionnee.
        foreach (var (state, soft) in new[] { ("ready", "ready-soft"), ("cue", "cue-soft"), ("warning", "warning-soft"), ("info", "info-soft"), ("auto", "auto-soft"), ("assist", "assist-soft"), ("live", "live-soft") })
            foreach (var surface in new[] { "panel", "panel-head", "selected", "hover" })
                Contrast(t[state], Over(t[soft], t[surface])).Should().BeGreaterThanOrEqualTo(4.5, $"{theme} : {state} dans sa pastille sur {surface}");
        // Bandeau d'erreur et zone de suppression : le texte courant et le titre rose sur leur teinte.
        foreach (var surface in new[] { "panel", "page" })
        {
            Contrast(t["text"], Over(t["error-soft"], t[surface])).Should().BeGreaterThanOrEqualTo(4.5, $"{theme} : texte sur bandeau d'erreur");
            Contrast(t["error"], Over(t["error-soft"], t[surface])).Should().BeGreaterThanOrEqualTo(4.5, $"{theme} : titre de la zone de suppression");
            Contrast(t["text"], Over(t["warning-soft"], t[surface])).Should().BeGreaterThanOrEqualTo(4.5, $"{theme} : texte sur bandeau d'alerte");
            Contrast(t["text"], Over(t["ready-soft"], t[surface])).Should().BeGreaterThanOrEqualTo(4.5, $"{theme} : texte sur bandeau de réussite");
        }
    }

    [Theory]
    [MemberData(nameof(Themes))]
    public void Solid_pills_and_buttons_reach_aa_and_focus_is_visible(string theme)
    {
        var t = Theme(theme);
        foreach (var (on, fill) in new[] { ("onair-on", "onair-fill"), ("ready-on", "ready-fill"), ("cue-on", "cue-fill"), ("warning-on", "warning-fill"), ("error-on", "error-fill") })
            Contrast(t[on], t[fill]).Should().BeGreaterThanOrEqualTo(4.5, $"{theme} : {on} sur {fill}");
        foreach (var surface in new[] { "page", "panel", "rail" })
            Contrast(t["focus"], t[surface]).Should().BeGreaterThanOrEqualTo(3, $"{theme} : anneau de focus sur {surface}");
        Contrast(t["hair-strong"], t["field"]).Should().BeGreaterThanOrEqualTo(1.8, $"{theme} : bord d'un champ");
    }

    [Fact]
    public void The_bridge_keys_are_readable_lit_or_not()
    {
        var b = Tokens(Block(Css(), ".bridge {"));
        foreach (var key in new[] { "key", "key-top" })
            foreach (var text in new[] { "key-text", "key-state" })
                Contrast(b[text], b[key]).Should().BeGreaterThanOrEqualTo(4.5, $"{text} sur {key}");
        foreach (var text in new[] { "key-lit-text", "key-lit-state" })
            Contrast(b[text], b["key-lit"]).Should().BeGreaterThanOrEqualTo(4.5, $"{text} sur la touche allumée");
        Contrast(b["key-text"], b["bridge"]).Should().BeGreaterThanOrEqualTo(4.5);
        Contrast(b["focus"], b["bridge"]).Should().BeGreaterThanOrEqualTo(3);
    }

    [Fact]
    public void The_style_sheet_loads_nothing_from_elsewhere()
    {
        string css = Css();
        Regex.Matches(css, @"url\(""?([^"")]+)""?\)").Select(m => m.Groups[1].Value).Should().OnlyContain(u => !u.Contains(':') && !u.StartsWith("//", StringComparison.Ordinal), "polices servies par le serveur");
        css.Should().NotContain("@import");
    }
}
