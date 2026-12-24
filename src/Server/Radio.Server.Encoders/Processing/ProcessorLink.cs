using System.Diagnostics;
using Radio.Audio.Buffers;

namespace Radio.Server.Encoders.Processing;

/// <summary>
/// Ce que le routeur voit d'un processeur externe en cours (une instance de stereo_tool_cmd) : l'anneau d'entree (le routeur ecrit, le thread
/// d'ecriture vers stdin lit), l'anneau de sortie (le thread de lecture de stdout ecrit, le routeur lit), la latence en trames et les
/// compteurs de sante. Deux anneaux SPSC sans verrou : aucun des threads ne bloque l'autre, le thread audio n'est jamais concerne.
/// <para>Correspondance des index : l'entree du processeur d'index i est la trame absolue du routeur <see cref="StartInputIndex"/> + i ; ses
/// <see cref="CalibrationFrames"/> premieres trames sont remplacees par le signal de calibration (le son de l'antenne de ces index ne lui est
/// jamais donne). La trame m de la sortie correspond a l'entree m − latence : au brut d'index <see cref="StartInputIndex"/> + m − latence, a
/// partir de <see cref="LiveInputIndex"/> seulement.</para>
/// </summary>
public sealed class ProcessorLink : IDisposable
{
    private readonly SpscRingBuffer<float> _feed;
    private readonly SpscRingBuffer<float> _output;
    private readonly AutoResetEvent _feedSignal = new(false);
    private readonly Func<long> _clock;
    private int _latencyFrames = int.MinValue;
    private long _framesFed, _framesReceived, _feedDropped, _outputDropped, _garbage;
    private long _lastFeedTicks, _lastOutputTicks, _lastOfferTicks;
    private long _startInputIndex = -1;
    private LatencyCalibrationSignal? _calibration;
    private float[]? _capture;
    private int _captured;

    /// <param name="clock">Horloge en ticks de <see cref="Stopwatch"/> (tests : temps simule) ; celle du systeme par defaut.</param>
    public ProcessorLink(int channels, int sampleRate, double feedSeconds = 10, double outputSeconds = 8, Func<long>? clock = null)
    {
        Channels = channels;
        SampleRate = sampleRate;
        _clock = clock ?? Stopwatch.GetTimestamp;
        _feed = new SpscRingBuffer<float>(Pow2((int)(feedSeconds * sampleRate) * channels));
        _output = new SpscRingBuffer<float>(Pow2((int)(outputSeconds * sampleRate) * channels));
    }

    private static int Pow2(int n)
    {
        int p = 1;
        while (p < n) p <<= 1;
        return p;
    }

    public int Channels { get; }
    public int SampleRate { get; }

    /// <summary>
    /// Latence (trames) entre l'entree et la sortie du processeur, calibree au demarrage ; null tant qu'elle n'est pas connue (pas d'alignement
    /// possible). Negative seulement pour un processeur qui aurait mange des trames au demarrage.
    /// </summary>
    public int? LatencyFrames
    {
        get { int v = Volatile.Read(ref _latencyFrames); return v == int.MinValue ? null : v; }
        set => Volatile.Write(ref _latencyFrames, value ?? int.MinValue);
    }

    /// <summary>Index absolu (cote routeur) de la premiere trame donnee a ce processeur ; -1 avant son rattachement.</summary>
    public long StartInputIndex { get => Volatile.Read(ref _startInputIndex); internal set => Volatile.Write(ref _startInputIndex, value); }

    /// <summary>Signal de calibration donne avant le son de l'antenne (null = aucun).</summary>
    public LatencyCalibrationSignal? Calibration => Volatile.Read(ref _calibration);

    /// <summary>Trames de calibration en tete de l'entree du processeur.</summary>
    public int CalibrationFrames => Calibration?.Frames ?? 0;

    /// <summary>Premier index absolu du brut reellement donne au processeur (apres la calibration) ; -1 avant le rattachement.</summary>
    public long LiveInputIndex => StartInputIndex < 0 ? -1 : StartInputIndex + CalibrationFrames;

    /// <summary>
    /// Pose le signal de calibration, AVANT le rattachement au routeur : il remplace les premieres trames donnees au processeur, et les premieres
    /// trames de sa sortie (mono) sont gardees pour y chercher le balayage.
    /// </summary>
    public void SetCalibration(LatencyCalibrationSignal signal)
    {
        if (StartInputIndex >= 0) throw new InvalidOperationException("calibration a poser avant le rattachement au routeur");
        _capture = new float[signal.CaptureFrames];
        Volatile.Write(ref _captured, 0);
        Volatile.Write(ref _calibration, signal);
    }

    /// <summary>Trames de sortie gardees pour la calibration (croit jusqu'a <see cref="LatencyCalibrationSignal.CaptureFrames"/>).</summary>
    public int CalibrationRecorded => Volatile.Read(ref _captured);

    /// <summary>Copie des <paramref name="frames"/> premieres trames de sortie gardees (mono), au plus celles deja recues.</summary>
    public float[] CalibrationOutput(int frames)
    {
        var capture = _capture;
        if (capture is null) return Array.Empty<float>();
        int n = Math.Min(frames, CalibrationRecorded);
        var copy = new float[n];
        Array.Copy(capture, copy, n);
        return copy;
    }

    public long FramesFed => Volatile.Read(ref _framesFed);
    public long FramesReceived => Volatile.Read(ref _framesReceived);
    /// <summary>Trames que le routeur n'a pas pu donner (anneau d'entree plein : processeur bloque). La correspondance des index est perdue.</summary>
    public long FeedDropped => Volatile.Read(ref _feedDropped);
    /// <summary>Trames de sortie perdues (anneau de sortie plein) : la correspondance des index est perdue aussi.</summary>
    public long OutputDropped => Volatile.Read(ref _outputDropped);
    /// <summary>Echantillons de sortie illisibles (NaN, infini, amplitude absurde) : sortie desalignee ou corrompue.</summary>
    public long GarbageSamples => Volatile.Read(ref _garbage);
    public long LastFeedTicks => Volatile.Read(ref _lastFeedTicks);
    /// <summary>Dernier bloc propose par le routeur (donne ou perdu) : l'entree « arrive », meme si le processus ne la lit plus.</summary>
    public long LastOfferTicks => Volatile.Read(ref _lastOfferTicks);
    public long LastOutputTicks => Volatile.Read(ref _lastOutputTicks);

    // ------------------------------------------------------------------ cote routeur

    /// <summary>
    /// Thread du routeur : bloc a donner au processeur pour les trames du brut a partir de <paramref name="firstDryIndex"/> : le brut tel quel,
    /// ou, pour les index encore dans la calibration, le signal de calibration (meme valeur sur chaque canal) recopie dans <paramref name="scratch"/>.
    /// </summary>
    internal ReadOnlySpan<float> PrepareFeed(ReadOnlySpan<float> live, Span<float> scratch, long firstDryIndex)
    {
        var cal = _calibration;
        long start = StartInputIndex;
        if (cal is null || start < 0) return live;
        long i0 = firstDryIndex - start;
        if (i0 >= cal.Frames) return live;
        int frames = live.Length / Channels;
        var block = scratch[..live.Length];
        live.CopyTo(block);
        var mono = cal.Mono;
        for (int f = 0; f < frames; f++)
        {
            long i = i0 + f;
            if (i >= cal.Frames) break;
            if (i < 0) continue;
            float v = mono[i];
            for (int c = 0; c < Channels; c++) block[f * Channels + c] = v;
        }
        return block;
    }

    /// <summary>Thread du routeur : donne un bloc au processeur (tout ou rien). Faux si l'anneau est plein (le bloc est perdu et compte).</summary>
    internal bool TryFeed(ReadOnlySpan<float> block)
    {
        Volatile.Write(ref _lastOfferTicks, _clock());
        if (!_feed.TryWrite(block))
        {
            Interlocked.Add(ref _feedDropped, block.Length / Channels);
            return false;
        }
        Signal();
        return true;
    }

    /// <summary>Thread du routeur : sortie disponible du processeur.</summary>
    internal int ReadOutput(Span<float> destination) => _output.Read(destination[..(destination.Length - destination.Length % Channels)]);

    internal int OutputAvailableFrames => _output.Count / Channels;

    /// <summary>Thread du routeur : garde les premieres trames de sortie (mono) pour la calibration, jusqu'a la capacite prevue.</summary>
    internal void RecordOutput(ReadOnlySpan<float> interleaved)
    {
        var capture = _capture;
        if (capture is null) return;
        int done = _captured;
        if (done >= capture.Length) return;
        int frames = Math.Min(interleaved.Length / Channels, capture.Length - done);
        for (int f = 0; f < frames; f++)
        {
            float s = 0;
            for (int c = 0; c < Channels; c++) s += interleaved[f * Channels + c];
            capture[done + f] = s / Channels;
        }
        // Publication apres l'ecriture des echantillons : le superviseur ne lit que sous ce compte.
        Volatile.Write(ref _captured, done + frames);
    }

    // ------------------------------------------------------------------ cote processus

    /// <summary>Thread d'ecriture vers le processus : prochain bloc a envoyer, attend au plus <paramref name="waitMs"/> s'il n'y a rien.</summary>
    public int ReadFeed(Span<float> destination, int waitMs = 20)
    {
        int max = destination.Length - destination.Length % Channels;
        int n = _feed.Read(destination[..max]);
        if (n == 0 && waitMs > 0)
        {
            _feedSignal.WaitOne(waitMs);
            n = _feed.Read(destination[..max]);
        }
        n -= n % Channels;
        return n;
    }

    /// <summary>Thread d'ecriture : le bloc vient d'etre ecrit sur stdin.</summary>
    public void MarkFed(int samples)
    {
        Interlocked.Add(ref _framesFed, samples / Channels);
        Volatile.Write(ref _lastFeedTicks, _clock());
    }

    /// <summary>Thread de lecture de stdout : trames traitees recues (entrelacees, multiple du nombre de canaux).</summary>
    public void WriteOutput(ReadOnlySpan<float> samples)
    {
        int bad = 0;
        foreach (float v in samples) if (!float.IsFinite(v) || v > 16f || v < -16f) bad++;
        if (bad > 0) Interlocked.Add(ref _garbage, bad);
        if (!_output.TryWrite(samples)) Interlocked.Add(ref _outputDropped, samples.Length / Channels);
        Interlocked.Add(ref _framesReceived, samples.Length / Channels);
        Volatile.Write(ref _lastOutputTicks, _clock());
    }

    /// <summary>Reveille le thread d'ecriture (arret).</summary>
    public void Wake() => Signal();

    private void Signal()
    {
        // Le routeur peut encore donner un bloc juste apres la fin du processus : un evenement libere ne doit rien casser.
        try { _feedSignal.Set(); } catch (ObjectDisposedException) { }
    }

    public void Dispose() { try { _feedSignal.Dispose(); } catch (Exception) { } }
}
