using System.Globalization;

namespace Radio.FakeStereoTool;

/// <summary>
/// Reglages du traitement du faux Stereo Tool (fichier partage par le faux binaire et par les tests en temps simule de Radio.Tests).
/// Defaut : retard pur et gain, comme avant. Le reste imite un traitement d'antenne brutal : attaque (Drive), compresseur rapide
/// (seuil, taux), ecretage dur (Clip), sortie muette au debut (MuteFrames : balayage de calibration detruit) et, pour imiter ce que l'on
/// soupconne de -l, remplissage par du silence quand l'entree arrive en retard (PadLateMs, gere par l'appelant qui connait l'heure).
/// Wobble : gain qui flotte lentement (± Wobble, valeur pseudo-aleatoire tous les 100 ms, lissee), comme un AGC pilote par le reste du
/// programme ; il ne doit rien changer a la calibration mais suffit a faire hesiter la mesure sur la musique d'un temps a l'autre.
/// </summary>
public sealed record FakeProcessingSettings(
    int DelayFrames = 0,
    float Gain = 1f,
    float Drive = 1f,
    float Clip = 0f,
    float CompThreshold = 0f,
    float CompRatio = 4f,
    int MuteFrames = 0,
    int PadLateMs = 0,
    int PadFrames = 1024,
    float Wobble = 0f,
    int SampleRate = 48000)
{
    /// <summary>Lecture depuis les variables d'environnement FAKE_ST_* (faux binaire).</summary>
    public static FakeProcessingSettings FromEnvironment(int sampleRate, int padFrames)
    {
        return new FakeProcessingSettings(
            DelayFrames: Int("FAKE_ST_DELAY_FRAMES", 0),
            Gain: Float("FAKE_ST_GAIN", 1f),
            Drive: Float("FAKE_ST_DRIVE", 1f),
            Clip: Float("FAKE_ST_CLIP", 0f),
            CompThreshold: Float("FAKE_ST_COMP_THRESHOLD", 0f),
            CompRatio: Float("FAKE_ST_COMP_RATIO", 4f),
            MuteFrames: Int("FAKE_ST_MUTE_FRAMES", 0),
            PadLateMs: Int("FAKE_ST_PAD_LATE_MS", 0),
            PadFrames: padFrames,
            Wobble: Float("FAKE_ST_WOBBLE", 0f),
            SampleRate: sampleRate);

        static int Int(string name, int fallback) => int.TryParse(Environment.GetEnvironmentVariable(name), NumberStyles.Integer, CultureInfo.InvariantCulture, out var v) ? v : fallback;
        static float Float(string name, float fallback) => float.TryParse(Environment.GetEnvironmentVariable(name), NumberStyles.Float, CultureInfo.InvariantCulture, out var v) ? v : fallback;
    }

    /// <summary>Variables d'environnement equivalentes (pour lancer le faux binaire avec ces reglages).</summary>
    public IReadOnlyDictionary<string, string> ToEnvironment() => new Dictionary<string, string>
    {
        ["FAKE_ST_DELAY_FRAMES"] = DelayFrames.ToString(CultureInfo.InvariantCulture),
        ["FAKE_ST_GAIN"] = Gain.ToString(CultureInfo.InvariantCulture),
        ["FAKE_ST_DRIVE"] = Drive.ToString(CultureInfo.InvariantCulture),
        ["FAKE_ST_CLIP"] = Clip.ToString(CultureInfo.InvariantCulture),
        ["FAKE_ST_COMP_THRESHOLD"] = CompThreshold.ToString(CultureInfo.InvariantCulture),
        ["FAKE_ST_COMP_RATIO"] = CompRatio.ToString(CultureInfo.InvariantCulture),
        ["FAKE_ST_MUTE_FRAMES"] = MuteFrames.ToString(CultureInfo.InvariantCulture),
        ["FAKE_ST_PAD_LATE_MS"] = PadLateMs.ToString(CultureInfo.InvariantCulture),
        ["FAKE_ST_WOBBLE"] = Wobble.ToString(CultureInfo.InvariantCulture),
    };

    /// <summary>Traitement brutal type « dance » : attaque x6, compresseur 8:1 rapide, ecretage dur a 0,5, gain 0,9.</summary>
    public static FakeProcessingSettings Heavy(int delayFrames) => new(delayFrames, Gain: 0.9f, Drive: 6f, Clip: 0.5f, CompThreshold: 0.25f, CompRatio: 8f);
}

/// <summary>
/// Traitement du faux Stereo Tool, stereo lie, trame par trame : attaque, compresseur (enveloppe crete, attaque 1 ms, relachement 80 ms),
/// ecretage, gain, puis ligne a retard de <see cref="FakeProcessingSettings.DelayFrames"/> trames (des zeros d'abord). Conserve le nombre
/// d'echantillons : autant de trames en sortie qu'en entree, sauf <see cref="Pad"/> (remplissage par du silence, qui en ajoute).
/// </summary>
public sealed class FakeProcessing
{
    private readonly FakeProcessingSettings _s;
    private readonly int _channels;
    private readonly float[] _line;
    private int _lineHead;
    private readonly double _attack, _release;
    private double _env;
    private long _outFrames;

    public FakeProcessing(FakeProcessingSettings settings, int channels = 2)
    {
        _s = settings;
        _channels = channels;
        _line = new float[Math.Max(1, settings.DelayFrames) * channels];
        _attack = Math.Exp(-1.0 / (0.001 * settings.SampleRate));
        _release = Math.Exp(-1.0 / (0.080 * settings.SampleRate));
    }

    public FakeProcessingSettings Settings => _s;
    /// <summary>Trames rendues depuis le debut (remplissage compris).</summary>
    public long OutputFrames => _outFrames;

    /// <summary>Traite des trames entrelacees ; ecrit exactement autant d'echantillons dans <paramref name="output"/>.</summary>
    public void Process(ReadOnlySpan<float> input, Span<float> output)
    {
        int frames = input.Length / _channels;
        Span<float> frame = stackalloc float[_channels];
        for (int f = 0; f < frames; f++)
        {
            double peak = 0;
            for (int c = 0; c < _channels; c++)
            {
                frame[c] = input[f * _channels + c] * _s.Drive;
                peak = Math.Max(peak, Math.Abs(frame[c]));
            }
            double g = 1;
            if (_s.CompThreshold > 0)
            {
                _env = peak > _env ? _attack * _env + (1 - _attack) * peak : _release * _env + (1 - _release) * peak;
                if (_env > _s.CompThreshold) g = _s.CompThreshold * Math.Pow(_env / _s.CompThreshold, 1.0 / _s.CompRatio) / _env;
            }
            bool mute = _outFrames < _s.MuteFrames;
            float wobble = _s.Wobble > 0 ? (float)(1 + _s.Wobble * Wander(_outFrames)) : 1f;
            for (int c = 0; c < _channels; c++)
            {
                double v = frame[c] * g;
                if (_s.Clip > 0) v = Math.Clamp(v, -_s.Clip, _s.Clip);
                float processed = (float)(v * _s.Gain);
                float delayed;
                if (_s.DelayFrames > 0)
                {
                    int at = _lineHead * _channels + c;
                    delayed = _line[at];
                    _line[at] = processed;
                }
                else delayed = processed;
                output[f * _channels + c] = mute ? 0f : delayed * wobble;
            }
            if (_s.DelayFrames > 0) _lineHead = (_lineHead + 1) % _s.DelayFrames;
            _outFrames++;
        }
    }

    /// <summary>Remplissage : <paramref name="frames"/> trames de silence ajoutees a la sortie (ce que l'on soupconne de -l quand l'entree tarde).</summary>
    public void Pad(Span<float> output, int frames)
    {
        output[..(frames * _channels)].Clear();
        _outFrames += frames;
    }

    /// <summary>Valeur lissee dans [−1, 1] a l'index de sortie <paramref name="o"/> : interpolation entre des valeurs tirees tous les 100 ms.</summary>
    private double Wander(long o)
    {
        int seg = Math.Max(1, _s.SampleRate / 10);
        long s = o / seg;
        double frac = (o - s * seg) / (double)seg;
        return Rand(s) * (1 - frac) + Rand(s + 1) * frac;
    }

    private static double Rand(long k)
    {
        ulong z = (ulong)k * 0x9E3779B97F4A7C15UL + 0x632BE59BD9B4E019UL;
        z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9UL;
        z = (z ^ (z >> 27)) * 0x94D049BB133111EBUL;
        z ^= z >> 31;
        return (z % 20001) / 10000.0 - 1.0;
    }
}
