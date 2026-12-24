using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Le niveau d'un volume d'ecoute dessine en barres qui montent, comme un rampe de console : allumees jusqu'au niveau, la barre du bord au prorata pour un
/// mouvement sans a-coup. Dessin seul : le geste est au curseur transparent pose dessus (<see cref="ListenVolumeSlider"/>).
/// </summary>
public sealed class VolumeBars : Control
{
    private const double BarWidth = 3, MinGap = 1.5, MinHeightShare = 0.26, Radius = 1.2, BaseOpacity = 0.62;

    public static readonly StyledProperty<double> ValueProperty = AvaloniaProperty.Register<VolumeBars, double>(nameof(Value));
    public static readonly StyledProperty<IBrush?> FillProperty = AvaloniaProperty.Register<VolumeBars, IBrush?>(nameof(Fill));
    public static readonly StyledProperty<IBrush?> TrackProperty = AvaloniaProperty.Register<VolumeBars, IBrush?>(nameof(Track));

    static VolumeBars() => AffectsRender<VolumeBars>(ValueProperty, FillProperty, TrackProperty);

    /// <summary>Niveau, de 0 a 100.</summary>
    public double Value
    {
        get => GetValue(ValueProperty);
        set => SetValue(ValueProperty, value);
    }

    public IBrush? Fill
    {
        get => GetValue(FillProperty);
        set => SetValue(FillProperty, value);
    }

    public IBrush? Track
    {
        get => GetValue(TrackProperty);
        set => SetValue(TrackProperty, value);
    }

    public override void Render(DrawingContext context)
    {
        double width = Bounds.Width, height = Bounds.Height;
        if (width < BarWidth || height <= 0) return;
        int count = Math.Max(1, (int)((width + MinGap) / (BarWidth + MinGap)));
        double pitch = count > 1 ? (width - BarWidth) / (count - 1) : 0;
        double lit = Math.Clamp(Value / 100, 0, 1) * count;
        for (int i = 0; i < count; i++)
        {
            double rise = count > 1 ? (double)i / (count - 1) : 1;
            double barHeight = Math.Round(height * (MinHeightShare + (1 - MinHeightShare) * rise));
            var bar = new RoundedRect(new Rect(i * pitch, height - barHeight, BarWidth, barHeight), Radius);
            double amount = Math.Clamp(lit - i, 0, 1);
            if (amount < 1 && Track is { } track) context.DrawRectangle(track, null, bar);
            if (amount <= 0 || Fill is not { } fill) continue;
            // Plus franc en montant : le niveau se lit d'un coup d'oeil, quel que soit le theme.
            using (context.PushOpacity(amount * (BaseOpacity + (1 - BaseOpacity) * rise))) context.DrawRectangle(fill, null, bar);
        }
    }
}
