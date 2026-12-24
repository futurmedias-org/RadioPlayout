using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Media;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Icone au trait (jeu Lucide, 24 × 24, trait de 2) dessinee a n'importe quelle taille : <see cref="Data"/> (geometrie) ou <see cref="Key"/>
/// (cle de ressource « Icon.play », pratique depuis un ViewModel). La couleur suit le texte environnant (<see cref="Foreground"/> herite) :
/// une icone d'etat prend la couleur de son libelle, jamais l'inverse. Rendu vectoriel direct, sans controle enfant.
/// </summary>
public sealed class Icon : Control
{
    public static readonly StyledProperty<Geometry?> DataProperty = AvaloniaProperty.Register<Icon, Geometry?>(nameof(Data));
    public static readonly StyledProperty<string?> KeyProperty = AvaloniaProperty.Register<Icon, string?>(nameof(Key));
    public static readonly StyledProperty<IBrush?> ForegroundProperty = TextElement.ForegroundProperty.AddOwner<Icon>();
    public static readonly StyledProperty<double> StrokeThicknessProperty = AvaloniaProperty.Register<Icon, double>(nameof(StrokeThickness), 2.0);

    static Icon()
    {
        AffectsRender<Icon>(DataProperty, ForegroundProperty, StrokeThicknessProperty);
        WidthProperty.OverrideDefaultValue<Icon>(16);
        HeightProperty.OverrideDefaultValue<Icon>(16);
        KeyProperty.Changed.AddClassHandler<Icon>((icon, _) => icon.ResolveKey());
    }

    public Geometry? Data { get => GetValue(DataProperty); set => SetValue(DataProperty, value); }
    public string? Key { get => GetValue(KeyProperty); set => SetValue(KeyProperty, value); }
    public IBrush? Foreground { get => GetValue(ForegroundProperty); set => SetValue(ForegroundProperty, value); }
    /// <summary>Epaisseur du trait dans l'espace 24 × 24 de l'icone (2 = Lucide).</summary>
    public double StrokeThickness { get => GetValue(StrokeThicknessProperty); set => SetValue(StrokeThicknessProperty, value); }

    protected override void OnAttachedToLogicalTree(Avalonia.LogicalTree.LogicalTreeAttachmentEventArgs e)
    {
        base.OnAttachedToLogicalTree(e);
        ResolveKey();
    }

    private void ResolveKey()
    {
        if (string.IsNullOrEmpty(Key)) return;
        if (this.TryFindResource(Key, out var res) && res is Geometry g) Data = g;
        else if (Application.Current?.TryFindResource(Key, out var appRes) == true && appRes is Geometry ag) Data = ag;
    }

    public override void Render(DrawingContext context)
    {
        if (Data is not { } geometry || Foreground is not { } brush) return;
        double size = Math.Min(Bounds.Width, Bounds.Height);
        if (size <= 0) return;
        double scale = size / 24.0;
        double ox = (Bounds.Width - size) / 2, oy = (Bounds.Height - size) / 2;
        var pen = new Pen(brush, StrokeThickness, lineCap: PenLineCap.Round, lineJoin: PenLineJoin.Round);
        using (context.PushTransform(Matrix.CreateScale(scale, scale) * Matrix.CreateTranslation(ox, oy)))
            context.DrawGeometry(null, pen, geometry);
    }
}
