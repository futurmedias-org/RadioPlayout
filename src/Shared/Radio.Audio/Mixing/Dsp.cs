namespace Radio.Audio.Mixing;

/// <summary>
/// Etage de traitement post-master d'un bus, execute sur le thread audio : contrat RT strict (aucune allocation,
/// aucun verrou, aucune E/S, temps borne). <see cref="Prepare"/> est appele hors RT avant insertion dans la chaine.
/// Les hotes de plug-ins natifs (VST cote client Windows, LADSPA/LV2 cote Linux) s'implementent derriere cette interface.
/// </summary>
public interface IDspStage
{
    string Name { get; }
    void Prepare(AudioFormat format);
    /// <summary>Traite le bloc entrelace en place.</summary>
    void Process(Span<float> interleaved, int frames);
}

/// <summary>Gain fixe en dB, ajustable a chaud (lecture volatile, pas de zipper noise notable a 20 ms).</summary>
public sealed class GainStage : IDspStage
{
    private float _linear = 1f;

    public GainStage(double gainDb = 0) => GainDb = gainDb;

    public string Name => "Gain";

    public double GainDb
    {
        get => 20 * Math.Log10(Math.Max(1e-9f, Volatile.Read(ref _linear)));
        set => Volatile.Write(ref _linear, (float)Math.Pow(10, value / 20));
    }

    public void Prepare(AudioFormat format) { }

    public void Process(Span<float> interleaved, int frames)
    {
        float g = Volatile.Read(ref _linear);
        if (g == 1f) return;
        for (int i = 0; i < interleaved.Length; i++) interleaved[i] *= g;
    }
}

/// <summary>
/// Limiteur de crete a attaque instantanee et relachement exponentiel : la sortie ne depasse jamais le plafond
/// (protection de l'encodeur et du DAC). Ce n'est pas un processeur de son : le traitement multibande
/// reste externe (Stereo Tool et consorts, en amont de l'encodeur via ProcessorCommand).
/// </summary>
public sealed class SoftLimiterStage : IDspStage
{
    private float _ceiling;
    private float _gain = 1f;
    private float _releaseCoef;
    private double _releaseMs;
    private int _sampleRate = 48000;

    public SoftLimiterStage(double ceilingDbfs = -1.0, double releaseMs = 80)
    {
        CeilingDbfs = ceilingDbfs;
        _releaseMs = releaseMs;
    }

    public string Name => "Limiteur";

    public double CeilingDbfs
    {
        get => 20 * Math.Log10(Volatile.Read(ref _ceiling));
        set => Volatile.Write(ref _ceiling, (float)Math.Pow(10, Math.Min(0, value) / 20));
    }

    /// <summary>Reduction de gain courante en dB (0 = aucune), pour l'affichage.</summary>
    public double GainReductionDb => -20 * Math.Log10(Math.Max(1e-6f, Volatile.Read(ref _gain)));

    public void Prepare(AudioFormat format)
    {
        _sampleRate = format.SampleRate;
        // Constante de temps : le gain remonte de 63 % de l'ecart en releaseMs.
        _releaseCoef = (float)Math.Exp(-1.0 / (_releaseMs * 0.001 * _sampleRate));
    }

    public void Process(Span<float> interleaved, int frames)
    {
        float ceiling = Volatile.Read(ref _ceiling);
        float gain = _gain;
        float rel = _releaseCoef;
        int ch = interleaved.Length / Math.Max(1, frames);
        for (int f = 0; f < frames; f++)
        {
            int baseIdx = f * ch;
            float peak = 0f;
            for (int c = 0; c < ch; c++) { float a = interleaved[baseIdx + c]; if (a < 0) a = -a; if (a > peak) peak = a; }
            float needed = peak * gain > ceiling ? ceiling / peak : 1f;
            if (needed < gain) gain = needed;                       // attaque instantanee
            else gain = needed + (gain - needed) * rel;             // relachement exponentiel vers 1 (ou vers needed)
            if (gain > 1f) gain = 1f;
            for (int c = 0; c < ch; c++)
            {
                float v = interleaved[baseIdx + c] * gain;
                if (v > ceiling) v = ceiling; else if (v < -ceiling) v = -ceiling; // securite absolue
                interleaved[baseIdx + c] = v;
            }
        }
        _gain = gain;
    }
}

/// <summary>
/// Chaine d'etages appliquee au master d'un bus. Immuable (on remplace la chaine entiere, lecture volatile cote RT).
/// Une exception dans un etage met la chaine en defaut : elle est contournee (le son passe sans traitement),
/// un evenement est emis, l'antenne n'est jamais coupee.
/// </summary>
public sealed class DspChain
{
    private readonly IDspStage[] _stages;
    private int _bypass;
    private int _faulted;

    public DspChain(params IDspStage[] stages) => _stages = stages;

    public IReadOnlyList<IDspStage> Stages => _stages;
    public bool IsFaulted => Volatile.Read(ref _faulted) == 1;

    public bool Bypass
    {
        get => Volatile.Read(ref _bypass) == 1;
        set => Volatile.Write(ref _bypass, value ? 1 : 0);
    }

    internal void Prepare(AudioFormat format)
    {
        foreach (var s in _stages) s.Prepare(format);
    }

    /// <summary>Retourne false si la chaine vient de passer en defaut sur ce bloc.</summary>
    internal bool Process(Span<float> interleaved, int frames)
    {
        if (Volatile.Read(ref _bypass) == 1 || Volatile.Read(ref _faulted) == 1) return true;
        try
        {
            foreach (var s in _stages) s.Process(interleaved, frames);
            return true;
        }
        catch (Exception)
        {
            Volatile.Write(ref _faulted, 1);
            return false;
        }
    }

    public void ResetFault() => Volatile.Write(ref _faulted, 0);
}
