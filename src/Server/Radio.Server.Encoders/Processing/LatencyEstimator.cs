namespace Radio.Server.Encoders.Processing;

/// <summary>
/// Resultat d'une mesure de latence sur la musique : retard en trames, confiance (correlation d'enveloppe), precision (echantillon ou
/// enveloppe), correlation de la forme d'onde au retard retenu.
/// </summary>
public sealed record LatencyEstimate(int LatencyFrames, double Confidence, bool SampleAccurate, string Note, double WaveformCorrelation = 0)
{
    public double LatencyMs(int sampleRate) => LatencyFrames * 1000.0 / sampleRate;
}

/// <summary>
/// Mesure du retard d'un processeur (Stereo Tool) entre son entree et sa sortie, sans rien injecter dans le son : correlation des enveloppes
/// (pas de 32 echantillons, robuste a la compression, a l'ecretage et aux rotations de phase d'un traitement d'antenne) pour le retard grossier,
/// puis correlation de la forme d'onde autour de ce retard pour la precision a l'echantillon quand le traitement la conserve. Un passage
/// silencieux ou trop pauvre ne donne pas de mesure (null) : on garde alors la derniere mesure connue.
/// <para>Depuis le complement ADR-0041 du 2026-10-03, ce n'est plus la mesure de reference : sur une musique tres reguliere (dance, 128 BPM)
/// la correlation a des pics presque egaux a chaque temps et le pic retenu saute d'un temps a l'autre (staging : 216, 23 159, 46 195 trames…).
/// La latence est calibree par un balayage au demarrage (<see cref="LatencyCalibrator"/>) ; cette mesure ne sert plus qu'au diagnostic
/// (verification periodique) et au secours quand la calibration a echoue deux fois.</para>
/// </summary>
public static class LatencyEstimator
{
    public const int Hop = 32;
    /// <summary>Correlation d'enveloppe minimale pour accepter une mesure.</summary>
    public const double MinConfidence = 0.5;
    /// <summary>Niveau RMS minimal (environ −54 dBFS) de l'entree comme de la sortie.</summary>
    public const double MinRms = 0.002;

    public static LatencyEstimate? Estimate(LatencyWindow window)
    {
        var x = window.Input;
        var y = window.Output;
        int maxLag = window.MaxLag - window.MaxLag % Hop;
        int offset = window.MaxLag - maxLag; // la fenetre d'entree commence MaxLag trames avant : on l'aligne sur un multiple du pas
        int w = y.Length - y.Length % Hop;
        if (w < 64 * Hop) return null;
        if (Rms(y, 0, w) < MinRms || Rms(x, offset, x.Length - offset) < MinRms) return null;

        // Enveloppes : moyenne des valeurs absolues par pas de Hop.
        int ny = w / Hop;
        var ey = new double[ny];
        for (int i = 0; i < ny; i++) ey[i] = MeanAbs(y, i * Hop, Hop);
        int nx = (x.Length - offset) / Hop;
        var ex = new double[nx];
        for (int i = 0; i < nx; i++) ex[i] = MeanAbs(x, offset + i * Hop, Hop);

        // y[j] correspond a x[j + MaxLag - L] ; pour L = c * Hop, ey[i] correspond a ex[i + maxLag/Hop - c].
        int lags = maxLag / Hop;
        double meanY = 0;
        foreach (var v in ey) meanY += v;
        meanY /= ny;
        double varY = 0;
        foreach (var v in ey) varY += (v - meanY) * (v - meanY);
        if (varY <= 1e-18) return null;
        var corr = new double[lags + 1];
        for (int c = 0; c <= lags; c++)
        {
            int start = lags - c;
            if (start + ny > nx) { corr[c] = double.MinValue; continue; }
            double meanX = 0;
            for (int i = 0; i < ny; i++) meanX += ex[start + i];
            meanX /= ny;
            double cov = 0, varX = 0;
            for (int i = 0; i < ny; i++)
            {
                double dx = ex[start + i] - meanX;
                cov += dx * (ey[i] - meanY);
                varX += dx * dx;
            }
            corr[c] = varX <= 1e-18 ? 0 : cov / Math.Sqrt(varX * varY);
        }
        int best = 0;
        for (int c = 1; c <= lags; c++) if (corr[c] > corr[best]) best = c;
        double peak = corr[best];
        if (peak < MinConfidence) return null;
        // Pic distinct : le meilleur retard hors voisinage (± 4 pas) doit etre nettement en dessous.
        double second = double.MinValue;
        for (int c = 0; c <= lags; c++) if (Math.Abs(c - best) > 4 && corr[c] > second) second = corr[c];
        if (second != double.MinValue && peak - second < 0.02) return null;

        // Affinage a l'echantillon : correlation de la forme d'onde entre L0 - Hop et L0 + Hop, sur la partie la plus forte de la fenetre.
        int coarse = best * Hop;
        int seg = Math.Min(w, window.SampleRate / 2);
        int segStart = LoudestSegment(y, w, seg);
        double bestAbs = -1;
        int bestLag = coarse;
        for (int lag = Math.Max(0, coarse - Hop); lag <= Math.Min(window.MaxLag, coarse + Hop); lag++)
        {
            int xs = segStart + window.MaxLag - lag;
            if (xs < 0 || xs + seg > x.Length) continue;
            double sxy = 0, sxx = 0, syy = 0;
            for (int j = 0; j < seg; j++)
            {
                double a = x[xs + j], b = y[segStart + j];
                sxy += a * b; sxx += a * a; syy += b * b;
            }
            double r = sxx <= 0 || syy <= 0 ? 0 : Math.Abs(sxy) / Math.Sqrt(sxx * syy);
            if (r > bestAbs) { bestAbs = r; bestLag = lag; }
        }
        bool sampleAccurate = bestAbs >= 0.5;
        int latency = sampleAccurate ? bestLag : coarse;
        return new LatencyEstimate(latency, peak, sampleAccurate,
            sampleAccurate ? $"forme d'onde (r = {bestAbs:F2}), enveloppe {peak:F2}" : $"enveloppe seule ({peak:F2}, ± {Hop / 2} échantillons)", Math.Max(0, bestAbs));
    }

    private static double MeanAbs(float[] a, int start, int count)
    {
        double s = 0;
        for (int i = start; i < start + count; i++) s += Math.Abs(a[i]);
        return s / count;
    }

    private static double Rms(float[] a, int start, int count)
    {
        if (count <= 0) return 0;
        double s = 0;
        for (int i = start; i < start + count; i++) s += a[i] * (double)a[i];
        return Math.Sqrt(s / count);
    }

    private static int LoudestSegment(float[] y, int w, int seg)
    {
        if (seg >= w) return 0;
        int bestStart = 0;
        double bestEnergy = -1;
        int step = Math.Max(Hop, seg / 4);
        for (int s = 0; s + seg <= w; s += step)
        {
            double e = 0;
            for (int j = s; j < s + seg; j += 8) e += y[j] * (double)y[j];
            if (e > bestEnergy) { bestEnergy = e; bestStart = s; }
        }
        return bestStart;
    }
}
