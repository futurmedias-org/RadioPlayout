using Radio.Audio.Mixing;

namespace Radio.Audio.Recording;

/// <summary>
/// Reglages de la chaine voix. Les valeurs par defaut conviennent a un micro de studio deja pre-amplifie
/// (voix autour de -18 dBFS). Tout etage se debranche individuellement (tests, reglages fins).
/// </summary>
public sealed record VoiceProcessorSettings(
    /// <summary>Coupe-bas 2e ordre (Butterworth) ; 0 ou moins = pas de filtre.</summary>
    double HighPassHz = 80,
    bool GateEnabled = true,
    /// <summary>Le gate s'ouvre a ce niveau crete et se referme 6 dB plus bas (hysteresis).</summary>
    double GateThresholdDbfs = -45,
    double GateAttackMs = 5,
    double GateHoldMs = 150,
    double GateReleaseMs = 100,
    /// <summary>Attenuation gate ferme : -40 dB par defaut, double.NegativeInfinity = coupure totale.</summary>
    double GateFloorDb = -40,
    bool CompressorEnabled = true,
    double CompressorThresholdDbfs = -18,
    /// <summary>Ratio n:1, 2 a 4 pour une voix parlee.</summary>
    double CompressorRatio = 3,
    double CompressorAttackMs = 10,
    double CompressorReleaseMs = 120,
    /// <summary>Largeur totale du genou doux en dB (0 = genou dur).</summary>
    double CompressorKneeDb = 6,
    double MakeupGainDb = 4,
    bool LimiterEnabled = true,
    double LimiterCeilingDbfs = -1,
    double LimiterReleaseMs = 80)
{
    public static readonly VoiceProcessorSettings Default = new();

    /// <summary>Chaine transparente : ni gate, ni compression, ni limiteur, ni filtre (mesure, tests).</summary>
    public static readonly VoiceProcessorSettings Bypass = new(HighPassHz: 0, GateEnabled: false, CompressorEnabled: false, LimiterEnabled: false, MakeupGainDb: 0);
}

/// <summary>
/// Traitement de voix pour l'enregistrement (voice tracking) : coupe-bas ~80 Hz, noise gate, compresseur leger a
/// genou doux, limiteur de securite. Etage <see cref="IDspStage"/> reutilisable dans n'importe quelle chaine.
/// Contrat RT : <see cref="Process"/> n'alloue pas, ne verrouille pas ; les detecteurs travaillent par frame
/// (crete sur les canaux), la conversion en dB et le gain se calculent une fois par frame, pas par canal.
/// Les mesures (<see cref="PeakDbfs"/>, <see cref="GainReductionDb"/>, <see cref="GateOpen"/>) sont ecrites
/// en fin de bloc et lues en volatile par l'UI.
/// </summary>
public sealed class VoiceProcessor : IDspStage
{
    private const float MinLevel = 1e-6f; // -120 dBFS : plancher des detecteurs

    private readonly SoftLimiterStage _limiter;
    private VoiceProcessorSettings _settings;
    private int _sampleRate = 48000;
    private int _channels;

    // Coupe-bas (biquad, forme directe I), un etat par canal.
    private bool _hpEnabled;
    private float _b0, _b1, _b2, _a1, _a2;
    private float[] _hpX1 = [], _hpX2 = [], _hpY1 = [], _hpY2 = [];

    // Gate
    private bool _gateEnabled;
    private float _gateOpenLin, _gateCloseLin, _gateFloorLin;
    private float _gateAttackCoef, _gateReleaseCoef, _gateDetectorDecay;
    private int _gateHoldFrames;
    private float _gateEnv;
    private float _gateGain = 1f;
    private bool _gateIsOpen;
    private int _gateHoldRemaining;

    // Compresseur
    private bool _compEnabled;
    private float _compThresholdDb, _compSlope, _compKneeDb;
    private float _compAttackCoef, _compReleaseCoef, _compEnvDecay;
    private float _compEnv;
    private float _compGrDb; // reduction lissee, dB positifs
    private float _makeupLin = 1f;

    private bool _limiterEnabled;

    // Mesures (RT ecrit, UI lit)
    private float _inputPeak;
    private float _compReductionDb;
    private int _gateOpenFlag;

    public VoiceProcessor(VoiceProcessorSettings? settings = null)
    {
        _settings = settings ?? VoiceProcessorSettings.Default;
        _limiter = new SoftLimiterStage(_settings.LimiterCeilingDbfs, _settings.LimiterReleaseMs);
        ApplySettings();
        ResetState();
    }

    /// <summary>Etat de depart : gate ferme au plancher, detecteurs a zero.</summary>
    private void ResetState()
    {
        _gateEnv = 0f; _gateGain = _gateFloorLin; _gateIsOpen = false; _gateHoldRemaining = 0;
        _compEnv = 0f; _compGrDb = 0f;
    }

    public string Name => "Voix";

    public VoiceProcessorSettings Settings => _settings;

    /// <summary>Crete de l'entree du dernier bloc en dBFS (-inf = silence numerique).</summary>
    public double PeakDbfs => ToDbfs(Volatile.Read(ref _inputPeak));

    /// <summary>Reduction de gain courante en fin de bloc (compresseur + limiteur), dB positifs, 0 = aucune.</summary>
    public double GainReductionDb => Volatile.Read(ref _compReductionDb) + (_limiterEnabled ? _limiter.GainReductionDb : 0);

    public bool GateOpen => Volatile.Read(ref _gateOpenFlag) == 1;

    /// <summary>Change les reglages a chaud (hors RT). L'etat des detecteurs est conserve.</summary>
    public void Configure(VoiceProcessorSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        _settings = settings;
        _limiter.CeilingDbfs = settings.LimiterCeilingDbfs;
        ApplySettings();
    }

    public void Prepare(AudioFormat format)
    {
        _sampleRate = format.SampleRate;
        _channels = format.Channels;
        _limiter.Prepare(format);
        _hpX1 = new float[format.Channels];
        _hpX2 = new float[format.Channels];
        _hpY1 = new float[format.Channels];
        _hpY2 = new float[format.Channels];
        ApplySettings();
        ResetState();
    }

    private void ApplySettings()
    {
        var s = _settings;
        double rate = _sampleRate;

        // Coupe-bas : Butterworth 2e ordre (RBJ), Q = 1/sqrt(2).
        _hpEnabled = s.HighPassHz > 0 && s.HighPassHz < rate / 2;
        if (_hpEnabled)
        {
            double w0 = 2 * Math.PI * s.HighPassHz / rate;
            double cos = Math.Cos(w0), sin = Math.Sin(w0);
            double alpha = sin / (2 * 0.70710678);
            double a0 = 1 + alpha;
            _b0 = (float)((1 + cos) / 2 / a0);
            _b1 = (float)(-(1 + cos) / a0);
            _b2 = (float)((1 + cos) / 2 / a0);
            _a1 = (float)(-2 * cos / a0);
            _a2 = (float)((1 - alpha) / a0);
        }

        _gateEnabled = s.GateEnabled;
        _gateOpenLin = DbToLin(s.GateThresholdDbfs);
        _gateCloseLin = DbToLin(s.GateThresholdDbfs - 6);
        _gateFloorLin = double.IsNegativeInfinity(s.GateFloorDb) ? 0f : DbToLin(Math.Min(0, s.GateFloorDb));
        _gateAttackCoef = OnePole(s.GateAttackMs, rate);
        _gateReleaseCoef = OnePole(s.GateReleaseMs, rate);
        _gateDetectorDecay = 1f - OnePole(20, rate); // memoire crete de 20 ms
        _gateHoldFrames = (int)Math.Max(0, s.GateHoldMs * rate / 1000);

        _compEnabled = s.CompressorEnabled;
        _compThresholdDb = (float)s.CompressorThresholdDbfs;
        double ratio = Math.Max(1, s.CompressorRatio);
        _compSlope = (float)(1 / ratio - 1); // dB de sortie par dB au-dessus du seuil, negatif
        _compKneeDb = (float)Math.Max(0, s.CompressorKneeDb);
        _compAttackCoef = OnePole(s.CompressorAttackMs, rate);
        _compReleaseCoef = OnePole(s.CompressorReleaseMs, rate);
        _compEnvDecay = 1f - OnePole(s.CompressorReleaseMs, rate); // memoire crete du detecteur = relachement
        _makeupLin = DbToLin(s.MakeupGainDb);

        _limiterEnabled = s.LimiterEnabled;
    }

    /// <summary>Coefficient d'un lissage exponentiel atteignant 63 % de l'ecart en <paramref name="ms"/>.</summary>
    private static float OnePole(double ms, double rate)
        => ms <= 0 ? 1f : (float)(1 - Math.Exp(-1.0 / (ms * 0.001 * rate)));

    private static float DbToLin(double db) => (float)Math.Pow(10, db / 20);

    private static double ToDbfs(float linear) => linear <= 0f ? double.NegativeInfinity : 20 * Math.Log10(linear);

    public void Process(Span<float> interleaved, int frames)
    {
        if (frames <= 0) return;
        int ch = interleaved.Length / frames;
        if (ch <= 0) return;
        int hpCh = Math.Min(ch, _hpX1.Length);
        bool hp = _hpEnabled && hpCh > 0;

        float inputPeak = 0f;
        float gateEnv = _gateEnv, gateGain = _gateGain;
        bool gateOpen = _gateIsOpen;
        int hold = _gateHoldRemaining;
        float compEnv = _compEnv, compGrDb = _compGrDb;
        float makeup = _makeupLin;

        for (int f = 0; f < frames; f++)
        {
            int baseIdx = f * ch;
            float peak = 0f;
            for (int c = 0; c < ch; c++)
            {
                float x = interleaved[baseIdx + c];
                float ax = x < 0 ? -x : x;
                if (ax > inputPeak) inputPeak = ax;
                if (hp && c < hpCh)
                {
                    float y = _b0 * x + _b1 * _hpX1[c] + _b2 * _hpX2[c] - _a1 * _hpY1[c] - _a2 * _hpY2[c];
                    _hpX2[c] = _hpX1[c]; _hpX1[c] = x;
                    _hpY2[c] = _hpY1[c]; _hpY1[c] = y;
                    interleaved[baseIdx + c] = y;
                    x = y;
                    ax = x < 0 ? -x : x;
                }
                if (ax > peak) peak = ax;
            }

            float gain = 1f;

            // --- Gate : detecteur crete a memoire courte, hysteresis, maintien, attaque / relachement sur le gain.
            if (_gateEnabled)
            {
                gateEnv = peak > gateEnv ? peak : gateEnv * _gateDetectorDecay;
                if (gateEnv >= _gateOpenLin) { gateOpen = true; hold = _gateHoldFrames; }
                else if (gateOpen && gateEnv < _gateCloseLin)
                {
                    if (hold > 0) hold--; else gateOpen = false;
                }
                float target = gateOpen ? 1f : _gateFloorLin;
                gateGain += (target - gateGain) * (target > gateGain ? _gateAttackCoef : _gateReleaseCoef);
                gain = gateGain;
            }

            // --- Compresseur (feed-forward) : detecteur crete a memoire (relachement), courbe statique a genou doux,
            //     attaque / relachement appliques a la reduction de gain, puis gain de compensation.
            if (_compEnabled)
            {
                float detected = peak * gain;
                compEnv = detected > compEnv ? detected : compEnv * _compEnvDecay;
                float levelDb = 20f * MathF.Log10(compEnv < MinLevel ? MinLevel : compEnv);
                float over = levelDb - _compThresholdDb;
                float target; // reduction visee, dB positifs
                if (_compKneeDb > 0f && over > -_compKneeDb / 2f && over < _compKneeDb / 2f)
                {
                    float t = over + _compKneeDb / 2f;
                    target = -_compSlope * t * t / (2f * _compKneeDb);
                }
                else target = over > 0f ? -_compSlope * over : 0f;
                compGrDb += (target - compGrDb) * (target > compGrDb ? _compAttackCoef : _compReleaseCoef);
                gain *= compGrDb < 0.001f ? makeup : makeup * MathF.Pow(10f, -compGrDb / 20f);
            }

            if (gain != 1f)
                for (int c = 0; c < ch; c++) interleaved[baseIdx + c] *= gain;
        }

        _gateEnv = gateEnv; _gateGain = gateGain; _gateIsOpen = gateOpen; _gateHoldRemaining = hold;
        _compEnv = compEnv; _compGrDb = compGrDb;

        if (_limiterEnabled) _limiter.Process(interleaved, frames);

        Volatile.Write(ref _inputPeak, inputPeak);
        Volatile.Write(ref _compReductionDb, compGrDb); // valeur courante en fin de bloc
        Volatile.Write(ref _gateOpenFlag, gateOpen || !_gateEnabled ? 1 : 0);
    }
}
