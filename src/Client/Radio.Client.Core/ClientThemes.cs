using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>Un theme sur mesure garde sur ce poste (ADR-0050) : les valeurs des jetons choisis ; le reste du theme se calcule a l'application.</summary>
public sealed class ThemePresetConfig
{
    public string Id { get; set; } = "";
    public string Name { get; set; } = "";
    /// <summary>La description d'ou il vient, pour s'en souvenir.</summary>
    public string? Description { get; set; }
    public DateTime CreatedUtc { get; set; }
    public Dictionary<string, string> Colors { get; set; } = new(StringComparer.Ordinal);
}

/// <summary>Le theme actif d'un poste. Un theme enregistre est une donnee : le fichier de reglages a pu etre change a la main.</summary>
public static class ClientThemes
{
    public static ThemePresetConfig? Find(ClientConfig config, string? id) => id is null ? null : config.ThemePresets.FirstOrDefault(p => p.Id == id);

    /// <summary>Palette complete d'un theme enregistre, ou la raison ecrite pour laquelle il ne s'applique pas (illisible : ThemeGuard).</summary>
    public static (IReadOnlyDictionary<string, string>? Palette, string? Problem) Palette(ThemePresetConfig preset)
    {
        var problems = ThemeGuard.Validate(preset.Colors);
        return problems.Count > 0
            ? (null, $"Le thème « {preset.Name} » n'est pas lisible ({problems[0]}) : thème d'origine.")
            : (ThemeGuard.Expand(preset.Colors), null);
    }

    /// <summary>
    /// Palette du theme actif du poste. (null, null) = le theme d'origine, choisi ; (null, raison) = le theme d'origine, parce que le theme choisi a
    /// disparu ou n'est pas lisible.
    /// </summary>
    public static (IReadOnlyDictionary<string, string>? Palette, string? Problem) Active(ClientConfig config)
    {
        if (config.ActiveThemeId is null) return (null, null);
        return Find(config, config.ActiveThemeId) is { } preset ? Palette(preset) : (null, "Le thème choisi n'est plus enregistré : thème d'origine.");
    }
}

/// <summary>Une palette composee sur ce poste, avant d'etre gardee.</summary>
public sealed record ComposedTheme(string Name, IReadOnlyDictionary<string, string> Colors);

/// <summary>
/// Theme compose sur ce poste, sans serveur, a partir des couleurs nommees dans une description : la premiere pour les fonds, celle qui suit le mot
/// « accent » pour l'accent. La palette passe par le garde-fou (<see cref="ThemeGuard"/>) avant de s'afficher.
/// </summary>
public static class ThemeComposer
{
    private static readonly (string Word, double Hue, double Saturation)[] Words =
    {
        ("nuit", 222, 0.45), ("marine", 218, 0.5), ("bleu", 214, 0.42), ("cyan", 190, 0.4), ("turquoise", 176, 0.38), ("emeraude", 155, 0.35), ("sapin", 150, 0.3),
        ("vert", 145, 0.3), ("jaune", 48, 0.3), ("dore", 42, 0.35), ("or", 42, 0.35), ("orange", 26, 0.35), ("rouge", 2, 0.35), ("bordeaux", 345, 0.3), ("rose", 330, 0.3),
        ("mauve", 285, 0.3), ("violet", 268, 0.35), ("gris", 215, 0.06), ("noir", 215, 0.04),
    };

    private static string Fold(string text)
    {
        var chars = text.Normalize(System.Text.NormalizationForm.FormD).Where(c => System.Globalization.CharUnicodeInfo.GetUnicodeCategory(c) != System.Globalization.UnicodeCategory.NonSpacingMark);
        return new string(chars.ToArray()).ToLowerInvariant();
    }

    private static (double Hue, double Saturation)? Named(string word)
    {
        foreach (var (name, hue, saturation) in Words)
            if (word == name || word == name + "s" || word == name + "e" || word == name + "es") return (hue, saturation);
        return null;
    }

    /// <summary>Les couleurs que <see cref="Compose"/> comprend, pour les citer quand une description n'en nomme aucune.</summary>
    public const string KnownColors = "bleu, nuit, marine, cyan, turquoise, émeraude, sapin, vert, jaune, doré, orange, rouge, bordeaux, rose, mauve, violet, gris, noir";

    /// <summary>La palette decrite ; null = aucune couleur reconnue.</summary>
    public static ComposedTheme? Compose(string description)
    {
        var words = new string(Fold(description).Select(c => char.IsLetter(c) ? c : ' ').ToArray()).Split(' ', StringSplitOptions.RemoveEmptyEntries);
        int accentAt = Array.FindIndex(words, w => w.StartsWith("accent", StringComparison.Ordinal));
        var named = words.Select((word, index) => (Word: word, Index: index, Color: Named(word))).Where(w => w.Color is not null).ToList();
        if (named.Count == 0) return null;
        // « bleu nuit avec des accents orange » : ce qui precede « accent » pour les fonds, ce qui suit pour l'accent ; sans ce mot, la premiere et la deuxieme couleur.
        var surfaceWord = named.Where(w => accentAt < 0 || w.Index < accentAt).Select(w => w.Word).FirstOrDefault();
        var accentWord = named.Where(w => accentAt >= 0 ? w.Index > accentAt : w.Word != surfaceWord).Select(w => w.Word).FirstOrDefault();
        var surface = surfaceWord is null ? null : Named(surfaceWord);
        var accent = accentWord is null ? null : Named(accentWord);
        var (hue, saturation) = surface ?? (222, 0.3);
        double accentHue = accent?.Hue ?? (hue + 180) % 360;

        string Surface(double lightness) => ThemeColor.FromHsl(hue, saturation, lightness).ToString();
        string Text(double lightness) => ThemeColor.FromHsl(hue, Math.Min(saturation, 0.2), lightness).ToString();
        string Accent(double s, double lightness) => ThemeColor.FromHsl(accentHue, s, lightness).ToString();
        var colors = new Dictionary<string, string>(StringComparer.Ordinal)
        {
            ["Brush.Bg"] = Surface(0.05),
            ["Brush.Layer1"] = Surface(0.08),
            ["Brush.Layer2"] = Surface(0.105),
            ["Brush.Layer3"] = Surface(0.135),
            ["Brush.Layer4"] = Surface(0.17),
            ["Brush.Layer5"] = Surface(0.215),
            ["Brush.Hairline"] = Surface(0.15),
            ["Brush.Hairline.Strong"] = Surface(0.2),
            ["Brush.Text.Primary"] = Text(0.95),
            ["Brush.Text.Secondary"] = Text(0.76),
            ["Brush.Text.Muted"] = Text(0.6),
            ["Brush.Text.Disabled"] = Text(0.36),
            ["Brush.Cue"] = Accent(1, 0.62),
            ["Brush.Cue.Fill"] = Accent(0.95, 0.36),
            ["Brush.Info"] = Accent(0.7, 0.72),
            ["Brush.Focus"] = Accent(1, 0.72),
            ["Brush.Selection"] = Accent(0.35, 0.16),
            ["Brush.Selection.Border"] = Accent(0.45, 0.38),
            ["Brush.Hover"] = Surface(0.125),
        };
        return new ComposedTheme("Thème " + string.Join(" et ", new[] { surfaceWord, accentWord }.Where(w => w is not null)), colors);
    }
}
