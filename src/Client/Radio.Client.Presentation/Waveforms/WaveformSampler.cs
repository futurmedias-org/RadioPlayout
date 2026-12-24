namespace Radio.Client.Presentation.Waveforms;

/// <summary>
/// Mathematiques du rendu de forme d'onde, sans framework d'interface : reduction (max par colonne de pixel quand on est dezoome), courbe lisse
/// (Catmull-Rom par colonne de pixel quand on est zoome au-dela de la resolution des donnees : jamais de marches), corps lisse
/// (moyenne glissante attenuee, qui suggere le poids RMS que la base ne stocke pas), normalisation d'affichage au pic du fichier,
/// pas de graduation adaptatif et partage joue / restant. La base ne stocke qu'un pic par colonne de <c>MsPerColumn</c> ms (octet 0..255,
/// echelle racine carree) : tout ce qui est ici n'est qu'une presentation de ces octets.
/// </summary>
public static class WaveformSampler
{
    /// <summary>Corps de l'onde : moyenne glissante de l'enveloppe sur cette largeur (colonnes de pixel), impaire.</summary>
    public const int BodyWindow = 5;
    /// <summary>Hauteur du corps par rapport a l'enveloppe lissee.</summary>
    public const double BodyScale = 0.65;

    /// <summary>Pas de graduation possibles (ms) : 0,1 s · 0,5 s · 1 s · 5 s · 10 s · 30 s · 1 min · 2 min · 5 min · 10 min · 30 min · 1 h (enregistrements d'emission).</summary>
    public static readonly int[] TickSteps = { 100, 500, 1000, 5000, 10_000, 30_000, 60_000, 120_000, 300_000, 600_000, 1_800_000, 3_600_000 };

    /// <summary>Espace libre minimal entre deux etiquettes de la regle, en pixels.</summary>
    public const double TickLabelGap = 18;

    /// <summary>Amplitudes 0..1 par colonne de pixel : enveloppe des pics et corps lisse ; <see cref="Interpolated"/> quand la vue est plus fine que les donnees.</summary>
    public readonly record struct Columns(double[] Envelope, double[] Body, bool Interpolated)
    {
        public int Count => Envelope.Length;
    }

    /// <summary>Pic du fichier (octet maximal) ; 0 pour un fichier vide ou silencieux.</summary>
    public static byte FilePeak(ReadOnlySpan<byte> peaks)
    {
        byte max = 0;
        foreach (var p in peaks) if (p > max) max = p;
        return max;
    }

    /// <summary>
    /// Facteur d'affichage : en vue normalisee, le pic du fichier occupe toute la hauteur (un fichier doux reste lisible) ; en 1:1
    /// l'octet 255 est la pleine hauteur. Calcule sur tout le fichier, jamais sur la fenetre visible : le zoom ne change pas l'echelle.
    /// </summary>
    public static double DisplayScale(byte filePeak, bool normalize) => normalize && filePeak > 0 ? 255.0 / filePeak : 1.0;

    /// <summary>
    /// Echantillonne la fenetre [viewStartMs, viewStartMs + viewLengthMs] sur <paramref name="columns"/> colonnes de pixel.
    /// Dezoome (une colonne couvre au moins une colonne de donnees) : maximum des colonnes couvertes, aucune crete perdue.
    /// Zoome (plusieurs pixels par colonne de donnees) : Catmull-Rom entre les centres des colonnes de donnees, evalue au centre de chaque pixel.
    /// </summary>
    public static Columns Sample(ReadOnlySpan<byte> peaks, int msPerColumn, double viewStartMs, double viewLengthMs, int columns, double displayScale = 1.0)
    {
        if (columns <= 0) return new Columns(Array.Empty<double>(), Array.Empty<double>(), false);
        var envelope = new double[columns];
        if (peaks.Length == 0 || msPerColumn <= 0 || viewLengthMs <= 0) return new Columns(envelope, new double[columns], false);

        double msPerPx = viewLengthMs / columns;
        bool interpolate = msPerPx < msPerColumn;
        double k = displayScale / 255.0;

        if (!interpolate)
        {
            for (int x = 0; x < columns; x++)
            {
                double ms0 = viewStartMs + x * msPerPx, ms1 = ms0 + msPerPx;
                int c0 = (int)Math.Floor(ms0 / msPerColumn);
                int c1 = Math.Max(c0 + 1, (int)Math.Ceiling(ms1 / msPerColumn)); // exclusif
                if (c1 <= 0 || c0 >= peaks.Length) continue;
                c0 = Math.Max(0, c0); c1 = Math.Min(peaks.Length, c1);
                int peak = 0;
                for (int c = c0; c < c1; c++) if (peaks[c] > peak) peak = peaks[c];
                envelope[x] = Math.Min(1.0, peak * k);
            }
        }
        else
        {
            for (int x = 0; x < columns; x++)
            {
                double t = viewStartMs + (x + 0.5) * msPerPx;
                double u = t / msPerColumn - 0.5; // les donnees sont posees au centre de leur colonne
                int i = (int)Math.Floor(u);
                double f = u - i;
                double v = CatmullRom(At(peaks, i - 1), At(peaks, i), At(peaks, i + 1), At(peaks, i + 2), f);
                envelope[x] = Math.Clamp(v * k, 0.0, 1.0);
            }
        }

        return new Columns(envelope, Body(envelope), interpolate);
    }

    /// <summary>En dessous, une colonne est du silence : hauteur nulle, jamais relevee.</summary>
    public const double OverviewSilenceDb = -50;
    /// <summary>Hauteur minimale d'un son audible, pour qu'un passage tres doux ne disparaisse pas.</summary>
    public const double OverviewFloor = 0.1;
    private const double OverviewGamma = 1.4, OverviewCrest = 0.65, OverviewLocalContrast = 2;

    /// <summary>
    /// Vue d'ensemble d'un morceau (deck) : une musique limitee touche son plafond presque toutes les 20 ms, et le maximum par pixel de <see cref="Sample"/> dessine alors un bloc plein.
    /// Ici, chaque pixel prend l'energie de ses colonnes, en dB (le corps) et une part de sa crete (l'enveloppe) ; l'ecart aux pixels voisins est amplifie, puis l'echelle est etiree sur
    /// la dynamique du morceau lui-meme. Couplets, refrains, ruptures et attaques se lisent. C'est une presentation, pas une mesure : la hauteur ne dit plus le niveau absolu, l'editeur
    /// zoome et la vue 1:1 gardent <see cref="Sample"/>. Le silence reste a zero. Vue plus fine que les donnees (morceau tres court) : <see cref="Sample"/>.
    /// </summary>
    public static Columns Overview(ReadOnlySpan<byte> peaks, int msPerColumn, double viewStartMs, double viewLengthMs, int columns, double displayScale = 1.0)
    {
        if (columns <= 0 || peaks.Length == 0 || msPerColumn <= 0 || viewLengthMs <= 0 || viewLengthMs / columns < msPerColumn)
            return Sample(peaks, msPerColumn, viewStartMs, viewLengthMs, columns, displayScale);

        double msPerPx = viewLengthMs / columns;
        var level = new double[columns];
        var top = new double[columns];
        var audible = new bool[columns];
        for (int x = 0; x < columns; x++)
        {
            double ms0 = viewStartMs + x * msPerPx;
            int c0 = (int)Math.Floor(ms0 / msPerColumn);
            int c1 = Math.Max(c0 + 1, (int)Math.Ceiling((ms0 + msPerPx) / msPerColumn));
            if (c1 <= 0 || c0 >= peaks.Length) continue;
            c0 = Math.Max(0, c0); c1 = Math.Min(peaks.Length, c1);
            double energy = 0;
            int peak = 0;
            for (int c = c0; c < c1; c++)
            {
                double v = peaks[c] / 255.0, amplitude = v * v; // octets en racine carree de l'amplitude
                energy += amplitude * amplitude;
                if (peaks[c] > peak) peak = peaks[c];
            }
            if (peak == 0) continue;
            level[x] = 10 * Math.Log10(energy / (c1 - c0));
            top[x] = 40 * Math.Log10(peak / 255.0);
            audible[x] = level[x] > OverviewSilenceDb;
        }

        // Contraste local : l'ecart a la moyenne des voisins audibles, sur une largeur qui suit celle de la vue (ecran haute densite compris).
        int radius = Math.Max(2, columns / 150);
        var body = new double[columns];
        var envelope = new double[columns];
        var bodies = new List<double>(columns);
        var envelopes = new List<double>(columns);
        for (int x = 0; x < columns; x++)
        {
            if (!audible[x]) continue;
            double sum = 0;
            int n = 0;
            for (int i = Math.Max(0, x - radius); i <= Math.Min(columns - 1, x + radius); i++)
                if (audible[i]) { sum += level[i]; n++; }
            double lift = OverviewLocalContrast * (level[x] - sum / n);
            body[x] = level[x] + lift;
            envelope[x] = body[x] + OverviewCrest * Math.Max(0, top[x] - level[x]);
            bodies.Add(body[x]);
            envelopes.Add(envelope[x]);
        }
        if (bodies.Count == 0) return new Columns(new double[columns], new double[columns], false);

        bodies.Sort();
        envelopes.Sort();
        double low = bodies[(int)(0.02 * (bodies.Count - 1))] - 1;
        double high = Math.Max(low + 3, envelopes[(int)(0.999 * (envelopes.Count - 1))]);
        double Height(double db) => OverviewFloor + (1 - OverviewFloor) * Math.Pow(Math.Clamp((db - low) / (high - low), 0, 1), OverviewGamma);
        for (int x = 0; x < columns; x++)
        {
            if (!audible[x]) { body[x] = envelope[x] = 0; continue; }
            envelope[x] = Height(envelope[x]);
            body[x] = Math.Min(envelope[x], Height(body[x]));
        }
        return new Columns(envelope, body, false);
    }

    /// <summary>Valeur d'une colonne de donnees : bord repete au debut, silence au-dela de la fin du fichier.</summary>
    private static double At(ReadOnlySpan<byte> peaks, int i) => i < 0 ? peaks[0] : i >= peaks.Length ? 0 : peaks[i];

    /// <summary>Spline de Catmull-Rom (uniforme) entre p1 et p2, t dans [0, 1].</summary>
    public static double CatmullRom(double p0, double p1, double p2, double p3, double t)
    {
        double t2 = t * t, t3 = t2 * t;
        return 0.5 * (2 * p1 + (-p0 + p2) * t + (2 * p0 - 5 * p1 + 4 * p2 - p3) * t2 + (-p0 + 3 * p1 - 3 * p2 + p3) * t3);
    }

    /// <summary>Corps : moyenne glissante de l'enveloppe sur <see cref="BodyWindow"/> colonnes, a <see cref="BodyScale"/>, jamais au-dessus de l'enveloppe.</summary>
    public static double[] Body(double[] envelope)
    {
        int n = envelope.Length, half = BodyWindow / 2;
        var body = new double[n];
        if (n == 0) return body;
        for (int x = 0; x < n; x++)
        {
            int a = Math.Max(0, x - half), b = Math.Min(n - 1, x + half);
            double sum = 0;
            for (int i = a; i <= b; i++) sum += envelope[i];
            body[x] = Math.Min(envelope[x], sum / (b - a + 1) * BodyScale);
        }
        return body;
    }

    /// <summary>
    /// Pas majeur (etiquette) et mineur (trait fin) de la regle : le plus petit pas de <see cref="TickSteps"/> qui laisse au moins
    /// <paramref name="labelWidthPx"/> + <see cref="TickLabelGap"/> pixels entre deux etiquettes ; elles ne se chevauchent jamais.
    /// </summary>
    public static (int Major, int Minor) ChooseTickStep(double viewLengthMs, double widthPx, double labelWidthPx)
    {
        double need = labelWidthPx + TickLabelGap;
        foreach (var step in TickSteps)
            if (widthPx * step / Math.Max(1, viewLengthMs) >= need) return (step, MinorOf(step));
        int last = TickSteps[^1];
        return (last, MinorOf(last));
    }

    /// <summary>Subdivision d'un pas majeur : 5 traits par etiquette (4 pour 1 min, 3 pour 30 s), la grille reste legere.</summary>
    public static int MinorOf(int major) => major switch
    {
        100 => 50,
        500 => 100,
        1000 => 200,
        5000 => 1000,
        10_000 => 2000,
        30_000 => 10_000,
        60_000 => 15_000,
        120_000 => 30_000,
        300_000 => 60_000,
        1_800_000 => 600_000,
        3_600_000 => 900_000,
        _ => major / 5,
    };

    /// <summary>Etiquette de graduation : m:ss comme toutes les durees (regle T2, refonte 2026-10 lot D), avec le dixieme quand le pas est inferieur a la seconde.</summary>
    public static string FormatTick(int ms, int major)
    {
        ms = Math.Max(0, ms);
        int m = ms / 60_000, s = ms / 1000 % 60, tenth = ms % 1000 / 100;
        return major < 1000 ? $"{m}:{s:00}.{tenth}" : $"{m}:{s:00}";
    }

    /// <summary>Largeur deja jouee (pixels) dans une vue : 0 avant la fenetre, toute la largeur apres.</summary>
    public static double PlayedWidth(int playheadMs, int viewStartMs, int viewLengthMs, double widthPx)
    {
        if (viewLengthMs <= 0 || widthPx <= 0) return 0;
        double f = (playheadMs - viewStartMs) / (double)viewLengthMs;
        return Math.Clamp(f, 0, 1) * widthPx;
    }
}
