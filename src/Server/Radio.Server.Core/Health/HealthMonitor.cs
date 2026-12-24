using System.Net;
using System.Net.Sockets;
using System.Text;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Server.Core.Health;

/// <summary>
/// Sante du serveur : des controles nommes (audio qui avance, base, encodeurs, silence, disque du logger) evalues a la
/// demande ; le pire statut fait le statut global. Le watchdog systemd n'est nourri que si rien n'est en panne : un
/// serveur dont l'audio ne rend plus de blocs est redemarre par systemd (Restart=always) plutot que de rester muet.
/// </summary>
public sealed class HealthMonitor
{
    private readonly List<(string Name, Func<HealthCheckDto> Check)> _checks = new();
    private readonly DateTime _startedUtc = DateTime.UtcNow;
    private readonly ILogger _log;
    private HealthStatus _last = HealthStatus.Ok;

    public HealthMonitor(ILogger? log = null) => _log = log ?? NullLogger.Instance;

    public event Action<HealthReportDto>? StatusChanged;

    public void Register(string name, Func<HealthCheckDto> check)
    {
        lock (_checks) _checks.Add((name, check));
    }

    /// <summary>Controle simple : condition + message.</summary>
    public void Register(string name, Func<(HealthStatus Status, string Message)> check)
        => Register(name, () => { var (s, m) = check(); return new HealthCheckDto(name, s, m, DateTime.UtcNow); });

    public HealthReportDto Evaluate()
    {
        List<(string Name, Func<HealthCheckDto> Check)> checks;
        lock (_checks) checks = _checks.ToList();
        var results = new List<HealthCheckDto>();
        foreach (var (name, check) in checks)
        {
            try { results.Add(check()); }
            catch (Exception ex) { results.Add(new HealthCheckDto(name, HealthStatus.Failed, "contrôle en erreur : " + ex.Message, DateTime.UtcNow)); }
        }
        var status = results.Count == 0 ? HealthStatus.Ok : results.Max(r => r.Status);
        var report = new HealthReportDto(status, DateTime.UtcNow, results, DateTime.UtcNow - _startedUtc);
        if (status != _last)
        {
            _log.Log(status == HealthStatus.Failed ? LogLevel.Error : status == HealthStatus.Degraded ? LogLevel.Warning : LogLevel.Information,
                "Santé : {Status} ({Details})", status, string.Join(" ; ", results.Where(r => r.Status != HealthStatus.Ok).Select(r => $"{r.Name} : {r.Message}")));
            _last = status;
            StatusChanged?.Invoke(report);
        }
        return report;
    }

    /// <summary>Controle « compteur qui avance » : Failed si la valeur n'a pas bouge depuis maxStall.</summary>
    public static Func<HealthCheckDto> Progress(string name, Func<long> counter, TimeSpan maxStall, Func<DateTime>? utcNow = null)
    {
        var now = utcNow ?? (() => DateTime.UtcNow);
        long last = counter();
        DateTime lastChange = now();
        return () =>
        {
            long v = counter();
            var t = now();
            if (v != last) { last = v; lastChange = t; }
            var stall = t - lastChange;
            return stall > maxStall
                ? new HealthCheckDto(name, HealthStatus.Failed, $"aucune progression depuis {stall:mm\\:ss}", t)
                : new HealthCheckDto(name, HealthStatus.Ok, $"{v}", t);
        };
    }
}

/// <summary>
/// Notification systemd (sd_notify) sans dependance native : datagrammes sur le socket Unix NOTIFY_SOCKET.
/// Inactif quand la variable n'est pas definie (Windows, lancement a la main) : toutes les methodes sont des no-op.
/// </summary>
public sealed class SystemdNotifier : IDisposable
{
    private readonly Socket? _socket;
    private readonly EndPoint? _endpoint;

    public SystemdNotifier(string? notifySocket = null, string? watchdogUsec = null)
    {
        notifySocket ??= Environment.GetEnvironmentVariable("NOTIFY_SOCKET");
        watchdogUsec ??= Environment.GetEnvironmentVariable("WATCHDOG_USEC");
        if (long.TryParse(watchdogUsec, out long usec) && usec > 0) WatchdogInterval = TimeSpan.FromMilliseconds(usec / 1000.0);
        if (string.IsNullOrEmpty(notifySocket) || !OperatingSystem.IsLinux()) return;
        try
        {
            string path = notifySocket.StartsWith('@') ? "\0" + notifySocket[1..] : notifySocket;
            _socket = new Socket(AddressFamily.Unix, SocketType.Dgram, ProtocolType.Unspecified);
            _endpoint = new UnixDomainSocketEndPoint(path);
        }
        catch (Exception) { _socket?.Dispose(); _socket = null; }
    }

    public bool IsEnabled => _socket is not null;
    /// <summary>Intervalle du watchdog demande par systemd (WatchdogSec) ; on nourrit a la moitie.</summary>
    public TimeSpan? WatchdogInterval { get; }
    public TimeSpan FeedInterval => WatchdogInterval is { } w ? TimeSpan.FromTicks(w.Ticks / 2) : TimeSpan.FromSeconds(30);

    public static string Format(params string[] fields) => string.Join('\n', fields) + "\n";

    public bool Send(params string[] fields)
    {
        if (_socket is null || _endpoint is null) return false;
        try { _socket.SendTo(Encoding.UTF8.GetBytes(Format(fields)), _endpoint); return true; }
        catch (Exception) { return false; }
    }

    public bool Ready(string? status = null) => Send(status is null ? new[] { "READY=1" } : new[] { "READY=1", "STATUS=" + status });
    public bool Watchdog() => Send("WATCHDOG=1");
    public bool Status(string status) => Send("STATUS=" + status);
    public bool Stopping() => Send("STOPPING=1");

    public void Dispose() => _socket?.Dispose();
}
