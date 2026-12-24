using System.ComponentModel;
using System.Windows.Input;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Media;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Controls;

/// <summary>Base des lignes de temps du voice track : une gouttiere de noms a gauche, des pistes d'onde (<see cref="Waveform"/>), une couche du dessus, une regle.</summary>
public abstract class VoiceTimelineBase : Control
{
    public const double GutterWidth = 92;
    protected const double LaneGap = 6;

    private readonly LayerControl _overlay;
    private readonly List<Waveform> _waves = new();

    protected VoiceTimelineBase()
    {
        _overlay = new LayerControl(this);
        ClipToBounds = true;
    }

    protected Waveform AddWave(Waveform w)
    {
        w.IsHitTestVisible = false;
        w.ShowPlayhead = false;
        w.ShowMarkerLabels = false;
        _waves.Add(w);
        VisualChildren.Add(w);
        LogicalChildren.Add(w);
        return w;
    }

    protected void AddOverlay()
    {
        VisualChildren.Add(_overlay);
        LogicalChildren.Add(_overlay);
    }

    protected void Redraw()
    {
        InvalidateArrange();
        InvalidateVisual();
        _overlay.InvalidateVisual();
    }

    protected double PlotLeft => GutterWidth;
    protected double PlotWidth => Math.Max(1, Bounds.Width - GutterWidth);
    protected double RulerTop => Math.Max(0, Bounds.Height - WaveRender.RulerHeight);
    protected IBrush Res(string key, string fallback) => WaveRender.Res(this, key, fallback);

    /// <summary>Pistes visibles (cle, haut, hauteur) dans l'ordre, a la taille courante.</summary>
    protected List<(int Lane, double Top, double Height)> LayoutLanes(IReadOnlyList<int> lanes, double height)
    {
        double available = Math.Max(10, height - WaveRender.RulerHeight - LaneGap * Math.Max(0, lanes.Count - 1));
        double h = Math.Floor(available / Math.Max(1, lanes.Count));
        var list = new List<(int, double, double)>();
        for (int i = 0; i < lanes.Count; i++) list.Add((lanes[i], i * (h + LaneGap), h));
        return list;
    }

    protected override Size MeasureOverride(Size availableSize)
    {
        foreach (var w in _waves) w.Measure(availableSize);
        _overlay.Measure(availableSize);
        return new Size(double.IsInfinity(availableSize.Width) ? 600 : availableSize.Width, double.IsInfinity(availableSize.Height) ? 300 : availableSize.Height);
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        foreach (var w in _waves) w.Arrange(new Rect(0, 0, 0, 0));
        ArrangeWaves(finalSize);
        _overlay.Arrange(new Rect(finalSize));
        return finalSize;
    }

    /// <summary>Place les ondes dans leurs pistes (les ondes d'une piste absente restent a zero).</summary>
    protected abstract void ArrangeWaves(Size size);

    protected abstract void RenderOverlay(DrawingContext ctx);

    /// <summary>Nom d'une piste et son etat ecrit dessous (« ● REC », « en attente », « à glisser ⇔ »), dans la gouttiere.</summary>
    protected void Gutter(DrawingContext ctx, double top, double height, string label, string sub, bool alert)
    {
        ctx.FillRectangle(Res("Brush.Layer1", "#11141A"), new Rect(0, top, GutterWidth, height));
        var ft = WaveRender.Text(label, WaveRender.Ui(this, FontWeight.Bold), 11, Res("Brush.Text.Secondary", "#A7B0BE"));
        ctx.DrawText(ft, new Point(10, top + 8));
        if (sub.Length > 0)
        {
            var st = WaveRender.Text(sub, WaveRender.Ui(this, alert ? FontWeight.Bold : FontWeight.Medium), 10, alert ? Res("Brush.OnAir", "#FF4A4A") : Res("Brush.Text.Muted", "#808A99"));
            st.MaxTextWidth = GutterWidth - 16;
            ctx.DrawText(st, new Point(10, top + 10 + ft.Height));
        }
        ctx.FillRectangle(Res("Brush.Hairline", "#20252E"), new Rect(GutterWidth - 1, top, 1, height));
    }

    /// <summary>Trait vertical nomme : le nom est ecrit a cote du trait (jamais la couleur seule).</summary>
    protected void Marker(DrawingContext ctx, double x, double top, double height, string label, IBrush brush, double thickness, bool labelLeft = false)
    {
        if (x < PlotLeft - 1 || x > Bounds.Width + 1) return;
        WaveRender.VLine(ctx, x, top, top + height, brush, thickness);
        WaveRender.FlagLabel(ctx, this, x, top + 3, label, brush, PlotLeft, Bounds.Width, preferLeft: labelLeft);
    }

    protected void Dim(DrawingContext ctx, double x0, double x1, double top, double height, double opacity = 0.62)
        => WaveRender.Tint(ctx, x0, x1, top, height, Res("Brush.Bg", "#0A0C0F"), opacity, PlotLeft, Bounds.Width);

    /// <summary>Poignee d'un bloc deplacable : trois traits au bord gauche, contour du bloc quand il est choisi ou survole.</summary>
    protected void Grip(DrawingContext ctx, double x, double top, double height, bool active, double xEnd)
    {
        var brush = active ? Res("Brush.Text.Primary", "#EDF0F5") : Res("Brush.Text.Secondary", "#A7B0BE");
        double gy = top + height / 2;
        for (int i = 0; i < 3; i++) ctx.FillRectangle(brush, new Rect(Math.Round(x + 5 + i * 4), gy - 8, 1, 16));
        if (!active) return;
        double x0 = Math.Max(PlotLeft, x), x1 = Math.Min(Bounds.Width, xEnd);
        if (x1 > x0) ctx.DrawRectangle(null, new Pen(brush, 1.5), new Rect(x0 + 0.75, top + 0.75, x1 - x0 - 1.5, height - 1.5));
    }

    private sealed class LayerControl : Control
    {
        private readonly VoiceTimelineBase _owner;
        public LayerControl(VoiceTimelineBase owner) { _owner = owner; IsHitTestVisible = false; ClipToBounds = true; }
        public override void Render(DrawingContext context) => _owner.RenderOverlay(context);
    }
}

/// <summary>
/// Ligne de temps du voice track entre deux elements (lot 2) : un axe commun, trois pistes — « A — fin » (moteur d'onde commun, enchainement
/// et fin nommes, eteinte la ou elle baisse sous la voix), « Voix » (la prise, onde construite en direct a l'echelle 1:1, silences du gate
/// eteints, rognage eteint apres le STOP), « B — intro » (en fantome tant qu'il n'est pas lance, fin d'intro nommee) — une seule tete de
/// lecture, une regle relative a l'enchainement de A. Apres le STOP, la voix et le depart de B se glissent a la souris (commandes vers le
/// ViewModel, qui applique les regles du planificateur). Lit <see cref="VoiceTrackTimelineModel"/> et se redessine quand il change.
/// </summary>
public sealed class VoiceTrackTimeline : VoiceTimelineBase
{
    private const int LanePrevious = 0, LaneVoice = 1, LaneNext = 2;

    public static readonly StyledProperty<VoiceTrackTimelineModel?> ModelProperty = AvaloniaProperty.Register<VoiceTrackTimeline, VoiceTrackTimelineModel?>(nameof(Model));
    public static readonly StyledProperty<ICommand?> HandleMovedCommandProperty = AvaloniaProperty.Register<VoiceTrackTimeline, ICommand?>(nameof(HandleMovedCommand));
    public static readonly StyledProperty<ICommand?> SelectHandleCommandProperty = AvaloniaProperty.Register<VoiceTrackTimeline, ICommand?>(nameof(SelectHandleCommand));

    private readonly Waveform _prev, _voice, _next;
    private VoiceTrackHandle? _dragging, _hover;
    private int _grabOffsetMs;

    static VoiceTrackTimeline()
    {
        ModelProperty.Changed.AddClassHandler<VoiceTrackTimeline>((t, e) =>
        {
            if (e.OldValue is VoiceTrackTimelineModel o) o.PropertyChanged -= t.OnModelChanged;
            if (e.NewValue is VoiceTrackTimelineModel n) n.PropertyChanged += t.OnModelChanged;
            t.Sync();
        });
    }

    public VoiceTrackTimeline()
    {
        _prev = AddWave(new Waveform { Tone = "Editor", DimOutsideCue = true, ShowGrid = true, EmptyText = "forme d'onde non disponible" });
        _voice = AddWave(new Waveform { Tone = "Voice", Normalize = false, ShowGrid = true });
        _next = AddWave(new Waveform { Tone = "Next", DimOutsideCue = true, ShowGrid = true, EmptyText = "forme d'onde non disponible" });
        AddOverlay();
    }

    public VoiceTrackTimelineModel? Model { get => GetValue(ModelProperty); set => SetValue(ModelProperty, value); }
    public ICommand? HandleMovedCommand { get => GetValue(HandleMovedCommandProperty); set => SetValue(HandleMovedCommandProperty, value); }
    public ICommand? SelectHandleCommand { get => GetValue(SelectHandleCommandProperty); set => SetValue(SelectHandleCommandProperty, value); }

    private void OnModelChanged(object? sender, PropertyChangedEventArgs e) => Sync();

    private double XOf(VoiceTrackTimelineModel m, double axisMs) => PlotLeft + (axisMs - m.ViewStartMs) / Math.Max(1, m.ViewLengthMs) * PlotWidth;
    private int MsOf(VoiceTrackTimelineModel m, double x) => m.ViewStartMs + (int)Math.Round((x - PlotLeft) / PlotWidth * m.ViewLengthMs);

    private List<(int Lane, double Top, double Height)> Lanes(VoiceTrackTimelineModel m, double height)
    {
        var kinds = new List<int>();
        if (m.HasPrevious) kinds.Add(LanePrevious);
        kinds.Add(LaneVoice);
        if (m.HasNext) kinds.Add(LaneNext);
        return LayoutLanes(kinds, height);
    }

    private void Sync()
    {
        if (Model is { } m)
        {
            int len = Math.Max(1, m.ViewLengthMs);
            _prev.Peaks = m.PreviousPeaks; _prev.MsPerColumn = m.PreviousMsPerColumn; _prev.CueInMs = m.PreviousCueInMs; _prev.CueOutMs = m.PreviousCueOutMs;
            _prev.ViewStartMs = m.PreviousFileMs(m.ViewStartMs); _prev.ViewLengthMs = len;
            bool hasVoice = m.VoiceStartMs is not null && m.VoicePeaks is not null && m.VoiceColumns > 0;
            _voice.Peaks = hasVoice ? m.VoicePeaks : null; _voice.PeakCount = m.VoiceColumns; _voice.PeaksVersion = m.VoiceVersion; _voice.MsPerColumn = m.VoiceMsPerColumn;
            _voice.ViewStartMs = m.ViewStartMs - (m.VoiceStartMs ?? 0); _voice.ViewLengthMs = len;
            _voice.CueInMs = m.VoiceTrimInMs; _voice.CueOutMs = m.IsRecordingLive ? 0 : m.VoiceTrimOutMs; _voice.DimOutsideCue = !m.IsRecordingLive && hasVoice;
            _voice.EmptyText = m.IsRecordingLive ? "la prise se dessine ici" : "la voix se dessinera ici pendant la prise";
            int? nextStart = m.NextStartMs ?? m.NextGhostMs;
            _next.Peaks = nextStart is null ? null : m.NextPeaks; _next.MsPerColumn = m.NextMsPerColumn; _next.CueInMs = m.NextCueInMs; _next.CueOutMs = m.NextCueOutMs;
            _next.ViewStartMs = m.NextCueInMs + (m.ViewStartMs - (nextStart ?? 0)); _next.ViewLengthMs = len; _next.VisibleFromMs = m.NextCueInMs;
            _next.Opacity = m.NextStartMs is null ? 0.38 : 1;
        }
        Redraw();
    }

    protected override void ArrangeWaves(Size size)
    {
        if (Model is not { } m) return;
        foreach (var (lane, top, height) in Lanes(m, size.Height))
        {
            var w = lane switch { LanePrevious => _prev, LaneVoice => _voice, _ => _next };
            w.Arrange(new Rect(GutterWidth, top, Math.Max(1, size.Width - GutterWidth), height));
        }
    }

    public override void Render(DrawingContext ctx)
    {
        ctx.FillRectangle(Res("Brush.Layer1", "#11141A"), new Rect(Bounds.Size));
        if (Model is not { } m) return;
        foreach (var (_, top, height) in Lanes(m, Bounds.Height)) ctx.FillRectangle(Res("Brush.Bg", "#0A0C0F"), new Rect(PlotLeft, top, PlotWidth, height));
    }

    protected override void RenderOverlay(DrawingContext ctx)
    {
        if (Model is not { } m) return;
        double w = Bounds.Width;
        foreach (var (lane, top, height) in Lanes(m, Bounds.Height))
        {
            using (ctx.PushClip(new Rect(PlotLeft, top, PlotWidth, height)))
            {
                switch (lane)
                {
                    case LanePrevious:
                        double xOut = XOf(m, m.PreviousAxisMs(m.PreviousCueOutMs));
                        if (m.PreviousFadeStartMs is { } fadeStart)
                        {
                            double x0 = XOf(m, m.PreviousAxisMs(fadeStart)), x1 = Math.Min(XOf(m, m.PreviousAxisMs(fadeStart + Math.Max(0, m.PreviousFadeMs))), xOut);
                            if (x1 > x0)
                            {
                                Dim(ctx, x0, x1, top, height, 0.4);
                                var ramp = new Pen(WaveRender.Alpha(Res("Brush.Text.Primary", "#EDF0F5"), 0.7), 1.5);
                                ctx.DrawLine(ramp, new Point(x0, top + 2), new Point(x1, top + height / 2));
                                ctx.DrawLine(ramp, new Point(x0, top + height - 2), new Point(x1, top + height / 2));
                            }
                            Dim(ctx, Math.Max(x0, x1), xOut, top, height, 0.7);
                        }
                        Marker(ctx, XOf(m, m.PreviousAxisMs(m.PreviousSegueMs)), top, height, "enchaînement", Res("Brush.Warning", "#FFB224"), 2, labelLeft: true);
                        Marker(ctx, xOut, top, height, "fin", Res("Brush.OnAir", "#FF4A4A"), 1.5);
                        break;
                    case LaneVoice when m.VoiceStartMs is { } start && m.VoiceColumns > 0:
                        if (m.VoiceGate is { } gate)
                        {
                            int msPer = Math.Max(1, m.VoiceMsPerColumn), runStart = -1, last = Math.Min(m.VoiceColumns, gate.Length);
                            for (int i = 0; i <= last; i++)
                            {
                                bool closed = i < last && gate[i] == 0;
                                if (closed && runStart < 0) runStart = i;
                                else if (!closed && runStart >= 0) { Dim(ctx, XOf(m, start + runStart * msPer), XOf(m, start + i * msPer), top, height, 0.5); runStart = -1; }
                            }
                        }
                        double xa = XOf(m, start + m.VoiceTrimInMs), xb = XOf(m, start + m.VoiceTrimOutMs);
                        if (m.CanMoveVoice) Grip(ctx, xa, top, height, m.SelectedHandle == VoiceTrackHandle.Voice || _hover == VoiceTrackHandle.Voice, xb);
                        Marker(ctx, xa, top, height, "voix", Res("Brush.Cue", "#4D9BFF"), m.CanMoveVoice ? 2 : 1.5);
                        break;
                    case LaneNext when (m.NextStartMs ?? m.NextGhostMs) is { } ns:
                        bool ghost = m.NextStartMs is null;
                        double xs = XOf(m, ns), xe = XOf(m, ns + Math.Max(0, m.NextCueOutMs - m.NextCueInMs));
                        if (m.NextIntroEndAxisMs is { } introEnd)
                        {
                            double xi = XOf(m, introEnd);
                            WaveRender.Tint(ctx, xs, xi, top, height, Res("Brush.Mode.Auto", "#22C7E8"), ghost ? 0.05 : 0.10, PlotLeft, w);
                            Marker(ctx, xi, top, height, "fin d'intro", Res("Brush.Mode.Auto", "#22C7E8"), 2);
                        }
                        if (m.CanMoveNext) Grip(ctx, xs, top, height, m.SelectedHandle == VoiceTrackHandle.Next || _hover == VoiceTrackHandle.Next, Math.Min(xe, w));
                        Marker(ctx, xs, top, height, ghost ? "début (si lancé maintenant)" : "début de B", Res("Brush.Ready", "#34D27B"), m.CanMoveNext ? 2 : 1.5);
                        break;
                }
            }
            string label = lane switch { LanePrevious => "A — fin", LaneVoice => "VOIX", _ => "B — intro" };
            string sub = lane switch
            {
                LanePrevious when m.IsDucking => "baisse sous la voix",
                LanePrevious when m.PreviousFadeStartMs is not null && !m.IsRecordingLive && m.VoiceStartMs is not null => "coupé sous la voix",
                LaneVoice when m.IsRecordingLive => "● REC",
                LaneVoice when m.CanMoveVoice => "à glisser ⇔",
                LaneNext when m.NextStartMs is null && m.HasNext => "en attente",
                LaneNext when m.CanMoveNext => "à glisser ⇔",
                _ => "",
            };
            Gutter(ctx, top, height, label, sub, sub == "● REC");
        }
        WaveRender.DrawRuler(ctx, this, new Rect(PlotLeft, RulerTop, PlotWidth, WaveRender.RulerHeight), m.ViewStartMs, Math.Max(1, m.ViewLengthMs), m.RulerZeroMs);
        var cap = WaveRender.Text("secondes", WaveRender.Ui(this, FontWeight.Medium), 10, Res("Brush.Text.Muted", "#808A99"));
        cap.MaxTextWidth = GutterWidth - 12;
        ctx.FillRectangle(Res("Brush.Layer2", "#171B22"), new Rect(0, RulerTop, GutterWidth, WaveRender.RulerHeight));
        ctx.DrawText(cap, new Point(8, RulerTop + 3));
        if (m.PlayheadMs is { } ph) { double px = XOf(m, ph); if (px >= PlotLeft && px <= w) WaveRender.Playhead(ctx, this, px, 0, RulerTop); }
    }

    private (VoiceTrackHandle Handle, int BlockStartAxisMs)? HitHandle(Point p)
    {
        if (Model is not { } m || p.X < PlotLeft) return null;
        int slack = (int)(8 / PlotWidth * m.ViewLengthMs);
        foreach (var (lane, top, height) in Lanes(m, Bounds.Height))
        {
            if (p.Y < top || p.Y >= top + height) continue;
            int ms = MsOf(m, p.X);
            if (lane == LaneVoice && m.CanMoveVoice && m.VoiceStartMs is { } vs)
            {
                int bs = vs + m.VoiceTrimInMs, be = vs + m.VoiceTrimOutMs;
                if (ms >= bs - slack && ms <= be) return (VoiceTrackHandle.Voice, bs);
            }
            if (lane == LaneNext && m.CanMoveNext && m.NextStartMs is { } ns && ms >= ns - slack && ms <= ns + Math.Max(0, m.NextCueOutMs - m.NextCueInMs))
                return (VoiceTrackHandle.Next, ns);
        }
        return null;
    }

    protected override void OnPointerPressed(PointerPressedEventArgs e)
    {
        base.OnPointerPressed(e);
        var pt = e.GetCurrentPoint(this);
        if (!pt.Properties.IsLeftButtonPressed || HitHandle(pt.Position) is not { } hit || Model is not { } m) return;
        _dragging = hit.Handle;
        _grabOffsetMs = MsOf(m, pt.Position.X) - hit.BlockStartAxisMs;
        SelectHandleCommand?.Execute(hit.Handle);
        e.Pointer.Capture(this);
        e.Handled = true;
    }

    protected override void OnPointerMoved(PointerEventArgs e)
    {
        base.OnPointerMoved(e);
        var p = e.GetPosition(this);
        if (_dragging is { } handle && Model is { } m)
        {
            int blockStart = MsOf(m, p.X) - _grabOffsetMs;
            HandleMovedCommand?.Execute(new VoiceTrackHandleMove(handle, handle == VoiceTrackHandle.Voice ? blockStart - m.VoiceTrimInMs : blockStart));
            return;
        }
        var hover = HitHandle(p)?.Handle;
        if (hover != _hover) { _hover = hover; Redraw(); }
        Cursor = new Cursor(hover is not null ? StandardCursorType.SizeWestEast : StandardCursorType.Arrow);
    }

    protected override void OnPointerReleased(PointerReleasedEventArgs e)
    {
        base.OnPointerReleased(e);
        if (_dragging is null) return;
        _dragging = null;
        e.Pointer.Capture(null);
    }

    protected override void OnPointerExited(PointerEventArgs e)
    {
        base.OnPointerExited(e);
        if (_hover is not null) { _hover = null; Redraw(); }
    }
}

/// <summary>
/// Ligne de temps du voice track pendant un element (lot 2) : l'element en haut (son onde, sa fin d'intro, le depart du suivant, la courbe de
/// baisse sous la voix, en S comme le moteur), la voix en bas (prise en direct a l'echelle 1:1, rognage eteint), l'endroit ou commencera la
/// voix tant qu'il n'y a pas de prise, une seule tete de lecture, une regle depuis le debut de l'element. La voix se glisse a la souris.
/// </summary>
public sealed class VoiceOverTimeline : VoiceTimelineBase
{
    public static readonly StyledProperty<VoiceOverTimelineModel?> ModelProperty = AvaloniaProperty.Register<VoiceOverTimeline, VoiceOverTimelineModel?>(nameof(Model));
    public static readonly StyledProperty<ICommand?> MoveVoiceCommandProperty = AvaloniaProperty.Register<VoiceOverTimeline, ICommand?>(nameof(MoveVoiceCommand));

    private readonly Waveform _host, _voice;
    private bool _dragging, _hover;
    private int _grabOffsetMs;

    static VoiceOverTimeline()
    {
        ModelProperty.Changed.AddClassHandler<VoiceOverTimeline>((t, e) =>
        {
            if (e.OldValue is VoiceOverTimelineModel o) o.PropertyChanged -= t.OnModelChanged;
            if (e.NewValue is VoiceOverTimelineModel n) n.PropertyChanged += t.OnModelChanged;
            t.Sync();
        });
    }

    public VoiceOverTimeline()
    {
        _host = AddWave(new Waveform { Tone = "Editor", DimOutsideCue = true, ShowGrid = true, EmptyText = "forme d'onde non disponible" });
        _voice = AddWave(new Waveform { Tone = "Voice", Normalize = false, ShowGrid = true });
        AddOverlay();
    }

    public VoiceOverTimelineModel? Model { get => GetValue(ModelProperty); set => SetValue(ModelProperty, value); }
    public ICommand? MoveVoiceCommand { get => GetValue(MoveVoiceCommandProperty); set => SetValue(MoveVoiceCommandProperty, value); }

    private void OnModelChanged(object? sender, PropertyChangedEventArgs e) => Sync();
    private double XOf(VoiceOverTimelineModel m, double axisMs) => PlotLeft + (axisMs - m.ViewStartMs) / Math.Max(1, m.ViewLengthMs) * PlotWidth;
    private int MsOf(VoiceOverTimelineModel m, double x) => m.ViewStartMs + (int)Math.Round((x - PlotLeft) / PlotWidth * m.ViewLengthMs);
    private List<(int Lane, double Top, double Height)> Lanes() => LayoutLanes(new[] { 0, 1 }, Bounds.Height);

    private void Sync()
    {
        if (Model is { } m)
        {
            int len = Math.Max(1, m.ViewLengthMs);
            _host.Peaks = m.HostPeaks; _host.MsPerColumn = m.HostMsPerColumn; _host.CueInMs = m.HostCueInMs; _host.CueOutMs = m.HostCueOutMs;
            _host.ViewStartMs = m.HostFileMs(m.ViewStartMs); _host.ViewLengthMs = len;
            _voice.Peaks = m.HasVoice ? m.VoicePeaks : null; _voice.PeakCount = m.VoiceColumns; _voice.PeaksVersion = m.VoiceVersion; _voice.MsPerColumn = m.VoiceMsPerColumn;
            _voice.ViewStartMs = m.ViewStartMs - (m.VoiceStartMs ?? 0); _voice.ViewLengthMs = len;
            _voice.CueInMs = m.VoiceTrimInMs; _voice.CueOutMs = m.IsRecordingLive ? 0 : m.VoiceTrimOutMs; _voice.DimOutsideCue = !m.IsRecordingLive && m.HasVoice;
            _voice.EmptyText = m.IsRecordingLive ? "la prise se dessine ici" : $"pas encore de voix : Espace écoute l'élément, M ouvre le micro, {Radio.Client.Presentation.Shortcuts.ShortcutCatalog.Display("Ctrl+I")} importe un WAV";
        }
        Redraw();
    }

    protected override void ArrangeWaves(Size size)
    {
        var lanes = LayoutLanes(new[] { 0, 1 }, size.Height);
        _host.Arrange(new Rect(GutterWidth, lanes[0].Top, Math.Max(1, size.Width - GutterWidth), lanes[0].Height));
        _voice.Arrange(new Rect(GutterWidth, lanes[1].Top, Math.Max(1, size.Width - GutterWidth), lanes[1].Height));
    }

    public override void Render(DrawingContext ctx)
    {
        ctx.FillRectangle(Res("Brush.Layer1", "#11141A"), new Rect(Bounds.Size));
        foreach (var (_, top, height) in Lanes()) ctx.FillRectangle(Res("Brush.Bg", "#0A0C0F"), new Rect(PlotLeft, top, PlotWidth, height));
    }

    protected override void RenderOverlay(DrawingContext ctx)
    {
        if (Model is not { } m) return;
        var lanes = Lanes();
        var (_, hostTop, hostH) = lanes[0];
        var (_, voiceTop, voiceH) = lanes[1];
        double w = Bounds.Width;

        using (ctx.PushClip(new Rect(PlotLeft, hostTop, PlotWidth, hostH)))
        {
            // apres le depart du suivant : la voix continue seule sur le suivant
            double xAir = XOf(m, m.HostAirMs);
            WaveRender.Tint(ctx, xAir, w, hostTop, hostH, Res("Brush.Bg", "#0A0C0F"), 0.45, PlotLeft, w);
            if (m.HostIntroEndMs is { } ie) Marker(ctx, XOf(m, m.HostAxisMs(ie)), hostTop, hostH, "fin d'intro", Res("Brush.Mode.Auto", "#22C7E8"), 1.5);
            Marker(ctx, xAir, hostTop, hostH, "départ du suivant", Res("Brush.Warning", "#FFB224"), 2);
            // courbe de baisse (gain de l'element sous la voix)
            if (m.DuckGain < 1 && m.HasVoice && !m.IsRecordingLive)
            {
                var duck = Res("Brush.Cue", "#4D9BFF");
                var geo = new StreamGeometry();
                using (var g = geo.Open())
                {
                    bool started = false;
                    for (double x = PlotLeft; x <= w; x += 2)
                    {
                        double gain = m.DuckAt(MsOf(m, x));
                        var pt = new Point(x, hostTop + 4 + (1 - gain) * (hostH - 8));
                        if (!started) { g.BeginFigure(pt, false); started = true; } else g.LineTo(pt);
                    }
                    if (started) g.EndFigure(false);
                }
                if (m.VoiceAudibleStartMs is { } a && m.VoiceAudibleEndMs is { } b)
                    WaveRender.Tint(ctx, XOf(m, a - m.DuckDownMs), XOf(m, b + m.DuckUpMs), hostTop, hostH, duck, 0.08, PlotLeft, w);
                ctx.DrawGeometry(null, new Pen(duck, 2), geo);
            }
        }
        Gutter(ctx, hostTop, hostH, m.HostLabel.ToUpperInvariant() is { Length: > 0 } hl ? hl : "ÉLÉMENT", m.DuckGain < 1 && m.HasVoice ? "baisse sous la voix" : "", false);

        using (ctx.PushClip(new Rect(PlotLeft, voiceTop, PlotWidth, voiceH)))
        {
            if (m.VoiceStartMs is { } vs && m.VoiceColumns > 0)
            {
                double xa = XOf(m, vs + m.VoiceTrimInMs), xb = XOf(m, vs + m.VoiceTrimOutMs);
                if (m.CanMoveVoice) Grip(ctx, xa, voiceTop, voiceH, m.IsVoiceSelected || _hover || _dragging, xb);
                Marker(ctx, xa, voiceTop, voiceH, "voix", Res("Brush.Cue", "#4D9BFF"), m.CanMoveVoice ? 2 : 1.5);
            }
        }
        string sub = m.IsRecordingLive ? "● REC" : m.CanMoveVoice ? "à glisser ⇔" : "";
        Gutter(ctx, voiceTop, voiceH, "VOIX", sub, m.IsRecordingLive);

        // tant qu'il n'y a pas de prise : ou la voix commencera
        if (!m.HasVoice && !m.IsRecordingLive)
        {
            double xc = XOf(m, m.CursorMs);
            if (xc >= PlotLeft && xc <= w)
            {
                var pen = new Pen(Res("Brush.Cue", "#4D9BFF"), 1.5) { DashStyle = DashStyle.Dash };
                ctx.DrawLine(pen, new Point(xc, hostTop), new Point(xc, voiceTop + voiceH));
                WaveRender.FlagLabel(ctx, this, xc, voiceTop + 4, "la voix commencera ici", Res("Brush.Cue", "#4D9BFF"), PlotLeft, w);
            }
        }

        WaveRender.DrawRuler(ctx, this, new Rect(PlotLeft, RulerTop, PlotWidth, WaveRender.RulerHeight), m.ViewStartMs, Math.Max(1, m.ViewLengthMs));
        var cap = WaveRender.Text("secondes", WaveRender.Ui(this, FontWeight.Medium), 10, Res("Brush.Text.Muted", "#808A99"));
        cap.MaxTextWidth = GutterWidth - 12;
        ctx.FillRectangle(Res("Brush.Layer2", "#171B22"), new Rect(0, RulerTop, GutterWidth, WaveRender.RulerHeight));
        ctx.DrawText(cap, new Point(8, RulerTop + 3));
        if (m.PlayheadMs is { } ph) { double px = XOf(m, ph); if (px >= PlotLeft && px <= w) WaveRender.Playhead(ctx, this, px, 0, RulerTop); }
    }

    private int? HitVoice(Point p)
    {
        if (Model is not { CanMoveVoice: true } m || m.VoiceStartMs is not { } vs || p.X < PlotLeft) return null;
        var (_, top, height) = Lanes()[1];
        if (p.Y < top || p.Y >= top + height) return null;
        int ms = MsOf(m, p.X), slack = (int)(8 / PlotWidth * m.ViewLengthMs);
        int bs = vs + m.VoiceTrimInMs, be = vs + m.VoiceTrimOutMs;
        return ms >= bs - slack && ms <= be ? bs : null;
    }

    protected override void OnPointerPressed(PointerPressedEventArgs e)
    {
        base.OnPointerPressed(e);
        var pt = e.GetCurrentPoint(this);
        if (!pt.Properties.IsLeftButtonPressed || HitVoice(pt.Position) is not { } blockStart || Model is not { } m) return;
        _dragging = true;
        _grabOffsetMs = MsOf(m, pt.Position.X) - blockStart;
        m.IsVoiceSelected = true;
        e.Pointer.Capture(this);
        e.Handled = true;
    }

    protected override void OnPointerMoved(PointerEventArgs e)
    {
        base.OnPointerMoved(e);
        var p = e.GetPosition(this);
        if (_dragging && Model is { } m) { MoveVoiceCommand?.Execute(MsOf(m, p.X) - _grabOffsetMs); return; }
        bool hover = HitVoice(p) is not null;
        if (hover != _hover) { _hover = hover; Redraw(); }
        Cursor = new Cursor(hover ? StandardCursorType.SizeWestEast : StandardCursorType.Arrow);
    }

    protected override void OnPointerReleased(PointerReleasedEventArgs e)
    {
        base.OnPointerReleased(e);
        if (!_dragging) return;
        _dragging = false;
        e.Pointer.Capture(null);
    }

    protected override void OnPointerExited(PointerEventArgs e)
    {
        base.OnPointerExited(e);
        if (_hover) { _hover = false; Redraw(); }
    }
}
