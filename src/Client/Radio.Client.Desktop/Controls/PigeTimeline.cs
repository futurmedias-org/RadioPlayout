using System.Globalization;
using System.Windows.Input;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Media;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Frise d'une pige (lot 4) : l'heure entiere (0:00 → 60:00) en une bande, la partie ecoutee teintee CUE, la tete de lecture, l'extrait
/// marque (bande ambre bornee de deux traits, debut et fin ecrits par l'ecran), graduations toutes les 5 min et heures ecrites a 0, 15, 30,
/// 45 et 60 min. Clic ou glisser = aller a cette position (<see cref="SeekCommand"/>, parametre : la position en ms, un double). Le controle
/// ne decide rien : l'ecran borne et joue.
/// </summary>
public sealed class PigeTimeline : Control
{
    public static readonly StyledProperty<double> DurationMsProperty = AvaloniaProperty.Register<PigeTimeline, double>(nameof(DurationMs), 3_600_000);
    public static readonly StyledProperty<double> PositionMsProperty = AvaloniaProperty.Register<PigeTimeline, double>(nameof(PositionMs));
    public static readonly StyledProperty<double> RangeStartMsProperty = AvaloniaProperty.Register<PigeTimeline, double>(nameof(RangeStartMs), -1);
    public static readonly StyledProperty<double> RangeEndMsProperty = AvaloniaProperty.Register<PigeTimeline, double>(nameof(RangeEndMs), -1);
    public static readonly StyledProperty<ICommand?> SeekCommandProperty = AvaloniaProperty.Register<PigeTimeline, ICommand?>(nameof(SeekCommand));

    private const double TrackTop = 6, TrackHeight = 18, Pad = 8;
    private bool _dragging;

    static PigeTimeline()
    {
        AffectsRender<PigeTimeline>(DurationMsProperty, PositionMsProperty, RangeStartMsProperty, RangeEndMsProperty);
    }

    public PigeTimeline()
    {
        Height = 52;
        Cursor = new Cursor(StandardCursorType.Hand);
        ClipToBounds = false;
    }

    public double DurationMs { get => GetValue(DurationMsProperty); set => SetValue(DurationMsProperty, value); }
    public double PositionMs { get => GetValue(PositionMsProperty); set => SetValue(PositionMsProperty, value); }
    public double RangeStartMs { get => GetValue(RangeStartMsProperty); set => SetValue(RangeStartMsProperty, value); }
    public double RangeEndMs { get => GetValue(RangeEndMsProperty); set => SetValue(RangeEndMsProperty, value); }
    public ICommand? SeekCommand { get => GetValue(SeekCommandProperty); set => SetValue(SeekCommandProperty, value); }

    private static IBrush Token(string key) => Application.Current?.TryFindResource(key, out var r) == true && r is IBrush b ? b : Brushes.Gray;

    private double Width0 => Math.Max(1, Bounds.Width - 2 * Pad);
    private double X(double ms) => Pad + Math.Clamp(ms / Math.Max(1, DurationMs), 0, 1) * Width0;
    private double Ms(double x) => Math.Clamp((x - Pad) / Width0, 0, 1) * Math.Max(1, DurationMs);

    public override void Render(DrawingContext ctx)
    {
        base.Render(ctx);
        double w = Bounds.Width;
        if (w < 20) return;
        var track = new Rect(Pad, TrackTop, Width0, TrackHeight);
        ctx.DrawRectangle(Token("Brush.Layer3"), new Pen(Token("Brush.Hairline.Strong"), 1), track, 4, 4);
        double head = X(PositionMs);
        if (head > Pad) ctx.DrawRectangle(Token("Brush.Cue.Soft"), null, new Rect(Pad, TrackTop, head - Pad, TrackHeight), 4, 4);

        // extrait : bande ambre et deux bornes
        if (RangeStartMs >= 0)
        {
            double a = X(RangeStartMs), b = RangeEndMs >= 0 ? X(RangeEndMs) : a;
            var amber = Token("Brush.Warning");
            if (b > a) ctx.DrawRectangle(Token("Brush.Warning.Soft"), null, new Rect(a, TrackTop, b - a, TrackHeight));
            var pen = new Pen(amber, 2);
            ctx.DrawLine(pen, new Point(a, TrackTop - 3), new Point(a, TrackTop + TrackHeight + 3));
            if (RangeEndMs >= 0) ctx.DrawLine(pen, new Point(b, TrackTop - 3), new Point(b, TrackTop + TrackHeight + 3));
        }

        // graduations : toutes les 5 min, heures ecrites toutes les 15 min
        var tick = new Pen(Token("Brush.Text.Muted"), 1);
        var font = new Typeface(Application.Current?.TryFindResource("Font.Mono", out var f) == true && f is FontFamily ff ? ff : FontFamily.Default);
        double minutes = DurationMs / 60_000;
        for (int m = 0; m <= (int)minutes; m += 5)
        {
            double x = X(m * 60_000);
            bool major = m % 15 == 0;
            ctx.DrawLine(tick, new Point(x, TrackTop + TrackHeight + 2), new Point(x, TrackTop + TrackHeight + (major ? 8 : 5)));
            if (!major) continue;
            var text = new FormattedText($"{m}:00", CultureInfo.InvariantCulture, FlowDirection.LeftToRight, font, 10, Token("Brush.Text.Muted"));
            double tx = Math.Clamp(x - text.Width / 2, 0, w - text.Width);
            ctx.DrawText(text, new Point(tx, TrackTop + TrackHeight + 10));
        }

        // tete de lecture
        var cue = Token("Brush.Cue");
        ctx.DrawLine(new Pen(cue, 2), new Point(head, TrackTop - 4), new Point(head, TrackTop + TrackHeight + 4));
        ctx.DrawEllipse(cue, null, new Point(head, TrackTop - 4), 4, 4);
    }

    protected override void OnPointerPressed(PointerPressedEventArgs e)
    {
        base.OnPointerPressed(e);
        if (!e.GetCurrentPoint(this).Properties.IsLeftButtonPressed) return;
        _dragging = true;
        e.Pointer.Capture(this);
        Seek(e.GetPosition(this).X);
        e.Handled = true;
    }

    protected override void OnPointerMoved(PointerEventArgs e)
    {
        base.OnPointerMoved(e);
        if (_dragging) Seek(e.GetPosition(this).X);
    }

    protected override void OnPointerReleased(PointerReleasedEventArgs e)
    {
        base.OnPointerReleased(e);
        if (!_dragging) return;
        _dragging = false;
        e.Pointer.Capture(null);
        e.Handled = true;
    }

    private void Seek(double x)
    {
        double ms = Ms(x);
        if (SeekCommand?.CanExecute(ms) == true) SeekCommand.Execute(ms);
    }
}
