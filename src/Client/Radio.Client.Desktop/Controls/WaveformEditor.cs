using System.Windows.Input;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Media;
using Radio.Client.Presentation.ViewModels;
using Radio.Client.Presentation.Waveforms;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Onde editable de l'editeur de cue, pleine largeur : vue d'ensemble du fichier en haut (fenetre visible encadree, clic ou glisser = centrer),
/// deux rangees d'etiquettes de drapeaux (le nom de chaque marqueur est ecrit, jamais la couleur seule), l'onde zoomee avec grille et regle
/// (le controle <see cref="Waveform"/> du deck, etendu au zoom et a la regle : couche statique en cache), et une couche dynamique redessinee
/// a chaque tic (zones, rampe du fondu de sortie, drapeaux et poignees, tete de lecture et son temps, survol).
/// Le controle ne decide rien : chaque geste part en commande vers le ViewModel. Souris : clic = curseur, glisser sur l'onde = parcourir,
/// glisser un drapeau ou son etiquette = deplacer le marqueur, molette = defiler, Ctrl+molette = zoom autour du pointeur, bouton du milieu
/// ou droit = panoramique, bande du haut = vue d'ensemble.
/// </summary>
public sealed class WaveformEditor : Control
{
    public const double OverviewHeight = 30;
    public const double LabelHeight = 18;
    public const int LabelLanes = 2;
    private const double HitTolerance = WaveRender.GrabHalfWidth;
    private const double HandleWidth = 14, HandleHeight = 16;

    public static readonly StyledProperty<byte[]?> PeaksProperty = AvaloniaProperty.Register<WaveformEditor, byte[]?>(nameof(Peaks));
    public static readonly StyledProperty<int> MsPerColumnProperty = AvaloniaProperty.Register<WaveformEditor, int>(nameof(MsPerColumn), 20);
    public static readonly StyledProperty<int> DurationMsProperty = AvaloniaProperty.Register<WaveformEditor, int>(nameof(DurationMs));
    public static readonly StyledProperty<int> ViewStartMsProperty = AvaloniaProperty.Register<WaveformEditor, int>(nameof(ViewStartMs));
    public static readonly StyledProperty<int> ViewLengthMsProperty = AvaloniaProperty.Register<WaveformEditor, int>(nameof(ViewLengthMs));
    public static readonly StyledProperty<int> CueInMsProperty = AvaloniaProperty.Register<WaveformEditor, int>(nameof(CueInMs));
    public static readonly StyledProperty<int> CueOutMsProperty = AvaloniaProperty.Register<WaveformEditor, int>(nameof(CueOutMs));
    public static readonly StyledProperty<int?> IntroEndMsProperty = AvaloniaProperty.Register<WaveformEditor, int?>(nameof(IntroEndMs));
    public static readonly StyledProperty<int?> Intro2MsProperty = AvaloniaProperty.Register<WaveformEditor, int?>(nameof(Intro2Ms));
    public static readonly StyledProperty<int?> Intro3MsProperty = AvaloniaProperty.Register<WaveformEditor, int?>(nameof(Intro3Ms));
    public static readonly StyledProperty<int?> OutroStartMsProperty = AvaloniaProperty.Register<WaveformEditor, int?>(nameof(OutroStartMs));
    public static readonly StyledProperty<int?> SegueMsProperty = AvaloniaProperty.Register<WaveformEditor, int?>(nameof(SegueMs));
    public static readonly StyledProperty<int?> FadeOutMsProperty = AvaloniaProperty.Register<WaveformEditor, int?>(nameof(FadeOutMs));
    public static readonly StyledProperty<int?> HookInMsProperty = AvaloniaProperty.Register<WaveformEditor, int?>(nameof(HookInMs));
    public static readonly StyledProperty<int?> HookOutMsProperty = AvaloniaProperty.Register<WaveformEditor, int?>(nameof(HookOutMs));
    public static readonly StyledProperty<int?> LoopInMsProperty = AvaloniaProperty.Register<WaveformEditor, int?>(nameof(LoopInMs));
    public static readonly StyledProperty<int?> LoopOutMsProperty = AvaloniaProperty.Register<WaveformEditor, int?>(nameof(LoopOutMs));
    public static readonly StyledProperty<int?> AnchorMsProperty = AvaloniaProperty.Register<WaveformEditor, int?>(nameof(AnchorMs));
    public static readonly StyledProperty<int> PlayheadMsProperty = AvaloniaProperty.Register<WaveformEditor, int>(nameof(PlayheadMs));
    public static readonly StyledProperty<CueMarker> SelectedMarkerProperty = AvaloniaProperty.Register<WaveformEditor, CueMarker>(nameof(SelectedMarker));
    public static readonly StyledProperty<bool> NormalizeProperty = AvaloniaProperty.Register<WaveformEditor, bool>(nameof(Normalize), true);
    public static readonly StyledProperty<ICommand?> MarkerMovedCommandProperty = AvaloniaProperty.Register<WaveformEditor, ICommand?>(nameof(MarkerMovedCommand));
    public static readonly StyledProperty<ICommand?> DragEndedCommandProperty = AvaloniaProperty.Register<WaveformEditor, ICommand?>(nameof(DragEndedCommand));
    public static readonly StyledProperty<ICommand?> SeekCommandProperty = AvaloniaProperty.Register<WaveformEditor, ICommand?>(nameof(SeekCommand));
    public static readonly StyledProperty<ICommand?> ScrubCommandProperty = AvaloniaProperty.Register<WaveformEditor, ICommand?>(nameof(ScrubCommand));
    public static readonly StyledProperty<ICommand?> SelectMarkerCommandProperty = AvaloniaProperty.Register<WaveformEditor, ICommand?>(nameof(SelectMarkerCommand));
    public static readonly StyledProperty<ICommand?> ZoomCommandProperty = AvaloniaProperty.Register<WaveformEditor, ICommand?>(nameof(ZoomCommand));
    public static readonly StyledProperty<ICommand?> ScrollCommandProperty = AvaloniaProperty.Register<WaveformEditor, ICommand?>(nameof(ScrollCommand));
    public static readonly StyledProperty<ICommand?> CenterViewCommandProperty = AvaloniaProperty.Register<WaveformEditor, ICommand?>(nameof(CenterViewCommand));

    private readonly Waveform _wave = new()
    {
        Tone = "Editor",
        ShowPlayhead = false,
        ShowMarkerLabels = false,
        ShowRuler = true,
        ShowGrid = true,
        DimOutsideCue = true,
        IsHitTestVisible = false,
        EmptyText = "forme d'onde non disponible : élément non analysé"
    };
    private readonly Overlay _overlay;
    private StreamGeometry? _overviewGeo;
    private (byte[]? Peaks, int Columns, bool Normalize, double Width) _overviewKey;

    // etat de la souris
    private CueMarker? _dragging, _hoverMarker;
    private bool _scrubbing, _scrubMoved, _overviewDrag, _panning;
    private Point _pressPoint;
    private double _panLastX;
    private Point? _hover;
    private readonly List<(CueMarker Marker, Rect Rect)> _labelRects = new();

    static WaveformEditor()
    {
        foreach (var p in new AvaloniaProperty[] { PeaksProperty, MsPerColumnProperty, DurationMsProperty, ViewStartMsProperty, ViewLengthMsProperty, CueInMsProperty, CueOutMsProperty, NormalizeProperty })
            p.Changed.AddClassHandler<WaveformEditor>((e, _) => e.SyncWave());
        foreach (var p in new AvaloniaProperty[] { IntroEndMsProperty, Intro2MsProperty, Intro3MsProperty, OutroStartMsProperty, SegueMsProperty, FadeOutMsProperty, HookInMsProperty, HookOutMsProperty,
                     LoopInMsProperty, LoopOutMsProperty, AnchorMsProperty, PlayheadMsProperty, SelectedMarkerProperty, CueInMsProperty, CueOutMsProperty, ViewStartMsProperty, ViewLengthMsProperty })
            p.Changed.AddClassHandler<WaveformEditor>((e, _) => { e._overlay.InvalidateVisual(); e.InvalidateVisual(); });
        ClipToBoundsProperty.OverrideDefaultValue<WaveformEditor>(true);
        FocusableProperty.OverrideDefaultValue<WaveformEditor>(true);
    }

    public WaveformEditor()
    {
        _overlay = new Overlay(this);
        VisualChildren.Add(_wave);
        VisualChildren.Add(_overlay);
        LogicalChildren.Add(_wave);
        LogicalChildren.Add(_overlay);
        Cursor = new Cursor(StandardCursorType.Cross);
    }

    public byte[]? Peaks { get => GetValue(PeaksProperty); set => SetValue(PeaksProperty, value); }
    public int MsPerColumn { get => GetValue(MsPerColumnProperty); set => SetValue(MsPerColumnProperty, value); }
    public int DurationMs { get => GetValue(DurationMsProperty); set => SetValue(DurationMsProperty, value); }
    public int ViewStartMs { get => GetValue(ViewStartMsProperty); set => SetValue(ViewStartMsProperty, value); }
    public int ViewLengthMs { get => GetValue(ViewLengthMsProperty); set => SetValue(ViewLengthMsProperty, value); }
    public int CueInMs { get => GetValue(CueInMsProperty); set => SetValue(CueInMsProperty, value); }
    public int CueOutMs { get => GetValue(CueOutMsProperty); set => SetValue(CueOutMsProperty, value); }
    public int? IntroEndMs { get => GetValue(IntroEndMsProperty); set => SetValue(IntroEndMsProperty, value); }
    public int? Intro2Ms { get => GetValue(Intro2MsProperty); set => SetValue(Intro2MsProperty, value); }
    public int? Intro3Ms { get => GetValue(Intro3MsProperty); set => SetValue(Intro3MsProperty, value); }
    public int? OutroStartMs { get => GetValue(OutroStartMsProperty); set => SetValue(OutroStartMsProperty, value); }
    public int? SegueMs { get => GetValue(SegueMsProperty); set => SetValue(SegueMsProperty, value); }
    public int? FadeOutMs { get => GetValue(FadeOutMsProperty); set => SetValue(FadeOutMsProperty, value); }
    public int? HookInMs { get => GetValue(HookInMsProperty); set => SetValue(HookInMsProperty, value); }
    public int? HookOutMs { get => GetValue(HookOutMsProperty); set => SetValue(HookOutMsProperty, value); }
    public int? LoopInMs { get => GetValue(LoopInMsProperty); set => SetValue(LoopInMsProperty, value); }
    public int? LoopOutMs { get => GetValue(LoopOutMsProperty); set => SetValue(LoopOutMsProperty, value); }
    public int? AnchorMs { get => GetValue(AnchorMsProperty); set => SetValue(AnchorMsProperty, value); }
    public int PlayheadMs { get => GetValue(PlayheadMsProperty); set => SetValue(PlayheadMsProperty, value); }
    public CueMarker SelectedMarker { get => GetValue(SelectedMarkerProperty); set => SetValue(SelectedMarkerProperty, value); }
    public bool Normalize { get => GetValue(NormalizeProperty); set => SetValue(NormalizeProperty, value); }
    public ICommand? MarkerMovedCommand { get => GetValue(MarkerMovedCommandProperty); set => SetValue(MarkerMovedCommandProperty, value); }
    public ICommand? DragEndedCommand { get => GetValue(DragEndedCommandProperty); set => SetValue(DragEndedCommandProperty, value); }
    public ICommand? SeekCommand { get => GetValue(SeekCommandProperty); set => SetValue(SeekCommandProperty, value); }
    public ICommand? ScrubCommand { get => GetValue(ScrubCommandProperty); set => SetValue(ScrubCommandProperty, value); }
    public ICommand? SelectMarkerCommand { get => GetValue(SelectMarkerCommandProperty); set => SetValue(SelectMarkerCommandProperty, value); }
    public ICommand? ZoomCommand { get => GetValue(ZoomCommandProperty); set => SetValue(ZoomCommandProperty, value); }
    public ICommand? ScrollCommand { get => GetValue(ScrollCommandProperty); set => SetValue(ScrollCommandProperty, value); }
    public ICommand? CenterViewCommand { get => GetValue(CenterViewCommandProperty); set => SetValue(CenterViewCommandProperty, value); }

    /// <summary>La couche statique (onde, grille, regle) : le controle d'onde du poste.</summary>
    internal Waveform Wave => _wave;
    /// <summary>Marqueur sous le pointeur (sa prise est allumee) ; null hors de toute prise. Pour les tests.</summary>
    internal CueMarker? HoverMarker => _hoverMarker;

    private void SyncWave()
    {
        _wave.Peaks = Peaks;
        _wave.MsPerColumn = MsPerColumn;
        _wave.ViewStartMs = ViewStartMs;
        _wave.ViewLengthMs = EffectiveViewLength;
        _wave.CueInMs = CueInMs;
        _wave.CueOutMs = CueOutMs;
        _wave.Normalize = Normalize;
        _overviewGeo = null;
        InvalidateVisual();
        _overlay.InvalidateVisual();
    }

    // ------------------------------------------------------------------ geometrie

    private int EffectiveViewLength => ViewLengthMs > 0 ? ViewLengthMs : Math.Max(1000, DurationMs);
    private double W => Bounds.Width;
    private double WaveTop => OverviewHeight + LabelHeight * LabelLanes;
    private double RulerTop => Math.Max(WaveTop + 10, Bounds.Height - WaveRender.RulerHeight);
    private double XOf(int ms) => (ms - ViewStartMs) / (double)EffectiveViewLength * W;
    private int MsOf(double x) => ViewStartMs + (int)Math.Round(x / Math.Max(1, W) * EffectiveViewLength);
    private double OverviewXOf(int ms) => DurationMs > 0 ? ms / (double)DurationMs * W : 0;
    private int OverviewMsOf(double x) => (int)Math.Round(Math.Clamp(x / Math.Max(1, W), 0, 1) * DurationMs);
    private IBrush Res(string key, string fallback) => WaveRender.Res(this, key, fallback);

    protected override Size MeasureOverride(Size availableSize)
    {
        _wave.Measure(availableSize);
        _overlay.Measure(availableSize);
        return new Size(double.IsInfinity(availableSize.Width) ? 400 : availableSize.Width, double.IsInfinity(availableSize.Height) ? 260 : availableSize.Height);
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        _wave.Arrange(new Rect(0, WaveTop, finalSize.Width, Math.Max(10, finalSize.Height - WaveTop)));
        _overlay.Arrange(new Rect(finalSize));
        return finalSize;
    }

    /// <summary>Drapeaux : le vocabulaire du glossaire (debut, intro, outro, enchainement, fin, extrait, boucle, ancre).</summary>
    private IEnumerable<(CueMarker Marker, int Ms, string Label, IBrush Brush)> Markers()
    {
        yield return (CueMarker.CueIn, CueInMs, "début", Res("Brush.Ready", "#34D27B"));
        if (IntroEndMs is { } i) yield return (CueMarker.IntroEnd, i, "intro", Res("Brush.Mode.Auto", "#22C7E8"));
        if (Intro2Ms is { } i2) yield return (CueMarker.Intro2, i2, "intro 2", Res("Brush.Mode.Auto", "#22C7E8"));
        if (Intro3Ms is { } i3) yield return (CueMarker.Intro3, i3, "intro 3", Res("Brush.Mode.Auto", "#22C7E8"));
        if (HookInMs is { } hi) yield return (CueMarker.HookIn, hi, "extrait", Res("Brush.Type.Ad", "#F06A9B"));
        if (HookOutMs is { } ho) yield return (CueMarker.HookOut, ho, "fin d'extrait", Res("Brush.Type.Ad", "#F06A9B"));
        if (LoopInMs is { } li) yield return (CueMarker.LoopIn, li, "boucle", Res("Brush.Type.Bed", "#8E9AAF"));
        if (LoopOutMs is { } lo) yield return (CueMarker.LoopOut, lo, "fin de boucle", Res("Brush.Type.Bed", "#8E9AAF"));
        if (OutroStartMs is { } o) yield return (CueMarker.OutroStart, o, "outro", Res("Brush.Mode.Assist", "#A98BFF"));
        if (SegueMs is { } s) yield return (CueMarker.Segue, s, "enchaînement", Res("Brush.Warning", "#FFB224"));
        if (AnchorMs is { } an) yield return (CueMarker.Anchor, an, "ancre", Res("Brush.Focus", "#9CC2FF"));
        yield return (CueMarker.CueOut, CueOutMs, "fin", Res("Brush.OnAir", "#FF4A4A"));
    }

    // ------------------------------------------------------------------ couche de fond : fond et vue d'ensemble

    public override void Render(DrawingContext ctx)
    {
        double w = W, h = Bounds.Height;
        if (w < 2 || h < 2) return;
        ctx.FillRectangle(Res("Brush.Bg", "#0A0C0F"), new Rect(0, 0, w, h));
        // vue d'ensemble : tout le fichier, fenetre visible encadree, marqueurs en traits
        ctx.FillRectangle(Res("Brush.Layer2", "#171B22"), new Rect(0, 0, w, OverviewHeight));
        if (Peaks is { Length: > 0 } peaks && MsPerColumn > 0)
        {
            double scaling = TopLevel.GetTopLevel(this)?.RenderScaling ?? 1.0;
            int columns = Math.Max(1, (int)Math.Ceiling(w * scaling));
            if (_overviewGeo is null || _overviewKey != (peaks, columns, Normalize, w))
            {
                _overviewKey = (peaks, columns, Normalize, w);
                var s = WaveformSampler.Sample(peaks, MsPerColumn, 0, Math.Max(1, (double)peaks.Length * MsPerColumn), columns, WaveformSampler.DisplayScale(WaveformSampler.FilePeak(peaks), Normalize));
                _overviewGeo = Waveform.Mirrored(s.Envelope, w / columns, OverviewHeight / 2, OverviewHeight / 2 - 3);
            }
            using (ctx.PushOpacity(0.6)) ctx.DrawGeometry(Res("Brush.Wave.Idle", "#5D6878"), null, _overviewGeo);
        }
        double x0 = Math.Clamp(OverviewXOf(ViewStartMs), 0, w), x1 = Math.Clamp(OverviewXOf(ViewStartMs + EffectiveViewLength), 0, w);
        if (x1 - x0 < w - 1)
        {
            ctx.FillRectangle(WaveRender.Alpha(Res("Brush.Cue", "#4D9BFF"), 0.16), new Rect(x0, 0, Math.Max(2, x1 - x0), OverviewHeight));
            ctx.DrawRectangle(null, new Pen(Res("Brush.Text.Secondary", "#A7B0BE"), 1), new Rect(Math.Round(x0) + 0.5, 0.5, Math.Max(2, Math.Round(x1 - x0)), OverviewHeight - 1));
        }
        foreach (var (_, ms, _, brush) in Markers()) WaveRender.VLine(ctx, OverviewXOf(ms), 3, OverviewHeight - 3, brush);
        ctx.FillRectangle(Res("Brush.Hairline", "#20252E"), new Rect(0, OverviewHeight - 1, w, 1));
        // bande des etiquettes
        ctx.FillRectangle(Res("Brush.Layer1", "#11141A"), new Rect(0, OverviewHeight, w, LabelHeight * LabelLanes));
    }

    // ------------------------------------------------------------------ couche dynamique

    private void RenderOverlay(DrawingContext ctx)
    {
        double w = W, top = WaveTop, rulerTop = RulerTop, wh = rulerTop - top;
        if (w < 2 || wh < 2) return;

        // zones : la couleur situe, le drapeau nomme
        void Zone(int? from, int? to, string key, string fb, double opacity, double t, double hgt)
        { if (from is { } a && to is { } b) WaveRender.Tint(ctx, XOf(a), XOf(b), t, hgt, Res(key, fb), opacity, 0, w); }
        Zone(CueInMs, IntroEndMs, "Brush.Mode.Auto", "#22C7E8", 0.10, top, wh);
        Zone(OutroStartMs, SegueMs ?? CueOutMs, "Brush.Mode.Assist", "#A98BFF", 0.09, top, wh);
        Zone(SegueMs, CueOutMs, "Brush.Warning", "#FFB224", 0.11, top, wh);
        Zone(HookInMs, HookOutMs, "Brush.Type.Ad", "#F06A9B", 0.18, top + wh * 0.62, wh * 0.38);
        Zone(LoopInMs, LoopOutMs, "Brush.Type.Bed", "#8E9AAF", 0.18, top, wh * 0.38);
        if (FadeOutMs is { } fade && fade > 0)
        {
            int segue = SegueMs ?? CueOutMs;
            double fx0 = XOf(segue), fx1 = XOf(segue + fade);
            if (fx1 > fx0 && fx1 >= 0 && fx0 <= w)
            {
                var pen = new Pen(WaveRender.Alpha(Res("Brush.Text.Primary", "#EDF0F5"), 0.7), 1.5);
                double mid = top + wh / 2;
                ctx.DrawLine(pen, new Point(fx0, top + 2), new Point(fx1, mid));
                ctx.DrawLine(pen, new Point(fx0, top + wh - 2), new Point(fx1, mid));
            }
        }

        // drapeaux : trait, poignee, etiquette dans la premiere rangee libre
        _labelRects.Clear();
        var laneRight = new double[LabelLanes];
        Array.Fill(laneRight, double.NegativeInfinity);
        foreach (var (marker, ms, label, brush) in Markers().OrderBy(m => m.Ms))
        {
            double x = Math.Round(XOf(ms)) + 0.5;
            if (x < -HitTolerance || x > w + HitTolerance) continue;
            bool selected = marker == SelectedMarker;
            bool active = marker == _hoverMarker || marker == _dragging;
            if (active) WaveRender.GrabBand(ctx, x, top, rulerTop, brush);
            WaveRender.VLine(ctx, x, OverviewHeight, rulerTop, brush, selected ? 3 : active ? 2.5 : 1);
            var ft = WaveRender.Text(label, WaveRender.Ui(this, selected || active ? FontWeight.Bold : FontWeight.SemiBold), 10.5, Res("Brush.Text.Inverse", "#0A0C0F"));
            double lw = ft.Width + 10, lx = x + 2;
            if (lx + lw > w) lx = x - lw - 2;
            int lane = 0;
            while (lane < LabelLanes - 1 && lx < laneRight[lane] + 4) lane++;
            if (lx < laneRight[lane] + 4) { int best = 0; for (int i = 1; i < LabelLanes; i++) if (laneRight[i] < laneRight[best]) best = i; lane = best; }
            laneRight[lane] = lx + lw;
            var rect = new Rect(lx, OverviewHeight + lane * LabelHeight + 1, lw, LabelHeight - 2);
            _labelRects.Add((marker, rect));
            if (selected) ctx.DrawRectangle(brush, null, new RoundedRect(rect, 3));
            else ctx.DrawRectangle(WaveRender.Alpha(Res("Brush.Layer3", "#1E232B"), 0.95), active ? new Pen(brush, 1) : null, new RoundedRect(rect, 3));
            var text = selected ? ft : WaveRender.Text(label, WaveRender.Ui(this, active ? FontWeight.Bold : FontWeight.SemiBold), 10.5, brush);
            ctx.DrawText(text, new Point(lx + 5, rect.Y + (rect.Height - text.Height) / 2));
            // languette a saisir, rayee comme une prise
            var grip = new Rect(x - HandleWidth / 2, rulerTop - HandleHeight, HandleWidth, HandleHeight);
            ctx.DrawRectangle(brush, null, new RoundedRect(grip, new CornerRadius(3, 3, 0, 0)));
            var ridge = WaveRender.Alpha(Res("Brush.Text.Inverse", "#0A0C0F"), 0.55);
            for (int r = -1; r <= 1; r += 2) ctx.FillRectangle(ridge, new Rect(Math.Round(x) + r * 2 - 0.5, grip.Y + 4, 1, HandleHeight - 7));
            if (active) WaveRender.TimeBadge(ctx, this, x, top + 4, CueTime.Format(ms), brush, w);
        }

        // tete de lecture : toujours au-dessus, temps sous le triangle
        double px = XOf(PlayheadMs);
        if (px >= 0 && px <= w)
        {
            WaveRender.Playhead(ctx, this, px, top, rulerTop);
            WaveRender.TimeBadge(ctx, this, px, top + 12, CueTime.Format(PlayheadMs), Res("Brush.Playhead", "#FFFFFF"), w);
        }
        WaveRender.VLine(ctx, OverviewXOf(PlayheadMs), 0, OverviewHeight, Res("Brush.Playhead", "#FFFFFF"), 2);

        // survol : l'instant sous le pointeur
        if (_hover is { } hp && _hoverMarker is null && _dragging is null && !_overviewDrag && hp.Y >= top && hp.Y < Bounds.Height)
        {
            var dash = new Pen(WaveRender.Alpha(Res("Brush.Text.Secondary", "#A7B0BE"), 0.6), 1) { DashStyle = DashStyle.Dot };
            double hx = Math.Round(hp.X) + 0.5;
            ctx.DrawLine(dash, new Point(hx, top), new Point(hx, rulerTop));
            var ft = WaveRender.Text(CueTime.Format(MsOf(hp.X)), WaveRender.Mono(this, FontWeight.SemiBold), 11, Res("Brush.Text.Primary", "#EDF0F5"));
            double bx = hx + 4 + ft.Width + 8 > w ? hx - ft.Width - 12 : hx + 4;
            ctx.DrawRectangle(Res("Brush.Layer4", "#272D37"), null, new RoundedRect(new Rect(bx, rulerTop + 2, ft.Width + 8, WaveRender.RulerHeight - 4), 3));
            ctx.DrawText(ft, new Point(bx + 4, rulerTop + 4));
        }

        if (IsFocused) ctx.DrawRectangle(null, new Pen(Res("Brush.Focus", "#9CC2FF"), 2), new Rect(1, 1, w - 2, Bounds.Height - 2));
    }

    // ------------------------------------------------------------------ souris

    private CueMarker? HitMarker(Point p)
    {
        if (p.Y < OverviewHeight) return null;
        foreach (var (marker, rect) in _labelRects) if (rect.Contains(p)) return marker;
        // Le plus proche dans la prise ; a egalite (marqueurs confondus, ou pointeur a mi-chemin), le marqueur deja choisi reste sous la main.
        CueMarker? best = null;
        double bestDist = HitTolerance;
        foreach (var (marker, ms, _, _) in Markers())
        {
            double d = Math.Abs(XOf(ms) - p.X);
            if (d < bestDist || (d == bestDist && best != SelectedMarker)) { bestDist = d; best = marker; }
        }
        return best;
    }

    protected override void OnPointerPressed(PointerPressedEventArgs e)
    {
        base.OnPointerPressed(e);
        Focus();
        var pt = e.GetCurrentPoint(this);
        var p = pt.Position;
        if (pt.Properties.IsMiddleButtonPressed || pt.Properties.IsRightButtonPressed)
        {
            _panning = true;
            _panLastX = p.X;
            e.Pointer.Capture(this);
            e.Handled = true;
            return;
        }
        if (!pt.Properties.IsLeftButtonPressed) return;
        _pressPoint = p;
        if (p.Y < OverviewHeight)
        {
            _overviewDrag = true;
            CenterViewCommand?.Execute(OverviewMsOf(p.X));
        }
        else if (HitMarker(p) is { } m)
        {
            _dragging = m;
            SelectMarkerCommand?.Execute(m);
            Cursor = new Cursor(StandardCursorType.SizeWestEast);
        }
        else
        {
            _scrubbing = true;
            _scrubMoved = false;
            SeekCommand?.Execute(MsOf(p.X));
        }
        e.Pointer.Capture(this);
        _overlay.InvalidateVisual();
        e.Handled = true;
    }

    protected override void OnPointerMoved(PointerEventArgs e)
    {
        base.OnPointerMoved(e);
        var p = e.GetPosition(this);
        if (_overviewDrag) { CenterViewCommand?.Execute(OverviewMsOf(p.X)); return; }
        if (_dragging is { } m) { MarkerMovedCommand?.Execute(new MarkerMove(m, MsOf(p.X), Continuing: true)); return; }
        if (_scrubbing)
        {
            if (Math.Abs(p.X - _pressPoint.X) > 2) _scrubMoved = true;
            if (_scrubMoved) ScrubCommand?.Execute(MsOf(p.X));
            return;
        }
        if (_panning)
        {
            double dx = p.X - _panLastX;
            _panLastX = p.X;
            ScrollCommand?.Execute((int)Math.Round(-dx / Math.Max(1, W) * EffectiveViewLength));
            return;
        }
        _hover = p;
        _hoverMarker = HitMarker(p);
        Cursor = new Cursor(_hoverMarker is not null || p.Y < OverviewHeight ? StandardCursorType.SizeWestEast : StandardCursorType.Cross);
        _overlay.InvalidateVisual();
    }

    protected override void OnPointerReleased(PointerReleasedEventArgs e)
    {
        base.OnPointerReleased(e);
        var p = e.GetPosition(this);
        if (_dragging is not null) { _dragging = null; DragEndedCommand?.Execute(null); Cursor = new Cursor(StandardCursorType.Cross); }
        else if (_scrubbing) { _scrubbing = false; if (_scrubMoved) SeekCommand?.Execute(MsOf(p.X)); }
        _overviewDrag = false;
        _panning = false;
        e.Pointer.Capture(null);
        _overlay.InvalidateVisual();
    }

    protected override void OnPointerExited(PointerEventArgs e)
    {
        base.OnPointerExited(e);
        _hover = null;
        _hoverMarker = null;
        _overlay.InvalidateVisual();
    }

    protected override void OnPointerWheelChanged(PointerWheelEventArgs e)
    {
        base.OnPointerWheelChanged(e);
        var p = e.GetPosition(this);
        if (e.KeyModifiers.HasFlag(KeyModifiers.Control) || e.KeyModifiers.HasFlag(KeyModifiers.Meta))
            ZoomCommand?.Execute(new ZoomRequest(e.Delta.Y > 0 ? 1.5 : 1 / 1.5, p.Y < OverviewHeight ? OverviewMsOf(p.X) : MsOf(p.X)));
        else
            ScrollCommand?.Execute((int)(-(e.Delta.Y != 0 ? e.Delta.Y : e.Delta.X) * EffectiveViewLength * 0.1));
        e.Handled = true;
    }

    protected override void OnGotFocus(GotFocusEventArgs e) { base.OnGotFocus(e); _overlay.InvalidateVisual(); }
    protected override void OnLostFocus(Avalonia.Interactivity.RoutedEventArgs e) { base.OnLostFocus(e); _overlay.InvalidateVisual(); }

    /// <summary>Couche dynamique (au-dessus de l'onde) : dessinee par l'editeur, transparente aux clics.</summary>
    private sealed class Overlay : Control
    {
        private readonly WaveformEditor _owner;
        public Overlay(WaveformEditor owner) { _owner = owner; IsHitTestVisible = false; ClipToBounds = true; }
        public override void Render(DrawingContext context) => _owner.RenderOverlay(context);
    }
}
