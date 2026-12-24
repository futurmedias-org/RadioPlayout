using System.Diagnostics;
using Radio.Audio.Buffers;
using Radio.Audio.Decoding;
using Radio.Audio.Events;
using Radio.Audio.Fades;
using Radio.Audio.Mixing;

namespace Radio.Audio.Players;

/// <summary>
/// Un player (deck). Trois contextes d'execution cohabitent, sans verrou partage :
///  - thread de controle (UI, scheduler) : Load / Play / Stop / FadeOut, via un ring de commandes ;
///  - thread decodeur (un par player)   : lit le fichier, reechantillonne, remplit le ring audio ;
///  - thread audio (RT)                 : consomme le ring, applique gain et enveloppe, additionne dans le bus.
/// Le thread audio ne fait ni allocation, ni verrou, ni I/O. Voir ARCHITECTURE.md.
/// </summary>
public sealed class Player : IDisposable
{
    private const int DecodeChunkFrames = 4096;
    private const int CommandQueueSize = 64;

    private readonly AudioFormat _format;
    private readonly IAudioDecoderFactory _decoders;
    private readonly SpscRingBuffer<float> _ring;
    private readonly SpscRingBuffer<PlayerCommand> _commands = new(CommandQueueSize);
    private readonly float[] _rtScratch;
    private readonly float[] _decodeScratch;
    private readonly object _controlLock = new(); // contention possible uniquement entre threads de controle
    private readonly Thread _decoderThread;
    private readonly AutoResetEvent _loadSignal = new(false);
    private readonly int _readyThresholdFrames;

    // --- Etat partage (acces atomiques) ---
    private int _state;                 // PlayerState
    private int _inRender;              // 1 pendant Render()
    private int _decodeComplete;        // 1 quand le decodeur a tout ecrit
    private int _loadGeneration;        // incremente a chaque Load : le decodeur abandonne une generation perimee
    private PlayerItem? _pendingItem;
    private PlayerItem? _currentItem;
    private Player? _armedNext;
    private OverlayCue? _overlayCue;    // voix posee sur cet element (ecrit par le controle, lu par le RT)
    private OverlayCue? _duckCue;       // baisse sous un voice track voisin (idem)
    private volatile bool _disposed;

    // --- Parametres de l'element courant, ecrits par le decodeur avant Ready, lus par le RT apres ---
    private long _segueFrame = long.MaxValue;
    private long _totalFrames = -1;
    private int _fadeOutFrames;
    private float _itemGain = 1f;

    // --- Etat RT (proprietaire exclusif : thread audio) ---
    private long _positionFrames;
    private float _userGain = 1f;
    private float _envGain = 1f;
    private float _envStart = 1f;
    private float _envTarget = 1f;
    private int _envTotal;
    private int _envElapsed;
    private FadeCurve _envCurve;
    private bool _segueEmitted;
    private bool _playPending;
    private long _playIssuedTicks;
    private int _pendingStartOffset = -1; // demarrage sample-accurate depuis un segue
    private int _pendingFadeInFrames;
    private FadeCurve _pendingFadeInCurve;
    // Enveloppe de baisse (voix posee, complement ADR-0014 du 2026-10-01) : multiplie le gain, independante des fondus.
    private float _duckGain = 1f;
    private float _duckStart = 1f;
    private float _duckTarget = 1f;
    private int _duckTotal;
    private int _duckElapsed;
    private int _duckDelay;             // frames a attendre avant le debut de la rampe (declenchement au milieu d'un bloc)
    private bool _duckFinishOnSilence;  // la rampe en cours eteint l'element : a 0, la lecture se termine (FadeCompleted)
    private OverlayCue? _overlayCueSeen;
    private int _overlayStage;
    private OverlayCue? _duckCueSeen;
    private int _duckStage;
    private long _renderedEpoch = -1;
    private long _lastUnderrunFrame = long.MinValue;
    private long _underruns;

    // Metrique RT lisible en dehors (Volatile)
    private float _peakL;
    private float _peakR;

    internal Player(int id, AudioFormat format, IAudioDecoderFactory decoders, int maxBufferFrames, int ringSeconds, IRtEventSink events)
    {
        Id = id;
        _format = format;
        _decoders = decoders;
        Events = events;

        int samplesNeeded = format.SampleRate * format.Channels * ringSeconds;
        int cap = 1;
        while (cap < samplesNeeded) cap <<= 1;
        _ring = new SpscRingBuffer<float>(cap);
        _readyThresholdFrames = Math.Min(format.SampleRate, cap / format.Channels / 2); // 1 s ou moitie du ring
        _rtScratch = new float[maxBufferFrames * format.Channels];
        _decodeScratch = new float[DecodeChunkFrames * format.Channels];

        _decoderThread = new Thread(DecoderLoop)
        {
            IsBackground = true,
            Name = $"Player{id}-Decoder",
            Priority = ThreadPriority.AboveNormal,
        };
        _decoderThread.Start();
    }

    public int Id { get; }
    public AudioFormat Format => _format;
    public PlayerState State => (PlayerState)Volatile.Read(ref _state);
    public PlayerItem? CurrentItem => Volatile.Read(ref _currentItem);
    public long PositionFrames => Volatile.Read(ref _positionFrames);
    public TimeSpan Position => _format.DurationFromFrames(PositionFrames);
    public long TotalFrames => Volatile.Read(ref _totalFrames);
    public TimeSpan? Remaining => TotalFrames >= 0 ? _format.DurationFromFrames(Math.Max(0, TotalFrames - PositionFrames)) : null;
    public int BufferedFrames => _ring.Count / _format.Channels;
    public long Underruns => Volatile.Read(ref _underruns);
    public float PeakLeft => Volatile.Read(ref _peakL);
    public float PeakRight => Volatile.Read(ref _peakR);
    internal IRtEventSink Events { get; }

    /// <summary>Evenements emis hors thread audio (erreurs de decodage). Appele depuis le thread decodeur.</summary>
    public event Action<AudioEvent>? NonRtEvent;

    // ------------------------------------------------------------------
    // API de controle
    // ------------------------------------------------------------------

    /// <summary>Charge un element : ouverture, seek au cue-in et pre-remplissage sur le thread decodeur. Non bloquant.</summary>
    public void Load(PlayerItem item)
    {
        ArgumentNullException.ThrowIfNull(item);
        lock (_controlLock)
        {
            Interlocked.Exchange(ref _pendingItem, item);
            Interlocked.Increment(ref _loadGeneration);
            // Invalide tout de suite l'etat Ready / Playing de l'element precedent : un Play() qui suit ce Load()
            // attendra le nouvel element au lieu de demarrer l'ancien tampon (course Load-Play).
            Interlocked.Exchange(ref _state, (int)PlayerState.Loading);
            _loadSignal.Set();
        }
    }

    /// <summary>Demarre la lecture. Si le chargement n'est pas termine, demarre des que Ready.</summary>
    public void Play() => Enqueue(new PlayerCommand(PlayerCommandKind.Play, Stopwatch.GetTimestamp()));

    /// <summary>Demarre avec un fondu d'entree (reprise d'antenne, bascule serveur/client).</summary>
    public void Play(TimeSpan fadeIn, FadeCurve curve = FadeCurve.Logarithmic)
        => Enqueue(new PlayerCommand(PlayerCommandKind.Play, Stopwatch.GetTimestamp(), (int)_format.FramesFromDuration(fadeIn), 0f, (int)curve));

    public void Stop() => Enqueue(new PlayerCommand(PlayerCommandKind.Stop, Stopwatch.GetTimestamp()));

    public void FadeOut(TimeSpan duration, FadeCurve curve = FadeCurve.Logarithmic)
        => Enqueue(new PlayerCommand(PlayerCommandKind.FadeOut, Stopwatch.GetTimestamp(),
            (int)_format.FramesFromDuration(duration), 0f, (int)curve));

    public void SetGain(float linear) => Enqueue(new PlayerCommand(PlayerCommandKind.SetGain, Stopwatch.GetTimestamp(), 0, linear));

    /// <summary>
    /// Amene l'enveloppe de baisse au gain lineaire <paramref name="targetLinear"/> en <paramref name="duration"/> (rampe en S), depuis sa
    /// valeur courante. Independante du fader (<see cref="SetGain"/>) et des fondus : elle sert a baisser un element sous une voix (ecoute
    /// pendant la prise, retour a l'unite quand une voix posee s'arrete avant l'heure). Remise a l'unite a chaque depart.
    /// </summary>
    public void RampGain(float targetLinear, TimeSpan duration)
        => Enqueue(new PlayerCommand(PlayerCommandKind.RampGain, Stopwatch.GetTimestamp(), (int)Math.Max(0, _format.FramesFromDuration(duration)),
            float.IsFinite(targetLinear) ? Math.Clamp(targetLinear, 0f, 4f) : 1f));

    /// <summary>
    /// Arme la voix posee sur cet element (<see cref="OverlayCue"/>) : baisse avant la voix, depart de la voix a l'echantillon pres, remontee
    /// apres. Null = desarme (une voix pas encore partie ne partira plus, une baisse en cours reste ou elle est : voir <see cref="RampGain"/>).
    /// A poser avant le depart ; les positions de la cue comptent depuis le depart de la lecture. La voix doit etre chargee (Load) avant :
    /// la baisse n'est engagee que lorsqu'elle est prete, une voix illisible ou pas prete a son depart ne fait rien baisser.
    /// </summary>
    public void ArmOverlay(OverlayCue? cue) => Volatile.Write(ref _overlayCue, cue);

    public OverlayCue? ArmedOverlay => Volatile.Read(ref _overlayCue);

    /// <summary>Arme une baisse sans voix propre (element joue sous un voice track pose avant / apres lui). Meme mecanique que <see cref="ArmOverlay"/>.</summary>
    public void ArmDuck(OverlayCue? cue) => Volatile.Write(ref _duckCue, cue);

    public OverlayCue? ArmedDuck => Volatile.Read(ref _duckCue);

    /// <summary>Valeur courante de l'enveloppe de baisse (1 = aucune baisse). Lecture benigne hors thread audio (tests, journal).</summary>
    public float DuckGain => Volatile.Read(ref _duckGain);

    /// <summary>Gele la lecture a la position courante (rien n'est consomme, le mix recoit du silence) ; l'etat reste Playing.</summary>
    public void Pause() => Enqueue(new PlayerCommand(PlayerCommandKind.Pause, Stopwatch.GetTimestamp()));

    /// <summary>Reprend apres une pause, a l'echantillon ou la lecture s'etait arretee.</summary>
    public void Resume() => Enqueue(new PlayerCommand(PlayerCommandKind.Resume, Stopwatch.GetTimestamp()));

    public bool IsPaused => Volatile.Read(ref _pausedFlag) == 1;
    private int _pausedFlag;

    /// <summary>
    /// Arme le player suivant : au point de segue de cet element, <paramref name="next"/> demarre
    /// (a l'echantillon pres) et cet element entame son fade-out.
    /// </summary>
    public void ArmNext(Player? next) => Volatile.Write(ref _armedNext, next);

    /// <summary>Deplace le point de segue de l'element en cours (editeur de mix pendant la diffusion) ; sans effet si le segue est deja passe.</summary>
    public void SetSegue(TimeSpan? segue)
    {
        var item = CurrentItem;
        if (item is null) return;
        long cueIn = _format.FramesFromDuration(item.CueIn);
        long frame = segue is { } s ? Math.Max(0, _format.FramesFromDuration(s) - cueIn) : long.MaxValue;
        Volatile.Write(ref _segueFrame, frame);
    }

    /// <summary>Duree du fondu de sortie declenche au segue (modifiable tant que le segue n'est pas passe).</summary>
    public void SetFadeOut(TimeSpan duration) => Volatile.Write(ref _fadeOutFrames, (int)_format.FramesFromDuration(duration));

    /// <summary>Fondu d'entree applique au prochain demarrage (Play ou depart arme par un segue). A poser avant le depart.</summary>
    public void SetStartFadeIn(TimeSpan fadeIn, FadeCurve curve = FadeCurve.Logarithmic)
    {
        _pendingFadeInCurve = curve;
        Volatile.Write(ref _pendingFadeInFrames, (int)_format.FramesFromDuration(fadeIn));
    }

    /// <summary>Point de segue courant en ms de fichier (null = pas de segue avant la fin).</summary>
    public TimeSpan? SegueAt
    {
        get
        {
            long f = Volatile.Read(ref _segueFrame);
            var item = CurrentItem;
            if (item is null || f == long.MaxValue) return null;
            return _format.DurationFromFrames(f) + item.CueIn;
        }
    }

    public Player? ArmedNext => Volatile.Read(ref _armedNext);

    /// <summary>Attend l'etat Ready (ou Error). Usage : tests et spike, jamais depuis l'UI.</summary>
    public bool WaitReady(TimeSpan timeout)
    {
        var sw = Stopwatch.StartNew();
        while (sw.Elapsed < timeout)
        {
            var s = State;
            if (s is PlayerState.Ready or PlayerState.Error or PlayerState.Playing) return s != PlayerState.Error;
            Thread.Sleep(2);
        }
        return false;
    }

    private void Enqueue(in PlayerCommand cmd)
    {
        lock (_controlLock)
        {
            if (!_commands.TryWrite(cmd))
                throw new InvalidOperationException("File de commandes du player saturee : le thread audio ne tourne pas ?");
        }
    }

    // ------------------------------------------------------------------
    // Thread decodeur
    // ------------------------------------------------------------------

    private void DecoderLoop()
    {
        while (!_disposed)
        {
            _loadSignal.WaitOne();
            if (_disposed) return;
            var item = Interlocked.Exchange(ref _pendingItem, null);
            if (item is null) continue;
            int generation = Volatile.Read(ref _loadGeneration);
            try
            {
                DecodeItem(item, generation);
            }
            catch (Exception)
            {
                // Toute erreur de decodage rend le player Error : l'automation saute l'element. Element deja remplace (nouveau Load) : son
                // erreur ne concerne plus personne, l'etat du nouvel element n'est pas touche.
                if (Volatile.Read(ref _loadGeneration) != generation) continue;
                // L'evenement part AVANT l'etat : qui voit Error (thread audio, simulation qui attend les decodeurs) sait que l'erreur est deja
                // publiee, quel que soit l'ordonnancement de ce thread (CI Linux du 2026-10-30 : etat vu, evenement encore en route).
                NonRtEvent?.Invoke(new AudioEvent(AudioEventKind.DecodeError, Id, 0, Stopwatch.GetTimestamp(), item.Tag));
                lock (_controlLock)
                    if (Volatile.Read(ref _loadGeneration) == generation) Interlocked.Exchange(ref _state, (int)PlayerState.Error);
            }
        }
    }

    private void DecodeItem(PlayerItem item, int generation)
    {
        // 1. Sortir le RT du player, puis prendre possession du ring.
        Interlocked.Exchange(ref _state, (int)PlayerState.Loading);
        Interlocked.Exchange(ref _decodeComplete, 0);
        var spin = new SpinWait();
        while (Volatile.Read(ref _inRender) == 1) spin.SpinOnce();
        _ring.Reset();
        Volatile.Write(ref _currentItem, item);

        // 2. Ouverture, parametres de l'element.
        using var decoder = _decoders.Open(item.Path, _format);
        decoder.Seek(item.CueIn);

        long cueInFrames = _format.FramesFromDuration(item.CueIn);
        long? total = null;
        if (item.CueOut is { } cueOut)
            total = Math.Max(0, _format.FramesFromDuration(cueOut) - cueInFrames);
        else if (decoder.TotalDuration is { } dur)
            total = Math.Max(0, _format.FramesFromDuration(dur) - cueInFrames);

        // Boucle : l'element n'a plus de fin ni de segue automatique ; c'est l'operateur (ou une heure fixe) qui enchaine.
        bool looping = item.HasLoop;
        long loopInFrames = looping ? _format.FramesFromDuration(item.LoopIn!.Value) : 0;
        long loopOutFrames = looping ? _format.FramesFromDuration(item.LoopOut!.Value) : long.MaxValue;
        if (looping) total = null;

        long segue = !looping && item.Segue is { } s ? Math.Max(0, _format.FramesFromDuration(s) - cueInFrames) : long.MaxValue;
        Volatile.Write(ref _totalFrames, total ?? -1);
        Volatile.Write(ref _segueFrame, segue);
        Volatile.Write(ref _fadeOutFrames, (int)_format.FramesFromDuration(item.FadeOutDuration));
        Volatile.Write(ref _itemGain, FadeShapes.DbToLinear(item.GainDb));

        // 3. Remplissage du ring jusqu'a la fin de l'element (ou sans fin en boucle).
        long written = 0;
        bool readySignaled = false;
        long limit = !looping && item.CueOut is not null && total is { } t ? t : long.MaxValue;
        int channels = _format.Channels;
        long filePos = cueInFrames; // position de decodage dans le fichier (frames), pour la boucle

        while (!_disposed)
        {
            if (Volatile.Read(ref _loadGeneration) != generation) return; // nouveau Load : on abandonne
            var state = State;
            if (state is PlayerState.Ended or PlayerState.Error or PlayerState.Empty) return;

            int want = (int)Math.Min(DecodeChunkFrames, limit - written);
            if (looping) want = (int)Math.Min(want, Math.Max(1, loopOutFrames - filePos));
            if (want <= 0) break;

            if (_ring.FreeSpace < want * channels)
            {
                if (!readySignaled) { SignalReady(); readySignaled = true; }
                Thread.Sleep(2);
                continue;
            }

            int got = decoder.Read(_decodeScratch.AsSpan(0, want * channels), want);
            if (got <= 0)
            {
                if (!looping) break;
                decoder.Seek(item.LoopIn!.Value);
                filePos = loopInFrames;
                continue;
            }
            filePos += got;
            if (looping && filePos >= loopOutFrames) { decoder.Seek(item.LoopIn!.Value); filePos = loopInFrames; }
            if (!_ring.TryWrite(_decodeScratch.AsSpan(0, got * channels)))
                throw new InvalidOperationException("Ecriture ring impossible malgre l'espace libre (bug).");
            written += got;

            if (!readySignaled && written >= _readyThresholdFrames) { SignalReady(); readySignaled = true; }
        }

        if (Volatile.Read(ref _loadGeneration) != generation) return;
        if (total is null || written < total) Volatile.Write(ref _totalFrames, written);
        Interlocked.Exchange(ref _decodeComplete, 1);
        if (!readySignaled) SignalReady();
    }

    private void SignalReady()
        => Interlocked.CompareExchange(ref _state, (int)PlayerState.Ready, (int)PlayerState.Loading);

    // ------------------------------------------------------------------
    // Thread audio
    // ------------------------------------------------------------------

    /// <summary>Marque ce player comme rendu pour l'epoque courante. Retourne true s'il avait deja ete rendu.</summary>
    internal bool MarkRendered(long epoch)
    {
        bool already = _renderedEpoch == epoch;
        _renderedEpoch = epoch;
        return already;
    }

    internal bool HasPendingStart => _pendingStartOffset >= 0;

    /// <summary>Point d'injection de panne pour les tests du contrat RT (null en production).</summary>
    internal Action? TestHookBeforeRender;

    /// <summary>Appele par le bus quand ce player a leve une exception sur le thread audio.</summary>
    internal void FaultFromRt()
    {
        Interlocked.Exchange(ref _state, (int)PlayerState.Error);
        _playPending = false;
        _pendingStartOffset = -1;
        Interlocked.Exchange(ref _inRender, 0);
    }

    /// <summary>
    /// Demarrage declenche depuis le thread audio (segue). <paramref name="offsetFrames"/> = position dans le bloc courant.
    /// </summary>
    internal void StartFromRt(int offsetFrames, long nowTicks)
    {
        _playPending = true;
        _playIssuedTicks = nowTicks;
        _pendingStartOffset = offsetFrames;
    }

    /// <summary>
    /// Additionne l'audio de ce player dans <paramref name="mix"/>. Contrat RT strict.
    /// </summary>
    internal void RenderAdd(Span<float> mix, int frames, long nowTicks, long epoch)
    {
        Interlocked.Exchange(ref _inRender, 1);
        try
        {
            TestHookBeforeRender?.Invoke();
            DrainCommands();
            var state = (PlayerState)Volatile.Read(ref _state);

            if (_playPending && state == PlayerState.Ready)
            {
                BeginPlayback(nowTicks);
                state = PlayerState.Playing;
            }
            if (state != PlayerState.Playing) return;
            // En pause : rien n'est lu ni compte, le mix recoit du silence ; un Stop / FadeOut restent honores par DrainCommands.
            if (Volatile.Read(ref _pausedFlag) == 1) { Volatile.Write(ref _peakL, 0f); Volatile.Write(ref _peakR, 0f); return; }

            int startOffset = 0;
            if (_pendingStartOffset >= 0)
            {
                startOffset = Math.Min(_pendingStartOffset, frames);
                _pendingStartOffset = -1;
            }
            int framesToRender = frames - startOffset;
            if (framesToRender <= 0) return;

            int channels = _format.Channels;
            var dest = mix.Slice(startOffset * channels, framesToRender * channels);
            int read = _ring.Read(_rtScratch.AsSpan(0, framesToRender * channels)) / channels;

            // Segue : le suivant demarre a l'echantillon exact, ce player entame son fade.
            if (!_segueEmitted && _positionFrames + read >= _segueFrame)
            {
                _segueEmitted = true;
                int segueOffset = (int)Math.Clamp(_segueFrame - _positionFrames, 0, read);
                var next = Volatile.Read(ref _armedNext);
                if (next is not null && !ReferenceEquals(next, this))
                    next.StartFromRt(startOffset + segueOffset, nowTicks);
                // Une baisse armee qui s'eteint d'elle-meme (element tenu sous un voice track) remplace le fondu de segue.
                bool heldUnderVoice = Volatile.Read(ref _duckCue) is { ReleaseToSilence: true };
                if (_fadeOutFrames > 0 && _envTotal == 0 && !heldUnderVoice)
                    StartEnvelope(0f, _fadeOutFrames, FadeCurve.Logarithmic);
                Events.Post(new AudioEvent(AudioEventKind.SegueReached, Id, _segueFrame, nowTicks, next?.Id ?? -1));
            }

            // Voix posee et baisse sous un voice track voisin : rampes et depart de la voix a l'echantillon pres dans ce bloc.
            ProcessCue(Volatile.Read(ref _overlayCue), ref _overlayCueSeen, ref _overlayStage, read, startOffset, nowTicks);
            ProcessCue(Volatile.Read(ref _duckCue), ref _duckCueSeen, ref _duckStage, read, startOffset, nowTicks);

            MixWithGain(_rtScratch.AsSpan(0, read * channels), dest, read, channels);
            _positionFrames += read;

            if (read < framesToRender)
            {
                if (Volatile.Read(ref _decodeComplete) == 1)
                {
                    FinishPlayback(nowTicks, AudioEventKind.PlayerEnded);
                }
                else
                {
                    _underruns++;
                    if (_positionFrames - _lastUnderrunFrame > _format.SampleRate) // 1 evenement par seconde max
                    {
                        _lastUnderrunFrame = _positionFrames;
                        Events.Post(new AudioEvent(AudioEventKind.Underrun, Id, _positionFrames, nowTicks, framesToRender - read));
                    }
                }
            }
            else if (_envTotal > 0 && _envElapsed >= _envTotal && _envTarget <= 0f)
            {
                FinishPlayback(nowTicks, AudioEventKind.FadeCompleted);
            }
            else if (_duckFinishOnSilence && _duckDelay == 0 && _duckElapsed >= _duckTotal && _duckTarget <= 0f)
            {
                // Fin d'un element eteint sous un voice track (baisse relachee vers le silence) : comme la fin d'un fondu.
                FinishPlayback(nowTicks, AudioEventKind.FadeCompleted);
            }
        }
        finally
        {
            Interlocked.Exchange(ref _inRender, 0);
        }
    }

    private void DrainCommands()
    {
        while (_commands.TryRead(out var cmd))
        {
            switch (cmd.Kind)
            {
                case PlayerCommandKind.Play:
                    _playPending = true;
                    _playIssuedTicks = cmd.IssuedTicks;
                    _pendingStartOffset = -1;
                    _pendingFadeInFrames = cmd.IntArg;
                    _pendingFadeInCurve = (FadeCurve)cmd.IntArg2;
                    break;
                case PlayerCommandKind.Stop:
                    _playPending = false;
                    if ((PlayerState)Volatile.Read(ref _state) == PlayerState.Playing)
                        FinishPlayback(Stopwatch.GetTimestamp(), AudioEventKind.PlayerStopped);
                    break;
                case PlayerCommandKind.FadeOut:
                    if ((PlayerState)Volatile.Read(ref _state) == PlayerState.Playing)
                        StartEnvelope(0f, Math.Max(1, cmd.IntArg), (FadeCurve)cmd.IntArg2);
                    break;
                case PlayerCommandKind.SetGain:
                    _userGain = cmd.FloatArg;
                    break;
                case PlayerCommandKind.Pause:
                    if ((PlayerState)Volatile.Read(ref _state) == PlayerState.Playing) Volatile.Write(ref _pausedFlag, 1);
                    break;
                case PlayerCommandKind.Resume:
                    Volatile.Write(ref _pausedFlag, 0);
                    break;
                case PlayerCommandKind.RampGain:
                    StartDuckRamp(cmd.FloatArg, cmd.IntArg, 0, finishOnSilence: false);
                    break;
            }
        }
    }

    /// <summary>
    /// Avance une cue (voix posee ou baisse seule) sur le bloc courant : debut de la baisse, depart de la voix, remontee (ou extinction).
    /// Plusieurs etapes peuvent tomber dans le meme bloc ; chacune est placee a sa frame (delai avant rampe, decalage de depart du player).
    /// Une nouvelle cue (autre reference) repart de la premiere etape. Contrat RT : lectures de champs, aucune allocation.
    /// <para>Voix posee : la baisse ne s'engage que sur une voix prete (premiers echantillons decodes : etat Ready ou Playing), jamais sur
    /// la seule foi du chargement. Encore en chargement au debut de la descente : la baisse attend (rampe raccourcie si la voix arrive
    /// avant son depart). Illisible, ou toujours pas prete a son depart : la voix ne passera pas, l'element reste a son niveau (une baisse
    /// deja engagee se defait) ; l'automation l'apprend par DecodeError ou a la fin de l'element. Ainsi l'antenne ne baisse jamais pour
    /// une voix qui ne partira pas, quel que soit le retard de l'evenement d'erreur du thread decodeur.</para>
    /// </summary>
    private void ProcessCue(OverlayCue? cue, ref OverlayCue? seen, ref int stage, int read, int startOffset, long nowTicks)
    {
        if (!ReferenceEquals(cue, seen)) { seen = cue; stage = 0; }
        if (cue is null || stage >= 3 || read <= 0) return;
        long pos = _positionFrames;
        long end = pos + read;
        if (stage < 2 && end > cue.DuckStartFrame && cue.Voice is { } pending && !ReferenceEquals(pending, this))
        {
            var voiceState = pending.State;
            if (voiceState is not (PlayerState.Ready or PlayerState.Playing))
            {
                if (voiceState == PlayerState.Loading && end <= cue.VoiceStartFrame) return; // la baisse attend la voix
                if (stage == 1) StartDuckRamp(1f, cue.UpFrames, 0, finishOnSilence: false);
                stage = 3; // la voix ne partira pas : ni baisse, ni depart decale
                return;
            }
        }
        if (stage == 0 && end > cue.DuckStartFrame)
        {
            long from = Math.Max(pos, cue.DuckStartFrame);
            int delay = (int)(from - pos);
            // Armee en retard (position deja dans la descente) : la rampe est raccourcie pour finir au depart de la voix.
            int ramp = (int)Math.Clamp(cue.VoiceStartFrame - from, 0, cue.DownFrames);
            if (cue.DuckGain < 1f || _duckGain < 1f) StartDuckRamp(cue.DuckGain, ramp, delay, finishOnSilence: false);
            stage = 1;
        }
        if (stage == 1 && end > cue.VoiceStartFrame)
        {
            var voice = cue.Voice;
            if (voice is not null && !ReferenceEquals(voice, this))
                voice.StartFromRt(startOffset + (int)Math.Clamp(cue.VoiceStartFrame - pos, 0, read), nowTicks);
            stage = 2;
        }
        if (stage == 2 && end > cue.DuckEndFrame)
        {
            int delay = (int)Math.Clamp(cue.DuckEndFrame - pos, 0, read);
            StartDuckRamp(cue.ReleaseToSilence ? 0f : 1f, cue.UpFrames, delay, cue.ReleaseToSilence);
            stage = 3;
        }
    }

    private void StartDuckRamp(float target, int frames, int delay, bool finishOnSilence)
    {
        _duckDelay = Math.Max(0, delay);
        _duckFinishOnSilence = finishOnSilence;
        _duckTarget = target;
        _duckElapsed = 0;
        if (frames <= 0 && _duckDelay == 0)
        {
            _duckGain = target; // saut immediat (baisse deja en place au depart)
            _duckStart = target;
            _duckTotal = 0;
            return;
        }
        _duckStart = _duckGain;
        _duckTotal = Math.Max(1, frames);
    }

    private void BeginPlayback(long nowTicks)
    {
        _playPending = false;
        _positionFrames = 0;
        Volatile.Write(ref _pausedFlag, 0);
        _envGain = 1f; _envStart = 1f; _envTarget = 1f; _envTotal = 0; _envElapsed = 0;
        // Baisse remise a l'unite : elle ne survit pas a l'element (les cues armees avant le depart repartent de leur premiere etape).
        _duckGain = 1f; _duckStart = 1f; _duckTarget = 1f; _duckTotal = 0; _duckElapsed = 0; _duckDelay = 0; _duckFinishOnSilence = false;
        _overlayCueSeen = Volatile.Read(ref _overlayCue); _overlayStage = 0;
        _duckCueSeen = Volatile.Read(ref _duckCue); _duckStage = 0;
        _segueEmitted = false;
        _lastUnderrunFrame = long.MinValue;
        if (_pendingFadeInFrames > 0)
        {
            _envGain = 0f; _envStart = 0f;
            StartEnvelope(1f, _pendingFadeInFrames, _pendingFadeInCurve);
            _pendingFadeInFrames = 0;
        }
        Interlocked.Exchange(ref _state, (int)PlayerState.Playing);
        Events.Post(new AudioEvent(AudioEventKind.PlayerStarted, Id, 0, nowTicks, nowTicks - _playIssuedTicks));
    }

    private void FinishPlayback(long nowTicks, AudioEventKind kind)
    {
        Interlocked.Exchange(ref _state, (int)PlayerState.Ended);
        _pendingStartOffset = -1;
        Events.Post(new AudioEvent(kind, Id, _positionFrames, nowTicks));
    }

    private void StartEnvelope(float target, int frames, FadeCurve curve)
    {
        _envStart = _envGain;
        _envTarget = target;
        _envTotal = frames;
        _envElapsed = 0;
        _envCurve = curve;
    }

    private void MixWithGain(ReadOnlySpan<float> src, Span<float> dest, int frames, int channels)
    {
        float baseGain = _itemGain * _userGain;
        float peakL = 0f, peakR = 0f;
        int i = 0;
        for (int f = 0; f < frames; f++)
        {
            float g = baseGain * NextEnvelopeGain() * NextDuckGain();
            for (int c = 0; c < channels; c++, i++)
            {
                float v = src[i] * g;
                dest[i] += v;
                float a = v < 0 ? -v : v;
                if (c == 0) { if (a > peakL) peakL = a; }
                else if (a > peakR) peakR = a;
            }
        }
        Volatile.Write(ref _peakL, peakL);
        Volatile.Write(ref _peakR, peakR);
    }

    private float NextEnvelopeGain()
    {
        if (_envTotal == 0) return _envGain;
        if (_envElapsed >= _envTotal)
        {
            _envGain = _envTarget;
            return _envGain;
        }
        float t = (float)_envElapsed / _envTotal;
        // Poids du niveau de depart : 1 -> 0 selon la courbe. Vaut pour un fade-out (1 -> 0) comme pour un fade-in (0 -> 1).
        float shape = FadeShapes.FadeOut(_envCurve, t);
        _envGain = _envTarget + (_envStart - _envTarget) * shape;
        _envElapsed++;
        return _envGain;
    }

    /// <summary>Enveloppe de baisse, une frame : attente du delai, puis rampe en S (smoothstep) de _duckStart a _duckTarget.</summary>
    private float NextDuckGain()
    {
        if (_duckDelay > 0) { _duckDelay--; return _duckGain; }
        if (_duckTotal == 0) return _duckGain;
        if (_duckElapsed >= _duckTotal)
        {
            _duckGain = _duckTarget;
            return _duckGain;
        }
        float t = (float)_duckElapsed / _duckTotal;
        float s = t * t * (3f - 2f * t);
        _duckGain = _duckStart + (_duckTarget - _duckStart) * s;
        _duckElapsed++;
        return _duckGain;
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        Interlocked.Exchange(ref _state, (int)PlayerState.Empty);
        _loadSignal.Set();
        if (!_decoderThread.Join(TimeSpan.FromSeconds(2)))
        {
            // Le thread est en arriere-plan : il mourra avec le process.
        }
        _loadSignal.Dispose();
    }
}
