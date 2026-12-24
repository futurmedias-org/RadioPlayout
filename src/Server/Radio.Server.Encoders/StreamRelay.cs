using System.Diagnostics;
using System.Threading.Channels;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Server.Encoders;

/// <summary>Relais d'un point de montage vers une cible externe (ADR-0051), vu du processus de secours.</summary>
public interface IStreamRelay : IAsyncDisposable
{
    EncoderProfileDto Target { get; }
    EncoderStatusDto Status { get; }
    void Start();
    void SetMetadata(string song);
}

/// <summary>Reglages d'un relais. InputRestart : pause entre deux lancements de ffmpeg ; InputStall : sans un octet pendant ce delai, ffmpeg est relance.</summary>
public sealed record StreamRelayOptions(TimeSpan? ConnectTimeout = null, TimeSpan? MaxBackoff = null, TimeSpan? InputRestart = null, TimeSpan? InputStall = null, int QueueSeconds = 6)
{
    public TimeSpan ConnectTimeoutValue => ConnectTimeout ?? TimeSpan.FromSeconds(10);
    /// <summary>3 s : pendant la bascule d'une sortie ou d'un pod, la cible refuse (montage occupe) jusqu'au depart de l'ancienne source, et le trou se mesure en essais.</summary>
    public TimeSpan MaxBackoffValue => MaxBackoff ?? TimeSpan.FromSeconds(3);
    public TimeSpan InputRestartValue => InputRestart ?? TimeSpan.FromMilliseconds(500);
    public TimeSpan InputStallValue => InputStall ?? TimeSpan.FromSeconds(10);
}

/// <summary>
/// Relais (ADR-0051) : <c>ffmpeg -i http://icecast/montage -c copy</c> vers la sortie standard, les octets partent vers la cible par les memes connexions
/// source que les encodeurs (<see cref="IStreamSink"/> : Icecast, SHOUTcast, mot de passe jamais sur une ligne de commande). Rien n'est reencode :
/// le flux relaye est celui du montage local, le serveur ou son secours selon le repli d'Icecast, et la cible n'a qu'une connexion source qui ne
/// tombe pas quand le serveur redemarre. Si ffmpeg s'arrete (Icecast relance), il est relance sans fermer la connexion vers la cible : elle
/// tient jusqu'au delai de son serveur. La connexion ne s'ouvre qu'une fois les premiers octets recus : une source muette ne prend pas le montage.
/// </summary>
public sealed class StreamRelay : IStreamRelay
{
    private readonly EncoderProfileDto _target;
    private readonly string _inputUrl;
    private readonly string _ffmpeg;
    private readonly Func<IStreamSink> _sinkFactory;
    private readonly StreamRelayOptions _opt;
    private readonly ILogger _log;
    private readonly Channel<ReadOnlyMemory<byte>> _queue;
    private readonly CancellationTokenSource _cts = new();
    private readonly object _gate = new();
    private Task? _input;
    private Task? _network;
    private CancellationTokenSource? _metadataCts;
    private EncoderState _state = EncoderState.Stopped;
    private DateTime? _connectedSince;
    private DateTime? _nextRetry;
    private long _bytesSent;
    private long _bytesIn;
    private int _reconnects;
    private int _inputRestarts;
    private long _dropped;
    private string? _lastError;
    private string? _lastSong;

    public StreamRelay(EncoderProfileDto target, string inputUrl, string ffmpegPath, Func<IStreamSink>? sinkFactory = null, StreamRelayOptions? options = null, ILogger? log = null)
    {
        _target = target;
        _inputUrl = inputUrl;
        _ffmpeg = ffmpegPath;
        _opt = options ?? new StreamRelayOptions();
        _log = log ?? NullLogger.Instance;
        _sinkFactory = sinkFactory ?? (() => SinkFactory.Create(target.ServerKind, SinkOptions.From(target), _opt.ConnectTimeoutValue));
        int chunks = Math.Max(16, FfmpegStreamEncoder.NominalBitrateKbps(target.Codec, target.BitrateKbps) * 1000 / 8 * _opt.QueueSeconds / 4096);
        _queue = Channel.CreateBounded<ReadOnlyMemory<byte>>(new BoundedChannelOptions(chunks) { FullMode = BoundedChannelFullMode.DropOldest, SingleReader = true, SingleWriter = true },
            _ => Interlocked.Increment(ref _dropped));
    }

    public EncoderProfileDto Target => _target;
    public string InputUrl => _inputUrl;
    public long BytesIn => Interlocked.Read(ref _bytesIn);
    public int InputRestarts => Volatile.Read(ref _inputRestarts);

    public EncoderStatusDto Status
    {
        get
        {
            lock (_gate)
                return new EncoderStatusDto(_target.Name, _state, TargetText, "relais " + FfmpegStreamEncoder.Describe(_target.Codec, _target.BitrateKbps), _connectedSince, Interlocked.Read(ref _bytesSent),
                    _reconnects, Interlocked.Read(ref _dropped), _lastError, _lastSong, _nextRetry, null, Volatile.Read(ref _inputRestarts), null);
        }
    }

    private string TargetText => _target.ServerKind == StreamServerKind.Shoutcast ? $"shoutcast://{_target.Host}:{_target.Port}" : $"icecast://{_target.Host}:{_target.Port}{(_target.Mount.StartsWith('/') ? "" : "/")}{_target.Mount}";

    /// <summary>
    /// Arguments ffmpeg (publics pour les tests). -c copy : rien n'est reencode, codec, debit et frequence sont ceux du montage local ; -icy 0 : pas de
    /// titres melanges aux trames ; une petite sonde : un flux radio n'a rien d'autre a montrer et le premier octet part plus vite.
    /// </summary>
    public static string BuildArguments(string inputUrl, StreamCodec codec)
    {
        string muxer = codec switch
        {
            StreamCodec.Mp3 => "-f mp3 -write_xing 0 -id3v2_version 0",
            StreamCodec.Aac => "-f adts",
            _ => throw new ArgumentOutOfRangeException(nameof(codec), "le relais ne prend que MP3 et AAC"),
        };
        return $"-hide_banner -loglevel error -nostdin -user_agent RadioPlayout-relais/1.0 -icy 0 -probesize 16384 -analyzeduration 0 -i {inputUrl} -vn -map 0:a:0 -c copy {muxer} -flush_packets 1 pipe:1";
    }

    public void Start()
    {
        if (_input is not null) return;
        _input = Task.Run(() => InputLoopAsync(_cts.Token));
        _network = Task.Run(() => NetworkLoopAsync(_cts.Token));
        SetState(EncoderState.Connecting, null);
    }

    // ------------------------------------------------------------------ entree : ffmpeg -c copy

    private async Task InputLoopAsync(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            long before = Interlocked.Read(ref _bytesIn);
            string? reason = null;
            try { reason = await RunFfmpegAsync(ct); }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception ex) { reason = ex.Message; }
            if (ct.IsCancellationRequested) break;
            Interlocked.Increment(ref _inputRestarts);
            bool flowed = Interlocked.Read(ref _bytesIn) > before;
            // Journal sobre : un montage absent (Icecast relance) fait echouer ffmpeg en boucle jusqu'a son retour.
            if (flowed) _log.LogWarning("Relais {Name} : entree {Url} interrompue ({Reason}) ; nouvel essai", _target.Name, _inputUrl, reason ?? "fin du flux");
            else _log.LogDebug("Relais {Name} : entree {Url} indisponible ({Reason})", _target.Name, _inputUrl, reason ?? "fin du flux");
            lock (_gate) _lastError = "entrée : " + (reason ?? "fin du flux");
            try { await Task.Delay(_opt.InputRestartValue, ct); } catch (OperationCanceledException) { break; }
        }
    }

    /// <summary>Un lancement de ffmpeg : rend la raison de sa fin. Le lecteur a sa propre minuterie : un ffmpeg qui ne rend plus rien est tue.</summary>
    private async Task<string?> RunFfmpegAsync(CancellationToken ct)
    {
        using var process = Process.Start(new ProcessStartInfo(_ffmpeg, BuildArguments(_inputUrl, _target.Codec))
        {
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
            CreateNoWindow = true,
        }) ?? throw new InvalidOperationException("ffmpeg n'a pas demarre");
        string lastError = "";
        process.ErrorDataReceived += (_, e) => { if (!string.IsNullOrWhiteSpace(e.Data)) lastError = e.Data; };
        process.BeginErrorReadLine();
        var stdout = process.StandardOutput.BaseStream;
        var buf = new byte[16 * 1024];
        try
        {
            while (true)
            {
                using var read = CancellationTokenSource.CreateLinkedTokenSource(ct);
                read.CancelAfter(_opt.InputStallValue);
                int n;
                try { n = await stdout.ReadAsync(buf, read.Token); }
                catch (OperationCanceledException) when (!ct.IsCancellationRequested) { return $"aucun octet depuis {_opt.InputStallValue.TotalSeconds:F0} s"; }
                if (n <= 0)
                {
                    await process.WaitForExitAsync(ct).WaitAsync(TimeSpan.FromSeconds(2), ct);
                    return string.IsNullOrEmpty(lastError) ? $"ffmpeg termine (code {process.ExitCode})" : lastError;
                }
                Interlocked.Add(ref _bytesIn, n);
                _queue.Writer.TryWrite(buf.AsMemory(0, n).ToArray());
            }
        }
        finally { Kill(process); }
    }

    private static void Kill(Process p)
    {
        try { if (!p.HasExited) p.Kill(entireProcessTree: true); } catch (Exception) { }
    }

    // ------------------------------------------------------------------ sortie : connexion source vers la cible

    private async Task NetworkLoopAsync(CancellationToken ct)
    {
        int attempt = 0;
        while (!ct.IsCancellationRequested)
        {
            IStreamSink? sink = null;
            bool connected = false;
            long sessionStart = 0;
            try
            {
                // Pas de source muette : la connexion attend les premiers octets de l'entree.
                if (!await _queue.Reader.WaitToReadAsync(ct)) break;
                sink = _sinkFactory();
                SetState(EncoderState.Connecting, null);
                await sink.ConnectAsync(ct);
                connected = true;
                attempt = 0;
                sessionStart = Stopwatch.GetTimestamp();
                lock (_gate) { _connectedSince = DateTime.UtcNow; _nextRetry = null; }
                SetState(EncoderState.Streaming, null);
                _log.LogInformation("Relais {Name} : {Url} -> {Target}", _target.Name, _inputUrl, sink.Target);
                // Ce qui s'est accumule pendant la coupure part a la trappe : on repart du direct, comme un encodeur.
                while (_queue.Reader.TryRead(out _)) { }
                if (_lastSong is { } song && _target.MetadataMode != MetadataMode.Off) ScheduleMetadata(song, TimeSpan.FromSeconds(2));
                using var session = CancellationTokenSource.CreateLinkedTokenSource(ct);
                var sending = SendAsync(sink, session.Token);
                var closed = sink.Closed;
                if (await Task.WhenAny(sending, closed) == closed)
                {
                    string reason = await closed;
                    session.Cancel();
                    try { await sending; } catch (Exception) { }
                    throw new IOException(reason);
                }
                await sending;
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { break; }
            catch (Exception ex)
            {
                double sessionSeconds = connected ? Stopwatch.GetElapsedTime(sessionStart).TotalSeconds : 0;
                bool immediate = sessionSeconds >= 5;
                attempt = immediate ? 0 : attempt + 1;
                var delay = immediate ? TimeSpan.Zero : TimeSpan.FromSeconds(Math.Min(_opt.MaxBackoffValue.TotalSeconds, Math.Pow(2, Math.Min(attempt - 1, 10))));
                lock (_gate) { if (_state == EncoderState.Streaming) _reconnects++; _connectedSince = null; _nextRetry = DateTime.UtcNow + delay; }
                SetState(EncoderState.Retrying, ex.Message);
                _log.LogWarning("Relais {Name} : {Error} ; nouvel essai dans {Delay} s", _target.Name, ex.Message, delay.TotalSeconds);
                if (delay > TimeSpan.Zero)
                {
                    try { await Task.Delay(delay, ct); } catch (OperationCanceledException) { break; }
                }
            }
            finally { sink?.Dispose(); }
        }
        SetState(EncoderState.Stopped, null);
    }

    private async Task SendAsync(IStreamSink sink, CancellationToken token)
    {
        await foreach (var chunk in _queue.Reader.ReadAllAsync(token))
        {
            await sink.WriteAsync(chunk, token);
            Interlocked.Add(ref _bytesSent, chunk.Length);
        }
    }

    // ------------------------------------------------------------------ titres : le meme appel que les encodeurs

    /// <summary>Nouveau titre : tout de suite, apres le delai du profil, ou jamais, selon son mode. Un titre en attente est remplace.</summary>
    public void SetMetadata(string song)
    {
        lock (_gate) _lastSong = song;
        if (_target.MetadataMode == MetadataMode.Off) return;
        ScheduleMetadata(song, _target.MetadataMode == MetadataMode.Delayed ? TimeSpan.FromSeconds(Math.Max(0, _target.MetadataDelaySeconds)) : TimeSpan.Zero);
    }

    private void ScheduleMetadata(string song, TimeSpan delay)
    {
        CancellationTokenSource cts;
        try { cts = CancellationTokenSource.CreateLinkedTokenSource(_cts.Token); }
        catch (ObjectDisposedException) { return; }
        var previous = Interlocked.Exchange(ref _metadataCts, cts);
        try { previous?.Cancel(); } catch (ObjectDisposedException) { }
        _ = Task.Run(async () =>
        {
            try
            {
                if (delay > TimeSpan.Zero) await Task.Delay(delay, cts.Token);
                bool streaming;
                lock (_gate) streaming = _state == EncoderState.Streaming;
                if (!streaming) return; // renvoye a la connexion
                using var sink = _sinkFactory();
                await sink.UpdateMetadataAsync(song, cts.Token);
                _log.LogInformation("Relais {Name} : titre « {Song} »", _target.Name, song);
            }
            catch (OperationCanceledException) { }
            catch (Exception ex)
            {
                lock (_gate) _lastError = "metadonnees : " + ex.Message;
                _log.LogWarning("Relais {Name} : metadonnees non envoyees : {Error}", _target.Name, ex.Message);
            }
        });
    }

    private void SetState(EncoderState state, string? error)
    {
        lock (_gate)
        {
            _state = state;
            if (error is not null) _lastError = error;
        }
    }

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        _queue.Writer.TryComplete();
        try { if (_input is not null) await _input; } catch (Exception) { }
        try { if (_network is not null) await _network; } catch (Exception) { }
        SetState(EncoderState.Stopped, null);
    }
}
