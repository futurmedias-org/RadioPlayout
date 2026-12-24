using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Media;
using Avalonia.Threading;
using Radio.Client.Presentation.Shell;
using SeverityLevel = Radio.Client.Presentation.Shell.Severity;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Puce / badge : texte ecrit (toujours), icone facultative, ton semantique (<see cref="Tone"/> : ok, info, warning, error, onair, ready, cue,
/// auto, assist, live, neutral) ou gravite (<see cref="Severity"/>). <see cref="Solid"/> : aplat plein (etat d'antenne, mode) ; sinon fond
/// teinte et texte colore (etat technique). Gabarit et couleurs : Design/Styles/Controls.axaml.
/// </summary>
public sealed class Pill : TemplatedControl
{
    private static readonly string[] Tones = { "ok", "info", "warning", "error", "onair", "ready", "cue", "auto", "assist", "live", "neutral" };

    public static readonly StyledProperty<string?> TextProperty = AvaloniaProperty.Register<Pill, string?>(nameof(Text));
    public static readonly StyledProperty<string?> IconKeyProperty = AvaloniaProperty.Register<Pill, string?>(nameof(IconKey));
    public static readonly StyledProperty<string> ToneProperty = AvaloniaProperty.Register<Pill, string>(nameof(Tone), "neutral");
    public static readonly StyledProperty<Severity?> SeverityProperty = AvaloniaProperty.Register<Pill, Severity?>(nameof(Severity));
    public static readonly StyledProperty<bool> SolidProperty = AvaloniaProperty.Register<Pill, bool>(nameof(Solid));

    static Pill()
    {
        ToneProperty.Changed.AddClassHandler<Pill>((p, _) => p.UpdateTone());
        SolidProperty.Changed.AddClassHandler<Pill>((p, _) => p.PseudoClasses.Set(":solid", p.Solid));
        SeverityProperty.Changed.AddClassHandler<Pill>((p, _) =>
        {
            if (p.Severity is { } s) p.Tone = s switch { SeverityLevel.Ok => "ok", SeverityLevel.Info => "info", SeverityLevel.Warning => "warning", _ => "error" };
        });
    }

    public Pill() => UpdateTone();

    public string? Text { get => GetValue(TextProperty); set => SetValue(TextProperty, value); }
    public string? IconKey { get => GetValue(IconKeyProperty); set => SetValue(IconKeyProperty, value); }
    public string Tone { get => GetValue(ToneProperty); set => SetValue(ToneProperty, value); }
    public Severity? Severity { get => GetValue(SeverityProperty); set => SetValue(SeverityProperty, value); }
    public bool Solid { get => GetValue(SolidProperty); set => SetValue(SolidProperty, value); }
    public bool HasIcon => !string.IsNullOrEmpty(IconKey);

    private void UpdateTone()
    {
        string t = (Tone ?? "neutral").ToLowerInvariant();
        foreach (var tone in Tones) PseudoClasses.Set(":" + tone, tone == t);
    }
}

/// <summary>
/// Grand compteur (reste, ecoule, decompte) en chiffres a chasse fixe : un libelle au-dessus, le temps, une ligne dessous. Ton Normal,
/// Warning (ambre) ou Critical (rouge) — couleur fixe, jamais de clignotement. Un seul tres grand compteur par ecran (taille Hero).
/// </summary>
public sealed class BigTime : TemplatedControl
{
    public static readonly StyledProperty<string?> TextProperty = AvaloniaProperty.Register<BigTime, string?>(nameof(Text));
    public static readonly StyledProperty<string?> CaptionProperty = AvaloniaProperty.Register<BigTime, string?>(nameof(Caption));
    public static readonly StyledProperty<string?> SubTextProperty = AvaloniaProperty.Register<BigTime, string?>(nameof(SubText));
    public static readonly StyledProperty<string> ToneProperty = AvaloniaProperty.Register<BigTime, string>(nameof(Tone), "Normal");

    static BigTime()
    {
        ToneProperty.Changed.AddClassHandler<BigTime>((b, _) => b.UpdateTone());
        FontSizeProperty.OverrideDefaultValue<BigTime>(84);
    }

    public BigTime() => UpdateTone();

    public string? Text { get => GetValue(TextProperty); set => SetValue(TextProperty, value); }
    public string? Caption { get => GetValue(CaptionProperty); set => SetValue(CaptionProperty, value); }
    public string? SubText { get => GetValue(SubTextProperty); set => SetValue(SubTextProperty, value); }
    /// <summary>« Normal », « Warning » (sous 10 s), « Critical » (sous 3 s) : le ton du deck.</summary>
    public string Tone { get => GetValue(ToneProperty); set => SetValue(ToneProperty, value); }

    private void UpdateTone()
    {
        PseudoClasses.Set(":warning", Tone == "Warning");
        PseudoClasses.Set(":critical", Tone == "Critical");
    }
}

/// <summary>
/// Etat vide : icone, titre, phrase, et un contenu facultatif (actions). Toujours une phrase utile (ce qui manque, comment l'obtenir),
/// jamais un ecran blanc.
/// </summary>
public sealed class EmptyState : ContentControl
{
    public static readonly StyledProperty<string?> IconKeyProperty = AvaloniaProperty.Register<EmptyState, string?>(nameof(IconKey));
    public static readonly StyledProperty<string?> TitleProperty = AvaloniaProperty.Register<EmptyState, string?>(nameof(Title));
    public static readonly StyledProperty<string?> MessageProperty = AvaloniaProperty.Register<EmptyState, string?>(nameof(Message));

    public string? IconKey { get => GetValue(IconKeyProperty); set => SetValue(IconKeyProperty, value); }
    public string? Title { get => GetValue(TitleProperty); set => SetValue(TitleProperty, value); }
    public string? Message { get => GetValue(MessageProperty); set => SetValue(MessageProperty, value); }
}

/// <summary>
/// Squelette de chargement : un bloc arrondi au gris des surfaces, parcouru d'un reflet lent (1,4 s). Sans animation quand le poste
/// demande moins de mouvement (<see cref="Motion.Reduced"/>) : le bloc reste fixe.
/// </summary>
public sealed class Skeleton : Control
{
    public static readonly StyledProperty<CornerRadius> CornerRadiusProperty = AvaloniaProperty.Register<Skeleton, CornerRadius>(nameof(CornerRadius), new CornerRadius(6));
    private DispatcherTimer? _timer;
    private double _phase;

    public CornerRadius CornerRadius { get => GetValue(CornerRadiusProperty); set => SetValue(CornerRadiusProperty, value); }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        if (Motion.Reduced) return;
        _timer = new DispatcherTimer(TimeSpan.FromMilliseconds(33), DispatcherPriority.Render, (_, _) => { _phase = (_phase + 0.033 / 1.4) % 1; InvalidateVisual(); });
        _timer.Start();
    }

    protected override void OnDetachedFromVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnDetachedFromVisualTree(e);
        _timer?.Stop();
        _timer = null;
    }

    public override void Render(DrawingContext ctx)
    {
        var r = new Rect(Bounds.Size);
        if (r.Width <= 0 || r.Height <= 0) return;
        var baseBrush = this.TryFindResource("Brush.Layer3", out var b) && b is IBrush ib ? ib : Brushes.DimGray;
        var rr = new RoundedRect(r, CornerRadius);
        ctx.DrawRectangle(baseBrush, null, rr);
        if (Motion.Reduced) return;
        double x = -0.4 + _phase * 1.8;
        var sheen = new LinearGradientBrush
        {
            StartPoint = new RelativePoint(x, 0, RelativeUnit.Relative),
            EndPoint = new RelativePoint(x + 0.4, 0, RelativeUnit.Relative),
            GradientStops = { new GradientStop(Color.FromArgb(0, 255, 255, 255), 0), new GradientStop(Color.FromArgb(18, 255, 255, 255), 0.5), new GradientStop(Color.FromArgb(0, 255, 255, 255), 1) },
        };
        ctx.DrawRectangle(sheen, null, rr);
    }
}

/// <summary>
/// Preference de mouvement du poste : Windows « Afficher les animations » desactive, ou RADIO_REDUCED_MOTION=1. Lue une fois au lancement ;
/// quand elle est vraie, les transitions de Design/Styles/Motion.axaml ne sont pas chargees et les squelettes restent fixes.
/// </summary>
public static class Motion
{
    public static bool Reduced { get; set; } = Detect();

    /// <summary>
    /// Preference du poste (Parametres › Apparence et accessibilite) : « toujours réduire » coupe les transitions du systeme de design tout de
    /// suite (MotionStyles retire de l'application) ; sinon le poste suit le systeme.
    /// </summary>
    public static void Apply(bool reduceAlways)
    {
        Reduced = reduceAlways || Detect();
        if (Avalonia.Application.Current is not { } app) return;
        var existing = app.Styles.OfType<Design.MotionStyles>().FirstOrDefault();
        if (Reduced && existing is not null) app.Styles.Remove(existing);
        else if (!Reduced && existing is null) app.Styles.Add(new Design.MotionStyles());
    }

    public static bool Detect()
    {
        if (Environment.GetEnvironmentVariable("RADIO_REDUCED_MOTION") is { } v) return v is "1" or "true" or "oui";
        if (!OperatingSystem.IsWindows()) return false;
        try
        {
            int enabled = 1;
            return SystemParametersInfo(0x1042 /* SPI_GETCLIENTAREAANIMATION */, 0, ref enabled, 0) != 0 && enabled == 0;
        }
        catch (Exception) { return false; }
    }

    // Signature blittable (int, pas bool) : aucun marshalling a l'execution, compatible Native AOT.
    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern int SystemParametersInfo(uint action, uint param, ref int value, uint winIni);
}
