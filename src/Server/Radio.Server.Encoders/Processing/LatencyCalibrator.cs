namespace Radio.Server.Encoders.Processing;

/// <summary>Reglages du signal de calibration et de sa recherche (valeurs par defaut = production).</summary>
public sealed record LatencyCalibrationOptions(
    /// <summary>Silence avant le balayage (ms).</summary>
    int LeadSilenceMs = 300,
    /// <summary>Duree du balayage logarithmique (ms).</summary>
    int ChirpMs = 1800,
    /// <summary>Silence apres le balayage, avant le son de l'antenne (ms).</summary>
    int TailSilenceMs = 300,
    double StartHz = 60,
    double EndHz = 8000,
    /// <summary>Niveau crete du balayage (dBFS), identique sur les deux canaux.</summary>
    double LevelDbfs = -14,
    /// <summary>Montee et descente en cosinus du balayage (pas de clic).</summary>
    int FadeMs = 20,
    /// <summary>Latence maximale cherchee (ms) : la sortie est gardee jusqu'a la fin du signal + ce delai.</summary>
    int MaxLagMs = 4000,
    /// <summary>Rapport minimal entre le pic et le pic suivant (hors voisinage et hors images harmoniques).</summary>
    double MinPeakRatio = 3,
    /// <summary>Voisinage du pic exclu de la recherche du pic suivant (ms).</summary>
    int ExclusionMs = 10);

/// <summary>Issue d'une recherche : trouve, sortie encore trop courte (attendre), introuvable (sortie complete examinee).</summary>
public enum CalibrationOutcome { Found, NeedMore, NotFound }

/// <summary>Resultat d'une recherche du balayage dans la sortie : latence en trames (sortie j = entree j − L), rapport du pic au suivant.</summary>
public sealed record LatencyCalibrationResult(CalibrationOutcome Outcome, int LatencyFrames, double PeakRatio, string Note)
{
    public double LatencyMs(int sampleRate) => LatencyFrames * 1000.0 / sampleRate;
}

/// <summary>
/// Signal de calibration d'une instance de Stereo Tool : silence, balayage logarithmique, silence (mono, a recopier sur chaque canal).
/// Donne au processus avant le son de l'antenne ; sa sortie n'atteint jamais les encodeurs.
/// </summary>
public sealed class LatencyCalibrationSignal
{
    internal LatencyCalibrationSignal(int sampleRate, LatencyCalibrationOptions options, float[] mono, int chirpStart, int chirpFrames)
    {
        SampleRate = sampleRate;
        Options = options;
        Mono = mono;
        ChirpStart = chirpStart;
        ChirpFrames = chirpFrames;
    }

    public int SampleRate { get; }
    public LatencyCalibrationOptions Options { get; }
    /// <summary>Echantillons du signal (mono).</summary>
    public float[] Mono { get; }
    public int Frames => Mono.Length;
    public int ChirpStart { get; }
    public int ChirpFrames { get; }
    public int ChirpEnd => ChirpStart + ChirpFrames;
    public int MaxLagFrames => (int)((long)Options.MaxLagMs * SampleRate / 1000);
    /// <summary>Latence negative toleree (sortie en avance d'index : processeur qui aurait mange des trames au demarrage).</summary>
    public int MinLagFrames => -ChirpStart / 2;
    /// <summary>Trames de sortie a garder pour la recherche complete.</summary>
    public int CaptureFrames => Frames + MaxLagFrames;
    /// <summary>Premier essai de recherche : le signal entier plus une seconde (latences jusqu'a environ 1,3 s).</summary>
    public int FirstAttemptFrames => Math.Min(CaptureFrames, Frames + SampleRate);
}

/// <summary>
/// Calibration de la latence de Stereo Tool au demarrage du processus (complement ADR-0041 du 2026-10-03) : un balayage logarithmique
/// (60 Hz → 8 kHz, −14 dBFS, 1,8 s, entre deux silences de 300 ms) est donne au processus avant le son de l'antenne, puis retrouve dans sa
/// sortie par un filtre adapte blanchi (GCC-PHAT : correlation croisee par FFT, chaque frequence ramenee a sa phase seule). Le blanchiment
/// rend la position du pic insensible a la compression, a l'ecretage, a l'egalisation et au traitement multibande ; un balayage n'a aucune
/// periodicite, donc aucun pic secondaire a un temps de musique. Seules images connues : les harmoniques d'un balayage logarithmique
/// (ecretage) donnent des pics AVANT le vrai, a T·ln(k)/ln(f1/f0) ; elles sont ecartees de la verification du rapport pic / suivant.
/// Jamais sur le thread audio ni sur celui du routeur (quelques FFT de 2^19 points, environ 100 ms).
/// </summary>
public static class LatencyCalibrator
{
    private static readonly object CacheGate = new();
    private static LatencyCalibrationSignal? _cached;

    /// <summary>Signal de calibration pour cette frequence et ces reglages (garde en cache : le meme a chaque demarrage).</summary>
    public static LatencyCalibrationSignal Signal(int sampleRate, LatencyCalibrationOptions? options = null)
    {
        var o = options ?? new LatencyCalibrationOptions();
        lock (CacheGate)
        {
            if (_cached is { } c && c.SampleRate == sampleRate && c.Options == o) return c;
            int lead = (int)((long)o.LeadSilenceMs * sampleRate / 1000);
            int chirp = (int)((long)o.ChirpMs * sampleRate / 1000);
            int tail = (int)((long)o.TailSilenceMs * sampleRate / 1000);
            int fade = Math.Max(1, (int)((long)o.FadeMs * sampleRate / 1000));
            var mono = new float[lead + chirp + tail];
            double amp = Math.Pow(10, o.LevelDbfs / 20);
            double t = chirp / (double)sampleRate;
            double k = Math.Log(o.EndHz / o.StartHz);
            for (int i = 0; i < chirp; i++)
            {
                double s = i / (double)sampleRate;
                // Balayage exponentiel : f(s) = f0·(f1/f0)^(s/T), phase = 2π·f0·T/ln(f1/f0)·((f1/f0)^(s/T) − 1).
                double phase = 2 * Math.PI * o.StartHz * t / k * (Math.Exp(s / t * k) - 1);
                double g = 1;
                if (i < fade) g = 0.5 - 0.5 * Math.Cos(Math.PI * i / fade);
                else if (i >= chirp - fade) g = 0.5 - 0.5 * Math.Cos(Math.PI * (chirp - 1 - i) / fade);
                mono[lead + i] = (float)(amp * g * Math.Sin(phase));
            }
            _cached = new LatencyCalibrationSignal(sampleRate, o, mono, lead, chirp);
            return _cached;
        }
    }

    /// <summary>
    /// Cherche le balayage dans les premieres trames de sortie (mono) du processus. <paramref name="final"/> : la sortie couvre toute la
    /// plage de recherche, une absence est definitive (introuvable) ; sinon elle demande d'attendre plus de sortie.
    /// </summary>
    public static LatencyCalibrationResult Locate(LatencyCalibrationSignal signal, ReadOnlySpan<float> output, bool final)
    {
        int n = output.Length;
        int sr = signal.SampleRate;
        var o = signal.Options;
        var notYet = final ? CalibrationOutcome.NotFound : CalibrationOutcome.NeedMore;
        if (n < signal.ChirpEnd) return new LatencyCalibrationResult(notYet, 0, 0, "sortie trop courte");

        int m = Fft.NextPow2(n + signal.Frames);
        var yr = new double[m];
        var yi = new double[m];
        for (int i = 0; i < n; i++) yr[i] = output[i];
        var sr0 = new double[m];
        var si = new double[m];
        var reference = signal.Mono;
        for (int i = 0; i < reference.Length; i++) sr0[i] = reference[i];
        Fft.Transform(yr, yi, inverse: false);
        Fft.Transform(sr0, si, inverse: false);

        // Interspectre Y·conj(S) blanchi (phase seule), limite a la bande du balayage : chaque frequence compte autant, quel que soit le
        // gain que le traitement lui a donne.
        double lo = o.StartHz * 0.9, hi = Math.Min(o.EndHz * 1.05, sr / 2.0);
        for (int b = 0; b < m; b++)
        {
            double f = Math.Min(b, m - b) * (double)sr / m;
            if (f < lo || f > hi) { yr[b] = 0; yi[b] = 0; continue; }
            double re = yr[b] * sr0[b] + yi[b] * si[b];
            double im = yi[b] * sr0[b] - yr[b] * si[b];
            double mag = Math.Sqrt(re * re + im * im);
            if (mag < 1e-20) { yr[b] = 0; yi[b] = 0; continue; }
            yr[b] = re / mag;
            yi[b] = im / mag;
        }
        Fft.Transform(yr, yi, inverse: true);
        // r[τ] (τ negatif rabattu en fin de tableau) : la sortie j ressemble au signal j − τ.
        double R(int lag) => Math.Abs(yr[lag >= 0 ? lag : m + lag]);

        int minLag = signal.MinLagFrames;
        int maxLag = Math.Min(signal.MaxLagFrames, n - signal.ChirpStart - sr / 10);
        if (maxLag <= minLag) return new LatencyCalibrationResult(notYet, 0, 0, "sortie trop courte");
        int best = minLag;
        double peak = -1;
        for (int lag = minLag; lag <= maxLag; lag++)
        {
            double v = R(lag);
            if (v > peak) { peak = v; best = lag; }
        }
        if (peak <= 0) return new LatencyCalibrationResult(notYet, 0, 0, "sortie muette");
        // Le balayage entier doit tenir dans la sortie examinee, sinon le pic peut encore changer : attendre plus de sortie.
        if (best + signal.ChirpEnd > n) return new LatencyCalibrationResult(notYet, best, 0, "balayage pas encore entierement sorti");

        int excl = Math.Max(1, o.ExclusionMs * sr / 1000);
        var images = new List<int>();
        double perLn = signal.ChirpFrames / Math.Log(o.EndHz / o.StartHz);
        for (int h = 2; h <= 8; h++) images.Add(best - (int)Math.Round(perLn * Math.Log(h)));
        double second = 0;
        int secondLag = best;
        for (int lag = minLag; lag <= maxLag; lag++)
        {
            if (Math.Abs(lag - best) <= excl) continue;
            bool image = false;
            foreach (int im in images) if (Math.Abs(lag - im) <= excl) { image = true; break; }
            if (image) continue;
            double v = R(lag);
            if (v > second) { second = v; secondLag = lag; }
        }
        double ratio = second <= 0 ? double.PositiveInfinity : peak / second;
        string ms = (best * 1000.0 / sr).ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
        string ratioText = double.IsPositiveInfinity(ratio) ? "∞" : ratio.ToString("F1", System.Globalization.CultureInfo.InvariantCulture);
        if (ratio < o.MinPeakRatio)
            return new LatencyCalibrationResult(notYet, best, ratio, $"pic ambigu ({best} trames, {ratioText} fois le suivant a {secondLag} trames)");
        return new LatencyCalibrationResult(CalibrationOutcome.Found, best, ratio, $"balayage retrouve a {best} trames ({ms} ms), pic {ratioText} fois au-dessus du suivant");
    }
}
