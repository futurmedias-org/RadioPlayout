using System.Globalization;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using Radio.Client.Presentation.Waveforms;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Forme d'onde, moteur unique du poste (decks, editeurs de cue, de mix et voice track) : les pics du media (octets 0..255, un par
/// <see cref="MsPerColumn"/> ms, ceux de la base / du magasin de cues) echantillonnes par <see cref="WaveformSampler"/> (memes mathematiques
/// que l'ancien client Windows : maximum par colonne de pixel, Catmull-Rom au zoom, corps lisse, normalisation au pic du fichier).
/// <list type="bullet">
/// <item>Deck (lot 1) : vue du debut a la fin (<see cref="CueInMs"/>, <see cref="CueOutMs"/>), part jouee eteinte, marqueurs fin d'intro,
/// outro et enchainement, tete de lecture, couleur du deck (<see cref="Tone"/>).</item>
/// <item>Editeurs (lot 2) : fenetre zoomee et defilable (<see cref="ViewStartMs"/>, <see cref="ViewLengthMs"/>), grille legere et regle
/// graduee (<see cref="ShowGrid"/>, <see cref="ShowRuler"/>), hors cue eteint (<see cref="DimOutsideCue"/>), vue normalisee ou 1:1
/// (<see cref="Normalize"/>), onde construite en direct (<see cref="PeakCount"/>, <see cref="PeaksVersion"/> : la prise du voice track),
/// rien avant un instant (<see cref="VisibleFromMs"/> : le suivant du mix ne commence qu'a l'enchainement).</item>
/// </list>
/// Geometrie mise en cache (reconstruite au changement de pics, de vue ou de taille) ; la tete de lecture ne coute qu'un decoupage.
/// </summary>
public sealed class Waveform : Control
{
    public static readonly StyledProperty<byte[]?> PeaksProperty = AvaloniaProperty.Register<Waveform, byte[]?>(nameof(Peaks));
    public static readonly StyledProperty<int> MsPerColumnProperty = AvaloniaProperty.Register<Waveform, int>(nameof(MsPerColumn), 20);
    public static readonly StyledProperty<int> CueInMsProperty = AvaloniaProperty.Register<Waveform, int>(nameof(CueInMs));
    public static readonly StyledProperty<int> CueOutMsProperty = AvaloniaProperty.Register<Waveform, int>(nameof(CueOutMs));
    public static readonly StyledProperty<int> PlayheadMsProperty = AvaloniaProperty.Register<Waveform, int>(nameof(PlayheadMs));
    public static readonly StyledProperty<int?> IntroEndMsProperty = AvaloniaProperty.Register<Waveform, int?>(nameof(IntroEndMs));
    public static readonly StyledProperty<int?> OutroStartMsProperty = AvaloniaProperty.Register<Waveform, int?>(nameof(OutroStartMs));
    public static readonly StyledProperty<int?> SegueMsProperty = AvaloniaProperty.Register<Waveform, int?>(nameof(SegueMs));
    public static readonly StyledProperty<string> ToneProperty = AvaloniaProperty.Register<Waveform, string>(nameof(Tone), "Empty");
    public static readonly StyledProperty<bool> ShowPlayheadProperty = AvaloniaProperty.Register<Waveform, bool>(nameof(ShowPlayhead), true);
    public static readonly StyledProperty<bool> ShowMarkerLabelsProperty = AvaloniaProperty.Register<Waveform, bool>(nameof(ShowMarkerLabels), true);
    // ---- lot 2 : zoom, defilement, regle, onde en direct
    public static readonly StyledProperty<int> ViewStartMsProperty = AvaloniaProperty.Register<Waveform, int>(nameof(ViewStartMs));
    public static readonly StyledProperty<int> ViewLengthMsProperty = AvaloniaProperty.Register<Waveform, int>(nameof(ViewLengthMs));
    public static readonly StyledProperty<int> PeakCountProperty = AvaloniaProperty.Register<Waveform, int>(nameof(PeakCount));
    public static readonly StyledProperty<int> PeaksVersionProperty = AvaloniaProperty.Register<Waveform, int>(nameof(PeaksVersion));
    public static readonly StyledProperty<bool> NormalizeProperty = AvaloniaProperty.Register<Waveform, bool>(nameof(Normalize), true);
    public static readonly StyledProperty<bool> ShowRulerProperty = AvaloniaProperty.Register<Waveform, bool>(nameof(ShowRuler));
    public static readonly StyledProperty<bool> ShowGridProperty = AvaloniaProperty.Register<Waveform, bool>(nameof(ShowGrid));
    public static readonly StyledProperty<bool> DimOutsideCueProperty = AvaloniaProperty.Register<Waveform, bool>(nameof(DimOutsideCue));
    public static readonly StyledProperty<int?> VisibleFromMsProperty = AvaloniaProperty.Register<Waveform, int?>(nameof(VisibleFromMs));
    public static readonly StyledProperty<string?> EmptyTextProperty = AvaloniaProperty.Register<Waveform, string?>(nameof(EmptyText));

    private StreamGeometry? _envelope, _body;
    private Size _builtFor;
    private bool _dirty = true;
    private (byte[]? Peaks, int Count, int Version, byte Peak) _filePeak;

    static Waveform()
    {
        AffectsRender<Waveform>(PlayheadMsProperty, IntroEndMsProperty, OutroStartMsProperty, SegueMsProperty, ToneProperty, ShowPlayheadProperty, ShowMarkerLabelsProperty,
            ShowRulerProperty, ShowGridProperty, DimOutsideCueProperty, VisibleFromMsProperty, EmptyTextProperty);
        foreach (var p in new AvaloniaProperty[] { PeaksProperty, MsPerColumnProperty, CueInMsProperty, CueOutMsProperty, ViewStartMsProperty, ViewLengthMsProperty,
                     PeakCountProperty, PeaksVersionProperty, NormalizeProperty, ShowRulerProperty })
            p.Changed.AddClassHandler<Waveform>((w, _) => { w._dirty = true; w.InvalidateVisual(); });
        ClipToBoundsProperty.OverrideDefaultValue<Waveform>(true);
    }

    public byte[]? Peaks { get => GetValue(PeaksProperty); set => SetValue(PeaksProperty, value); }
    public int MsPerColumn { get => GetValue(MsPerColumnProperty); set => SetValue(MsPerColumnProperty, value); }
    public int CueInMs { get => GetValue(CueInMsProperty); set => SetValue(CueInMsProperty, value); }
    public int CueOutMs { get => GetValue(CueOutMsProperty); set => SetValue(CueOutMsProperty, value); }
    public int PlayheadMs { get => GetValue(PlayheadMsProperty); set => SetValue(PlayheadMsProperty, value); }
    public int? IntroEndMs { get => GetValue(IntroEndMsProperty); set => SetValue(IntroEndMsProperty, value); }
    public int? OutroStartMs { get => GetValue(OutroStartMsProperty); set => SetValue(OutroStartMsProperty, value); }
    public int? SegueMs { get => GetValue(SegueMsProperty); set => SetValue(SegueMsProperty, value); }
    /// <summary>Ton : « OnAir » (onde claire, part jouee eteinte), « Ready » (vert), « Paused » (ambre), « Editor » (claire, sans part jouee), « Next » (neutre), « Voice » (voix), autre (gris).</summary>
    public string Tone { get => GetValue(ToneProperty); set => SetValue(ToneProperty, value); }
    public bool ShowPlayhead { get => GetValue(ShowPlayheadProperty); set => SetValue(ShowPlayheadProperty, value); }
    public bool ShowMarkerLabels { get => GetValue(ShowMarkerLabelsProperty); set => SetValue(ShowMarkerLabelsProperty, value); }
    /// <summary>Debut de la fenetre visible (ms du fichier, negatif possible) ; avec <see cref="ViewLengthMs"/> &gt; 0 elle remplace la vue debut → fin.</summary>
    public int ViewStartMs { get => GetValue(ViewStartMsProperty); set => SetValue(ViewStartMsProperty, value); }
    /// <summary>Longueur de la fenetre visible (ms) ; 0 = du debut a la fin (deck).</summary>
    public int ViewLengthMs { get => GetValue(ViewLengthMsProperty); set => SetValue(ViewLengthMsProperty, value); }
    /// <summary>Colonnes valides de <see cref="Peaks"/> (onde en direct dans un tampon plus grand) ; 0 = toutes.</summary>
    public int PeakCount { get => GetValue(PeakCountProperty); set => SetValue(PeakCountProperty, value); }
    /// <summary>Change quand les pics sont modifies sur place (prise en cours) : la geometrie se reconstruit.</summary>
    public int PeaksVersion { get => GetValue(PeaksVersionProperty); set => SetValue(PeaksVersionProperty, value); }
    /// <summary>Vue normalisee (le pic du fichier occupe toute la hauteur) ; faux = echelle 1:1 (la voix dit son vrai niveau).</summary>
    public bool Normalize { get => GetValue(NormalizeProperty); set => SetValue(NormalizeProperty, value); }
    public bool ShowRuler { get => GetValue(ShowRulerProperty); set => SetValue(ShowRulerProperty, value); }
    public bool ShowGrid { get => GetValue(ShowGridProperty); set => SetValue(ShowGridProperty, value); }
    /// <summary>Avant le debut et apres la fin : nettement eteint (editeur de cue, pistes du mix).</summary>
    public bool DimOutsideCue { get => GetValue(DimOutsideCueProperty); set => SetValue(DimOutsideCueProperty, value); }
    /// <summary>Rien n'est dessine avant cet instant (ms du fichier) ; null = tout.</summary>
    public int? VisibleFromMs { get => GetValue(VisibleFromMsProperty); set => SetValue(VisibleFromMsProperty, value); }
    /// <summary>Phrase ecrite quand il n'y a pas d'onde (« forme d'onde non disponible : élément non analysé ») ; vide = un axe seul.</summary>
    public string? EmptyText { get => GetValue(EmptyTextProperty); set => SetValue(EmptyTextProperty, value); }

    private bool Zoomed => ViewLengthMs > 0;
    private int ViewStart => Zoomed ? ViewStartMs : Math.Max(0, CueInMs);
    private int ViewLength => Zoomed ? Math.Max(1, ViewLengthMs) : Math.Max(1000, CueOutMs - CueInMs);
    private double WaveHeight(Size size) => Math.Max(4, size.Height - (ShowRuler ? WaveRender.RulerHeight : 0));

    private IBrush Res(string key, string fallback) => WaveRender.Res(this, key, fallback);

    /// <summary>Figure fermee symetrique (port de WaveformGeometry.Mirrored) : amplitudes 0..1 vers ± halfHeight autour de midY.</summary>
    internal static StreamGeometry Mirrored(double[] amplitudes, double dipPerColumn, double midY, double halfHeight)
    {
        var geo = new StreamGeometry();
        int n = amplitudes.Length;
        if (n == 0) return geo;
        using var g = geo.Open();
        g.BeginFigure(new Point(0.5 * dipPerColumn, midY - amplitudes[0] * halfHeight), true);
        for (int i = 1; i < n; i++) g.LineTo(new Point((i + 0.5) * dipPerColumn, midY - amplitudes[i] * halfHeight));
        for (int i = n - 1; i >= 0; i--) g.LineTo(new Point((i + 0.5) * dipPerColumn, midY + amplitudes[i] * halfHeight));
        g.EndFigure(true);
        return geo;
    }

    /// <summary>Pics valides (tampon d'une prise en cours : seulement les colonnes ecrites).</summary>
    private ReadOnlySpan<byte> ValidPeaks(byte[] peaks) => PeakCount > 0 && PeakCount < peaks.Length ? peaks.AsSpan(0, PeakCount) : peaks;

    private void Build(Size size)
    {
        _envelope = _body = null;
        _builtFor = size;
        _dirty = false;
        if (Peaks is not { Length: > 0 } peaks || size.Width < 2 || size.Height < 2) return;
        var span = ValidPeaks(peaks);
        if (span.Length == 0) return;
        double scaling = TopLevel.GetTopLevel(this)?.RenderScaling ?? 1.0;
        int columns = Math.Max(1, (int)Math.Round(size.Width * scaling));
        if (!ReferenceEquals(_filePeak.Peaks, peaks) || _filePeak.Count != span.Length || _filePeak.Version != PeaksVersion)
            _filePeak = (peaks, span.Length, PeaksVersion, WaveformSampler.FilePeak(span));
        var scale = WaveformSampler.DisplayScale(_filePeak.Peak, Normalize);
        // Vue d'ensemble (deck) : le relief du morceau. Editeur zoome, vue 1:1 : l'amplitude reelle, c'est sur elle qu'on pose un point.
        var s = !Zoomed && Normalize
            ? WaveformSampler.Overview(span, MsPerColumn, ViewStart, ViewLength, columns, scale)
            : WaveformSampler.Sample(span, MsPerColumn, ViewStart, ViewLength, columns, scale);
        if (s.Count == 0) return;
        double h = WaveHeight(size);
        double mid = h / 2, half = h / 2 - (Zoomed ? 3 : 1);
        _envelope = Mirrored(s.Envelope, 1.0 / scaling, mid, half);
        _body = Mirrored(s.Body, 1.0 / scaling, mid, half);
    }

    private double X(int ms, double width) => (ms - ViewStart) / (double)ViewLength * width;

    public override void Render(DrawingContext ctx)
    {
        var size = Bounds.Size;
        if (size.Width <= 0 || size.Height <= 0) return;
        if (_dirty || _builtFor != size) Build(size);

        IBrush remaining = Tone switch
        {
            "OnAir" => Res("Brush.Wave.Remaining", "#D3DBE7"),
            "Editor" => Res("Brush.Text.Secondary", "#A7B0BE"),
            "Ready" => Res("Brush.Wave.Ready", "#7FDDA8"),
            "Paused" => Res("Brush.Warning", "#FFB224"),
            "Next" => Res("Brush.Text.Secondary", "#A7B0BE"),
            "Voice" => Res("Brush.Cue", "#4D9BFF"),
            _ => Res("Brush.Wave.Idle", "#5D6878"),
        };
        var played = Res("Brush.Wave.Played", "#3A4250");
        double w = size.Width, h = WaveHeight(size);
        double left = VisibleFromMs is { } from ? Math.Clamp(X(from, w), 0, w) : 0;

        if (ShowGrid) DrawGrid(ctx, w, h);

        // intro : zone de parole teintee, du debut a la fin d'intro
        if (IntroEndMs is { } intro && intro > ViewStart)
            ctx.FillRectangle(Res("Brush.Ready.Soft", "#2434D27B"), new Rect(0, 0, Math.Clamp(X(intro, w), 0, w), h));

        using (ctx.PushClip(new Rect(left, 0, Math.Max(0, w - left), h)))
        {
            if (_body is not null && _envelope is not null)
            {
                double split = Tone == "OnAir" || Tone == "Paused" ? Math.Clamp(WaveformSampler.PlayedWidth(PlayheadMs, ViewStart, ViewLength, w), 0, w) : 0;
                if (split > 0)
                    using (ctx.PushClip(new Rect(0, 0, split, h)))
                    {
                        using (ctx.PushOpacity(0.55)) ctx.DrawGeometry(played, null, _envelope);
                        ctx.DrawGeometry(played, null, _body);
                    }
                using (ctx.PushClip(new Rect(split, 0, w - split, h)))
                {
                    using (ctx.PushOpacity(0.45)) ctx.DrawGeometry(remaining, null, _envelope);
                    ctx.DrawGeometry(remaining, null, _body);
                }
                if (Zoomed) ctx.FillRectangle(Res("Brush.Hairline.Strong", "#2D3440"), new Rect(0, Math.Round(h / 2), w, 1));
            }
            else
            {
                // jamais analyse : un axe, et la raison ecrite quand l'ecran en donne une
                ctx.FillRectangle(Res("Brush.Hairline.Strong", "#2D3440"), new Rect(0, Math.Round(h / 2), w, 1));
                if (!string.IsNullOrEmpty(EmptyText))
                {
                    var ft = WaveRender.Text(EmptyText, WaveRender.Ui(this, FontWeight.Medium), 12, Res("Brush.Text.Muted", "#808A99"));
                    ctx.FillRectangle(Res("Brush.Bg", "#0A0C0F"), new Rect(w / 2 - ft.Width / 2 - 8, h / 2 - ft.Height / 2 - 3, ft.Width + 16, ft.Height + 6));
                    ctx.DrawText(ft, new Point(w / 2 - ft.Width / 2, h / 2 - ft.Height / 2));
                }
            }

            if (DimOutsideCue)
            {
                var dim = Res("Brush.Scrim", "#B3050608");
                double xIn = Math.Clamp(X(CueInMs, w), 0, w), xOut = Math.Clamp(X(CueOutMs, w), 0, w);
                if (xIn > 0) ctx.FillRectangle(dim, new Rect(0, 0, xIn, h));
                if (CueOutMs > 0 && xOut < w) ctx.FillRectangle(dim, new Rect(xOut, 0, w - xOut, h));
            }
        }

        if (ShowRuler) WaveRender.DrawRuler(ctx, this, new Rect(0, h, w, WaveRender.RulerHeight), ViewStart, ViewLength);

        var face = this.TryFindResource("Font.Mono", out var f) && f is FontFamily ff ? new Typeface(ff, FontStyle.Normal, FontWeight.SemiBold) : Typeface.Default;
        void Marker(int? ms, string key, string fallback, string label)
        {
            if (ms is not { } m || m < ViewStart || m > ViewStart + ViewLength) return;
            var brush = Res(key, fallback);
            double x = Math.Round(Math.Clamp(X(m, w), 0, w - 1));
            ctx.FillRectangle(brush, new Rect(x, 0, 1, h));
            if (!ShowMarkerLabels) return;
            var text = new FormattedText(label, CultureInfo.InvariantCulture, FlowDirection.LeftToRight, face, 9, brush);
            double tx = x + 3 + text.Width > w ? x - 3 - text.Width : x + 3;
            ctx.DrawText(text, new Point(tx, 1));
        }
        Marker(IntroEndMs, "Brush.Marker.Intro", "#34D27B", "INTRO");
        Marker(OutroStartMs, "Brush.Marker.Outro", "#A98BFF", "OUTRO");
        Marker(SegueMs, "Brush.Marker.Segue", "#FFB224", "ENCH.");

        if (ShowPlayhead && (Tone == "OnAir" || Tone == "Paused"))
        {
            double x = Math.Round(Math.Clamp(X(PlayheadMs, w), 0, w - 2));
            var head = Res("Brush.Playhead", "#FFFFFF");
            ctx.FillRectangle(head, new Rect(x - 0.5, 0, 2, h));
            var tri = new StreamGeometry();
            using (var g = tri.Open())
            {
                g.BeginFigure(new Point(x - 4, 0), true);
                g.LineTo(new Point(x + 5, 0));
                g.LineTo(new Point(x + 0.5, 5));
                g.EndFigure(true);
            }
            ctx.DrawGeometry(head, null, tri);
        }
    }

    /// <summary>Grille legere (traits majeurs et mineurs de la regle) : elle situe sans concurrencer l'onde ni les marqueurs.</summary>
    private void DrawGrid(DrawingContext ctx, double w, double h)
    {
        var face = WaveRender.Mono(this);
        var (major, minor) = WaveformSampler.ChooseTickStep(ViewLength, w, WaveRender.Text("00:00.0", face, 11, Brushes.Gray).Width);
        var minorBrush = WaveRender.Alpha(Res("Brush.Hairline", "#20252E"), 0.8);
        var majorBrush = Res("Brush.Hairline.Strong", "#2D3440");
        long first = (long)Math.Floor(ViewStart / (double)minor) * minor;
        for (long ms = first; ms <= ViewStart + ViewLength; ms += minor)
        {
            double x = Math.Round(X((int)ms, w));
            if (x < 0 || x > w) continue;
            ctx.FillRectangle(ms % major == 0 ? majorBrush : minorBrush, new Rect(x, 0, 1, h));
        }
    }
}
