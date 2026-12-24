namespace Radio.Audio.Analysis;

public sealed record CueDetectorOptions(
    double SilenceThresholdDbfs = -50.0,
    double OutroDropDb = 9.0,
    double MaxOutroSeconds = 15.0,
    double MinOutroSeconds = 0.5,
    double FadeInDropDb = 9.0,
    double MaxFadeInSeconds = 8.0,
    /// <summary>Duree de l'extrait « hook » propose (teasers, jingles de programmation).</summary>
    double HookSeconds = 10.0);

public sealed record CueDetection(
    int CueInMs,
    int CueOutMs,
    int? SegueMs,
    int? OutroStartMs,
    int? FadeInEndMs,
    double SilenceThresholdDbfs,
    /// <summary>Hook propose : fenetre de HookSeconds la plus energique du titre (RMS 1 s), hors intro et outro ; null si le titre est trop court.</summary>
    int? HookInMs = null,
    int? HookOutMs = null);

/// <summary>
/// Detection des points de montage par analyse de niveau, en flux, par blocs de 10 ms :
///  - cue-in  : premier bloc dont le pic depasse le seuil de silence ;
///  - cue-out : fin du dernier bloc au-dessus du seuil ;
///  - outro / segue : dernier instant ou le niveau RMS (fenetre 1 s) reste a moins de OutroDropDb sous le
///    niveau RMS de croisiere du titre ; borne a MaxOutroSeconds avant le cue-out. Le segue = debut d'outro ;
///  - fade-in : premier instant ou le RMS 1 s atteint le niveau de croisiere - FadeInDropDb (null si immediat).
/// L'intro (ramp) n'est pas detectable par le niveau seul : elle reste a saisir dans l'editeur de cue.
/// </summary>
public sealed class CueDetector
{
    private readonly int _rate;
    private readonly int _channels;
    private readonly CueDetectorOptions _opt;
    private readonly int _blockFrames;
    private readonly List<float> _blockPeaks = new();
    private readonly List<double> _blockMs = new(); // moyenne des carres par bloc
    private float _curPeak;
    private double _curSum;
    private int _curFill;

    public CueDetector(int sampleRate, int channels, CueDetectorOptions? options = null)
    {
        _rate = sampleRate;
        _channels = channels;
        _opt = options ?? new CueDetectorOptions();
        _blockFrames = Math.Max(1, sampleRate / 100);
    }

    public void Process(ReadOnlySpan<float> interleaved, int frames)
    {
        int ch = _channels;
        for (int f = 0; f < frames; f++)
        {
            double mono = 0;
            for (int c = 0; c < ch; c++)
            {
                float v = interleaved[f * ch + c];
                float a = v < 0 ? -v : v;
                if (a > _curPeak) _curPeak = a;
                mono += v;
            }
            mono /= ch;
            _curSum += mono * mono;
            if (++_curFill == _blockFrames) Flush();
        }
    }

    private void Flush()
    {
        _blockPeaks.Add(_curPeak);
        _blockMs.Add(_curSum / _blockFrames);
        _curPeak = 0; _curSum = 0; _curFill = 0;
    }

    public CueDetection Result()
    {
        if (_curFill > 0) Flush();
        int n = _blockPeaks.Count;
        int blockMs = 1000 / 100;
        if (n == 0) return new CueDetection(0, 0, null, null, null, _opt.SilenceThresholdDbfs);

        float thr = (float)Math.Pow(10, _opt.SilenceThresholdDbfs / 20);
        int first = 0; while (first < n && _blockPeaks[first] < thr) first++;
        int last = n - 1; while (last >= 0 && _blockPeaks[last] < thr) last--;
        if (first >= n || last < 0) return new CueDetection(0, n * blockMs, null, null, null, _opt.SilenceThresholdDbfs);

        int cueIn = first * blockMs;
        int cueOut = (last + 1) * blockMs;

        // RMS glissant 1 s (100 blocs) sur la zone utile.
        int win = 100;
        var rmsDb = new double[n];
        double acc = 0;
        for (int i = 0; i < n; i++)
        {
            acc += _blockMs[i];
            if (i >= win) acc -= _blockMs[i - win];
            int len = Math.Min(i + 1, win);
            rmsDb[i] = acc / len <= 1e-12 ? -120 : 10 * Math.Log10(acc / len);
        }

        // Niveau de croisiere : mediane du RMS entre cue-in et cue-out.
        var body = new List<double>();
        for (int i = first; i <= last; i++) body.Add(rmsDb[i]);
        body.Sort();
        double cruise = body[body.Count / 2];

        // Outro : dernier bloc dont le RMS 1 s est >= cruise - OutroDropDb.
        int? outroStart = null, segue = null;
        int lastLoud = last;
        while (lastLoud > first && rmsDb[lastLoud] < cruise - _opt.OutroDropDb) lastLoud--;
        double outroSec = (last - lastLoud) * blockMs / 1000.0;
        if (outroSec >= _opt.MinOutroSeconds)
        {
            outroSec = Math.Min(outroSec, _opt.MaxOutroSeconds);
            outroStart = cueOut - (int)Math.Round(outroSec * 1000);
            segue = outroStart;
        }

        // Fade-in : premier bloc ou le RMS 1 s atteint cruise - FadeInDropDb (seulement si ce n'est pas quasi immediat).
        int? fadeInEnd = null;
        int firstLoud = first;
        while (firstLoud < last && rmsDb[firstLoud] < cruise - _opt.FadeInDropDb) firstLoud++;
        double fadeSec = (firstLoud - first) * blockMs / 1000.0;
        if (fadeSec >= 1.0 && fadeSec <= _opt.MaxFadeInSeconds) fadeInEnd = firstLoud * blockMs;

        // Hook : fenetre glissante de HookSeconds la plus forte (somme des RMS 1 s), entre le fade-in et l'outro ;
        // un titre plus court que 3 fenetres ne propose rien (l'extrait serait le titre entier).
        int? hookIn = null, hookOut = null;
        int hookBlocks = (int)Math.Round(_opt.HookSeconds * 1000 / blockMs);
        int zoneStart = firstLoud, zoneEnd = outroStart is { } os ? os / blockMs : last;
        if (hookBlocks > 0 && zoneEnd - zoneStart >= hookBlocks * 3)
        {
            double best = double.NegativeInfinity, sum = 0;
            int bestStart = zoneStart;
            for (int i = zoneStart; i < zoneEnd; i++)
            {
                sum += rmsDb[i];
                if (i - zoneStart >= hookBlocks) sum -= rmsDb[i - hookBlocks];
                if (i - zoneStart >= hookBlocks - 1 && sum > best) { best = sum; bestStart = i - hookBlocks + 1; }
            }
            // Alignement sur la seconde : un depart de hook en plein milieu d'une mesure sonne rarement bien ; l'operateur affine.
            hookIn = bestStart * blockMs / 1000 * 1000;
            hookOut = Math.Min(cueOut, hookIn.Value + (int)(_opt.HookSeconds * 1000));
        }

        return new CueDetection(cueIn, cueOut, segue, outroStart, fadeInEnd, _opt.SilenceThresholdDbfs, hookIn, hookOut);
    }
}
