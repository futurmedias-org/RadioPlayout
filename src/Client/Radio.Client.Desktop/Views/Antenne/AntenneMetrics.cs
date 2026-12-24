using Avalonia;

namespace Radio.Client.Desktop.Views.Antenne;

/// <summary>
/// Tailles de l'ecran Antenne selon la place disponible (complement 2026-11, « plus grande si l'ecran le permet ») : au lieu de sauter par paliers,
/// chaque taille suit un facteur continu, 1 pour la fenetre de reference de 1600 × 900 (vue de 1516 × 826). Sous 1 l'ecran se resserre jusqu'au
/// 1280 × 720, au-dessus il grandit, et les lignes de la playlist grandissent moins que le reste : un grand ecran montre plus de lignes.
/// Valeurs posees en ressources de la vue, lues par ses styles (DynamicResource) ; le facteur avance par pas de 2 % pour ne pas relancer les
/// styles a chaque pixel quand on tire la fenetre.
/// </summary>
public static class AntenneMetrics
{
    public const double ReferenceWidth = 1516;
    public const double ReferenceHeight = 826;
    private const double Small = 0.78;
    private const double Large = 1.6;
    private const double Max = 2.4;
    private const double Step = 0.02;

    /// <summary>Facteur de la vue : le plus petit des deux sens, pour que tout tienne.</summary>
    public static double Factor(double width, double height) => Quantize(Math.Min(width / ReferenceWidth, height / ReferenceHeight));

    private static double Quantize(double k) => Math.Round(Math.Clamp(k, Small, Max) / Step) * Step;

    /// <summary>Interpolation entre la taille du 1280 × 720, celle de la reference et celle du 2560 × 1400 ; proportionnelle au-dela.</summary>
    private static double Size(double k, double small, double reference, double large)
    {
        if (k <= 1) return small + (reference - small) * (k - Small) / (1 - Small);
        if (k <= Large) return reference + (large - reference) * (k - 1) / (Large - 1);
        return large * k / Large;
    }

    private static double Px(double v) => Math.Round(v);
    private static double Font(double v) => Math.Round(v * 2) / 2;

    public static double RowHeight(double k) => Px(Size(k, 28, 29, 34));

    /// <summary>Ressources de l'ecran Cartoucheur (cles « Cart.* ») : en pleine taille, les libelles grandissent avec les cases.</summary>
    public static IReadOnlyDictionary<string, object> ForCartwall(double width, double height)
    {
        double k = Factor(width, height);
        return new Dictionary<string, object>
        {
            ["Cart.LabelFont"] = Font(Size(k, 17, 22, 34)),
            ["Cart.KeyFont"] = Font(Size(k, 10.5, 12, 15)),
            ["Cart.TimeFont"] = Font(Size(k, 12, 14, 19)),
            ["Cart.AddIcon"] = Px(Size(k, 18, 22, 30)),
        };
    }

    /// <summary>Ressources de la vue pour cette place (cles « Antenne.* »).</summary>
    public static IReadOnlyDictionary<string, object> For(double width, double height)
    {
        double k = Factor(width, height);
        double timeFont = Font(Size(k, 12.5, 13, 15));
        double time = Px(5.1 * timeFont), type = Px(Size(k, 36, 38, 46));
        const double rowInset = 12, typeGap = 4, titleGap = 8;
        double titleLeft = rowInset + time + typeGap + type + typeGap + titleGap;
        return new Dictionary<string, object>
        {
            ["Antenne.HardTime.Font"] = Font(Size(k, 20, 24, 34)),
            ["Antenne.HardTime.AtFont"] = Font(Size(k, 12.5, 14, 18)),
            ["Antenne.Action.Height"] = Px(Size(k, 46, 54, 72)),
            ["Antenne.Action.Icon"] = Px(Size(k, 15, 17, 22)),
            ["Antenne.Action.Font"] = Font(Size(k, 12, 13, 16)),

            ["Antenne.Row.Height"] = RowHeight(k),
            ["Antenne.Row.TimeFont"] = timeFont,
            ["Antenne.Row.TitleFont"] = Font(Size(k, 13, 14, 16)),
            ["Antenne.Col.Time"] = time,
            ["Antenne.Col.Type"] = type + typeGap,
            ["Antenne.Col.Intro"] = Px(3.4 * timeFont),
            ["Antenne.Col.Duration"] = Px(4 * timeFont),
            ["Antenne.Col.End"] = Px(5.7 * timeFont),
            ["Antenne.Col.State"] = Px(Size(k, 92, 96, 124)),
            ["Antenne.Chip.Width"] = type,
            ["Antenne.Chip.Height"] = Px(Size(k, 16, 18, 22)),
            ["Antenne.Row.OverlayMargin"] = new Thickness(titleLeft, 0, 0, 3),
            ["Antenne.Row.HourEndMargin"] = new Thickness(rowInset + time, 1, 14, 3),

            ["Antenne.Deck.HeroTime"] = Px(Size(k, 54, 72, 120)),
            ["Antenne.Deck.HeroTitle"] = Font(Size(k, 20, 24, 34)),
            ["Antenne.Deck.HeroArtist"] = Font(Size(k, 15, 15, 20)),
            ["Antenne.Deck.HeroInfo"] = Font(Size(k, 13, 13, 16)),
            ["Antenne.Deck.NextTitle"] = Font(Size(k, 16, 16, 20)),
            ["Antenne.Deck.NextFact"] = Font(Size(k, 15, 17, 22)),
            ["Antenne.Deck.Time"] = Font(Size(k, 18, 26, 34)),
            ["Antenne.Deck.WaveMin"] = Px(Size(k, 20, 28, 28)),
            ["Antenne.Deck.WaveMax"] = Px(Size(k, 90, 130, 200)),
            ["Antenne.Deck.WaveMaxSecondary"] = Px(Size(k, 48, 64, 110)),
        };
    }
}
