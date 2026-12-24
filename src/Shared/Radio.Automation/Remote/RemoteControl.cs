using System.IO.Ports;
using System.Text.RegularExpressions;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;

namespace Radio.Automation.Remote;

/// <summary>
/// Peripherique de telecommande (GPIO serie / USB, console, protocoles constructeurs) : produit des declenchements
/// nommes que le moteur d'actions relie a des listes (TriggerKind.Gpio, cle « peripherique:broche:front »).
/// DHD / Lawo / Axia / Wheatstone / Ember+ s'implementent derriere cette interface (non livres en V1).
/// </summary>
public interface IRemoteControlDevice : IDisposable
{
    string Name { get; }
    bool IsOpen { get; }
    /// <summary>Cle de declenchement, ex. « pupitre:3:up ».</summary>
    event Action<string>? Triggered;
    event Action<string>? Fault;
    void Start();
    void Stop();
}

/// <summary>
/// Boitier GPIO sur port serie (USB) : lignes texte, une par changement d'entree. Formats acceptes (insensibles a la casse) :
/// « GPI 3 ON », « GPI3=1 », « IN 3 HIGH », « 3:1 », « I3+ ». ON / 1 / HIGH / + = front montant (up), OFF / 0 / LOW / - = descendant (down).
/// Reconnexion automatique si le port disparait (cable debranche). Aucune trame construite ici n'est envoyee au boitier.
/// </summary>
public sealed class SerialGpioDevice : IRemoteControlDevice
{
    private static readonly Regex Line = new(@"^\s*(?:GPI|GPIO|IN|I)?\s*(\d{1,3})\s*[:= ]?\s*(ON|OFF|1|0|HIGH|LOW|\+|-)\s*$", RegexOptions.IgnoreCase | RegexOptions.Compiled);
    private readonly string _port;
    private readonly int _baud;
    private readonly ILogger _log;
    private readonly CancellationTokenSource _cts = new();
    private SerialPort? _serial;
    private Thread? _thread;

    public SerialGpioDevice(string name, string portName, int baud = 9600, ILogger? log = null)
    {
        Name = name;
        _port = portName;
        _baud = baud;
        _log = log ?? NullLogger.Instance;
    }

    public string Name { get; }
    public bool IsOpen => _serial is { IsOpen: true };
    public event Action<string>? Triggered;
    public event Action<string>? Fault;

    /// <summary>Analyse une ligne ; null si elle n'est pas un evenement GPIO. Public pour les tests et les autres transports (TCP).</summary>
    public static string? Parse(string deviceName, string line)
    {
        var m = Line.Match(line);
        if (!m.Success) return null;
        string edge = m.Groups[2].Value.ToUpperInvariant() switch { "ON" or "1" or "HIGH" or "+" => "up", _ => "down" };
        return $"{deviceName}:{int.Parse(m.Groups[1].Value)}:{edge}";
    }

    public void Start()
    {
        if (_thread is not null) return;
        _thread = new Thread(Loop) { IsBackground = true, Name = "gpio-" + Name };
        _thread.Start();
    }

    private void Loop()
    {
        while (!_cts.IsCancellationRequested)
        {
            try
            {
                _serial = new SerialPort(_port, _baud) { ReadTimeout = 1000, NewLine = "\n", Encoding = System.Text.Encoding.ASCII, DtrEnable = true };
                _serial.Open();
                _log.LogInformation("GPIO {Name} : port {Port} ouvert a {Baud} bauds", Name, _port, _baud);
                while (!_cts.IsCancellationRequested && _serial.IsOpen)
                {
                    string line;
                    try { line = _serial.ReadLine(); }
                    catch (TimeoutException) { continue; }
                    var key = Parse(Name, line.TrimEnd('\r'));
                    if (key is null) continue;
                    try { Triggered?.Invoke(key); }
                    catch (Exception ex) { _log.LogWarning("GPIO {Name} : abonne en erreur : {Error}", Name, ex.Message); }
                }
            }
            catch (Exception ex) when (!_cts.IsCancellationRequested)
            {
                _log.LogWarning("GPIO {Name} : {Error} ; nouvel essai dans 5 s", Name, ex.Message);
                Fault?.Invoke(ex.Message);
                try { Task.Delay(5000, _cts.Token).Wait(_cts.Token); } catch (Exception) { }
            }
            finally
            {
                try { _serial?.Dispose(); } catch (Exception) { }
                _serial = null;
            }
        }
    }

    public void Stop()
    {
        _cts.Cancel();
        try { _serial?.Close(); } catch (Exception) { }
        try { _thread?.Join(2000); } catch (Exception) { }
    }

    public void Dispose()
    {
        Stop();
        _cts.Dispose();
    }

    /// <summary>« COM3:9600:pupitre » ou « /dev/ttyUSB0:115200:regie » ; nom par defaut = nom du port.</summary>
    public static SerialGpioDevice FromSpec(string spec, ILogger? log = null)
    {
        var parts = spec.Split(':');
        string port = parts[0];
        int baud = parts.Length > 1 && int.TryParse(parts[1], out var b) ? b : 9600;
        string name = parts.Length > 2 && parts[2].Length > 0 ? parts[2] : port.Replace("/dev/", "").ToLowerInvariant();
        return new SerialGpioDevice(name, port, baud, log);
    }
}
