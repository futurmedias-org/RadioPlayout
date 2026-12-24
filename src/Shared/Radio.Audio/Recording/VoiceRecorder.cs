using Radio.Audio.Buffers;

namespace Radio.Audio.Recording;

/// <summary>
/// Resultat d'un enregistrement termine : fichier WAV finalise au chemin final. Les silences sont mesures sur le signal
/// ecrit (apres traitement) au seuil <see cref="VoiceRecorder.SilenceThresholdDbfs"/>. Si rien ne depasse le seuil,
/// LeadingSilenceMs = DurationMs et TrailingSilenceMs = 0. DroppedFrames : frames perdues faute de place dans la file
/// (disque trop lent), 0 en fonctionnement normal.
/// </summary>
public sealed record VoiceRecordingResult(
    string FilePath,
    int DurationMs,
    int LeadingSilenceMs,
    int TrailingSilenceMs,
    double PeakDbfs,
    AudioFormat Format,
    long DroppedFrames);

/// <summary>
/// Enregistreur de voix : entree audio -> <see cref="VoiceProcessor"/> -> <see cref="WavWriter"/>.
/// Trois contextes : le thread de capture du pilote (traitement en place, depot dans un anneau SPSC, jamais d'E/S),
/// un thread d'ecriture par enregistrement (lit l'anneau, mesure, ecrit le disque), et le thread de controle
/// (Start / Stop / Abort). L'entree est ouverte et demarree des la construction : les niveaux
/// (<see cref="InputPeakDbfs"/>, <see cref="GateOpen"/>) sont vivants avant meme d'enregistrer, pour regler le micro.
/// Meme forme que le contrat IVoiceRecorder de Radio.Automation (adapte cote client, Radio.Audio ne referencant pas
/// Radio.Automation).
/// </summary>
public sealed class VoiceRecorder : IAudioCaptureCallback, IDisposable
{
    public const double SilenceThresholdDbfs = -50;
    private const int ChunkFrames = 4096;

    private readonly IAudioInput _input;
    private readonly SpscRingBuffer<float> _ring;
    private readonly float[] _captureScratch;
    private readonly float[] _writeScratch;
    private readonly float _silenceLin;
    private readonly object _controlLock = new();
    private readonly WavSampleFormat _sampleFormat;

    // Partage capture <-> controle
    private int _recording;
    private int _inCapture;
    private long _capturedFrames;
    private long _droppedFrames;
    // Crete (bits d'un float positif) du signal traite depuis le dernier TakePeak : lue par l'interface a 25 Hz pour l'onde en direct.
    private int _peakSinceReadBits;

    // Enregistrement en cours (controle + thread d'ecriture)
    private WavWriter? _writer;
    private Thread? _writerThread;
    private int _drainAndExit;
    private Exception? _writerError;
    private long _firstLoudFrame;
    private long _lastLoudFrame;
    private float _outputPeak;
    private bool _disposed;

    public VoiceRecorder(IAudioInputBackend backend, AudioInputSettings settings, VoiceProcessorSettings? processing = null,
        WavSampleFormat sampleFormat = WavSampleFormat.Pcm24, double queueSeconds = 4)
    {
        ArgumentNullException.ThrowIfNull(backend);
        ArgumentNullException.ThrowIfNull(settings);
        Format = settings.Format;
        _sampleFormat = sampleFormat;
        Processor = new VoiceProcessor(processing);
        Processor.Prepare(Format);

        int samples = (int)Math.Max(1, queueSeconds * Format.SampleRate) * Format.Channels;
        int cap = 1;
        while (cap < samples) cap <<= 1;
        _ring = new SpscRingBuffer<float>(cap);
        _captureScratch = new float[ChunkFrames * Format.Channels];
        _writeScratch = new float[ChunkFrames * Format.Channels];
        _silenceLin = (float)Math.Pow(10, SilenceThresholdDbfs / 20);

        _input = backend.OpenInput(settings, this); // peripherique absent : exception ici, explicite
        try
        {
            _input.Start();
        }
        catch
        {
            _input.Dispose(); // demarrage refuse : on ne laisse pas une entree ouverte derriere l'exception
            throw;
        }
    }

    public AudioFormat Format { get; }
    public VoiceProcessor Processor { get; }
    public IAudioInput Input => _input;

    public bool IsRecording => Volatile.Read(ref _recording) == 1;

    /// <summary>Duree capturee depuis Start (frames deposees dans la file).</summary>
    public TimeSpan Elapsed => Format.DurationFromFrames(Volatile.Read(ref _capturedFrames));

    public double InputPeakDbfs => Processor.PeakDbfs;
    public double GainReductionDb => Processor.GainReductionDb;
    public bool GateOpen => Processor.GateOpen;
    public long DroppedFrames => Volatile.Read(ref _droppedFrames);
    public string? CurrentFilePath => _writer?.Path;

    /// <summary>
    /// Crete lineaire (0..1) du signal traite (ce qui est ecrit dans le fichier) depuis le dernier appel, puis remise a zero.
    /// Un lecteur unique (l'interface, a chaque tic) : la forme d'onde en direct ne rate aucune crete entre deux tics, contrairement
    /// a <see cref="InputPeakDbfs"/> qui est la valeur du dernier bloc capture. Vivante des l'ouverture de l'entree, enregistrement ou non.
    /// </summary>
    public float TakePeak() => BitConverter.Int32BitsToSingle(Interlocked.Exchange(ref _peakSinceReadBits, 0));

    // ------------------------------------------------------------------
    // Thread de capture
    // ------------------------------------------------------------------

    void IAudioCaptureCallback.Capture(ReadOnlySpan<float> interleaved, int frames)
    {
        Interlocked.Exchange(ref _inCapture, 1);
        try
        {
            int ch = Format.Channels;
            int done = 0;
            while (done < frames)
            {
                int n = Math.Min(ChunkFrames, frames - done);
                var chunk = _captureScratch.AsSpan(0, n * ch);
                interleaved.Slice(done * ch, n * ch).CopyTo(chunk);
                Processor.Process(chunk, n);
                AccumulatePeak(chunk);
                if (Volatile.Read(ref _recording) == 1)
                {
                    if (_ring.TryWrite(chunk)) Volatile.Write(ref _capturedFrames, _capturedFrames + n);
                    else Volatile.Write(ref _droppedFrames, _droppedFrames + n);
                }
                done += n;
            }
        }
        finally
        {
            Interlocked.Exchange(ref _inCapture, 0);
        }
    }

    /// <summary>Max des |echantillons| du bloc traite, fusionne sans verrou ni allocation : les bits d'un float positif se comparent comme des entiers.</summary>
    private void AccumulatePeak(ReadOnlySpan<float> chunk)
    {
        float max = 0f;
        foreach (float v in chunk)
        {
            float a = v < 0 ? -v : v;
            if (a > max) max = a;
        }
        if (max <= 0f) return;
        int bits = BitConverter.SingleToInt32Bits(max);
        int seen = Volatile.Read(ref _peakSinceReadBits);
        while (bits > seen)
        {
            int prior = Interlocked.CompareExchange(ref _peakSinceReadBits, bits, seen);
            if (prior == seen) break;
            seen = prior;
        }
    }

    // ------------------------------------------------------------------
    // Controle
    // ------------------------------------------------------------------

    public void Start(string filePath)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(filePath);
        lock (_controlLock)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            if (Volatile.Read(ref _recording) == 1) throw new InvalidOperationException("Un enregistrement est déjà en cours.");

            // Entree arretee (peripherique tombe) : on la relance AVANT de creer le fichier et le thread d'ecriture,
            // sinon un echec ici laisserait un .tmp ouvert et un thread consommateur orphelin sur l'anneau.
            if (!_input.IsRunning) _input.Start();

            _writer = new WavWriter(filePath, Format, _sampleFormat); // erreur disque : ici, avant tout demarrage
            _ring.Reset(); // producteur inactif (_recording = 0 depuis le dernier arret), consommateur non demarre
            Volatile.Write(ref _capturedFrames, 0);
            Volatile.Write(ref _droppedFrames, 0);
            _firstLoudFrame = -1;
            _lastLoudFrame = -1;
            _outputPeak = 0f;
            _writerError = null;
            Volatile.Write(ref _drainAndExit, 0);
            _writerThread = new Thread(WriterLoop) { IsBackground = true, Name = "VoiceRecorder-Writer", Priority = ThreadPriority.AboveNormal };
            _writerThread.Start();
            Volatile.Write(ref _recording, 1);
        }
    }

    /// <summary>Arrete, finalise le fichier et retourne les mesures. Leve si rien n'est en cours.</summary>
    public VoiceRecordingResult Stop()
    {
        lock (_controlLock)
        {
            if (Volatile.Read(ref _recording) != 1 || _writer is null)
                throw new InvalidOperationException("Aucun enregistrement en cours.");
            var writer = _writer;
            ShutdownWriter();

            if (_writerError is { } err)
            {
                writer.Abort();
                throw new IOException($"Écriture du fichier « {writer.Path} » impossible.", err);
            }

            long frames = writer.FramesWritten;
            writer.Close();

            int durationMs = ToMs(frames);
            int leadingMs = _firstLoudFrame < 0 ? durationMs : ToMs(_firstLoudFrame);
            int trailingMs = _firstLoudFrame < 0 ? 0 : ToMs(Math.Max(0, frames - _lastLoudFrame - 1));
            double peakDbfs = _outputPeak <= 0f ? double.NegativeInfinity : 20 * Math.Log10(_outputPeak);
            return new VoiceRecordingResult(writer.Path, durationMs, leadingMs, trailingMs, peakDbfs, Format, DroppedFrames);
        }
    }

    /// <summary>Abandonne l'enregistrement en cours : aucun fichier n'apparait au chemin final. Sans effet si rien n'est en cours.</summary>
    public void Abort()
    {
        lock (_controlLock)
        {
            if (Volatile.Read(ref _recording) != 1 || _writer is null) return;
            var writer = _writer;
            ShutdownWriter();
            writer.Abort();
        }
    }

    /// <summary>Coupe le producteur, attend la fin du callback en cours, laisse le thread d'ecriture vider la file et le rejoint.</summary>
    private void ShutdownWriter()
    {
        // Barriere complete (store-load) : le callback pose _inCapture = 1 puis lit _recording ; ici on ecrit
        // _recording = 0 puis on lit _inCapture. Une ecriture volatile seule pourrait etre reordonnee apres la lecture.
        Interlocked.Exchange(ref _recording, 0);
        var spin = new SpinWait();
        while (Volatile.Read(ref _inCapture) == 1) spin.SpinOnce();
        Volatile.Write(ref _drainAndExit, 1);
        _writerThread?.Join(TimeSpan.FromSeconds(10));
        _writerThread = null;
        _writer = null;
    }

    private int ToMs(long frames) => (int)Math.Round(frames * 1000.0 / Format.SampleRate);

    // ------------------------------------------------------------------
    // Thread d'ecriture
    // ------------------------------------------------------------------

    private void WriterLoop()
    {
        var writer = _writer!;
        int ch = Format.Channels;
        while (true)
        {
            int samples = _ring.Read(_writeScratch);
            if (samples == 0)
            {
                if (Volatile.Read(ref _drainAndExit) == 1 && _ring.Count == 0) return;
                Thread.Sleep(2);
                continue;
            }
            int frames = samples / ch;
            Analyze(_writeScratch.AsSpan(0, frames * ch), frames, writer.FramesWritten);
            if (_writerError is null)
            {
                try { writer.Write(_writeScratch.AsSpan(0, frames * ch), frames); }
                catch (Exception ex) { _writerError = ex; }
            }
        }
    }

    private void Analyze(ReadOnlySpan<float> block, int frames, long firstFrameIndex)
    {
        int ch = Format.Channels;
        float peak = _outputPeak;
        for (int f = 0; f < frames; f++)
        {
            float framePeak = 0f;
            for (int c = 0; c < ch; c++)
            {
                float a = block[f * ch + c];
                if (a < 0) a = -a;
                if (a > framePeak) framePeak = a;
            }
            if (framePeak > peak) peak = framePeak;
            if (framePeak > _silenceLin)
            {
                if (_firstLoudFrame < 0) _firstLoudFrame = firstFrameIndex + f;
                _lastLoudFrame = firstFrameIndex + f;
            }
        }
        _outputPeak = peak;
    }

    public void Dispose()
    {
        lock (_controlLock)
        {
            if (_disposed) return;
            _disposed = true;
            try { Abort(); } catch (Exception) { }
            try { _input.Stop(); } catch (Exception) { }
            _input.Dispose();
        }
    }
}
