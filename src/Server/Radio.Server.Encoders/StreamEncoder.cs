using System.Diagnostics;
using System.Threading.Channels;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio;
using Radio.Audio.Mixing;
using Radio.Contracts;

namespace Radio.Server.Encoders;

/// <summary>Source PCM d'un encodeur : prise de bus en production, generateur en test.</summary>
public interface IPcmSource
{
    AudioFormat Format { get; }
    /// <summary>Lit jusqu'a destination.Length echantillons entrelaces disponibles ; 0 si rien pour l'instant.</summary>
    int Read(Span<float> destination);
    /// <summary>True si la source produit reellement du son en ce moment (sinon l'encodeur genere du silence au rythme reel).</summary>
    bool IsLive { get; }
}

/// <summary>Source qui peut ne pas encore avoir de son au demarrage de l'encodeur (prise du routeur, ADR-0051).</summary>
public interface IGatedPcmSource : IPcmSource
{
    /// <summary>Se termine quand la source a du son a rendre, ou quand son attente bornee est finie : jamais une attente sans fin.</summary>
    Task WaitForSoundAsync(CancellationToken ct);
}

/// <summary>Prise de bus : live tant que le bus rend des blocs.</summary>
public sealed class TapPcmSource : IPcmSource
{
    private readonly BusTap _tap;
    private long _lastWritten;
    private long _lastChangeTicks = Stopwatch.GetTimestamp();

    public TapPcmSource(BusTap tap) => _tap = tap;
    public AudioFormat Format => _tap.Format;
    /// <summary>La prise elle-meme (blocs perdus quand le lecteur ne suit plus).</summary>
    public BusTap Tap => _tap;
    public int Read(Span<float> destination) => _tap.Read(destination);
    public bool IsLive
    {
        get
        {
            long w = _tap.WrittenFrames;
            if (w != _lastWritten) { _lastWritten = w; _lastChangeTicks = Stopwatch.GetTimestamp(); return true; }
            return MonotonicClock.Default.MsSince(_lastChangeTicks) < 500;
        }
    }
}

/// <summary>Generateur de test : sinus a -12 dBFS, pour verifier une connexion sans moteur audio.</summary>
public sealed class TonePcmSource : IPcmSource
{
    private double _phase;
    private readonly double _freq;

    public TonePcmSource(AudioFormat format, double frequencyHz = 1000) { Format = format; _freq = frequencyHz; }
    public AudioFormat Format { get; }
    public bool IsLive => true;

    public int Read(Span<float> destination)
    {
        int ch = Format.Channels;
        double step = 2 * Math.PI * _freq / Format.SampleRate;
        for (int i = 0; i < destination.Length; i += ch)
        {
            float v = (float)(0.25 * Math.Sin(_phase));
            for (int c = 0; c < ch && i + c < destination.Length; c++) destination[i + c] = v;
            _phase += step;
            if (_phase > 2 * Math.PI) _phase -= 2 * Math.PI;
        }
        return destination.Length;
    }
}

/// <summary>
/// Reglages d'un encodeur. StallTimeout : chien de garde (complement ADR-0013 du 2026-10-08), un flux connecte qui n'envoie plus aucun octet,
/// ou un FFmpeg que la pompe n'alimente plus, pendant ce delai est relance (nouvel FFmpeg, cadence remise a zero, nouvelle connexion) ;
/// 5 s par defaut, <see cref="TimeSpan.Zero"/> le desactive. Clock : horloge de la pompe et du chien de garde (tests de longue duree).
/// FirstBytesTimeout : attente des premiers octets de FFmpeg avant une connexion, 2 s par defaut (voir <see cref="StreamEncoder"/>) ; au-dela, la connexion part quand meme.
/// </summary>
public sealed record StreamEncoderOptions(TimeSpan? ConnectTimeout = null, TimeSpan? MaxBackoff = null, int PumpMs = 20, int QueueSeconds = 6,
    TimeSpan? StallTimeout = null, TimeSpan? WatchdogPeriod = null, MonotonicClock? Clock = null, TimeSpan? FirstBytesTimeout = null)
{
    public TimeSpan ConnectTimeoutValue => ConnectTimeout ?? TimeSpan.FromSeconds(10);
    public TimeSpan MaxBackoffValue => MaxBackoff ?? TimeSpan.FromSeconds(60);
    public TimeSpan StallTimeoutValue => StallTimeout ?? TimeSpan.FromSeconds(5);
    public TimeSpan WatchdogPeriodValue => WatchdogPeriod ?? TimeSpan.FromSeconds(1);
    public MonotonicClock ClockValue => Clock ?? MonotonicClock.Default;
    public TimeSpan FirstBytesTimeoutValue => FirstBytesTimeout ?? TimeSpan.FromSeconds(2);
}

/// <summary>
/// Un flux : pompe PCM au rythme reel (prise de bus ou silence si le bus ne rend rien), FFmpeg, file d'octets bornee,
/// connexion serveur avec reconnexion a recul exponentiel (1, 2, 4... 60 s) sans jamais bloquer la pompe, metadonnees
/// immediates ou differees. Aucun appel ne remonte d'exception vers l'antenne : tout finit dans le statut.
/// <para>Chiens de garde (complement ADR-0013 du 2026-10-08, apres deux jours de flux mort sans alerte) : octets envoyes et alimentation de
/// FFmpeg surveilles chaque seconde (relance au-dela de <see cref="StreamEncoderOptions.StallTimeout"/>, comptee dans Restarts) ; fermeture de
/// la connexion par le serveur detectee tout de suite (<see cref="IStreamSink.Closed"/>) ; titres refuses par le serveur (« source
/// inexistante ») verifies, puis reconnexion.</para>
/// <para>Prise du montage (ADR-0051, complement du 2026-11-05) : une connexion fait basculer les auditeurs du flux de secours (fallback-override), elle ne part donc
/// qu'avec du son a envoyer. <see cref="Start"/> ne bloque jamais : sur une source qui n'a pas encore de son (<see cref="IGatedPcmSource"/>), FFmpeg, la pompe et la
/// connexion attendent en tache de fond (etat « connexion »), et la connexion attend ensuite les premiers octets de FFmpeg. Ces deux attentes sont bornees.</para>
/// </summary>
public sealed class StreamEncoder : IAsyncDisposable
{
    private readonly EncoderProfileDto _profile;
    private readonly string _ffmpeg;
    private readonly IPcmSource _source;
    private readonly Func<IStreamSink> _sinkFactory;
    private readonly StreamEncoderOptions _opt;
    private readonly MonotonicClock _clock;
    private readonly ILogger _log;
    private readonly Channel<ReadOnlyMemory<byte>> _queue;
    private readonly CancellationTokenSource _cts = new();
    private readonly object _statusGate = new();
    private readonly object _ffmpegGate = new();
    private FfmpegStreamEncoder? _encoder;
    private PcmPump? _pump;
    private int _startRequested;
    private Task? _starting;
    private Task? _network;
    private Task? _watchdog;
    private Task? _metadataTask;
    private CancellationTokenSource? _metadataCts;
    private string? _pendingSong;
    private string? _lastSong;
    private EncoderState _state = EncoderState.Stopped;
    private DateTime? _connectedSince;
    private DateTime? _nextRetry;
    private long _bytesSent;
    private long _pcmBytesFed;
    private int _reconnects;
    private long _droppedChunks;
    private string? _lastError;

    // Connexion en cours (annulee par le chien de garde ou par la verification des titres) et raison de la coupure demandee.
    private CancellationTokenSource? _session;
    private string? _dropReason;
    private int _metadataRejections;

    // Chien de garde (thread du chien de garde seul, sauf lectures publiees)
    private long _wdSent, _wdSentTicks, _wdFed, _wdFedTicks;
    private long _streamingSinceTicks;
    private long _graceUntilTicks;
    private long _nextRestartTicks;
    private long _restartBackoffTicks;
    private long _stallFromTicks; // 0 = pas de blocage en cours ; sinon derniere progression avant le blocage (publie)
    private bool _episodeWhileStreaming;
    private int _restarts;

    public StreamEncoder(EncoderProfileDto profile, string ffmpegPath, IPcmSource source, Func<IStreamSink>? sinkFactory = null, StreamEncoderOptions? options = null, ILogger? log = null)
    {
        _profile = profile;
        _ffmpeg = ffmpegPath;
        _source = source;
        _opt = options ?? new StreamEncoderOptions();
        _clock = _opt.ClockValue;
        _log = log ?? NullLogger.Instance;
        _sinkFactory = sinkFactory ?? (() => SinkFactory.Create(profile.ServerKind, SinkOptions.From(profile), _opt.ConnectTimeoutValue));
        // File bornee a QueueSeconds : dimensionnee sur le debit du profil, ou sur le pire cas d'un codec sans perte.
        int chunks = Math.Max(16, FfmpegStreamEncoder.NominalBitrateKbps(profile.Codec, profile.BitrateKbps) * 1000 / 8 * _opt.QueueSeconds / 4096);
        _queue = Channel.CreateBounded<ReadOnlyMemory<byte>>(new BoundedChannelOptions(chunks) { FullMode = BoundedChannelFullMode.DropOldest, SingleReader = true, SingleWriter = true },
            _ => Interlocked.Increment(ref _droppedChunks));
    }

    public EncoderProfileDto Profile => _profile;
    public event Action<EncoderStatusDto>? StatusChanged;

    /// <summary>
    /// Blocage detecte hors connexion (FFmpeg plus alimente pendant une reconnexion) : le flux connecte, lui, passe en reconnexion et l'hote
    /// leve l'incident « flux coupe » sur ce changement d'etat. Message pret a afficher.
    /// </summary>
    public event Action<string>? Incident;

    /// <summary>Octets PCM donnes a FFmpeg depuis le demarrage (diagnostic du chien de garde).</summary>
    public long PcmBytesFed => Interlocked.Read(ref _pcmBytesFed);

    /// <summary>Relances par le chien de garde.</summary>
    public int Restarts => Volatile.Read(ref _restarts);

    /// <summary>Secondes sans octet envoye quand le flux est BLOQUE (detecte par le chien de garde), null sinon.</summary>
    public double? StalledSeconds
    {
        get
        {
            long from = Interlocked.Read(ref _stallFromTicks);
            return from == 0 ? null : Math.Round(_clock.SecondsSince(from), 1);
        }
    }

    public EncoderStatusDto Status
    {
        get
        {
            lock (_statusGate)
            {
                // Debit reel (contrat 1.7) : octets envoyes depuis la lecture precedente, echantillonne au plus une fois par seconde.
                long now = Stopwatch.GetTimestamp(), bytes = Interlocked.Read(ref _bytesSent);
                double elapsed = (now - _rateTicks) / (double)Stopwatch.Frequency;
                if (_rateTicks == 0) { _rateTicks = now; _rateBytes = bytes; }
                else if (elapsed >= 1)
                {
                    _rateKbps = (bytes - _rateBytes) * 8 / elapsed / 1000;
                    _rateTicks = now;
                    _rateBytes = bytes;
                }
                return new EncoderStatusDto(_profile.Name, _state, Target, FfmpegStreamEncoder.Describe(_profile.Codec, _profile.BitrateKbps), _connectedSince, bytes,
                    _reconnects, Volatile.Read(ref _droppedChunks), _lastError, _lastSong, _nextRetry, _state == EncoderState.Streaming ? Math.Round(_rateKbps, 1) : null,
                    Volatile.Read(ref _restarts), StalledSeconds);
            }
        }
    }

    private long _rateTicks, _rateBytes;
    private double _rateKbps;

    private string Target => _profile.ServerKind == StreamServerKind.Shoutcast ? $"shoutcast://{_profile.Host}:{_profile.Port}" : $"icecast://{_profile.Host}:{_profile.Port}{(_profile.Mount.StartsWith('/') ? "" : "/")}{_profile.Mount}";

    /// <summary>Demarre le flux, sans jamais attendre : une source sans son encore retient FFmpeg, la pompe et la connexion, pas l'appelant.</summary>
    public void Start()
    {
        if (Interlocked.Exchange(ref _startRequested, 1) == 1) return;
        if (_source is IGatedPcmSource gated)
        {
            var sound = gated.WaitForSoundAsync(_cts.Token);
            if (!sound.IsCompletedSuccessfully)
            {
                _log.LogInformation("Encodeur {Name} : attend le premier son de sa prise avant de prendre {Target}", _profile.Name, Target);
                SetState(EncoderState.Connecting, null);
                _starting = StartAfterAsync(sound);
                return;
            }
        }
        StartNow();
    }

    private async Task StartAfterAsync(Task sound)
    {
        try { await sound; }
        catch (OperationCanceledException) { return; } // arrete avant d'avoir commence
        if (_cts.IsCancellationRequested) return;
        try { StartNow(); }
        catch (Exception ex)
        {
            _log.LogError("Encodeur {Name} : demarrage impossible : {Error}", _profile.Name, ex.Message);
            SetState(EncoderState.Failed, "démarrage impossible : " + ex.Message);
        }
    }

    private void StartNow()
    {
        long now = _clock.Now();
        _wdSentTicks = _wdFedTicks = now;
        _graceUntilTicks = now + _clock.TicksFor(_opt.StallTimeoutValue);
        StartFfmpeg();
        var fmt = _source.Format;
        int framesPerTick = Math.Max(64, fmt.SampleRate * _opt.PumpMs / 1000);
        _pump = new PcmPump(_profile.Name, _source, Write, readFrames: framesPerTick * 4, silenceFrames: framesPerTick, sleepMs: Math.Max(1, _opt.PumpMs / 2), _clock,
            onError: ex => { lock (_statusGate) _lastError = "pompe : " + ex.Message; });
        _pump.Start();
        _network = Task.Run(() => NetworkLoopAsync(_cts.Token));
        if (_opt.StallTimeoutValue > TimeSpan.Zero) _watchdog = Task.Run(() => WatchdogLoopAsync(_cts.Token));
        SetState(EncoderState.Connecting, null);
    }

    private void StartFfmpeg()
    {
        var enc = new FfmpegStreamEncoder(_ffmpeg, _source.Format, _profile.Codec, _profile.BitrateKbps, OnEncoded, _profile.ProcessorCommand, _profile.ExtraFfmpegArgs);
        enc.Exited += reason =>
        {
            if (_cts.IsCancellationRequested) return;
            _log.LogWarning("Encodeur {Name} : {Reason} ; redemarrage", _profile.Name, reason);
            lock (_statusGate) _lastError = reason;
            _ = Task.Run(async () =>
            {
                await Task.Delay(1000, _cts.Token).ContinueWith(_ => { });
                if (_cts.IsCancellationRequested) return;
                try { ReplaceFfmpeg(enc); }
                catch (Exception ex) { lock (_statusGate) _lastError = "ffmpeg : " + ex.Message; }
            });
        };
        enc.Start();
        Volatile.Write(ref _encoder, enc);
    }

    /// <summary>
    /// Arrete l'FFmpeg courant et en demarre un neuf. <paramref name="expected"/> : seulement si c'est encore lui le courant (redemarrage apres
    /// sa sortie, qui ne doit pas tuer celui qu'une relance du chien de garde vient de lancer) ; null : quel qu'il soit.
    /// </summary>
    private void ReplaceFfmpeg(FfmpegStreamEncoder? expected)
    {
        lock (_ffmpegGate)
        {
            var current = Volatile.Read(ref _encoder);
            if (expected is not null && !ReferenceEquals(current, expected))
            {
                try { expected.Stop(); } catch (Exception) { }
                return;
            }
            try { current?.Stop(); } catch (Exception) { }
            if (_cts.IsCancellationRequested) return;
            StartFfmpeg();
        }
    }

    private void OnEncoded(ReadOnlyMemory<byte> data)
    {
        // Copie : le tampon de lecture est reutilise par le thread lecteur.
        _queue.Writer.TryWrite(data.ToArray());
    }

    private void Write(ReadOnlySpan<byte> pcm)
    {
        var enc = Volatile.Read(ref _encoder);
        if (enc is null || !enc.IsRunning) return;
        try
        {
            enc.WritePcm(pcm);
            Interlocked.Add(ref _pcmBytesFed, pcm.Length);
        }
        catch (Exception) { /* ffmpeg en cours de redemarrage : le bloc est perdu, Exited s'en charge */ }
    }

    // ------------------------------------------------------------------
    // Connexion
    // ------------------------------------------------------------------

    /// <summary>Le serveur a ferme la connexion source (FIN ou reset).</summary>
    private sealed class SourceClosedException : IOException
    {
        public SourceClosedException(string message) : base(message) { }
    }

    private async Task NetworkLoopAsync(CancellationToken ct)
    {
        int attempt = 0;
        bool nothingStale = true;
        while (!ct.IsCancellationRequested)
        {
            // Une source muette ne prend pas le montage : les auditeurs resteraient sans rien entre la bascule du repli et les premiers octets de FFmpeg.
            await WaitForEncodedBytesAsync(ct);
            if (ct.IsCancellationRequested) break;
            IStreamSink? sink = null;
            var session = CancellationTokenSource.CreateLinkedTokenSource(ct);
            bool connected = false;
            long sessionStart = 0;
            try
            {
                sink = _sinkFactory();
                SetState(EncoderState.Connecting, null);
                await sink.ConnectAsync(ct);
                connected = true;
                attempt = 0;
                sessionStart = _clock.Now();
                Volatile.Write(ref _dropReason, null);
                Volatile.Write(ref _session, session);
                lock (_statusGate) { _connectedSince = DateTime.UtcNow; _nextRetry = null; }
                Interlocked.Exchange(ref _streamingSinceTicks, _clock.Now());
                SetState(EncoderState.Streaming, null);
                _log.LogInformation("Encodeur {Name} connecte a {Target}", _profile.Name, sink.Target);
                // Purge ce qui s'est accumule pendant la coupure : on repart du direct. Premiere connexion, du premier coup : rien n'est perime, et ces
                // premiers octets, attendus avant de se connecter, portent les en-tetes d'un flux Ogg.
                if (!nothingStale) while (_queue.Reader.TryRead(out _)) { }
                nothingStale = false;
                if (_lastSong is { } song && _profile.MetadataMode != MetadataMode.Off) ScheduleMetadata(song, TimeSpan.FromSeconds(2));
                // Envoi des octets, et en meme temps guet de la fermeture par le serveur : sans rien a envoyer (FFmpeg muet), une ecriture
                // n'echoue jamais et la socket resterait en CLOSE-WAIT (incident du 2026-10-06).
                var sending = SendAsync(sink, session.Token);
                var closed = sink.Closed;
                if (await Task.WhenAny(sending, closed) == closed)
                {
                    string reason = await closed;
                    session.Cancel();
                    try { await sending; } catch (Exception) { }
                    throw new SourceClosedException(reason);
                }
                await sending;
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception ex)
            {
                nothingStale = false;
                // Coupure demandee (chien de garde, titres refuses) ou fermeture par le serveur apres une vraie session : reconnexion immediate.
                string? requested = connected ? Interlocked.Exchange(ref _dropReason, null) : null;
                string message = requested ?? ex.Message;
                bool immediate = connected && (requested is not null || (ex is SourceClosedException && _clock.MsSince(sessionStart) >= 5000));
                attempt = immediate ? 0 : attempt + 1;
                var delay = immediate ? TimeSpan.Zero : TimeSpan.FromSeconds(Math.Min(_opt.MaxBackoffValue.TotalSeconds, Math.Pow(2, Math.Min(attempt - 1, 10))));
                lock (_statusGate) { if (_state == EncoderState.Streaming) _reconnects++; _connectedSince = null; _nextRetry = DateTime.UtcNow + delay; }
                SetState(EncoderState.Retrying, message);
                if (immediate) _log.LogWarning("Encodeur {Name} : {Error} ; reconnexion immediate", _profile.Name, message);
                else _log.LogWarning("Encodeur {Name} : {Error} ; nouvel essai dans {Delay} s", _profile.Name, message, delay.TotalSeconds);
                if (delay > TimeSpan.Zero)
                {
                    try { await Task.Delay(delay, ct); } catch (OperationCanceledException) { break; }
                }
            }
            finally
            {
                Interlocked.CompareExchange(ref _session, null, session);
                sink?.Dispose();
                session.Dispose();
            }
        }
        SetState(EncoderState.Stopped, null);
    }

    private async Task WaitForEncodedBytesAsync(CancellationToken ct)
    {
        // Bornee : un FFmpeg muet finit connecte, ou le chien de garde des octets le voit et le relance.
        using var bound = CancellationTokenSource.CreateLinkedTokenSource(ct);
        bound.CancelAfter(_opt.FirstBytesTimeoutValue);
        try { await _queue.Reader.WaitToReadAsync(bound.Token); }
        catch (OperationCanceledException) { }
    }

    private async Task SendAsync(IStreamSink sink, CancellationToken token)
    {
        await foreach (var chunk in _queue.Reader.ReadAllAsync(token))
        {
            await sink.WriteAsync(chunk, token);
            Interlocked.Add(ref _bytesSent, chunk.Length);
        }
    }

    /// <summary>Coupe la connexion en cours (s'il y en a une) : la boucle reseau se reconnecte tout de suite, avec cette raison dans le statut.</summary>
    private void DropSession(string reason)
    {
        var session = Volatile.Read(ref _session);
        if (session is null) return;
        Volatile.Write(ref _dropReason, reason);
        try { session.Cancel(); } catch (ObjectDisposedException) { }
    }

    // ------------------------------------------------------------------
    // Chien de garde (complement ADR-0013 du 2026-10-08)
    // ------------------------------------------------------------------

    private async Task WatchdogLoopAsync(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            try { await Task.Delay(_opt.WatchdogPeriodValue, ct); } catch (OperationCanceledException) { break; }
            try { CheckLiveness(); }
            catch (Exception ex) { _log.LogWarning("Encodeur {Name} : chien de garde : {Error}", _profile.Name, ex.Message); }
        }
    }

    /// <summary>
    /// Un tour du chien de garde : progression des octets envoyes (flux connecte) et de l'alimentation de FFmpeg (toujours : la pompe donne
    /// du silence quand le bus se tait, elle ne s'arrete jamais d'elle-meme). Au-dela du delai : relance. Interne pour les tests.
    /// </summary>
    internal void CheckLiveness()
    {
        if (_cts.IsCancellationRequested) return;
        long now = _clock.Now();
        long stallTicks = _clock.TicksFor(_opt.StallTimeoutValue);
        long sent = Interlocked.Read(ref _bytesSent), fed = Interlocked.Read(ref _pcmBytesFed);
        EncoderState state;
        lock (_statusGate) state = _state;
        bool sentMoved = sent != _wdSent, fedMoved = fed != _wdFed;
        if (sentMoved) { _wdSent = sent; _wdSentTicks = now; }
        if (fedMoved) { _wdFed = fed; _wdFedTicks = now; }
        // Grace apres une relance : FFmpeg et la connexion repartent ; les octets de la fin de l'ancien FFmpeg ne prouvent rien.
        bool inGrace = now < _graceUntilTicks;

        // Fin d'un blocage : le flux connecte envoie de nouveau (ou, pour un blocage hors connexion, FFmpeg est de nouveau alimente).
        if (!inGrace && Interlocked.Read(ref _stallFromTicks) != 0 && ((state == EncoderState.Streaming && sentMoved) || (!_episodeWhileStreaming && state != EncoderState.Streaming && fedMoved)))
        {
            double seconds = _clock.SecondsSince(Interlocked.Read(ref _stallFromTicks));
            Interlocked.Exchange(ref _stallFromTicks, 0);
            _restartBackoffTicks = 0;
            _nextRestartTicks = 0;
            _log.LogInformation("Encodeur {Name} : le flux avance de nouveau apres {Seconds:F0} s de blocage ({Restarts} relance(s) au total)", _profile.Name, seconds, Volatile.Read(ref _restarts));
        }

        if (inGrace) return;
        string? what = null;
        long lastProgress = 0;
        long streamingRef = Math.Max(_wdSentTicks, Interlocked.Read(ref _streamingSinceTicks));
        if (state == EncoderState.Streaming && now - streamingRef > stallTicks) { what = "aucun octet envoyé"; lastProgress = streamingRef; }
        else if (now - _wdFedTicks > stallTicks) { what = "FFmpeg n'est plus alimenté"; lastProgress = _wdFedTicks; }
        if (what is null) return;

        bool newEpisode = Interlocked.Read(ref _stallFromTicks) == 0;
        if (newEpisode)
        {
            Interlocked.Exchange(ref _stallFromTicks, lastProgress);
            _episodeWhileStreaming = state == EncoderState.Streaming;
        }
        if (now < _nextRestartTicks) return; // relance recente sans effet : on espace les suivantes
        Restart(what, now - lastProgress, state, newEpisode);
    }

    private void Restart(string what, long stalledTicks, EncoderState state, bool newEpisode)
    {
        int n = Interlocked.Increment(ref _restarts);
        double seconds = stalledTicks / (double)_clock.Frequency;
        string message = $"BLOQUÉ : {what} depuis {seconds:F0} s ; relance n° {n} (nouvel FFmpeg, nouvelle connexion)";
        _log.LogWarning("Encodeur {Name} : {Message}", _profile.Name, message);
        if (state == EncoderState.Streaming)
        {
            // L'hote leve l'incident « flux coupe » sur ce passage en reconnexion, avec ce message ; « retabli » quand il repart.
            lock (_statusGate) _nextRetry = DateTime.UtcNow;
            SetState(EncoderState.Retrying, message);
        }
        else
        {
            lock (_statusGate) _lastError = message;
            if (newEpisode) Incident?.Invoke($"Flux « {_profile.Name} » {message}");
        }

        long stallTicks = _clock.TicksFor(_opt.StallTimeoutValue);
        // 1. Connexion neuve (en parallele de la suite : la boucle reseau se reconnecte tout de suite).
        DropSession(message);
        // 2. Pompe : cadence remise a zero et arriere jete ; thread neuf si l'ancien ne tourne plus.
        if (_pump is { } pump)
        {
            pump.Resync();
            if (pump.BeatAgeMs > _opt.StallTimeoutValue.TotalMilliseconds)
            {
                _log.LogError("Encodeur {Name} : la pompe PCM ne tourne plus depuis {Ms} ms : nouveau thread", _profile.Name, pump.BeatAgeMs);
                pump.ReplaceThread();
            }
        }
        // 3. FFmpeg neuf (l'arret de l'ancien debloque aussi une ecriture coincee sur son entree).
        try { ReplaceFfmpeg(null); }
        catch (Exception ex) { lock (_statusGate) _lastError = "ffmpeg : " + ex.Message; }

        long now = _clock.Now();
        _graceUntilTicks = now + stallTicks;
        _restartBackoffTicks = _restartBackoffTicks == 0 ? 2 * stallTicks : Math.Min(_restartBackoffTicks * 2, _clock.TicksFor(_opt.MaxBackoffValue));
        _nextRestartTicks = now + _restartBackoffTicks;
        _wdFedTicks = now;
    }

    // ------------------------------------------------------------------
    // Metadonnees
    // ------------------------------------------------------------------

    /// <summary>Nouveau titre : envoye tout de suite, apres le delai du profil, ou jamais selon MetadataMode. Un titre en attente est remplace.</summary>
    public void SetMetadata(string song)
    {
        lock (_statusGate) _lastSong = song;
        if (_profile.MetadataMode == MetadataMode.Off) return;
        ScheduleMetadata(song, _profile.MetadataMode == MetadataMode.Delayed ? TimeSpan.FromSeconds(Math.Max(0, _profile.MetadataDelaySeconds)) : TimeSpan.Zero);
    }

    private void ScheduleMetadata(string song, TimeSpan delay)
    {
        _metadataCts?.Cancel();
        var cts = CancellationTokenSource.CreateLinkedTokenSource(_cts.Token);
        _metadataCts = cts;
        _pendingSong = song;
        _metadataTask = Task.Run(async () =>
        {
            try
            {
                if (delay > TimeSpan.Zero) await Task.Delay(delay, cts.Token);
                if (_state != EncoderState.Streaming) return; // renvoye a la reconnexion
                using var sink = _sinkFactory();
                await sink.UpdateMetadataAsync(song, cts.Token);
                Interlocked.Exchange(ref _metadataRejections, 0);
                _log.LogInformation("Encodeur {Name} : titre « {Song} »{Mount}", _profile.Name, song, string.IsNullOrWhiteSpace(_profile.MetadataMount) ? "" : " -> " + _profile.MetadataMount);
            }
            catch (OperationCanceledException) { }
            catch (Exception ex)
            {
                lock (_statusGate) _lastError = "métadonnées : " + ex.Message;
                _log.LogWarning("Encodeur {Name} : metadonnees non envoyees : {Error}", _profile.Name, ex.Message);
                if (ex is MetadataRejectedException rejected)
                {
                    try { await CheckAfterRejectedTitleAsync(rejected, cts.Token); }
                    catch (OperationCanceledException) { }
                }
            }
        }, cts.Token);
    }

    /// <summary>
    /// Titre refuse par le serveur (HTTP 400 / 404) sur le mount que cet encodeur alimente : le serveur ne connait peut-etre plus notre source
    /// (incident observe : « metadata on non-existent source /live » pendant deux jours, et rien d'autre). Verification : le serveur dit
    /// que la source n'existe pas, ou plus aucun octet ne part, ou deux refus de suite pour un codec dont le serveur accepte les titres
    /// (MP3, AAC) : reconnexion. Un refus isole sur un flux Ogg qui avance (titres ignores par Icecast) ne coupe rien.
    /// </summary>
    private async Task CheckAfterRejectedTitleAsync(MetadataRejectedException ex, CancellationToken ct)
    {
        if (ex.Status is not (400 or 404)) return; // 401 / 403 : identifiants d'administration, rien a voir avec la connexion source
        if (!string.IsNullOrWhiteSpace(_profile.MetadataMount) && !SameMount(_profile.MetadataMount!, _profile.Mount)) return; // titres sur un autre mount (ADR-0040)
        int rejections = Interlocked.Increment(ref _metadataRejections);
        if (_state != EncoderState.Streaming) return;
        long before = Interlocked.Read(ref _bytesSent);
        await Task.Delay(1500, ct);
        if (_state != EncoderState.Streaming) return;
        bool flowing = Interlocked.Read(ref _bytesSent) > before;
        bool acceptsTitles = _profile.Codec is StreamCodec.Mp3 or StreamCodec.Aac;
        string? why = ex.SourceMissing ? "le serveur ne connaît plus la source"
            : !flowing ? "plus aucun octet envoyé"
            : acceptsTitles && rejections >= 2 ? $"{rejections} refus de suite"
            : null;
        if (why is null)
        {
            _log.LogInformation("Encodeur {Name} : titre refuse, verification de la connexion : le flux avance, connexion gardee", _profile.Name);
            return;
        }
        string message = $"titres refusés par le serveur ({ex.Message}) : {why} ; reconnexion";
        _log.LogWarning("Encodeur {Name} : {Message}", _profile.Name, message);
        DropSession(message);
    }

    private static bool SameMount(string a, string b) => string.Equals("/" + a.Trim().TrimStart('/'), "/" + b.Trim().TrimStart('/'), StringComparison.Ordinal);

    private void SetState(EncoderState state, string? error)
    {
        EncoderStatusDto status;
        lock (_statusGate)
        {
            _state = state;
            if (error is not null) _lastError = error;
            status = Status;
        }
        StatusChanged?.Invoke(status);
    }

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        _metadataCts?.Cancel();
        _queue.Writer.TryComplete();
        try { if (_starting is not null) await _starting; } catch (Exception) { }
        try { if (_network is not null) await _network; } catch (Exception) { }
        try { if (_watchdog is not null) await _watchdog; } catch (Exception) { }
        try { _pump?.Dispose(); } catch (Exception) { }
        lock (_ffmpegGate) { try { Volatile.Read(ref _encoder)?.Stop(); } catch (Exception) { } }
        SetState(EncoderState.Stopped, null);
        _cts.Dispose();
    }
}
