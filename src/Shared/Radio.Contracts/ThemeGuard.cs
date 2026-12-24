using System.Globalization;

namespace Radio.Contracts;

/// <summary>Une couleur 8 bits par canal, sans dependance a une bibliotheque graphique (le serveur n'en a pas).</summary>
public readonly record struct ThemeColor(byte A, byte R, byte G, byte B)
{
    public static readonly ThemeColor White = new(255, 255, 255, 255);

    /// <summary>« #RRGGBB » ou « #AARRGGBB », rien d'autre.</summary>
    public static bool TryParse(string? text, out ThemeColor color)
    {
        color = default;
        if (text is null) return false;
        var s = text.AsSpan().Trim();
        if (s.Length is not (7 or 9) || s[0] != '#') return false;
        if (!uint.TryParse(s[1..], NumberStyles.AllowHexSpecifier, CultureInfo.InvariantCulture, out uint v)) return false;
        color = s.Length == 7
            ? new ThemeColor(255, (byte)(v >> 16), (byte)(v >> 8), (byte)v)
            : new ThemeColor((byte)(v >> 24), (byte)(v >> 16), (byte)(v >> 8), (byte)v);
        return true;
    }

    public override string ToString() => $"#{A:X2}{R:X2}{G:X2}{B:X2}";

    public bool IsOpaque => A == 255;
    public ThemeColor WithAlpha(byte alpha) => this with { A = alpha };

    /// <summary>Luminance relative (WCAG 2.x), alpha ignore.</summary>
    public double Luminance => 0.2126 * Linear(R) + 0.7152 * Linear(G) + 0.0722 * Linear(B);

    private static double Linear(byte c)
    {
        double v = c / 255.0;
        return v <= 0.04045 ? v / 12.92 : Math.Pow((v + 0.055) / 1.055, 2.4);
    }

    /// <summary>Rapport de contraste WCAG, de 1 a 21.</summary>
    public static double Contrast(ThemeColor a, ThemeColor b)
    {
        double la = a.Luminance, lb = b.Luminance;
        return (Math.Max(la, lb) + 0.05) / (Math.Min(la, lb) + 0.05);
    }

    private static byte Channel(double v) => (byte)Math.Clamp(Math.Round(v), 0, 255);

    /// <summary>Melange vers <paramref name="other"/> : 0 = cette couleur, 1 = l'autre (canaux et opacite).</summary>
    public ThemeColor Mix(ThemeColor other, double amount)
    {
        double t = Math.Clamp(amount, 0, 1);
        return new ThemeColor(Channel(A + (other.A - A) * t), Channel(R + (other.R - R) * t), Channel(G + (other.G - G) * t), Channel(B + (other.B - B) * t));
    }

    /// <summary>Canaux multiplies par <paramref name="factor"/> : la teinte reste, la couleur s'assombrit.</summary>
    public ThemeColor Scaled(double factor) => new(A, Channel(R * factor), Channel(G * factor), Channel(B * factor));

    /// <summary>Teinte (0 a 360), saturation et clarte (0 a 1), au sens de HSL.</summary>
    public (double Hue, double Saturation, double Lightness) ToHsl()
    {
        double r = R / 255.0, g = G / 255.0, b = B / 255.0;
        double max = Math.Max(r, Math.Max(g, b)), min = Math.Min(r, Math.Min(g, b)), d = max - min, l = (max + min) / 2;
        if (d < 1e-9) return (0, 0, l);
        double s = d / (1 - Math.Abs(2 * l - 1));
        double h = max == r ? ((g - b) / d + (g < b ? 6 : 0)) : max == g ? (b - r) / d + 2 : (r - g) / d + 4;
        return (h * 60, s, l);
    }

    public static ThemeColor FromHsl(double hue, double saturation, double lightness, byte alpha = 255)
    {
        double h = ((hue % 360) + 360) % 360 / 60, s = Math.Clamp(saturation, 0, 1), l = Math.Clamp(lightness, 0, 1);
        double c = (1 - Math.Abs(2 * l - 1)) * s, x = c * (1 - Math.Abs(h % 2 - 1)), m = l - c / 2;
        var (r, g, b) = h switch
        {
            < 1 => (c, x, 0d),
            < 2 => (x, c, 0d),
            < 3 => (0d, c, x),
            < 4 => (0d, x, c),
            < 5 => (x, 0d, c),
            _ => (c, 0d, x),
        };
        return new ThemeColor(alpha, Channel((r + m) * 255), Channel((g + m) * 255), Channel((b + m) * 255));
    }
}

/// <summary>Resultat du garde-fou : soit des couleurs (avec ce qui a ete corrige), soit un refus ecrit.</summary>
public sealed record ThemeGuardResult(IReadOnlyDictionary<string, string> Colors, IReadOnlyList<string> Corrections, string? Refusal)
{
    public bool IsAccepted => Refusal is null;
}

/// <summary>
/// Le garde-fou des themes (ADR-0050), applique par le poste : une palette composee a partir d'une description ou lue dans un fichier de reglages est
/// une donnee non fiable. Seules les cles <see cref="ThemeTokenKind.Proposed"/> sont lues (une cle inconnue ou fixe est ignoree), une couleur doit etre
/// « #RRGGBB » ou « #AARRGGBB » et devient opaque, tous les contrastes de <see cref="ThemeManifest.ContrastRules"/> sont tenus. ON AIR et les
/// erreurs gardent le rouge pour eux : accent et fonds n'y entrent pas. <see cref="Repair"/> corrige et le dit ; <see cref="Validate"/> ne corrige rien
/// (theme enregistre relu au demarrage : illisible = thème d'origine).
/// </summary>
public static class ThemeGuard
{
    public const int MaxDescriptionLength = 300;
    public const int MaxNameLength = 40;

    /// <summary>Au-dela de cette part de couleurs absentes ou invalides, la proposition est refusee plutot que completee par le theme d'origine.</summary>
    public const double MaxMissingShare = 0.25;

    /// <summary>Le rouge reserve a ON AIR et aux erreurs (#FF4A4A a 0°, #FF5C8A a 343°), en degres de teinte.</summary>
    private const double RedBandStart = 325, RedBandEnd = 20;
    /// <summary>Ou va une teinte sortie de la bande : un peu au-dela du bord le plus proche (l'arrondi ne l'y ramene pas).</summary>
    private const double RedBandExitLow = 318, RedBandExitHigh = 26;
    /// <summary>Saturation au-dessus de laquelle un accent se lit comme une couleur, et plafond d'un fond dans la bande rouge.</summary>
    private const double AccentSaturation = 0.25, SurfaceSaturationCheck = 0.36, SurfaceSaturationCap = 0.30;
    /// <summary>Sous cette clarte, un fond est du noir : sa teinte ne se lit pas, et l'arrondi rend sa saturation sans signification.</summary>
    private const double SurfaceHueVisibleFrom = 0.04;

    /// <summary>Marges de <see cref="Validate"/> sur <see cref="Repair"/> : l'arrondi d'une couleur assombrie peut deplacer sa teinte ou sa saturation d'un rien.</summary>
    private const double ValidateHueMargin = 3, ValidateSaturationMargin = 0.15;

    private static bool InRedBand(double hue, double margin = 0) => hue >= RedBandStart + margin || hue < RedBandEnd - margin;

    private static readonly string[] SurfaceKeys = ThemeManifest.Proposed.Where(t => t.Group == ThemeManifest.GroupSurfaces).Select(t => t.Key).ToArray();

    /// <summary>Palette complete du theme d'origine : toutes les cles du manifeste, valeurs d'origine.</summary>
    public static readonly IReadOnlyDictionary<string, string> OriginPalette = ThemeManifest.All.ToDictionary(t => t.Key, t => t.Origin, StringComparer.Ordinal);

    /// <summary>Description nettoyee, ou null si elle est vide ou trop longue.</summary>
    public static string? CleanDescription(string? description)
    {
        string text = (description ?? "").Trim();
        return text.Length == 0 || text.Length > MaxDescriptionLength ? null : text;
    }

    /// <summary>Texte rendu sur une ligne, sans caractere de controle, borne ; null s'il ne reste rien.</summary>
    public static string? CleanText(string? text, int maxLength)
    {
        if (string.IsNullOrWhiteSpace(text)) return null;
        var kept = new string(text.Select(c => char.IsControl(c) ? ' ' : c).ToArray()).Trim();
        if (kept.Length > maxLength) kept = kept[..maxLength].TrimEnd();
        return kept.Length == 0 ? null : kept;
    }

    /// <summary>Les couleurs proposees lues telles quelles : jetons proposes seulement, valeurs valides seulement ; le reste compte dans <paramref name="missing"/>.</summary>
    private static Dictionary<string, ThemeColor> Read(IReadOnlyDictionary<string, string>? proposed, out List<ThemeToken> missing)
    {
        var colors = new Dictionary<string, ThemeColor>(StringComparer.Ordinal);
        missing = new List<ThemeToken>();
        foreach (var token in ThemeManifest.Proposed)
        {
            if (proposed is not null && proposed.TryGetValue(token.Key, out var text) && ThemeColor.TryParse(text, out var color)) colors[token.Key] = color;
            else missing.Add(token);
        }
        return colors;
    }

    private static string? RefusalFor(int missing)
    {
        int total = ThemeManifest.Proposed.Count;
        return missing > total * MaxMissingShare ? $"Proposition incomplète : {missing} couleurs sur {total} sont absentes ou invalides. Relancez la demande." : null;
    }

    private static ThemeColor Origin(string key) => ThemeColor.TryParse(ThemeManifest.Find(key)?.Origin, out var c) ? c : default;

    /// <summary>
    /// Couleur d'un jeton dans une palette en cours : valeur de <paramref name="colors"/> pour un jeton propose, valeur d'origine pour un jeton fixe, calcul
    /// pour un jeton derive.
    /// </summary>
    private static ThemeColor Resolve(string keyOrColor, IReadOnlyDictionary<string, ThemeColor> colors)
    {
        if (keyOrColor.StartsWith('#')) return ThemeColor.TryParse(keyOrColor, out var literal) ? literal : default;
        var token = ThemeManifest.Find(keyOrColor);
        if (token is null) return default;
        return token.Kind switch
        {
            ThemeTokenKind.Proposed => colors.TryGetValue(token.Key, out var c) ? c : Origin(token.Key),
            ThemeTokenKind.Fixed => Origin(token.Key),
            _ => Compute(token.Derivation!, colors),
        };
    }

    private static ThemeColor Compute(ThemeDerivation d, IReadOnlyDictionary<string, ThemeColor> colors)
    {
        var color = Resolve(d.Source, colors);
        if (d.Towards is { } towards) color = color.Mix(Resolve(towards, colors), d.Amount);
        return d.Alpha is { } alpha ? color.WithAlpha(alpha) : color;
    }

    /// <summary>
    /// Palette complete a appliquer (toutes les cles du manifeste) a partir des seules valeurs proposees : les jetons fixes gardent leur valeur d'origine,
    /// les derives sont calcules, un jeton propose absent reprend la valeur d'origine.
    /// </summary>
    public static IReadOnlyDictionary<string, string> Expand(IReadOnlyDictionary<string, string> colors)
    {
        var parsed = Read(colors, out _);
        return ThemeManifest.All.ToDictionary(t => t.Key, t => Resolve(t.Key, parsed).ToString(), StringComparer.Ordinal);
    }

    /// <summary>Raisons pour lesquelles un theme enregistre ne peut pas s'appliquer tel quel ; vide = lisible. Ne corrige rien.</summary>
    public static IReadOnlyList<string> Validate(IReadOnlyDictionary<string, string>? colors)
    {
        var problems = new List<string>();
        var parsed = Read(colors, out var missing);
        if (RefusalFor(missing.Count) is { } refusal) { problems.Add(refusal); return problems; }
        foreach (var (key, color) in parsed)
            if (!color.IsOpaque) problems.Add($"{Role(key)} : couleur transparente");
        problems.AddRange(ContrastProblems(parsed));
        foreach (var key in ThemeManifest.AccentTokens)
            if (Resolve(key, parsed).ToHsl() is var hsl && hsl.Saturation >= AccentSaturation + ValidateSaturationMargin && InRedBand(hsl.Hue, ValidateHueMargin))
                problems.Add($"{Role(key)} : le rouge est réservé à ON AIR et aux erreurs");
        foreach (var key in SurfaceKeys)
            if (Resolve(key, parsed).ToHsl() is var hsl && hsl.Lightness >= SurfaceHueVisibleFrom && hsl.Saturation > SurfaceSaturationCheck + ValidateSaturationMargin && InRedBand(hsl.Hue, ValidateHueMargin))
                problems.Add($"{Role(key)} : fond trop rouge, ON AIR ne se détacherait plus");
        return problems;
    }

    private static IEnumerable<string> ContrastProblems(IReadOnlyDictionary<string, ThemeColor> colors)
    {
        foreach (var rule in ThemeManifest.ContrastRules)
        {
            double contrast = ThemeColor.Contrast(Resolve(rule.Foreground, colors), Resolve(rule.Background, colors));
            if (contrast < rule.Minimum) yield return $"{Role(rule.Foreground)} sur {Role(rule.Background)} : contraste {contrast:0.0}:1, il faut {rule.Minimum:0.0}:1";
        }
    }

    private static string Role(string key) => ThemeManifest.Find(key)?.Role ?? key;

    /// <summary>
    /// Rend une proposition lisible, ou la refuse avec une raison ecrite : couleurs invalides ou absentes (au-dela de <see cref="MaxMissingShare"/> : refus,
    /// sinon valeur d'origine), transparence retiree, accent et fonds sortis du rouge, fonds assombris ensemble (les couches gardent leur ecart) pour que
    /// les couleurs d'antenne restent lisibles, texte eclairci puis fond assombri jusqu'au contraste exige. Rejouee sur son resultat, elle ne change plus rien.
    /// </summary>
    public static ThemeGuardResult Repair(IReadOnlyDictionary<string, string>? proposed)
    {
        var colors = Read(proposed, out var missing);
        if (RefusalFor(missing.Count) is { } refusal) return new ThemeGuardResult(new Dictionary<string, string>(), Array.Empty<string>(), refusal);
        var corrections = new List<string>();
        if (missing.Count > 0)
            corrections.Add($"Couleurs absentes ou invalides reprises du thème d'origine : {string.Join(", ", missing.Select(t => t.Role))}.");
        foreach (var token in missing) colors[token.Key] = Origin(token.Key);

        var opaque = colors.Where(kv => !kv.Value.IsOpaque).Select(kv => kv.Key).ToList();
        foreach (var key in opaque) colors[key] = colors[key].WithAlpha(255);
        if (opaque.Count > 0) corrections.Add("Transparence retirée : les couleurs du thème sont opaques.");

        LeaveRed(colors, corrections);
        DarkenSurfacesForAir(colors, corrections);
        TightenContrasts(colors, corrections);

        var problems = ContrastProblems(colors).ToList();
        if (problems.Count > 0)
            return new ThemeGuardResult(new Dictionary<string, string>(), Array.Empty<string>(), $"Thème illisible, refusé : {problems[0]}.");
        return new ThemeGuardResult(colors.ToDictionary(kv => kv.Key, kv => kv.Value.ToString(), StringComparer.Ordinal), corrections, null);
    }

    /// <summary>L'accent quitte la bande rouge (teinte seule) ; un fond dans la bande perd de sa saturation.</summary>
    private static void LeaveRed(Dictionary<string, ThemeColor> colors, List<string> corrections)
    {
        bool accent = false, surface = false;
        foreach (var key in ThemeManifest.AccentTokens)
        {
            var (h, s, l) = colors[key].ToHsl();
            if (s < AccentSaturation || !InRedBand(h)) continue;
            double exit = h >= RedBandStart && h < 340 ? RedBandExitLow : RedBandExitHigh;
            colors[key] = ThemeColor.FromHsl(exit, s, l);
            accent = true;
        }
        foreach (var key in SurfaceKeys)
        {
            var (h, s, l) = colors[key].ToHsl();
            if (l < SurfaceHueVisibleFrom || s <= SurfaceSaturationCheck || !InRedBand(h)) continue;
            colors[key] = ThemeColor.FromHsl(h, SurfaceSaturationCap, l);
            surface = true;
        }
        if (accent) corrections.Add("Accent déplacé hors du rouge : le rouge reste réservé à ON AIR et aux erreurs.");
        if (surface) corrections.Add("Fonds moins rouges : ON AIR doit se détacher du fond.");
    }

    /// <summary>Tant qu'une couleur fixe (ON AIR, modes, natures) n'est pas lisible sur un fond : tous les fonds s'assombrissent du meme facteur, les couches gardent leur ecart.</summary>
    private static void DarkenSurfacesForAir(Dictionary<string, ThemeColor> colors, List<string> corrections)
    {
        var rules = ThemeManifest.ContrastRules.Where(r => ThemeManifest.Find(r.Foreground)?.Kind == ThemeTokenKind.Fixed && SurfaceKeys.Contains(r.Background)).ToArray();
        bool Violated() => rules.Any(r => ThemeColor.Contrast(Resolve(r.Foreground, colors), colors[r.Background]) < r.Minimum);
        if (!Violated()) return;
        // Toujours depuis la couleur de depart : des arrondis cumules teinteraient les fonds sombres.
        var start = SurfaceKeys.ToDictionary(k => k, k => colors[k], StringComparer.Ordinal);
        for (int step = 1; step <= 150 && Violated(); step++)
            foreach (var key in SurfaceKeys) colors[key] = start[key].Scaled(Math.Pow(0.97, step));
        corrections.Add("Fonds assombris : ON AIR, les modes et les états d'antenne doivent rester lisibles (le poste reste un thème sombre).");
    }

    /// <summary>Pour chaque regle sur des jetons proposes : le trait s'eclaircit vers le blanc ; s'il ne suffit pas (ou s'il est fixe), le fond s'assombrit.</summary>
    private static void TightenContrasts(Dictionary<string, ThemeColor> colors, List<string> corrections)
    {
        var lightened = new HashSet<string>(StringComparer.Ordinal);
        var darkened = new HashSet<string>(StringComparer.Ordinal);
        foreach (var rule in ThemeManifest.ContrastRules)
        {
            if (ThemeManifest.Find(rule.Background)?.Kind != ThemeTokenKind.Proposed) continue;
            bool Short() => ThemeColor.Contrast(Resolve(rule.Foreground, colors), colors[rule.Background]) < rule.Minimum;
            if (!Short()) continue;
            if (ThemeManifest.Find(rule.Foreground)?.Kind == ThemeTokenKind.Proposed)
            {
                var foreground = colors[rule.Foreground];
                for (int step = 1; step <= 20 && Short(); step++) colors[rule.Foreground] = foreground.Mix(ThemeColor.White, step / 20.0);
                lightened.Add(rule.Foreground);
            }
            if (!Short()) continue;
            var background = colors[rule.Background];
            for (int step = 1; step <= 150 && Short(); step++) colors[rule.Background] = background.Scaled(Math.Pow(0.97, step));
            darkened.Add(rule.Background);
        }
        if (lightened.Count > 0) corrections.Add($"Éclairci pour rester lisible : {string.Join(", ", lightened.Select(Role))}.");
        if (darkened.Count > 0) corrections.Add($"Assombri pour rester lisible : {string.Join(", ", darkened.Select(Role))}.");
    }
}
