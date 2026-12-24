namespace Radio.Audio.Analysis;

/// <summary>
/// Mesure EBU R128 / ITU-R BS.1770-4 : loudness integree (gating absolu -70 LUFS, relatif -10 LU),
/// loudness range (LRA, fenetres 3 s, gating relatif -20 LU), pic echantillon et true peak (sur-echantillonnage x4).
/// Traitement en flux : appeler <see cref="Process"/> par blocs, puis lire les resultats.
/// Hors chemin temps reel (scan) : les allocations sont libres.
/// </summary>
public sealed class LoudnessMeter
{
    private readonly int _rate;
    private readonly int _channels;
    private readonly Biquad[] _shelf;
    private readonly Biquad[] _highPass;

    // Blocs de 400 ms, pas de 100 ms (recouvrement 75 %).
    private readonly int _hopFrames;
    private readonly double[] _hopSumSquares;      // somme des carres par canal pour le hop courant
    private int _hopFill;
    private readonly List<double> _hopEnergies = new(); // energie moyenne (toutes voies ponderees) de chaque hop de 100 ms

    // True peak : sur-echantillonnage x4 par interpolation FIR (12 taps par phase, fenetre de Hann).
    private readonly float[][] _history;
    private readonly int _hist = 12;
    private double _samplePeak;
    private double _truePeak;
    private long _frames;

    private static readonly double[][] TpPhases = BuildPhases(4, 12);

    public LoudnessMeter(int sampleRate, int channels)
    {
        if (channels is < 1 or > 5) throw new ArgumentOutOfRangeException(nameof(channels));
        _rate = sampleRate;
        _channels = channels;
        _hopFrames = Math.Max(1, sampleRate / 10);
        _hopSumSquares = new double[channels];
        _shelf = new Biquad[channels];
        _highPass = new Biquad[channels];
        (double[] b1, double[] a1, double[] b2, double[] a2) = KWeighting(sampleRate);
        for (int c = 0; c < channels; c++)
        {
            _shelf[c] = new Biquad(b1, a1);
            _highPass[c] = new Biquad(b2, a2);
        }
        _history = new float[channels][];
        for (int c = 0; c < channels; c++) _history[c] = new float[_hist];
    }

    public long Frames => _frames;
    public TimeSpan Duration => TimeSpan.FromSeconds(_frames / (double)_rate);

    /// <summary>Traite un bloc interleave.</summary>
    public void Process(ReadOnlySpan<float> interleaved, int frames)
    {
        int ch = _channels;
        for (int f = 0; f < frames; f++)
        {
            for (int c = 0; c < ch; c++)
            {
                float x = interleaved[f * ch + c];
                double ax = Math.Abs(x);
                if (ax > _samplePeak) _samplePeak = ax;
                TruePeakStep(c, x);

                double y = _highPass[c].Process(_shelf[c].Process(x));
                _hopSumSquares[c] += y * y;
            }
            if (++_hopFill == _hopFrames) FlushHop();
        }
        _frames += frames;
    }

    private void FlushHop()
    {
        double e = 0;
        for (int c = 0; c < _channels; c++)
        {
            e += ChannelWeight(c) * _hopSumSquares[c] / _hopFrames;
            _hopSumSquares[c] = 0;
        }
        _hopEnergies.Add(e);
        _hopFill = 0;
    }

    private static double ChannelWeight(int c) => c >= 3 ? 1.41 : 1.0; // Ls / Rs a +1.5 dB (5.0), LFE exclu en amont

    private void TruePeakStep(int c, float x)
    {
        var h = _history[c];
        Array.Copy(h, 1, h, 0, _hist - 1);
        h[_hist - 1] = x;
        for (int p = 0; p < TpPhases.Length; p++)
        {
            var taps = TpPhases[p];
            double acc = 0;
            for (int i = 0; i < _hist; i++) acc += taps[i] * h[i];
            double a = Math.Abs(acc);
            if (a > _truePeak) _truePeak = a;
        }
    }

    // ------------------------------------------------------------------
    // Resultats
    // ------------------------------------------------------------------

    /// <summary>Loudness integree en LUFS, ou -infini si tout est sous le gate absolu.</summary>
    public double IntegratedLufs
    {
        get
        {
            var blocks = BlockEnergies(4); // 400 ms = 4 hops
            if (blocks.Count == 0) return double.NegativeInfinity;
            const double absGate = -70.0;
            var above = blocks.Where(z => ToLufs(z) > absGate).ToList();
            if (above.Count == 0) return double.NegativeInfinity;
            double relGate = ToLufs(above.Average()) - 10.0;
            var gated = above.Where(z => ToLufs(z) > relGate).ToList();
            if (gated.Count == 0) return double.NegativeInfinity;
            return ToLufs(gated.Average());
        }
    }

    /// <summary>Loudness range en LU (EBU Tech 3342).</summary>
    public double LoudnessRangeLu
    {
        get
        {
            var st = BlockEnergies(30, hopStep: 10); // fenetres 3 s, pas 1 s
            if (st.Count < 2) return 0;
            var above = st.Select(ToLufs).Where(l => l > -70.0).ToList();
            if (above.Count < 2) return 0;
            double relGate = ToLufs(st.Where(z => ToLufs(z) > -70.0).Average()) - 20.0;
            var gated = above.Where(l => l > relGate).OrderBy(l => l).ToList();
            if (gated.Count < 2) return 0;
            return Percentile(gated, 0.95) - Percentile(gated, 0.10);
        }
    }

    public double SamplePeakDbfs => _samplePeak <= 0 ? double.NegativeInfinity : 20 * Math.Log10(_samplePeak);
    public double TruePeakDbtp => Math.Max(SamplePeakDbfs, _truePeak <= 0 ? double.NegativeInfinity : 20 * Math.Log10(_truePeak));

    /// <summary>ReplayGain 2.0 : reference -18 LUFS.</summary>
    public double ReplayGainDb => double.IsNegativeInfinity(IntegratedLufs) ? 0 : Math.Round(-18.0 - IntegratedLufs, 2);

    private List<double> BlockEnergies(int hopsPerBlock, int hopStep = 1)
    {
        var list = new List<double>();
        for (int start = 0; start + hopsPerBlock <= _hopEnergies.Count; start += hopStep)
        {
            double sum = 0;
            for (int i = 0; i < hopsPerBlock; i++) sum += _hopEnergies[start + i];
            list.Add(sum / hopsPerBlock);
        }
        return list;
    }

    private static double ToLufs(double meanSquare) => meanSquare <= 0 ? double.NegativeInfinity : -0.691 + 10 * Math.Log10(meanSquare);

    private static double Percentile(List<double> sorted, double p)
    {
        double idx = p * (sorted.Count - 1);
        int lo = (int)Math.Floor(idx), hi = (int)Math.Ceiling(idx);
        return sorted[lo] + (sorted[hi] - sorted[lo]) * (idx - lo);
    }

    // ------------------------------------------------------------------
    // Filtres
    // ------------------------------------------------------------------

    /// <summary>Coefficients du filtre K (pre-filtre en plateau + passe-haut) pour une frequence quelconque (derivation libebur128).</summary>
    internal static (double[] b1, double[] a1, double[] b2, double[] a2) KWeighting(int fs)
    {
        double f0 = 1681.974450955533, G = 3.999843853973347, Q = 0.7071752369554196;
        double K = Math.Tan(Math.PI * f0 / fs);
        double Vh = Math.Pow(10.0, G / 20.0);
        double Vb = Math.Pow(Vh, 0.4996667741545416);
        double a0 = 1.0 + K / Q + K * K;
        double[] b1 = { (Vh + Vb * K / Q + K * K) / a0, 2.0 * (K * K - Vh) / a0, (Vh - Vb * K / Q + K * K) / a0 };
        double[] a1 = { 1.0, 2.0 * (K * K - 1.0) / a0, (1.0 - K / Q + K * K) / a0 };

        f0 = 38.13547087602444; Q = 0.5003270373238773;
        K = Math.Tan(Math.PI * f0 / fs);
        double[] b2 = { 1.0, -2.0, 1.0 };
        double[] a2 = { 1.0, 2.0 * (K * K - 1.0) / (1.0 + K / Q + K * K), (1.0 - K / Q + K * K) / (1.0 + K / Q + K * K) };
        return (b1, a1, b2, a2);
    }

    private static double[][] BuildPhases(int factor, int taps)
    {
        var phases = new double[factor][];
        for (int p = 0; p < factor; p++)
        {
            var h = new double[taps];
            double sum = 0;
            for (int i = 0; i < taps; i++)
            {
                double t = i - (taps - 1) / 2.0 - (double)p / factor; // decalage fractionnaire (vers le passe)
                double sinc = t == 0 ? 1.0 : Math.Sin(Math.PI * t) / (Math.PI * t);
                double win = 0.5 * (1 - Math.Cos(2 * Math.PI * (i + 0.5) / taps));
                h[i] = sinc * win;
                sum += h[i];
            }
            for (int i = 0; i < taps; i++) h[i] /= sum; // gain DC unitaire
            phases[p] = h;
        }
        return phases;
    }

    private sealed class Biquad
    {
        private readonly double _b0, _b1, _b2, _a1, _a2;
        private double _z1, _z2;

        public Biquad(double[] b, double[] a)
        {
            _b0 = b[0]; _b1 = b[1]; _b2 = b[2]; _a1 = a[1]; _a2 = a[2];
        }

        public double Process(double x)
        {
            // Forme directe II transposee
            double y = _b0 * x + _z1;
            _z1 = _b1 * x - _a1 * y + _z2;
            _z2 = _b2 * x - _a2 * y;
            return y;
        }
    }
}
