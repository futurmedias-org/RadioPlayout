using System.Windows.Input;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Media;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Cadran d'une horloge de programmation : l'heure (60:00, ou la cible d'un ecran) en anneau, chaque creneau en arc a sa place et a sa duree
/// (couleur de sa nature ou de sa categorie, toujours doublee du libelle de la liste et de l'infobulle), les reperes en traits ambres, les
/// trous en pointilles, les debordements en rose sur un anneau exterieur ; graduations 0 · 15 · 30 · 45. Le creneau choisi ressort. Un clic
/// sur un arc le choisit (<see cref="SelectCommand"/>, parametre : index du creneau). Aucun texte d'etat ici : le total et l'ecart sont
/// ecrits au centre par la vue.
/// </summary>
public sealed class ClockWheel : Control
{
    public static readonly StyledProperty<IReadOnlyList<ClockPlanner.Segment>?> SegmentsProperty = AvaloniaProperty.Register<ClockWheel, IReadOnlyList<ClockPlanner.Segment>?>(nameof(Segments));
    public static readonly StyledProperty<int> TargetMsProperty = AvaloniaProperty.Register<ClockWheel, int>(nameof(TargetMs), ClockPlanner.HourMs);
    public static readonly StyledProperty<int> PlannedMsProperty = AvaloniaProperty.Register<ClockWheel, int>(nameof(PlannedMs));
    public static readonly StyledProperty<int> SelectedIndexProperty = AvaloniaProperty.Register<ClockWheel, int>(nameof(SelectedIndex), -1);
    public static readonly StyledProperty<ICommand?> SelectCommandProperty = AvaloniaProperty.Register<ClockWheel, ICommand?>(nameof(SelectCommand));

    private const double Ring = 26;

    static ClockWheel()
    {
        AffectsRender<ClockWheel>(SegmentsProperty, TargetMsProperty, PlannedMsProperty, SelectedIndexProperty);
    }

    public IReadOnlyList<ClockPlanner.Segment>? Segments { get => GetValue(SegmentsProperty); set => SetValue(SegmentsProperty, value); }
    public int TargetMs { get => GetValue(TargetMsProperty); set => SetValue(TargetMsProperty, value); }
    public int PlannedMs { get => GetValue(PlannedMsProperty); set => SetValue(PlannedMsProperty, value); }
    public int SelectedIndex { get => GetValue(SelectedIndexProperty); set => SetValue(SelectedIndexProperty, value); }
    public ICommand? SelectCommand { get => GetValue(SelectCommandProperty); set => SetValue(SelectCommandProperty, value); }

    /// <summary>Duree representee par un tour : la cible (60:00), ou le total planifie d'un ecran sans cible.</summary>
    private double Scale => TargetMs > 0 ? TargetMs : Math.Max(PlannedMs, 60_000);

    private static IBrush Token(string key)
    {
        string k = key == "Brush.Alert" ? "Brush.Warning" : key;
        return Application.Current?.TryFindResource(k, out var r) == true && r is IBrush b ? b : Brushes.Gray;
    }

    private static IBrush SegmentBrush(ClockPlanner.Segment s)
        => s.ColorHex is { } hex && Color.TryParse(hex, out var c) ? new SolidColorBrush(c) : Token(s.BrushKey);

    private (Point Center, double Radius) Geometry()
    {
        double size = Math.Min(Bounds.Width, Bounds.Height);
        var center = new Point(Bounds.Width / 2, Bounds.Height / 2);
        return (center, size / 2 - 44);
    }

    private static Point At(Point c, double r, double angle) => new(c.X + r * Math.Cos(angle), c.Y + r * Math.Sin(angle));

    private double Angle(double ms) => -Math.PI / 2 + 2 * Math.PI * (ms / Scale);

    /// <summary>Arc epais (couronne) de <paramref name="a0"/> a <paramref name="a1"/> (radians), rayon moyen <paramref name="r"/>.</summary>
    private static StreamGeometry Band(Point c, double r, double thickness, double a0, double a1)
    {
        var g = new StreamGeometry();
        double ro = r + thickness / 2, ri = r - thickness / 2;
        double sweep = a1 - a0;
        if (sweep >= 2 * Math.PI - 1e-4) a1 = a0 + 2 * Math.PI - 1e-4;
        bool large = a1 - a0 > Math.PI;
        using (var ctx = g.Open())
        {
            ctx.BeginFigure(At(c, ro, a0), true);
            ctx.ArcTo(At(c, ro, a1), new Size(ro, ro), 0, large, SweepDirection.Clockwise);
            ctx.LineTo(At(c, ri, a1));
            ctx.ArcTo(At(c, ri, a0), new Size(ri, ri), 0, large, SweepDirection.CounterClockwise);
            ctx.EndFigure(true);
        }
        return g;
    }

    public override void Render(DrawingContext ctx)
    {
        var (c, r) = Geometry();
        if (r <= Ring) return;
        // piste de l'heure
        ctx.DrawGeometry(Token("Brush.Layer3"), null, Band(c, r, Ring, -Math.PI / 2, -Math.PI / 2 + 2 * Math.PI - 1e-4));
        var segments = Segments ?? Array.Empty<ClockPlanner.Segment>();
        var gapPen = new Pen(Token("Brush.Warning"), 1.5, new DashStyle(new double[] { 2, 2 }, 0));
        foreach (var s in segments)
        {
            if (s.Type == ClockPlanner.SegmentType.Marker || s.LengthMs <= 0) continue;
            double a0 = Angle(Math.Min(s.StartMs, Scale)), a1 = Angle(Math.Min(s.EndMs, Scale));
            if (s.Type == ClockPlanner.SegmentType.Overrun || s.StartMs >= Scale)
            {
                // Debordement : anneau exterieur rose (ce qui depasse l'heure fixe ou la cible).
                double o0 = Angle(s.StartMs % Scale), o1 = o0 + 2 * Math.PI * Math.Min(1, s.LengthMs / Scale);
                ctx.DrawGeometry(Token("Brush.Error"), null, Band(c, r + Ring / 2 + 7, 6, o0, o1));
                continue;
            }
            if (a1 - a0 < 0.004) continue;
            if (s.Type == ClockPlanner.SegmentType.Gap)
            {
                ctx.DrawGeometry(Token("Brush.Warning.Soft"), gapPen, Band(c, r, Ring - 8, a0 + 0.004, a1 - 0.004));
                continue;
            }
            bool selected = s.SlotIndex == SelectedIndex;
            var brush = SegmentBrush(s);
            double thickness = selected ? Ring + 8 : Ring;
            var band = Band(c, r, thickness, a0 + 0.006, a1 - 0.006);
            // Duree estimee (moyenne de categorie, valeur par defaut) : un peu attenuee ; la liste l'ecrit « ≈ ».
            if (s.IsEstimated && !selected) { using (ctx.PushOpacity(0.72)) ctx.DrawGeometry(brush, null, band); }
            else ctx.DrawGeometry(brush, selected ? new Pen(Token("Brush.Focus"), 2) : null, band);
        }
        // la partie de l'heure au-dela de la cible quand le total la depasse : la fin du dernier creneau deborde
        if (TargetMs > 0 && PlannedMs > TargetMs)
        {
            double extra = Math.Min(PlannedMs - TargetMs, TargetMs);
            ctx.DrawGeometry(Token("Brush.Error"), null, Band(c, r + Ring / 2 + 7, 6, Angle(0), Angle(extra)));
        }
        // reperes (traits ambres au travers de l'anneau)
        var markerPen = new Pen(Token("Brush.Warning"), 3, lineCap: PenLineCap.Round);
        foreach (var s in segments.Where(s => s.Type == ClockPlanner.SegmentType.Marker))
        {
            double a = Angle(Math.Min(s.StartMs, Scale));
            ctx.DrawLine(markerPen, At(c, r - Ring / 2 - 4, a), At(c, r + Ring / 2 + 4, a));
        }
        // graduations 0 · 15 · 30 · 45 (minutes) a l'exterieur
        var tickPen = new Pen(Token("Brush.Text.Muted"), 1);
        var font = new Typeface(Application.Current?.TryFindResource("Font.Mono", out var f) == true && f is FontFamily ff ? ff : FontFamily.Default);
        for (int q = 0; q < 4; q++)
        {
            double a = -Math.PI / 2 + q * Math.PI / 2;
            ctx.DrawLine(tickPen, At(c, r + Ring / 2 + 2, a), At(c, r + Ring / 2 + 6, a));
            string label = TargetMs > 0 ? ClockPlanner.Time(TargetMs / 4 * q) : ClockPlanner.Time((int)(Scale / 4 * q));
            if (q == 0) label = "0:00";
            var text = new FormattedText(label, System.Globalization.CultureInfo.InvariantCulture, FlowDirection.LeftToRight, font, 10, Token("Brush.Text.Muted"));
            var p = At(c, r + Ring / 2 + 22, a);
            ctx.DrawText(text, new Point(p.X - text.Width / 2, p.Y - text.Height / 2));
        }
    }

    protected override void OnPointerPressed(PointerPressedEventArgs e)
    {
        base.OnPointerPressed(e);
        var (c, r) = Geometry();
        var p = e.GetPosition(this);
        double dx = p.X - c.X, dy = p.Y - c.Y, dist = Math.Sqrt(dx * dx + dy * dy);
        if (dist < r - Ring || dist > r + Ring) return;
        double angle = Math.Atan2(dy, dx) + Math.PI / 2;
        if (angle < 0) angle += 2 * Math.PI;
        double ms = angle / (2 * Math.PI) * Scale;
        var hit = (Segments ?? Array.Empty<ClockPlanner.Segment>()).FirstOrDefault(s => s.Type == ClockPlanner.SegmentType.Slot && ms >= s.StartMs && ms < s.EndMs);
        if (hit is not null && SelectCommand?.CanExecute(hit.SlotIndex) == true)
        {
            SelectCommand.Execute(hit.SlotIndex);
            e.Handled = true;
        }
    }
}
