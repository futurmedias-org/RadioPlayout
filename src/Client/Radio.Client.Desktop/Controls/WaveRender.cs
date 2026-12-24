using System.Globalization;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using Radio.Client.Presentation.Waveforms;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Briques de dessin communes aux controles d'onde (deck, editeurs de cue, de mix, voice track) : jetons du systeme de design, textes a
/// chasse fixe, regle graduee (absolue « 1:05 » ou relative « −10 s · 0 · +5 s »), teintes de zone, etiquettes de drapeau ecrites (la couleur
/// ne porte jamais seule l'information), tete de lecture. Aucun etat : chaque controle garde ses caches.
/// </summary>
internal static class WaveRender
{
    public const double RulerHeight = 22;

    /// <summary>
    /// Demi-largeur de la prise d'un marqueur ou d'une poignee : 12 px de chaque cote du trait, soit une cible de 24 px, le minimum
    /// du WCAG 2.5.8. Le plus proche gagne entre deux marqueurs voisins.
    /// </summary>
    public const double GrabHalfWidth = 12;

    /// <summary>Prise allumee (survol ou glisser) : la bande ou le marqueur se saisit, dans sa couleur, sur la hauteur de l'onde.</summary>
    public static void GrabBand(DrawingContext ctx, double x, double top, double bottom, IBrush brush)
        => ctx.FillRectangle(Alpha(brush, 0.16), new Rect(x - GrabHalfWidth, top, GrabHalfWidth * 2, Math.Max(0, bottom - top)));

    public static IBrush Res(Control c, string key, string fallback)
        => c.TryFindResource(key, out var r) && r is IBrush b ? b : SolidColorBrush.Parse(fallback);

    /// <summary>Le meme pinceau a une opacite donnee (aplat translucide d'une zone, onde fantome).</summary>
    public static IBrush Alpha(IBrush brush, double opacity)
        => brush is ISolidColorBrush s ? new SolidColorBrush(s.Color, Math.Clamp(opacity, 0, 1) * s.Opacity) : brush;

    public static Typeface Mono(Control c, FontWeight weight = FontWeight.Medium)
        => c.TryFindResource("Font.Mono", out var f) && f is FontFamily ff ? new Typeface(ff, FontStyle.Normal, weight) : new Typeface(FontFamily.Default, FontStyle.Normal, weight);

    public static Typeface Ui(Control c, FontWeight weight = FontWeight.SemiBold)
        => c.TryFindResource("Font.UI", out var f) && f is FontFamily ff ? new Typeface(ff, FontStyle.Normal, weight) : new Typeface(FontFamily.Default, FontStyle.Normal, weight);

    public static FormattedText Text(string s, Typeface face, double size, IBrush brush)
        => new(s, CultureInfo.CurrentCulture, FlowDirection.LeftToRight, face, size, brush);

    /// <summary>Etiquette d'une graduation relative a une origine : « 0 », « +5 s », « −1:30 » (au-dela d'une minute).</summary>
    public static string Relative(int ms)
    {
        if (ms == 0) return "0";
        string sign = ms > 0 ? "+" : "−";
        int a = Math.Abs(ms);
        return a >= 60_000 ? $"{sign}{a / 60_000}:{a / 1000 % 60:00}" : a % 1000 == 0 ? $"{sign}{a / 1000} s" : $"{sign}{(a / 1000.0).ToString("0.#", CultureInfo.GetCultureInfo("fr-FR"))} s";
    }

    /// <summary>
    /// Regle graduee dans <paramref name="area"/> (fond, traits majeurs et mineurs, etiquettes qui ne se chevauchent jamais). <paramref name="zeroMs"/>
    /// null : temps du fichier (« 1:05 ») ; sinon temps relatif a cette origine (enchainement du mix, voix du voice track).
    /// <paramref name="gridTop"/> : lignes de grille legere au-dessus de la regle (majeures), sinon rien.
    /// </summary>
    public static void DrawRuler(DrawingContext ctx, Control c, Rect area, double viewStartMs, double viewLengthMs, int? zeroMs = null, double? gridTop = null, string? caption = null)
    {
        if (area.Width < 4 || viewLengthMs <= 0) return;
        ctx.FillRectangle(Res(c, "Brush.Layer2", "#171B22"), area);
        ctx.FillRectangle(Res(c, "Brush.Hairline", "#20252E"), new Rect(area.X, area.Y, area.Width, 1));
        var muted = Res(c, "Brush.Text.Muted", "#808A99");
        var label = Res(c, "Brush.Text.Secondary", "#A7B0BE");
        var face = Mono(c);
        double labelWidth = Text(zeroMs is null ? "00:00.0" : "−1:30", face, 11, label).Width;
        var (major, minor) = WaveformSampler.ChooseTickStep(viewLengthMs, area.Width, labelWidth);
        int origin = zeroMs ?? 0;
        double X(double ms) => area.X + (ms - viewStartMs) / viewLengthMs * area.Width;
        long first = (long)Math.Floor((viewStartMs - origin) / minor) * minor;
        var grid = gridTop is { } gt ? Alpha(Res(c, "Brush.Hairline.Strong", "#2D3440"), 0.55) : null;
        double lastRight = double.NegativeInfinity;
        for (long rel = first; origin + rel <= viewStartMs + viewLengthMs; rel += minor)
        {
            double x = Math.Round(X(origin + rel)) + 0.5;
            if (x < area.X || x > area.Right) continue;
            bool isMajor = rel % major == 0;
            ctx.FillRectangle(isMajor ? label : muted, new Rect(x - 0.5, area.Y + 1, 1, isMajor ? 7 : 4));
            if (isMajor && grid is not null) ctx.FillRectangle(grid, new Rect(x - 0.5, gridTop!.Value, 1, area.Y - gridTop.Value));
            if (!isMajor) continue;
            string text = zeroMs is null ? WaveformSampler.FormatTick((int)(origin + rel), major) : Relative((int)rel);
            var ft = Text(text, face, 11, rel == 0 && zeroMs is not null ? Res(c, "Brush.Text.Primary", "#EDF0F5") : label);
            if (x + 3 + ft.Width <= area.Right && x + 3 > lastRight + 4) { ctx.DrawText(ft, new Point(x + 3, area.Y + 5)); lastRight = x + 3 + ft.Width; }
        }
        if (caption is not null)
        {
            var ft = Text(caption, Ui(c, FontWeight.Medium), 10, muted);
            ctx.FillRectangle(Res(c, "Brush.Layer2", "#171B22"), new Rect(area.X, area.Y + 1, ft.Width + 10, area.Height - 1));
            ctx.DrawText(ft, new Point(area.X + 5, area.Y + 5));
        }
    }

    public static void Tint(DrawingContext ctx, double x0, double x1, double top, double height, IBrush brush, double opacity, double left, double right)
    {
        x0 = Math.Clamp(x0, left, right);
        x1 = Math.Clamp(x1, left, right);
        if (x1 > x0) ctx.FillRectangle(Alpha(brush, opacity), new Rect(x0, top, x1 - x0, height));
    }

    /// <summary>Trait vertical d'un pixel net (aligne sur la grille des pixels).</summary>
    public static void VLine(DrawingContext ctx, double x, double top, double bottom, IBrush brush, double thickness = 1)
        => ctx.FillRectangle(brush, new Rect(Math.Round(x) - thickness / 2, top, thickness, Math.Max(0, bottom - top)));

    /// <summary>
    /// Etiquette ecrite d'un drapeau (aplat de la couleur du marqueur, texte sombre) a droite du trait, a gauche quand elle deborderait.
    /// Rend son rectangle (clic sur l'etiquette).
    /// </summary>
    public static Rect FlagLabel(DrawingContext ctx, Control c, double x, double y, string text, IBrush fill, double minX, double maxX, bool emphasized = false, bool preferLeft = false)
    {
        var ft = Text(text, Ui(c, emphasized ? FontWeight.Bold : FontWeight.SemiBold), 10.5, Res(c, "Brush.Text.Inverse", "#0A0C0F"));
        double w = ft.Width + 10, h = ft.Height + 3;
        double lx = preferLeft ? x - w - 2 : x + 2;
        if (lx + w > maxX) lx = x - w - 2;
        if (lx < minX) lx = Math.Min(x + 2, maxX - w);
        var rect = new Rect(lx, y, w, h);
        ctx.DrawRectangle(fill, null, new RoundedRect(rect, 3));
        ctx.DrawText(ft, new Point(lx + 5, y + 1.5));
        return rect;
    }

    /// <summary>Bulle de temps (aplat clair, texte sombre) pres d'une abscisse.</summary>
    public static void TimeBadge(DrawingContext ctx, Control c, double x, double y, string text, IBrush fill, double maxX)
    {
        var ft = Text(text, Mono(c, FontWeight.SemiBold), 11, Res(c, "Brush.Text.Inverse", "#0A0C0F"));
        double w = ft.Width + 10, h = ft.Height + 4;
        double bx = x + 6;
        if (bx + w > maxX) bx = x - w - 6;
        ctx.DrawRectangle(fill, null, new RoundedRect(new Rect(bx, y, w, h), 3));
        ctx.DrawText(ft, new Point(bx + 5, y + 2));
    }

    /// <summary>Tete de lecture : trait de 2 px dans la couleur la plus contrastee, triangle en haut.</summary>
    public static void Playhead(DrawingContext ctx, Control c, double x, double top, double bottom, bool triangle = true)
    {
        var head = Res(c, "Brush.Playhead", "#FFFFFF");
        double px = Math.Round(x);
        ctx.FillRectangle(head, new Rect(px - 1, top, 2, Math.Max(0, bottom - top)));
        if (!triangle) return;
        var tri = new StreamGeometry();
        using (var g = tri.Open())
        {
            g.BeginFigure(new Point(px - 6, top), true);
            g.LineTo(new Point(px + 6, top));
            g.LineTo(new Point(px, top + 8));
            g.EndFigure(true);
        }
        ctx.DrawGeometry(head, null, tri);
    }

    /// <summary>Triangle plein (rampe de fondu).</summary>
    public static StreamGeometry Triangle(Point a, Point b, Point c)
    {
        var geo = new StreamGeometry();
        using (var g = geo.Open())
        {
            g.BeginFigure(a, true);
            g.LineTo(b);
            g.LineTo(c);
            g.EndFigure(true);
        }
        return geo;
    }
}
