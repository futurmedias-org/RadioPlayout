using System.Windows.Input;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Media;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Transition de l'editeur de mix sur un axe commun (ms du fichier precedent) : la fin du precedent en haut, le debut du suivant en bas,
/// decale pour que son debut tombe sous l'enchainement (deux controles <see cref="Waveform"/>, rien avant l'enchainement sur la piste du bas).
/// Couche du dessus : chevauchement teinte (l'autre piste en filigrane), rampes des fondus, cinq poignees nommees (enchainement, fin du
/// precedent, fin du fondu de sortie, debut du suivant, fin du fondu d'entree) avec une languette a saisir, tetes de lecture de l'ecoute,
/// regle relative a l'enchainement (« −10 s · 0 · +5 s »). Molette = zoom autour du pointeur, Maj+molette = defiler.
/// </summary>
public sealed class MixTimeline : Control
{
    private const double LaneGap = 8;
    private const double HitTolerance = WaveRender.GrabHalfWidth;
    private const double GripWidth = 12, GripHeight = 14;

    public static readonly StyledProperty<byte[]?> PrevPeaksProperty = AvaloniaProperty.Register<MixTimeline, byte[]?>(nameof(PrevPeaks));
    public static readonly StyledProperty<int> PrevMsPerColumnProperty = AvaloniaProperty.Register<MixTimeline, int>(nameof(PrevMsPerColumn), 20);
    public static readonly StyledProperty<int> PrevCueInMsProperty = AvaloniaProperty.Register<MixTimeline, int>(nameof(PrevCueInMs));
    public static readonly StyledProperty<int> PrevCueOutMsProperty = AvaloniaProperty.Register<MixTimeline, int>(nameof(PrevCueOutMs));
    public static readonly StyledProperty<int> SegueMsProperty = AvaloniaProperty.Register<MixTimeline, int>(nameof(SegueMs));
    public static readonly StyledProperty<int> PrevFadeEndMsProperty = AvaloniaProperty.Register<MixTimeline, int>(nameof(PrevFadeEndMs));
    public static readonly StyledProperty<byte[]?> NextPeaksProperty = AvaloniaProperty.Register<MixTimeline, byte[]?>(nameof(NextPeaks));
    public static readonly StyledProperty<int> NextMsPerColumnProperty = AvaloniaProperty.Register<MixTimeline, int>(nameof(NextMsPerColumn), 20);
    public static readonly StyledProperty<int> NextCueInMsProperty = AvaloniaProperty.Register<MixTimeline, int>(nameof(NextCueInMs));
    public static readonly StyledProperty<int?> NextCueOutMsProperty = AvaloniaProperty.Register<MixTimeline, int?>(nameof(NextCueOutMs));
    public static readonly StyledProperty<int> NextFadeEndMsProperty = AvaloniaProperty.Register<MixTimeline, int>(nameof(NextFadeEndMs));
    public static readonly StyledProperty<int> ViewStartMsProperty = AvaloniaProperty.Register<MixTimeline, int>(nameof(ViewStartMs));
    public static readonly StyledProperty<int> ViewLengthMsProperty = AvaloniaProperty.Register<MixTimeline, int>(nameof(ViewLengthMs), 60_000);
    public static readonly StyledProperty<int?> PrevPlayheadMsProperty = AvaloniaProperty.Register<MixTimeline, int?>(nameof(PrevPlayheadMs));
    public static readonly StyledProperty<int?> NextPlayheadMsProperty = AvaloniaProperty.Register<MixTimeline, int?>(nameof(NextPlayheadMs));
    public static readonly StyledProperty<MixHandle> SelectedHandleProperty = AvaloniaProperty.Register<MixTimeline, MixHandle>(nameof(SelectedHandle));
    public static readonly StyledProperty<ICommand?> HandleMovedCommandProperty = AvaloniaProperty.Register<MixTimeline, ICommand?>(nameof(HandleMovedCommand));
    public static readonly StyledProperty<ICommand?> SelectHandleCommandProperty = AvaloniaProperty.Register<MixTimeline, ICommand?>(nameof(SelectHandleCommand));
    public static readonly StyledProperty<ICommand?> ZoomCommandProperty = AvaloniaProperty.Register<MixTimeline, ICommand?>(nameof(ZoomCommand));
    public static readonly StyledProperty<ICommand?> ScrollCommandProperty = AvaloniaProperty.Register<MixTimeline, ICommand?>(nameof(ScrollCommand));

    private readonly Waveform _prev = new() { Tone = "Editor", ShowPlayhead = false, ShowMarkerLabels = false, ShowGrid = true, DimOutsideCue = true, IsHitTestVisible = false, EmptyText = "forme d'onde non disponible" };
    private readonly Waveform _next = new() { Tone = "Next", ShowPlayhead = false, ShowMarkerLabels = false, ShowGrid = true, DimOutsideCue = true, IsHitTestVisible = false, EmptyText = "forme d'onde non disponible" };
    private readonly Layer _overlay;
    private MixHandle? _dragging, _hover;
    private int _lastDragMs;

    static MixTimeline()
    {
        foreach (var p in new AvaloniaProperty[] { PrevPeaksProperty, PrevMsPerColumnProperty, PrevCueInMsProperty, PrevCueOutMsProperty, SegueMsProperty, PrevFadeEndMsProperty, NextPeaksProperty,
                     NextMsPerColumnProperty, NextCueInMsProperty, NextCueOutMsProperty, NextFadeEndMsProperty, ViewStartMsProperty, ViewLengthMsProperty, PrevPlayheadMsProperty, NextPlayheadMsProperty, SelectedHandleProperty })
            p.Changed.AddClassHandler<MixTimeline>((t, _) => t.Sync());
        ClipToBoundsProperty.OverrideDefaultValue<MixTimeline>(true);
        FocusableProperty.OverrideDefaultValue<MixTimeline>(true);
    }

    public MixTimeline()
    {
        _overlay = new Layer(this);
        VisualChildren.Add(_prev); VisualChildren.Add(_next); VisualChildren.Add(_overlay);
        LogicalChildren.Add(_prev); LogicalChildren.Add(_next); LogicalChildren.Add(_overlay);
    }

    public byte[]? PrevPeaks { get => GetValue(PrevPeaksProperty); set => SetValue(PrevPeaksProperty, value); }
    public int PrevMsPerColumn { get => GetValue(PrevMsPerColumnProperty); set => SetValue(PrevMsPerColumnProperty, value); }
    public int PrevCueInMs { get => GetValue(PrevCueInMsProperty); set => SetValue(PrevCueInMsProperty, value); }
    public int PrevCueOutMs { get => GetValue(PrevCueOutMsProperty); set => SetValue(PrevCueOutMsProperty, value); }
    public int SegueMs { get => GetValue(SegueMsProperty); set => SetValue(SegueMsProperty, value); }
    public int PrevFadeEndMs { get => GetValue(PrevFadeEndMsProperty); set => SetValue(PrevFadeEndMsProperty, value); }
    public byte[]? NextPeaks { get => GetValue(NextPeaksProperty); set => SetValue(NextPeaksProperty, value); }
    public int NextMsPerColumn { get => GetValue(NextMsPerColumnProperty); set => SetValue(NextMsPerColumnProperty, value); }
    public int NextCueInMs { get => GetValue(NextCueInMsProperty); set => SetValue(NextCueInMsProperty, value); }
    public int? NextCueOutMs { get => GetValue(NextCueOutMsProperty); set => SetValue(NextCueOutMsProperty, value); }
    public int NextFadeEndMs { get => GetValue(NextFadeEndMsProperty); set => SetValue(NextFadeEndMsProperty, value); }
    public int ViewStartMs { get => GetValue(ViewStartMsProperty); set => SetValue(ViewStartMsProperty, value); }
    public int ViewLengthMs { get => GetValue(ViewLengthMsProperty); set => SetValue(ViewLengthMsProperty, value); }
    public int? PrevPlayheadMs { get => GetValue(PrevPlayheadMsProperty); set => SetValue(PrevPlayheadMsProperty, value); }
    public int? NextPlayheadMs { get => GetValue(NextPlayheadMsProperty); set => SetValue(NextPlayheadMsProperty, value); }
    public MixHandle SelectedHandle { get => GetValue(SelectedHandleProperty); set => SetValue(SelectedHandleProperty, value); }
    public ICommand? HandleMovedCommand { get => GetValue(HandleMovedCommandProperty); set => SetValue(HandleMovedCommandProperty, value); }
    public ICommand? SelectHandleCommand { get => GetValue(SelectHandleCommandProperty); set => SetValue(SelectHandleCommandProperty, value); }
    public ICommand? ZoomCommand { get => GetValue(ZoomCommandProperty); set => SetValue(ZoomCommandProperty, value); }
    public ICommand? ScrollCommand { get => GetValue(ScrollCommandProperty); set => SetValue(ScrollCommandProperty, value); }

    private int ViewLen => Math.Max(1000, ViewLengthMs);
    private double W => Bounds.Width;
    private double LaneHeight => Math.Max(10, (Bounds.Height - WaveRender.RulerHeight - LaneGap) / 2);
    private double NextTop => LaneHeight + LaneGap;
    private double RulerTop => NextTop + LaneHeight;
    private double XOf(double ms) => (ms - ViewStartMs) / ViewLen * W;
    private int MsOf(double x) => ViewStartMs + (int)Math.Round(x / Math.Max(1, W) * ViewLen);
    private int Offset => SegueMs - NextCueInMs;
    private IBrush Res(string key, string fallback) => WaveRender.Res(this, key, fallback);

    private void Sync()
    {
        _prev.Peaks = PrevPeaks; _prev.MsPerColumn = PrevMsPerColumn; _prev.CueInMs = PrevCueInMs; _prev.CueOutMs = PrevCueOutMs;
        _prev.ViewStartMs = ViewStartMs; _prev.ViewLengthMs = ViewLen;
        _next.Peaks = NextPeaks; _next.MsPerColumn = NextMsPerColumn; _next.CueInMs = NextCueInMs; _next.CueOutMs = NextCueOutMs ?? 0;
        _next.ViewStartMs = ViewStartMs - Offset; _next.ViewLengthMs = ViewLen; _next.VisibleFromMs = NextCueInMs;
        InvalidateVisual();
        _overlay.InvalidateVisual();
    }

    protected override Size MeasureOverride(Size availableSize)
    {
        foreach (var c in new Control[] { _prev, _next, _overlay }) c.Measure(availableSize);
        return new Size(double.IsInfinity(availableSize.Width) ? 600 : availableSize.Width, double.IsInfinity(availableSize.Height) ? 300 : availableSize.Height);
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        double lane = Math.Max(10, (finalSize.Height - WaveRender.RulerHeight - LaneGap) / 2);
        _prev.Arrange(new Rect(0, 0, finalSize.Width, lane));
        _next.Arrange(new Rect(0, lane + LaneGap, finalSize.Width, lane));
        _overlay.Arrange(new Rect(finalSize));
        return finalSize;
    }

    public override void Render(DrawingContext ctx)
    {
        double w = W;
        if (w < 2) return;
        var bg = Res("Brush.Bg", "#0A0C0F");
        ctx.FillRectangle(Res("Brush.Layer1", "#11141A"), new Rect(Bounds.Size));
        ctx.FillRectangle(bg, new Rect(0, 0, w, LaneHeight));
        ctx.FillRectangle(bg, new Rect(0, NextTop, w, LaneHeight));
    }

    /// <summary>Poignees : axe, piste (haut, bas, les deux), languette (haut ou bas de sa piste), nom ecrit, couleur.</summary>
    private IEnumerable<(MixHandle Handle, double X, string Label, IBrush Brush, int Lane, bool GripTop)> Handles()
    {
        yield return (MixHandle.PrevCueOut, XOf(PrevCueOutMs), "fin", Res("Brush.OnAir", "#FF4A4A"), 0, true);
        yield return (MixHandle.PrevFadeEnd, XOf(PrevFadeEndMs), "fin du fondu de sortie", Res("Brush.Mode.Assist", "#A98BFF"), 0, false);
        yield return (MixHandle.NextFadeEnd, XOf(NextFadeEndMs), "fin du fondu d'entrée", Res("Brush.Mode.Auto", "#22C7E8"), 1, true);
        yield return (MixHandle.NextCueIn, XOf(SegueMs), "début du suivant", Res("Brush.Ready", "#34D27B"), 1, false);
        yield return (MixHandle.Segue, XOf(SegueMs), "enchaînement", Res("Brush.Warning", "#FFB224"), 2, true);
    }

    private void RenderOverlay(DrawingContext ctx)
    {
        double w = W, lane = LaneHeight, nextTop = NextTop;
        if (w < 2) return;
        double xSegue = XOf(SegueMs), xCueOut = XOf(PrevCueOutMs), xFadeEnd = XOf(PrevFadeEndMs), xNextFadeEnd = XOf(NextFadeEndMs);

        // chevauchement : enchainement → fin du precedent, sur les deux pistes
        var amber = Res("Brush.Warning", "#FFB224");
        WaveRender.Tint(ctx, xSegue, xCueOut, 0, lane, amber, 0.12, 0, w);
        WaveRender.Tint(ctx, xSegue, xCueOut, nextTop, lane, amber, 0.12, 0, w);

        // rampes des fondus
        var ramp = WaveRender.Alpha(Res("Brush.Text.Primary", "#EDF0F5"), 0.18);
        if (PrevFadeEndMs > SegueMs) ctx.DrawGeometry(ramp, null, WaveRender.Triangle(new Point(xSegue, 0), new Point(Math.Min(xFadeEnd, xCueOut), lane), new Point(xSegue, lane)));
        if (NextFadeEndMs > SegueMs) ctx.DrawGeometry(ramp, null, WaveRender.Triangle(new Point(xSegue, nextTop + lane), new Point(xNextFadeEnd, nextTop), new Point(xSegue, nextTop)));

        // noms des pistes
        var laneLabel = WaveRender.Ui(this, FontWeight.Bold);
        void LaneName(string text, double top)
        {
            var ft = WaveRender.Text(text, laneLabel, 10, Res("Brush.Text.Secondary", "#A7B0BE"));
            ctx.DrawRectangle(WaveRender.Alpha(Res("Brush.Layer2", "#171B22"), 0.92), null, new RoundedRect(new Rect(6, top + 6, ft.Width + 10, ft.Height + 4), 3));
            ctx.DrawText(ft, new Point(11, top + 8));
        }
        LaneName("PRÉCÉDENT", 0);
        LaneName("SUIVANT", nextTop);

        WaveRender.DrawRuler(ctx, this, new Rect(0, RulerTop, w, WaveRender.RulerHeight), ViewStartMs, ViewLen, SegueMs, caption: "depuis l'enchaînement");

        // poignees (l'enchainement en dernier : au-dessus)
        foreach (var (handle, x, label, brush, laneIndex, gripTop) in Handles())
        {
            if (x < -HitTolerance || x > w + HitTolerance) continue;
            bool selected = SelectedHandle == handle, active = _hover == handle || _dragging == handle;
            double top = laneIndex == 1 ? nextTop : 0;
            double bottom = laneIndex == 0 ? lane : laneIndex == 1 ? nextTop + lane : RulerTop;
            if (active) WaveRender.GrabBand(ctx, x, top, bottom, brush);
            WaveRender.VLine(ctx, x, top, bottom, brush, selected ? 3 : active ? 2.5 : 1.5);
            if (laneIndex == 2) continue; // l'enchainement porte son nom dans la piste du haut, a gauche du trait
            double gy = gripTop ? top : bottom - GripHeight;
            ctx.DrawRectangle(brush, null, new RoundedRect(new Rect(x - GripWidth / 2, gy, GripWidth, GripHeight), gripTop ? new CornerRadius(0, 0, 3, 3) : new CornerRadius(3, 3, 0, 0)));
            double ly = gripTop ? top + GripHeight + 4 : bottom - GripHeight - 22;
            WaveRender.FlagLabel(ctx, this, x + 4, ly, label, brush, 0, w, selected || active);
        }
        var segueBrush = Res("Brush.Warning", "#FFB224");
        if (xSegue >= -HitTolerance && xSegue <= w + HitTolerance)
        {
            bool sel = SelectedHandle == MixHandle.Segue || _hover == MixHandle.Segue || _dragging == MixHandle.Segue;
            ctx.DrawRectangle(segueBrush, null, new RoundedRect(new Rect(xSegue - GripWidth / 2, lane / 2 - GripHeight / 2, GripWidth, GripHeight), 3));
            WaveRender.FlagLabel(ctx, this, xSegue - 4, lane / 2 + GripHeight / 2 + 4, "enchaînement", segueBrush, 0, w, sel, preferLeft: true);
        }

        if (PrevPlayheadMs is { } pp) { double x = XOf(pp); if (x >= 0 && x <= w) WaveRender.Playhead(ctx, this, x, 0, lane, triangle: true); }
        if (NextPlayheadMs is { } np) { double x = XOf(np); if (x >= 0 && x <= w) WaveRender.Playhead(ctx, this, x, nextTop, nextTop + lane, triangle: true); }
        if (IsFocused) ctx.DrawRectangle(null, new Pen(Res("Brush.Focus", "#9CC2FF"), 2), new Rect(1, 1, w - 2, Bounds.Height - 2));
    }

    /// <summary>Poignee sous le pointeur : la plus proche dans la piste visee, la languette (haut ou bas) departage deux poignees confondues.</summary>
    private MixHandle? HitHandle(Point p)
    {
        int laneHit = p.Y < LaneHeight + LaneGap / 2 ? 0 : p.Y < RulerTop ? 1 : -1;
        if (laneHit < 0) return null;
        double laneTop = laneHit == 0 ? 0 : NextTop;
        bool upper = p.Y - laneTop < LaneHeight / 2;
        MixHandle? best = null;
        double bestScore = double.MaxValue;
        foreach (var (handle, x, _, _, laneIndex, gripTop) in Handles())
        {
            if (laneIndex != 2 && laneIndex != laneHit) continue;
            if (laneIndex == 2 && laneHit != 0) continue;
            double d = Math.Abs(p.X - x);
            if (d > HitTolerance) continue;
            double score = d + (laneIndex == 2 ? 3 : upper == gripTop ? 0 : 6);
            if (score < bestScore) { bestScore = score; best = handle; }
        }
        return best;
    }

    protected override void OnPointerPressed(PointerPressedEventArgs e)
    {
        base.OnPointerPressed(e);
        Focus();
        var pt = e.GetCurrentPoint(this);
        if (!pt.Properties.IsLeftButtonPressed) return;
        if (HitHandle(pt.Position) is not { } h) return;
        _dragging = h;
        _lastDragMs = MsOf(pt.Position.X);
        SelectHandleCommand?.Execute(h);
        e.Pointer.Capture(this);
        e.Handled = true;
        _overlay.InvalidateVisual();
    }

    protected override void OnPointerMoved(PointerEventArgs e)
    {
        base.OnPointerMoved(e);
        var p = e.GetPosition(this);
        if (_dragging is { } h)
        {
            int ms = MsOf(p.X);
            // Debut du suivant : on fait glisser son onde sous l'enchainement (deplacement relatif).
            int target = h == MixHandle.NextCueIn ? SegueMs + (ms - _lastDragMs) : ms;
            _lastDragMs = ms;
            HandleMovedCommand?.Execute(new MixHandleMove(h, target));
            return;
        }
        var hover = HitHandle(p);
        if (hover != _hover) { _hover = hover; _overlay.InvalidateVisual(); }
        Cursor = new Cursor(hover is not null ? StandardCursorType.SizeWestEast : StandardCursorType.Arrow);
    }

    protected override void OnPointerReleased(PointerReleasedEventArgs e)
    {
        base.OnPointerReleased(e);
        if (_dragging is null) return;
        _dragging = null;
        e.Pointer.Capture(null);
        _overlay.InvalidateVisual();
    }

    protected override void OnPointerExited(PointerEventArgs e)
    {
        base.OnPointerExited(e);
        if (_hover is not null) { _hover = null; _overlay.InvalidateVisual(); }
    }

    protected override void OnPointerWheelChanged(PointerWheelEventArgs e)
    {
        base.OnPointerWheelChanged(e);
        var p = e.GetPosition(this);
        if (e.KeyModifiers.HasFlag(KeyModifiers.Shift)) ScrollCommand?.Execute((int)(-(e.Delta.Y != 0 ? e.Delta.Y : e.Delta.X) * ViewLen * 0.1));
        else ZoomCommand?.Execute(new ZoomRequest(e.Delta.Y > 0 ? 1.5 : 1 / 1.5, MsOf(p.X)));
        e.Handled = true;
    }

    protected override void OnGotFocus(GotFocusEventArgs e) { base.OnGotFocus(e); _overlay.InvalidateVisual(); }
    protected override void OnLostFocus(Avalonia.Interactivity.RoutedEventArgs e) { base.OnLostFocus(e); _overlay.InvalidateVisual(); }

    private sealed class Layer : Control
    {
        private readonly MixTimeline _owner;
        public Layer(MixTimeline owner) { _owner = owner; IsHitTestVisible = false; ClipToBounds = true; }
        public override void Render(DrawingContext context) => _owner.RenderOverlay(context);
    }
}
