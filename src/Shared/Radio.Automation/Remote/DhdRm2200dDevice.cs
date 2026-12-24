using System.Net;
using System.Net.Sockets;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;

namespace Radio.Automation.Remote;

public enum ConsoleLinkState { Disconnected = 0, Connecting = 1, Connected = 2 }

/// <summary>Etat de la liaison avec la console, tel que la fenetre Parametres et la puce d'etat l'affichent.</summary>
public sealed record ConsoleLinkStatus(
    ConsoleLinkState State,
    string Host,
    int Port,
    long BytesReceived,
    long FramesReceived,
    string? LastFrameHex,
    DateTime? LastFrameUtc,
    string? LastError,
    int Attempts,
    DateTime? ConnectedSinceUtc,
    DateTime? NextAttemptUtc,
    long Resyncs,
    string? DiscoveryError)
{
    public bool IsConnected => State == ConsoleLinkState.Connected;
    public static ConsoleLinkStatus Idle(string host, int port) => new(ConsoleLinkState.Disconnected, host, port, 0, 0, null, null, null, 0, null, null, 0, null);
}

/// <summary>Une source de diffusions UDP vue sur le port de decouverte (le RM2200D et son logiciel se cherchent en 2201).</summary>
public sealed record ConsoleDiscovery(string Address, int Port, DateTime FirstSeenUtc, DateTime LastSeenUtc, int Datagrams, string SampleHex);

/// <summary>Liaison avec une console : ce que le poste utilise (le pilote reel, ou un double dans les tests).</summary>
public interface IConsoleLink : IDisposable
{
    string Name { get; }
    ConsoleFraming Framing { get; }
    ConsoleLinkStatus Status { get; }
    /// <summary>A chaque changement d'etat, et au plus quatre fois par seconde quand les compteurs bougent. Thread quelconque.</summary>
    event Action<ConsoleLinkStatus>? StatusChanged;
    /// <summary>Chaque trame recue. Thread de lecture : ne pas toucher l'interface directement.</summary>
    event Action<ConsoleFrame>? FrameReceived;
    bool CaptureEnabled { get; set; }
    string CaptureDirectory { get; }
    /// <summary>Fichier de capture en cours (null tant que la capture n'est pas active) ; membre par defaut pour les doubles de test.</summary>
    string? CaptureFile => null;
    IReadOnlyList<ConsoleDiscovery> Discovered { get; }
    void Start();
    void Stop();
}

public sealed class DhdRm2200dOptions
{
    public string Host { get; set; } = "";
    public int Port { get; set; } = ConsoleMapping.DefaultPort;
    public ConsoleFraming Framing { get; set; } = ConsoleFraming.Dhd;
    /// <summary>Prefixe des cles de declenchement (« dhd:… »).</summary>
    public string Name { get; set; } = "dhd";
    /// <summary>Dossier des captures ; null = %LocalAppData%\RadioPlayout\console.</summary>
    public string? CaptureDirectory { get; set; }
    public bool CaptureEnabled { get; set; }
    public bool EnableDiscovery { get; set; } = true;
    public int DiscoveryPort { get; set; } = ConsoleMapping.DiscoveryPort;
    public TimeSpan InitialBackoff { get; set; } = TimeSpan.FromSeconds(1);
    public TimeSpan MaxBackoff { get; set; } = TimeSpan.FromSeconds(30);
    public TimeSpan ConnectTimeout { get; set; } = TimeSpan.FromSeconds(5);
    /// <summary>Blocs de 16 seulement : silence du flux apres lequel un bloc sans marqueurs en attente est livre tel quel.</summary>
    public TimeSpan IdleDrain { get; set; } = TimeSpan.FromMilliseconds(100);
}

/// <summary>
/// Annonce UDP du RM2200D sur le port 2201, toutes les 5 s : « DEADBEEF 00000326 24010898 C0A80A02 FFFFFF00 00000000 00000000 C0A80A02 »
/// — l'adresse IP de la console aux octets 12..15 (et repetee a la fin), son masque de sous-reseau aux octets 16..19.
/// </summary>
public static class DhdBeacon
{
    public static readonly byte[] Magic = { 0xDE, 0xAD, 0xBE, 0xEF };

    public static bool TryParse(ReadOnlySpan<byte> datagram, out IPAddress address, out IPAddress mask)
    {
        address = IPAddress.None;
        mask = IPAddress.None;
        if (datagram.Length < 20 || !datagram[..4].SequenceEqual(Magic)) return false;
        address = new IPAddress(datagram.Slice(12, 4));
        mask = new IPAddress(datagram.Slice(16, 4));
        return true;
    }

    /// <summary>Depuis l'hexadecimal compact garde comme echantillon d'une source de decouverte.</summary>
    public static bool TryParse(string? hex, out IPAddress address, out IPAddress mask)
    {
        address = IPAddress.None;
        mask = IPAddress.None;
        return ConsoleHex.TryParse(hex, out var bytes) && TryParse(bytes, out address, out mask);
    }
}

/// <summary>Recul exponentiel des reconnexions : 1 s, 2 s, 4 s… plafonne (30 s), remis a zero a chaque connexion reussie.</summary>
public sealed class ReconnectBackoff
{
    private readonly TimeSpan _initial;
    private readonly TimeSpan _max;
    private TimeSpan _current;

    public ReconnectBackoff(TimeSpan initial, TimeSpan max)
    {
        _initial = initial <= TimeSpan.Zero ? TimeSpan.FromMilliseconds(1) : initial;
        _max = max < _initial ? _initial : max;
        _current = TimeSpan.Zero;
    }

    public int Attempts { get; private set; }

    /// <summary>Delai avant la prochaine tentative (double a chaque appel jusqu'au plafond).</summary>
    public TimeSpan Next()
    {
        Attempts++;
        _current = _current == TimeSpan.Zero ? _initial : TimeSpan.FromTicks(Math.Min(_max.Ticks, _current.Ticks * 2));
        return _current;
    }

    public void Reset() { _current = TimeSpan.Zero; Attempts = 0; }
}

/// <summary>
/// Console DHD RM2200D (ADR-0038) : client TCP sur &lt;ip&gt;:2200 (le port du logiciel RM2200D.exe), a sens unique — la console parle, le
/// poste ecoute, rien n'est jamais renvoye. Le flux est decoupe en messages « FD LEN charge utile » (protocole releve sur la capture du
/// 2026-09-24 ; blocs de 16 et flux brut conserves pour les anciens reglages), decodes par <see cref="ConsoleMessage"/>. Reconnexion a
/// recul exponentiel (1 s → 30 s), compteurs, derniere trame, capture brute horodatee (les lectures TCP telles quelles : la verite terrain),
/// ecoute passive des diffusions UDP 2201 pour reperer l'adresse de la console. Comme peripherique de telecommande, chaque trame est un
/// declenchement « dhd:frame:&lt;hex&gt; » et les messages decodes en levent de types : « dhd:fader:&lt;n&gt;:open|close » (bit a l'antenne),
/// « dhd:fader:&lt;n&gt;:on|off » (bit ON), « dhd:key:&lt;id hex 4&gt;:down|up » et, pour une touche ON, « dhd:onkey:&lt;n&gt;:down|up ».
/// </summary>
public sealed class DhdRm2200dDevice : IRemoteControlDevice, IConsoleLink
{
    private static readonly TimeSpan StatusThrottle = TimeSpan.FromMilliseconds(250);
    private readonly DhdRm2200dOptions _options;
    private readonly ILogger _log;
    private readonly IClock _clock;
    private readonly object _gate = new();
    private readonly List<ConsoleDiscovery> _discovered = new();
    private readonly ConsoleCaptureLog _capture;
    private readonly ReconnectBackoff _backoff;
    /// <summary>Dernier etat connu de chaque fader (a l'antenne, ON) pour ne lever qu'un declencheur par changement ; oublie a chaque connexion.</summary>
    private readonly Dictionary<int, (bool OnAir, bool On)> _faderStates = new();
    private CancellationTokenSource? _cts;
    private Task? _loop;
    private Task? _discovery;
    private UdpClient? _udp;
    private TcpClient? _client;
    private ConsoleLinkStatus _status;
    private DateTime _lastStatusRaise;
    private bool _statusDirty;

    public DhdRm2200dDevice(DhdRm2200dOptions options, ILogger? log = null, IClock? clock = null)
    {
        _options = options;
        _log = log ?? NullLogger.Instance;
        _clock = clock ?? SystemClock.Instance;
        _backoff = new ReconnectBackoff(options.InitialBackoff, options.MaxBackoff);
        CaptureDirectory = options.CaptureDirectory ?? ConsoleMapping.DefaultCaptureDirectory;
        _capture = new ConsoleCaptureLog(CaptureDirectory, _log) { Enabled = options.CaptureEnabled };
        _status = ConsoleLinkStatus.Idle(options.Host, options.Port);
    }

    public string Name => _options.Name;
    public string Host => _options.Host;
    public int Port => _options.Port;
    public ConsoleFraming Framing => _options.Framing;
    public bool IsOpen => Status.IsConnected;
    public ConsoleLinkStatus Status { get { lock (_gate) return _status; } }
    public string CaptureDirectory { get; }
    public bool CaptureEnabled { get => _capture.Enabled; set => _capture.Enabled = value; }
    public string? CaptureFile => _capture.CurrentFile;
    public IReadOnlyList<ConsoleDiscovery> Discovered { get { lock (_gate) return _discovered.ToList(); } }

    public event Action<string>? Triggered;
    public event Action<string>? Fault;
    public event Action<ConsoleFrame>? FrameReceived;
    public event Action<ConsoleLinkStatus>? StatusChanged;

    /// <summary>
    /// « dhd:192.168.1.50 », « dhd:192.168.1.50:2200 » ou « 192.168.1.50:2200 » ; decoupage DHD par defaut, « :raw » en dernier segment
    /// force le flux brut, « :blocks16 » les anciens blocs de 16.
    /// </summary>
    public static DhdRm2200dDevice FromSpec(string spec, ILogger? log = null)
    {
        var options = ParseSpec(spec);
        return new DhdRm2200dDevice(options, log);
    }

    public static DhdRm2200dOptions ParseSpec(string spec)
    {
        var parts = spec.Split(':', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).ToList();
        if (parts.Count > 0 && parts[0].Equals("dhd", StringComparison.OrdinalIgnoreCase)) parts.RemoveAt(0);
        if (parts.Count == 0) throw new ArgumentException("Console : adresse attendue, ex. dhd:192.168.1.50[:2200]");
        var options = new DhdRm2200dOptions { Host = parts[0] };
        for (int i = 1; i < parts.Count; i++)
        {
            if (int.TryParse(parts[i], out var port) && port is >= 1 and <= 65535) options.Port = port;
            else if (parts[i].Equals("raw", StringComparison.OrdinalIgnoreCase)) options.Framing = ConsoleFraming.Raw;
            else if (parts[i].Equals("blocks16", StringComparison.OrdinalIgnoreCase)) options.Framing = ConsoleFraming.Blocks16;
            else if (parts[i].Equals("dhd", StringComparison.OrdinalIgnoreCase)) options.Framing = ConsoleFraming.Dhd;
            else throw new ArgumentException($"Console : segment « {parts[i]} » inconnu dans « {spec} » (port, dhd, raw ou blocks16)");
        }
        return options;
    }

    public void Start()
    {
        lock (_gate)
        {
            if (_loop is not null) return;
            _cts = new CancellationTokenSource();
        }
        var ct = _cts!.Token;
        // Sans adresse, seule l'ecoute des annonces UDP tourne (bouton « Rechercher sur le reseau » avant toute configuration).
        if (!string.IsNullOrWhiteSpace(_options.Host)) _loop = Task.Run(() => LoopAsync(ct), CancellationToken.None);
        else Update(s => s with { State = ConsoleLinkState.Disconnected, LastError = "aucune adresse : écoute des annonces UDP seulement" }, force: true);
        if (_options.EnableDiscovery) _discovery = Task.Run(() => DiscoveryLoopAsync(ct), CancellationToken.None);
    }

    public void Stop()
    {
        CancellationTokenSource? cts;
        lock (_gate) { cts = _cts; _cts = null; }
        if (cts is null) return;
        try { cts.Cancel(); } catch (ObjectDisposedException) { }
        try { _client?.Close(); } catch (Exception) { }
        try { _udp?.Close(); } catch (Exception) { }
        try { Task.WhenAll(new[] { _loop, _discovery }.Where(t => t is not null)!).Wait(TimeSpan.FromSeconds(2)); } catch (Exception) { }
        _loop = null;
        _discovery = null;
        cts.Dispose();
        _capture.Close(); // le fichier de capture se lit et se copie librement une fois la liaison arretee
        Update(s => s with { State = ConsoleLinkState.Disconnected, ConnectedSinceUtc = null, NextAttemptUtc = null }, force: true);
    }

    public void Dispose()
    {
        Stop();
        _capture.Dispose();
    }

    // ------------------------------------------------------------------ TCP

    private async Task LoopAsync(CancellationToken ct)
    {
        var reader = new ConsoleFrameReader(_options.Framing);
        bool wasConnected = false;
        while (!ct.IsCancellationRequested)
        {
            Update(s => s with { State = ConsoleLinkState.Connecting, Attempts = s.Attempts + 1, NextAttemptUtc = null }, force: true);
            var client = new TcpClient { NoDelay = true };
            lock (_gate) _client = client;
            try
            {
                using (var timeout = CancellationTokenSource.CreateLinkedTokenSource(ct))
                {
                    timeout.CancelAfter(_options.ConnectTimeout);
                    try { await client.ConnectAsync(_options.Host, _options.Port, timeout.Token); }
                    catch (OperationCanceledException) when (!ct.IsCancellationRequested) { throw new TimeoutException($"pas de réponse de {_options.Host}:{_options.Port} en {_options.ConnectTimeout.TotalSeconds:0} s"); }
                }
                _backoff.Reset();
                reader.Reset();
                lock (_gate) _faderStates.Clear(); // nouvelle connexion : l'etat des faders est inconnu
                var now = _clock.UtcNow;
                Update(s => s with { State = ConsoleLinkState.Connected, LastError = null, ConnectedSinceUtc = now, NextAttemptUtc = null }, force: true);
                _capture.Write("CONNECT", $"{_options.Host}:{_options.Port} {_options.Framing}");
                _log.LogInformation("Console {Name} : reliee a {Host}:{Port} ({Framing})", Name, _options.Host, _options.Port, _options.Framing);
                wasConnected = true;
                await ReadAsync(client.GetStream(), reader, ct);
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { }
            catch (Exception ex) when (!ct.IsCancellationRequested)
            {
                string message = ex is SocketException se ? SocketMessage(se) : ex.Message;
                _capture.Write("DISCONNECT", message);
                if (wasConnected)
                {
                    _log.LogWarning("Console {Name} : liaison perdue ({Error})", Name, message);
                    try { Fault?.Invoke(message); } catch (Exception) { }
                }
                else if (_backoff.Attempts == 0) _log.LogWarning("Console {Name} : {Host}:{Port} injoignable ({Error}) ; nouveaux essais en recul exponentiel", Name, _options.Host, _options.Port, message);
                wasConnected = false;
                foreach (var f in reader.Flush()) Emit(f);
                var delay = _backoff.Next();
                var next = _clock.UtcNow + delay;
                Update(s => s with { State = ConsoleLinkState.Disconnected, LastError = message, ConnectedSinceUtc = null, NextAttemptUtc = next }, force: true);
                try { client.Dispose(); } catch (Exception) { }
                try { await Task.Delay(delay, ct); } catch (OperationCanceledException) { }
                continue;
            }
            try { client.Dispose(); } catch (Exception) { }
        }
        Update(s => s with { State = ConsoleLinkState.Disconnected, ConnectedSinceUtc = null, NextAttemptUtc = null }, force: true);
    }

    private async Task ReadAsync(NetworkStream stream, ConsoleFrameReader reader, CancellationToken ct)
    {
        var buffer = new byte[4096];
        Task<int>? pending = null;
        while (!ct.IsCancellationRequested)
        {
            pending ??= stream.ReadAsync(buffer, 0, buffer.Length, ct);
            if (_options.Framing == ConsoleFraming.Blocks16 && reader.Buffered >= ConsoleFrameReader.BlockSize && !pending.IsCompleted)
            {
                // Blocs de 16 seulement : un bloc sans marqueurs attend une decision ; apres un court silence du flux, il est livre tel quel.
                // En DHD, un message n'est livre que complet (le FD suivant recale de lui-meme).
                var winner = await Task.WhenAny(pending, Task.Delay(_options.IdleDrain, ct));
                if (winner != pending)
                {
                    foreach (var f in reader.Drain()) Emit(f);
                    continue;
                }
            }
            int n = await pending;
            pending = null;
            if (n == 0) throw new IOException("connexion fermée par la console");
            ProcessChunk(buffer, n, reader);
        }
    }

    private void ProcessChunk(byte[] buffer, int n, ConsoleFrameReader reader)
    {
        var chunk = buffer.AsSpan(0, n);
        _capture.Write("RX", ConsoleHex.Compact(chunk));
        long resyncsBefore = reader.Resyncs;
        var frames = reader.Push(chunk);
        if (reader.Resyncs != resyncsBefore) _capture.Write("SYNC", $"recalage, {reader.DiscardedBytes} octet(s) jetes au total");
        Update(s => s with { BytesReceived = s.BytesReceived + n, Resyncs = reader.Resyncs }, force: false);
        foreach (var f in frames) Emit(f);
    }

    private void Emit(byte[] bytes)
    {
        var frame = new ConsoleFrame(_clock.UtcNow, bytes, _options.Framing);
        Update(s => s with { FramesReceived = s.FramesReceived + 1, LastFrameHex = frame.Hex, LastFrameUtc = frame.Utc }, force: false);
        try { FrameReceived?.Invoke(frame); }
        catch (Exception ex) { _log.LogWarning("Console {Name} : abonne en erreur : {Error}", Name, ex.Message); }
        Trigger($"{Name}:frame:{frame.CompactHex}");
        foreach (var key in TypedTriggerKeys(ConsoleMessage.Parse(bytes))) Trigger(key);
    }

    /// <summary>
    /// Declencheurs types d'un message decode : etat de tranche → « fader:n:open|close » (bit a l'antenne) et « fader:n:on|off » (bit ON),
    /// un par changement (le premier etat vu est toujours signale, meme ferme : un STOP inoffensif) ; touche → « key:xxxx:down|up » et,
    /// pour la touche ON d'une tranche, « onkey:n:down|up ». Rien pour les mesureurs, les valeurs de fader et les types inconnus.
    /// </summary>
    private IEnumerable<string> TypedTriggerKeys(ConsoleMessage? message)
    {
        switch (message)
        {
            case ConsoleFaderState state:
            {
                bool onAirChanged, onChanged;
                lock (_gate)
                {
                    var previous = _faderStates.TryGetValue(state.Fader, out var p) ? p : ((bool OnAir, bool On)?)null;
                    onAirChanged = previous?.OnAir != state.IsOnAir;
                    onChanged = previous?.On != state.IsOn;
                    _faderStates[state.Fader] = (state.IsOnAir, state.IsOn);
                }
                if (onAirChanged) yield return $"{Name}:fader:{state.Fader}:{(state.IsOnAir ? "open" : "close")}";
                if (onChanged) yield return $"{Name}:fader:{state.Fader}:{(state.IsOn ? "on" : "off")}";
                break;
            }
            case ConsoleKey key:
            {
                string edge = key.Pressed ? "down" : "up";
                yield return $"{Name}:key:{key.Id.ToString("X4", System.Globalization.CultureInfo.InvariantCulture)}:{edge}";
                if (key.IsOnKey) yield return $"{Name}:onkey:{key.Fader}:{edge}";
                break;
            }
        }
    }

    private void Trigger(string key)
    {
        try { Triggered?.Invoke(key); }
        catch (Exception ex) { _log.LogWarning("Console {Name} : abonne en erreur : {Error}", Name, ex.Message); }
    }

    private static string SocketMessage(SocketException se) => se.SocketErrorCode switch
    {
        SocketError.ConnectionRefused => "connexion refusée (port 2200 fermé : la console est-elle allumée ?)",
        SocketError.HostUnreachable or SocketError.NetworkUnreachable => "console injoignable sur le réseau",
        SocketError.TimedOut => "pas de réponse de la console",
        SocketError.HostNotFound => "adresse introuvable",
        SocketError.ConnectionReset => "connexion coupée par la console",
        _ => se.Message,
    };

    private void Update(Func<ConsoleLinkStatus, ConsoleLinkStatus> change, bool force)
    {
        ConsoleLinkStatus snapshot;
        bool raise;
        lock (_gate)
        {
            _status = change(_status);
            snapshot = _status;
            var now = _clock.UtcNow;
            raise = force || now - _lastStatusRaise >= StatusThrottle;
            if (raise) { _lastStatusRaise = now; _statusDirty = false; }
            else _statusDirty = true;
        }
        if (raise) RaiseStatus(snapshot);
    }

    private void RaiseStatus(ConsoleLinkStatus snapshot)
    {
        try { StatusChanged?.Invoke(snapshot); }
        catch (Exception ex) { _log.LogWarning("Console {Name} : abonne en erreur : {Error}", Name, ex.Message); }
    }

    /// <summary>Compteurs en attente d'affichage (mis a jour entre deux publications) : vrai s'il reste quelque chose a publier.</summary>
    public bool HasPendingStatus { get { lock (_gate) return _statusDirty; } }

    // ------------------------------------------------------------------ UDP 2201

    private async Task DiscoveryLoopAsync(CancellationToken ct)
    {
        UdpClient udp;
        try
        {
            udp = new UdpClient();
            udp.Client.SetSocketOption(SocketOptionLevel.Socket, SocketOptionName.ReuseAddress, true);
            udp.Client.Bind(new IPEndPoint(IPAddress.Any, _options.DiscoveryPort));
            udp.EnableBroadcast = true;
            lock (_gate) _udp = udp;
        }
        catch (Exception ex)
        {
            string message = $"écoute UDP {_options.DiscoveryPort} impossible ({ex.Message}) : la recherche sur le réseau est indisponible sur ce poste (RM2200D.exe ouvert ?)";
            _log.LogWarning("Console {Name} : {Message}", Name, message);
            Update(s => s with { DiscoveryError = message }, force: true);
            return;
        }
        try
        {
            while (!ct.IsCancellationRequested)
            {
                UdpReceiveResult r;
                try { r = await udp.ReceiveAsync(ct); }
                catch (OperationCanceledException) { break; }
                catch (SocketException) when (!ct.IsCancellationRequested) { continue; }
                catch (ObjectDisposedException) { break; }
                var now = _clock.UtcNow;
                string address = r.RemoteEndPoint.Address.ToString();
                string sample = ConsoleHex.Compact(r.Buffer.AsSpan(0, Math.Min(32, r.Buffer.Length)));
                lock (_gate)
                {
                    int i = _discovered.FindIndex(d => d.Address == address);
                    if (i < 0) _discovered.Add(new ConsoleDiscovery(address, r.RemoteEndPoint.Port, now, now, 1, sample));
                    else _discovered[i] = _discovered[i] with { LastSeenUtc = now, Datagrams = _discovered[i].Datagrams + 1, SampleHex = sample };
                }
                _capture.Write("UDP", $"{r.RemoteEndPoint} {ConsoleHex.Compact(r.Buffer)}");
                Update(s => s, force: true);
            }
        }
        finally
        {
            try { udp.Dispose(); } catch (Exception) { }
        }
    }
}

/// <summary>
/// Capture brute horodatee : un fichier par jour (capture-&lt;date&gt;.log, suite -2, -3… au-dela de 20 Mo), une ligne par lecture TCP
/// (« RX »), par connexion, recalage ou diffusion UDP. C'est ce fichier que l'on envoie pour decoder le protocole de la console.
/// </summary>
public sealed class ConsoleCaptureLog : IDisposable
{
    private const long MaxBytes = 20L * 1024 * 1024;
    private readonly object _gate = new();
    private readonly string _directory;
    private readonly ILogger _log;
    private StreamWriter? _writer;
    private string? _day;
    private int _part = 1;
    private long _written;
    private bool _enabled;
    private bool _failed;

    public ConsoleCaptureLog(string directory, ILogger? log = null)
    {
        _directory = directory;
        _log = log ?? NullLogger.Instance;
    }

    public bool Enabled
    {
        get { lock (_gate) return _enabled; }
        set
        {
            lock (_gate)
            {
                bool was = _enabled;
                _enabled = value;
                _failed = false;
                if (!value) { CloseLocked(); return; }
                if (was && _writer is not null) return;
            }
            // Le fichier existe des que la case est cochee (l'operateur le voit tout de suite dans le dossier), sans attendre la premiere trame.
            Write("INFO", "capture activee");
        }
    }

    public string? CurrentFile { get { lock (_gate) return _writer is null ? null : Path.Combine(_directory, FileName(_day!, _part)); } }

    public static string FileName(string day, int part) => part <= 1 ? $"capture-{day}.log" : $"capture-{day}-{part}.log";

    public void Write(string kind, string text)
    {
        lock (_gate)
        {
            if (!_enabled || _failed) return;
            var now = DateTimeOffset.Now;
            string day = now.ToString("yyyyMMdd", System.Globalization.CultureInfo.InvariantCulture);
            try
            {
                if (_writer is null || day != _day) { CloseLocked(); _day = day; _part = 1; OpenLocked(); }
                else if (_written > MaxBytes) { CloseLocked(); _part++; OpenLocked(); }
                string line = $"{now:yyyy-MM-ddTHH:mm:ss.fffzzz} {kind} {text}";
                _writer!.WriteLine(line);
                _written += line.Length + 2;
            }
            catch (Exception ex)
            {
                _failed = true;
                _log.LogWarning("Capture console : ecriture impossible dans {Dir} ({Error}) ; capture suspendue", _directory, ex.Message);
            }
        }
    }

    private void OpenLocked()
    {
        Directory.CreateDirectory(_directory);
        string path = Path.Combine(_directory, FileName(_day!, _part));
        _written = File.Exists(path) ? new FileInfo(path).Length : 0;
        _writer = new StreamWriter(new FileStream(path, FileMode.Append, FileAccess.Write, FileShare.ReadWrite)) { AutoFlush = true };
    }

    private void CloseLocked()
    {
        try { _writer?.Dispose(); } catch (Exception) { }
        _writer = null;
    }

    /// <summary>Ferme le fichier courant (il se rouvre en ajout a la prochaine ligne) : lisible par d'autres outils entre-temps.</summary>
    public void Close() { lock (_gate) CloseLocked(); }

    public void Dispose() { lock (_gate) CloseLocked(); }
}
