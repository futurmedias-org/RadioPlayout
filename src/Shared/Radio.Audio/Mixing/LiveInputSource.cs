using Radio.Audio.Buffers;
using Radio.Audio.Recording;

namespace Radio.Audio.Mixing;

/// <summary>
/// Reglages d'une entree en direct (<see cref="LiveInputSource"/>).
/// </summary>
/// <param name="TargetLatencyMs">Remplissage vise de l'anneau entre la capture et le rendu (20 a 40 ms) ; releve au besoin a un bloc de capture plus un bloc de rendu.</param>
/// <param name="RampMs">Duree de la rampe d'ouverture et de fermeture (sans clic).</param>
/// <param name="MaxCorrection">Ecart relatif maximal du reechantillonnage de rattrapage (0,005 = 0,5 %, inaudible sur une voix).</param>
/// <param name="CapacityMs">Capacite de l'anneau : au-dela (sortie arretee, rendu bloque), les blocs de capture sont perdus et comptes.</param>
public sealed record LiveInputOptions(double TargetLatencyMs = 30, double RampMs = 10, double MaxCorrection = 0.005, double CapacityMs = 500)
{
    public static readonly LiveInputOptions Default = new();
}

/// <summary>
/// Entree en direct (micro, ligne) melangee par un <see cref="MixBus"/> apres ses players (<see cref="MixBus.AddLiveInput"/>). Deux threads
/// temps reel, sans verrou ni allocation apres la construction :
/// <list type="bullet">
/// <item>le thread de capture du pilote d'entree (<see cref="IAudioCaptureCallback.Capture"/>) : traitement optionnel en place
/// (<see cref="Processing"/>, par exemple <see cref="VoiceProcessor"/>), depot dans un anneau SPSC ; anneau plein = bloc perdu et compte ;</item>
/// <item>le thread de rendu du bus (<see cref="RenderAdd"/>) : lecture de l'anneau, rattrapage de la derive d'horloge entre la carte d'entree
/// et la carte de sortie, gain avec rampe, addition au melange.</item>
/// </list>
/// Derive d'horloge : le remplissage de l'anneau est tenu pres d'une cible faible (<see cref="LiveInputOptions.TargetLatencyMs"/>) par un
/// reechantillonnage fractionnaire minime (interpolation cubique, ecart borne par <see cref="LiveInputOptions.MaxCorrection"/>) proportionnel
/// a l'ecart de remplissage lisse. Un ecart grossier (sortie restee arretee, rafale du pilote) est rattrape par un saut, encadre d'un fondu
/// de 5 ms. Un sous-remplissage donne du silence, sans exception : le rendu attend que la cible soit de nouveau atteinte, puis reprend en fondu.
/// <para>Le gain (ouverture × niveau) suit une rampe lineaire d'environ <see cref="LiveInputOptions.RampMs"/> : ouvrir ou fermer ne claque pas.</para>
/// </summary>
public sealed class LiveInputSource : IAudioCaptureCallback
{
    private const int CaptureChunkFrames = 1024;
    /// <summary>Correction relative par unite d'ecart relatif de remplissage (boucle proportionnelle, amortie, ~2 s).</summary>
    private const double ControllerGain = 0.01;
    private const double FillSmoothingSeconds = 0.5;

    private readonly int _ch;
    private readonly int _rate;
    private readonly SpscRingBuffer<float> _ring;
    private readonly float[] _captureScratch;
    private readonly float[] _work;
    private readonly int _maxRenderFrames;
    private readonly int _rampFrames;
    private readonly int _contRampFrames;
    private readonly int _configTargetFrames;
    private readonly int _marginFrames;
    private readonly int _resyncMarginFrames;
    private readonly int _maxTargetFrames;
    private readonly double _maxCorrection;

    // Controle (thread d'interface) -> rendu
    private int _open;
    private float _levelLinear = 1f;
    private float _targetGain;
    private IDspStage? _processing;
    private int _processingFaulted;

    // Etat du rendu (thread du bus seul)
    private bool _running;
    private int _have;
    private double _phase;
    private double _fillAvg;
    private float _gain;
    private float _cont;
    private float _contTarget = 1f;
    private bool _skipPending;

    // Mesures (un ecrivain chacune, lues en volatile)
    private int _lastCaptureFrames;
    private long _capturedFrames;
    private long _droppedFrames;
    private long _underruns;
    private long _resyncs;
    private long _renderFaults;
    private int _fillFrames;
    private int _targetFrames;
    private double _ratio = 1;
    private float _currentGain;
    private int _inputPeakBits;
    private int _outputPeakBits;

    /// <param name="name">Nom pour le journal (« MICRO »).</param>
    /// <param name="format">Format du bus (et des blocs de capture : le pilote d'entree convertit frequence et canaux).</param>
    /// <param name="maxRenderFrames">Plus grand bloc rendu d'un coup (<see cref="MixBus.MaxBufferFrames"/>) ; un bloc plus grand est rendu en morceaux.</param>
    /// <param name="processing">Traitement applique sur le thread de capture (coupe-bas, porte, compresseur…) ; prepare ici.</param>
    public LiveInputSource(string name, AudioFormat format, int maxRenderFrames = 8192, LiveInputOptions? options = null, IDspStage? processing = null)
    {
        if (format.SampleRate <= 0 || format.Channels <= 0) throw new ArgumentException("Format d'entrée invalide.", nameof(format));
        if (maxRenderFrames <= 0) throw new ArgumentOutOfRangeException(nameof(maxRenderFrames));
        var o = options ?? LiveInputOptions.Default;
        Name = name;
        Format = format;
        Options = o;
        _ch = format.Channels;
        _rate = format.SampleRate;
        _maxRenderFrames = maxRenderFrames;
        _maxCorrection = Math.Clamp(o.MaxCorrection, 0, 0.05);

        int samples = (int)Math.Max(1024, o.CapacityMs * _rate / 1000.0) * _ch;
        int cap = 1;
        while (cap < samples) cap <<= 1;
        _ring = new SpscRingBuffer<float>(cap);
        _captureScratch = new float[CaptureChunkFrames * _ch];
        int workFrames = maxRenderFrames + (int)Math.Ceiling(maxRenderFrames * _maxCorrection) + 8;
        _work = new float[workFrames * _ch];

        _rampFrames = Math.Max(1, (int)(o.RampMs * _rate / 1000.0));
        _contRampFrames = Math.Max(1, _rate * 5 / 1000);
        _configTargetFrames = Math.Max(1, (int)(o.TargetLatencyMs * _rate / 1000.0));
        _marginFrames = _rate * 2 / 1000;
        _resyncMarginFrames = _rate * 40 / 1000;
        _maxTargetFrames = Math.Max(_configTargetFrames, cap / _ch / 4);
        _targetFrames = _configTargetFrames;
        Processing = processing;
    }

    public string Name { get; }
    public AudioFormat Format { get; }
    public LiveInputOptions Options { get; }

    /// <summary>Plus grand bloc rendu d'un coup sans decoupage.</summary>
    public int MaxRenderFrames => _maxRenderFrames;

    // ------------------------------------------------------------------ controle (hors temps reel)

    /// <summary>Entree ouverte a l'antenne (etat vise ; le gain y arrive par la rampe).</summary>
    public bool IsOpen => Volatile.Read(ref _open) == 1;

    public void Open() { Volatile.Write(ref _open, 1); PublishTarget(); }

    public void Close() { Volatile.Write(ref _open, 0); PublishTarget(); }

    /// <summary>Niveau a l'antenne en dB (borne a −60…+20 dB ; −60 = muet), applique par la rampe.</summary>
    public double LevelDb
    {
        get { float l = Volatile.Read(ref _levelLinear); return l <= 0f ? -60 : 20 * Math.Log10(l); }
        set
        {
            double db = double.IsFinite(value) ? Math.Clamp(value, -60, 20) : 0;
            Volatile.Write(ref _levelLinear, db <= -60 ? 0f : (float)Math.Pow(10, db / 20));
            PublishTarget();
        }
    }

    private void PublishTarget() => Volatile.Write(ref _targetGain, Volatile.Read(ref _open) == 1 ? Volatile.Read(ref _levelLinear) : 0f);

    /// <summary>
    /// Traitement du thread de capture (null = aucun) ; remplace d'un coup, prepare ici (hors temps reel). Un etage qui leve est contourne
    /// jusqu'au prochain remplacement : le son passe sans traitement, jamais de coupure.
    /// </summary>
    public IDspStage? Processing
    {
        get => Volatile.Read(ref _processing);
        set
        {
            value?.Prepare(Format);
            Volatile.Write(ref _processing, value);
            Volatile.Write(ref _processingFaulted, 0);
        }
    }

    public bool IsProcessingFaulted => Volatile.Read(ref _processingFaulted) == 1;

    // ------------------------------------------------------------------ mesures

    /// <summary>Gain courant (rampe comprise), lineaire.</summary>
    public float CurrentGain => Volatile.Read(ref _currentGain);
    /// <summary>Le rendu lit l'anneau (faux pendant l'amorce : silence jusqu'a la cible).</summary>
    public bool IsStreaming => Volatile.Read(ref _running);
    /// <summary>Remplissage mesure au dernier rendu, en frames (anneau + reserve d'interpolation).</summary>
    public int FillFrames => Volatile.Read(ref _fillFrames);
    public double FillMs => FillFrames * 1000.0 / _rate;
    /// <summary>Remplissage vise au dernier rendu, en frames.</summary>
    public int TargetFrames => Volatile.Read(ref _targetFrames);
    public double TargetMs => TargetFrames * 1000.0 / _rate;
    /// <summary>Pas de lecture du dernier rendu (1 = aucune correction ; > 1 : la capture va plus vite que la sortie).</summary>
    public double Ratio => Volatile.Read(ref _ratio);
    public long CapturedFrames => Volatile.Read(ref _capturedFrames);
    /// <summary>Frames de capture perdues faute de place (sortie arretee, rendu en retard).</summary>
    public long DroppedFrames => Volatile.Read(ref _droppedFrames);
    /// <summary>Sous-remplissages : blocs rendus en silence faute d'entree.</summary>
    public long Underruns => Volatile.Read(ref _underruns);
    /// <summary>Sauts de rattrapage (ecart de remplissage trop grand pour le reechantillonnage).</summary>
    public long Resyncs => Volatile.Read(ref _resyncs);
    /// <summary>Exceptions du rendu isolees par le bus.</summary>
    public long RenderFaults => Volatile.Read(ref _renderFaults);

    /// <summary>Crete lineaire de l'entree (apres traitement, avant niveau) depuis le dernier appel, puis remise a zero (un seul lecteur).</summary>
    public float TakeInputPeak() => BitConverter.Int32BitsToSingle(Interlocked.Exchange(ref _inputPeakBits, 0));

    /// <summary>Crete lineaire de ce qui est ajoute au melange (gain compris) depuis le dernier appel, puis remise a zero (un seul lecteur).</summary>
    public float TakeOutputPeak() => BitConverter.Int32BitsToSingle(Interlocked.Exchange(ref _outputPeakBits, 0));

    // ------------------------------------------------------------------ thread de capture

    void IAudioCaptureCallback.Capture(ReadOnlySpan<float> interleaved, int frames) => Capture(interleaved, frames);

    /// <summary>Thread de capture : traitement en place dans un tampon pre-alloue, puis depot dans l'anneau (tout ou rien par morceau).</summary>
    public void Capture(ReadOnlySpan<float> interleaved, int frames)
    {
        int ch = _ch;
        frames = Math.Min(frames, interleaved.Length / ch);
        if (frames <= 0) return;
        Volatile.Write(ref _lastCaptureFrames, frames);
        var processing = Volatile.Read(ref _processing);
        float peak = 0f;
        long captured = _capturedFrames, dropped = _droppedFrames;
        for (int done = 0; done < frames;)
        {
            int n = Math.Min(CaptureChunkFrames, frames - done);
            var source = interleaved.Slice(done * ch, n * ch);
            var chunk = _captureScratch.AsSpan(0, n * ch);
            source.CopyTo(chunk);
            if (processing is not null && Volatile.Read(ref _processingFaulted) == 0)
            {
                try { processing.Process(chunk, n); }
                catch (Exception)
                {
                    Volatile.Write(ref _processingFaulted, 1);
                    source.CopyTo(chunk); // etage en panne : le son brut passe
                }
            }
            for (int i = 0; i < chunk.Length; i++) { float a = chunk[i]; if (a < 0) a = -a; if (a > peak) peak = a; }
            if (_ring.TryWrite(chunk)) captured += n;
            else dropped += n;
            done += n;
        }
        Volatile.Write(ref _capturedFrames, captured);
        Volatile.Write(ref _droppedFrames, dropped);
        AccumulatePeak(ref _inputPeakBits, peak);
    }

    // ------------------------------------------------------------------ thread de rendu du bus

    /// <summary>Thread de rendu : ajoute <paramref name="frames"/> frames de l'entree a <paramref name="mix"/> (entrelace, au format du bus).</summary>
    public void RenderAdd(Span<float> mix, int frames)
    {
        int ch = _ch;
        frames = Math.Min(frames, mix.Length / ch);
        for (int done = 0; done < frames;)
        {
            int n = Math.Min(_maxRenderFrames, frames - done);
            RenderChunk(mix.Slice(done * ch, n * ch), n);
            done += n;
        }
    }

    /// <summary>Une exception du rendu a ete isolee par le bus : l'etat repart de l'amorce (silence puis fondu).</summary>
    internal void FaultFromRender()
    {
        _renderFaults++;
        _running = false;
        _have = 0;
        _phase = 0;
        _cont = 0f;
        _skipPending = false;
        _contTarget = 1f;
    }

    private void RenderChunk(Span<float> mix, int frames)
    {
        int ch = _ch;
        float target = Volatile.Read(ref _targetGain);
        float step = Math.Max(1f, Math.Max(target, _gain)) / _rampFrames;
        int ringFrames = _ring.Count / ch;
        int targetFrames = ComputeTarget(frames);
        int fill = ringFrames + Math.Max(0, _have - 2);
        Volatile.Write(ref _fillFrames, fill);

        if (!_running)
        {
            // Amorce (depart, apres un sous-remplissage) : silence jusqu'a la cible ; un trop-plein est jete (rien n'est encore audible).
            if (fill < targetFrames) { Idle(frames, target, step); return; }
            _have = 0;
            _phase = 0;
            int excess = ringFrames - targetFrames;
            if (excess > 0) Skip(excess);
            ringFrames = _ring.Count / ch;
            _fillAvg = targetFrames;
            _running = true;
            _cont = 0f;
            _contTarget = 1f;
            _skipPending = false;
        }
        else if (!_skipPending && fill > targetFrames + Math.Max(targetFrames, _resyncMarginFrames))
        {
            // Ecart grossier : fondu de 5 ms, puis saut a la cible a la fin du fondu (voir plus bas).
            _skipPending = true;
            _contTarget = 0f;
            Volatile.Write(ref _resyncs, _resyncs + 1);
        }

        // Derive d'horloge : pas de lecture proportionnel a l'ecart de remplissage lisse (~0,5 s), borne.
        double alpha = 1 - Math.Exp(-frames / (FillSmoothingSeconds * _rate));
        _fillAvg += (fill - _fillAvg) * alpha;
        double error = (_fillAvg - targetFrames) / targetFrames;
        double ratio = 1 + Math.Clamp(error * ControllerGain, -_maxCorrection, _maxCorrection);
        Volatile.Write(ref _ratio, ratio);

        // Frames d'entree necessaires : la position la plus lointaine du bloc, plus les voisins de l'interpolation cubique.
        int need = (int)(_phase + (frames - 1) * ratio) + 4;
        int pull = need - _have;
        if (pull > 0)
        {
            if (ringFrames < pull)
            {
                // Sous-remplissage : silence, sans exception ; reprise en fondu une fois la cible atteinte.
                Volatile.Write(ref _underruns, _underruns + 1);
                _running = false;
                _have = 0;
                _phase = 0;
                _cont = 0f;
                _skipPending = false;
                Idle(frames, target, step);
                return;
            }
            _ring.Read(_work.AsSpan(_have * ch, pull * ch));
            _have += pull;
        }

        var w = _work;
        double pos = _phase;
        float gain = _gain, cont = _cont, contTarget = _contTarget;
        float contStep = 1f / _contRampFrames;
        float peak = 0f;
        for (int j = 0; j < frames; j++)
        {
            if (gain != target)
            {
                float d = target - gain;
                gain = d > step ? gain + step : d < -step ? gain - step : target;
            }
            if (cont != contTarget)
            {
                float d = contTarget - cont;
                cont = d > contStep ? cont + contStep : d < -contStep ? cont - contStep : contTarget;
            }
            float g = gain * cont;
            if (g != 0f)
            {
                int i = (int)pos;
                float t = (float)(pos - i);
                int b = i * ch, o = j * ch;
                for (int c = 0; c < ch; c++)
                {
                    float x0 = w[b + c], x1 = w[b + ch + c], x2 = w[b + 2 * ch + c], x3 = w[b + 3 * ch + c];
                    // Catmull-Rom entre x1 et x2 : exact a t = 0, constant conserve.
                    float y = x1 + 0.5f * t * (x2 - x0 + t * (2f * x0 - 5f * x1 + 4f * x2 - x3 + t * (3f * (x1 - x2) + x3 - x0)));
                    float v = y * g;
                    mix[o + c] += v;
                    if (v < 0) v = -v;
                    if (v > peak) peak = v;
                }
            }
            pos += ratio;
        }

        int advance = (int)pos;
        _phase = pos - advance;
        int keep = _have - advance;
        if (keep > 0 && advance > 0) w.AsSpan(advance * ch, keep * ch).CopyTo(w.AsSpan(0, keep * ch));
        _have = Math.Max(0, keep);
        _gain = gain;
        _cont = cont;
        Volatile.Write(ref _currentGain, gain * cont);
        AccumulatePeak(ref _outputPeakBits, peak);

        if (_skipPending && cont == 0f)
        {
            // Fin du fondu : saut a la cible (la reserve d'interpolation est abandonnee), puis fondu de reprise.
            _have = 0;
            _phase = 0;
            int excess = _ring.Count / ch - targetFrames;
            if (excess > 0) Skip(excess);
            _fillAvg = targetFrames;
            _skipPending = false;
            _contTarget = 1f;
        }
    }

    /// <summary>Bloc sans entree : rien n'est ajoute, la rampe de gain avance comme le temps.</summary>
    private void Idle(int frames, float target, float step)
    {
        float d = target - _gain, max = step * frames;
        _gain = d > max ? _gain + max : d < -max ? _gain - max : target;
        Volatile.Write(ref _currentGain, 0f);
    }

    /// <summary>Remplissage vise : la cible des reglages, relevee a un bloc de capture plus un bloc de rendu (et 2 ms) quand ils sont plus grands.</summary>
    private int ComputeTarget(int renderFrames)
    {
        int t = Math.Max(_configTargetFrames, Volatile.Read(ref _lastCaptureFrames) + renderFrames + _marginFrames);
        if (t > _maxTargetFrames) t = _maxTargetFrames;
        Volatile.Write(ref _targetFrames, t);
        return t;
    }

    /// <summary>Jette <paramref name="frames"/> frames de l'anneau (consommateur), par le tampon de travail.</summary>
    private void Skip(int frames)
    {
        int ch = _ch;
        int chunk = _work.Length / ch;
        while (frames > 0)
        {
            int n = Math.Min(frames, chunk);
            int read = _ring.Read(_work.AsSpan(0, n * ch));
            if (read == 0) break;
            frames -= read / ch;
        }
    }

    private static void AccumulatePeak(ref int bits, float peak)
    {
        if (!(peak > 0f)) return;
        int current = Volatile.Read(ref bits);
        while (BitConverter.Int32BitsToSingle(current) < peak)
        {
            int seen = Interlocked.CompareExchange(ref bits, BitConverter.SingleToInt32Bits(peak), current);
            if (seen == current) break;
            current = seen;
        }
    }
}
