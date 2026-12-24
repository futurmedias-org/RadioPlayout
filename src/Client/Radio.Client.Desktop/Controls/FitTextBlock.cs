using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using Avalonia.Media.TextFormatting;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Texte qui tient dans sa case sans etre coupe (cases du cartwall), dans cet ordre :
/// <list type="number">
/// <item>renvoi a la ligne entre les mots, au plus <see cref="TextBlock.MaxLines"/> lignes dans la hauteur offerte, la taille descendant par
/// demi-points de <see cref="MaxFontSize"/> a <see cref="MinFontSize"/> ;</item>
/// <item>sinon (un mot plus long que la case), le mot passe sur la ligne suivante, toujours entier a l'ecran, de la plus grande a la plus
/// petite taille ;</item>
/// <item>en dernier recours seulement, les points de suspension (le texte complet reste en infobulle).</item>
/// </list>
/// Les styles de TextBlock s'appliquent (classes, couleurs).
/// </summary>
public sealed class FitTextBlock : TextBlock
{
    public static readonly StyledProperty<double> MaxFontSizeProperty = AvaloniaProperty.Register<FitTextBlock, double>(nameof(MaxFontSize), 12);
    public static readonly StyledProperty<double> MinFontSizeProperty = AvaloniaProperty.Register<FitTextBlock, double>(nameof(MinFontSize), 10);

    static FitTextBlock()
    {
        AffectsMeasure<FitTextBlock>(MaxFontSizeProperty, MinFontSizeProperty);
    }

    protected override Type StyleKeyOverride => typeof(TextBlock);

    /// <summary>Taille de depart (celle du texte quand il tient).</summary>
    public double MaxFontSize { get => GetValue(MaxFontSizeProperty); set => SetValue(MaxFontSizeProperty, value); }
    /// <summary>Taille la plus petite (10 : la taille Micro du systeme de design).</summary>
    public double MinFontSize { get => GetValue(MinFontSizeProperty); set => SetValue(MinFontSizeProperty, value); }

    /// <summary>Le texte est entierement visible a la taille retenue (aucun point de suspension) : verifie par les tests de l'ecran.</summary>
    public bool Fits { get; private set; } = true;
    /// <summary>Un mot trop long pour la case a du passer sur deux lignes (tout reste visible).</summary>
    public bool BreaksWord { get; private set; }

    protected override Size MeasureOverride(Size availableSize)
    {
        var (size, wrapping, fits) = Fit(availableSize);
        Fits = fits;
        BreaksWord = fits && wrapping == TextWrapping.Wrap;
        if (!size.Equals(FontSize)) SetCurrentValue(FontSizeProperty, size);
        if (TextWrapping != wrapping) SetCurrentValue(TextWrappingProperty, wrapping);
        return base.MeasureOverride(availableSize);
    }

    private (double Size, TextWrapping Wrapping, bool Fits) Fit(Size available)
    {
        string text = Text ?? "";
        double max = MaxFontSize, min = Math.Min(MinFontSize, max);
        if (text.Length == 0 || double.IsInfinity(available.Width)) return (max, TextWrapping.WrapWithOverflow, true);
        double width = Math.Max(0, available.Width - Padding.Left - Padding.Right);
        double height = Math.Max(0, available.Height - Padding.Top - Padding.Bottom);
        var typeface = new Typeface(FontFamily, FontStyle, FontWeight, FontStretch);
        foreach (var wrapping in new[] { TextWrapping.WrapWithOverflow, TextWrapping.Wrap })
            for (double size = max; size >= min - 0.01; size -= 0.5)
            {
                using var layout = new TextLayout(text, typeface, size, null, TextAlignment.Left, wrapping, TextTrimming.None, null,
                    FlowDirection, width, double.PositiveInfinity, LineHeight, LetterSpacing, 0);
                bool linesOk = MaxLines <= 0 || layout.TextLines.Count <= MaxLines;
                bool widthOk = layout.TextLines.All(l => l.Width <= width + 0.5);
                bool heightOk = double.IsInfinity(height) || layout.Height <= height + 0.5;
                if (linesOk && widthOk && heightOk) return (size, wrapping, true);
            }
        return (min, TextWrapping.Wrap, false);
    }
}
