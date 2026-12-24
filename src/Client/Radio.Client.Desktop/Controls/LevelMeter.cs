using System.Diagnostics;
using System.Globalization;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Vumetre stereo (crete + RMS + maintien de crete), vertical ou horizontal, en dBFS. Deviation IEC 60268-18 (le haut de l'echelle est
/// aere, le bas compresse) ; zones vert / ambre / rouge a −9 et −3 dBFS ; RMS en plein, ecart crete-RMS en voile, maintien 1,5 s puis
/// chute de 20 dB/s. Quelques rectangles par image, aucun controle enfant, aucune animation propre : il suit les valeurs posees par le
/// ViewModel (25 Hz). L'echelle facultative (<see cref="ShowScale"/>) ecrit les dB en chiffres mono.
/// </summary>
public sealed class LevelMeter : Control
{
    public const double FloorDb = -60;
    public const double WarnDb = -9;
    public const double HotDb = -3;
    private static readonly TimeSpan HoldTime = TimeSpan.FromSeconds(1.5);
    private const double FallDbPerSecond = 20;

    public static readonly StyledProperty<double> PeakLeftDbProperty = AvaloniaProperty.Register<LevelMeter, double>(nameof(PeakLeftDb), FloorDb);
    public static readonly StyledProperty<double> PeakRightDbProperty = AvaloniaProperty.Register<LevelMeter, double>(nameof(PeakRightDb), FloorDb);
    public static readonly StyledProperty<double> RmsLeftDbProperty = AvaloniaProperty.Register<LevelMeter, double>(nameof(RmsLeftDb), FloorDb);
    public static readonly StyledProperty<double> RmsRightDbProperty = AvaloniaProperty.Register<LevelMeter, double>(nameof(RmsRightDb), FloorDb);
    public static readonly StyledProperty<Orientation> OrientationProperty = AvaloniaProperty.Register<LevelMeter, Orientation>(nameof(Orientation), Orientation.Vertical);
    public static readonly StyledProperty<bool> ShowScaleProperty = AvaloniaProperty.Register<LevelMeter, bool>(nameof(ShowScale));

    private readonly Hold _holdL = new(), _holdR = new();

    static LevelMeter()
    {
        AffectsRender<LevelMeter>(PeakLeftDbProperty, PeakRightDbProperty, RmsLeftDbProperty, RmsRightDbProperty, OrientationProperty, ShowScaleProperty);
    }

    public double PeakLeftDb { get => GetValue(PeakLeftDbProperty); set => SetValue(PeakLeftDbProperty, value); }
    public double PeakRightDb { get => GetValue(PeakRightDbProperty); set => SetValue(PeakRightDbProperty, value); }
    public double RmsLeftDb { get => GetValue(RmsLeftDbProperty); set => SetValue(RmsLeftDbProperty, value); }
    public double RmsRightDb { get => GetValue(RmsRightDbProperty); set => SetValue(RmsRightDbProperty, value); }
    public Orientation Orientation { get => GetValue(OrientationProperty); set => SetValue(OrientationProperty, value); }
    public bool ShowScale { get => GetValue(ShowScaleProperty); set => SetValue(ShowScaleProperty, value); }

    /// <summary>Deviation 0..1 d'un niveau en dBFS (IEC 60268-18, par segments).</summary>
    public static double Deflection(double db)
    {
        if (!double.IsFinite(db) || db <= FloorDb) return 0;
        double pct = db switch
        {
            < -50 => (db + 60) * 0.75,
            < -40 => (db + 50) * 0.75 + 7.5,
            < -30 => (db + 40) * 1.5 + 15,
            < -20 => (db + 30) * 2 + 30,
            < 0 => (db + 20) * 2.5 + 50,
            _ => 100,
        };
        return Math.Clamp(pct / 100.0, 0, 1);
    }

    private sealed class Hold
    {
        private double _peak = FloorDb;
        private long _at;

        /// <summary>Valeur maintenue : la crete gardee 1,5 s, puis qui chute de 20 dB/s, jamais sous la crete courante.</summary>
        public double Update(double peak)
        {
            long now = Stopwatch.GetTimestamp();
            double current = Current(now);
            if (peak >= current) { _peak = peak; _at = now; return peak; }
            return Math.Max(peak, current);
        }

        private double Current(long now)
        {
            var since = Stopwatch.GetElapsedTime(_at, now);
            return since <= HoldTime ? _peak : _peak - (since - HoldTime).TotalSeconds * FallDbPerSecond;
        }
    }

    private IBrush Brush(string key, Color fallback)
        => this.TryFindResource(key, out var r) && r is IBrush b ? b : new SolidColorBrush(fallback);

    public override void Render(DrawingContext ctx)
    {
        var bounds = new Rect(Bounds.Size);
        if (bounds.Width <= 0 || bounds.Height <= 0) return;
        var track = Brush("Brush.Meter.Track", Color.Parse("#161A21"));
        var low = Brush("Brush.Meter.Low", Colors.LimeGreen);
        var mid = Brush("Brush.Meter.Mid", Colors.Orange);
        var high = Brush("Brush.Meter.High", Colors.Red);
        var hold = Brush("Brush.Meter.Hold", Colors.White);
        bool vertical = Orientation == Orientation.Vertical;

        double scaleSpace = ShowScale ? (vertical ? 22 : 14) : 0;
        double gap = 2;
        double length = vertical ? bounds.Height : bounds.Width;
        double thickness = ((vertical ? bounds.Width : bounds.Height) - scaleSpace - gap) / 2;
        if (thickness <= 0) return;

        void Bar(int index, double peakDb, double rmsDb, Hold holdState)
        {
            double offset = index * (thickness + gap);
            Rect Seg(double from, double to)
                => vertical ? new Rect(offset, length * (1 - to), thickness, length * (to - from)) : new Rect(length * from, offset, length * (to - from), thickness);
            ctx.FillRectangle(track, Seg(0, 1), 2);
            double warn = Deflection(WarnDb), hot = Deflection(HotDb);
            void Fill(double level, double opacity)
            {
                if (level <= 0) return;
                using (ctx.PushOpacity(opacity))
                {
                    ctx.FillRectangle(low, Seg(0, Math.Min(level, warn)));
                    if (level > warn) ctx.FillRectangle(mid, Seg(warn, Math.Min(level, hot)));
                    if (level > hot) ctx.FillRectangle(high, Seg(hot, level));
                }
            }
            double peak = Deflection(peakDb), rms = Deflection(rmsDb);
            Fill(peak, 0.38);
            Fill(Math.Min(rms, peak), 1.0);
            double h = Deflection(holdState.Update(peakDb));
            if (h > 0.004)
            {
                var r = vertical ? new Rect(offset, Math.Max(0, length * (1 - h) - 1), thickness, 2) : new Rect(Math.Min(length - 2, length * h - 1), offset, 2, thickness);
                ctx.FillRectangle(h >= hot ? high : hold, r);
            }
        }

        Bar(0, PeakLeftDb, RmsLeftDb, _holdL);
        Bar(1, PeakRightDb, RmsRightDb, _holdR);

        if (ShowScale)
        {
            var muted = Brush("Brush.Text.Muted", Colors.Gray);
            var face = this.TryFindResource("Font.Mono", out var f) && f is FontFamily ff ? new Typeface(ff) : Typeface.Default;
            foreach (int db in length > 220 ? new[] { 0, -3, -6, -9, -12, -18, -24, -36, -48 } : new[] { 0, -6, -12, -24, -48 })
            {
                double d = Deflection(db);
                var text = new FormattedText(db == 0 ? "0" : db.ToString(CultureInfo.InvariantCulture).Replace("-", "−"), CultureInfo.InvariantCulture, FlowDirection.LeftToRight, face, 9, muted);
                double barsEnd = 2 * thickness + gap;
                if (vertical) ctx.DrawText(text, new Point(barsEnd + 3, Math.Clamp(length * (1 - d) - text.Height / 2, 0, length - text.Height)));
                else ctx.DrawText(text, new Point(Math.Clamp(length * d - text.Width / 2, 0, length - text.Width), barsEnd + 1));
            }
        }
    }
}
