using System.Collections.Concurrent;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;

namespace Radio.Server.Encoders.Processing;

/// <summary>
/// Lancement de stereo_tool_cmd (Thimeo, 11.05) en tube : <c>stereo_tool_cmd - - -b 32f -r 48000 [-s preset.sts] [-k "&lt;cle&gt;"] [-w port] [-l trames] -q</c>.
/// Le binaire ne garde jamais la licence : elle est passee a chaque demarrage. <see cref="PrefixArguments"/> sert aux tests (« dotnet faux.dll »).
/// <see cref="NiceTarget"/> : priorite absolue visee sous Linux (5 par defaut cote serveur) : Stereo Tool passe derriere le moteur d'antenne
/// (complement ADR-0040 du 2026-09-29), lance par /usr/bin/nice -n (increment calcule depuis la priorite du serveur).
/// <see cref="LowLatencySamples"/> : 0 par defaut, -l n'est pas passe (complement ADR-0041 du 2026-10-03 : en faible latence, Stereo Tool est
/// soupconne de completer par du silence quand son entree arrive en retard, ce qui decale les index).
/// </summary>
public sealed record StereoToolLaunch(
    string Executable,
    string? StsPath,
    string? LicenceKey,
    int WebPort,
    int LowLatencySamples = 0,
    int SampleRate = 48000,
    int? NiceTarget = null,
    string? HomeDirectory = null,
    IReadOnlyList<string>? PrefixArguments = null,
    /// <summary>Empreinte du preset (SHA-256) : un meme chemin avec un autre contenu relance quand meme.</summary>
    string? StsSha256 = null,
    /// <summary>Variables d'environnement ajoutees au processus (tests : pilotage du faux binaire).</summary>
    IReadOnlyDictionary<string, string>? Environment = null)
{
    /// <summary>Arguments de stereo_tool_cmd, dans l'ordre de son aide.</summary>
    public IReadOnlyList<string> Arguments()
    {
        var a = new List<string> { "-", "-", "-b", "32f", "-r", SampleRate.ToString(CultureInfo.InvariantCulture) };
        if (!string.IsNullOrWhiteSpace(StsPath)) { a.Add("-s"); a.Add(StsPath); }
        if (!string.IsNullOrWhiteSpace(LicenceKey)) { a.Add("-k"); a.Add(LicenceKey.Trim()); }
        if (WebPort > 0) { a.Add("-w"); a.Add(WebPort.ToString(CultureInfo.InvariantCulture)); }
        if (LowLatencySamples > 0) { a.Add("-l"); a.Add(Math.Clamp(LowLatencySamples, 32, 32768).ToString(CultureInfo.InvariantCulture)); }
        a.Add("-q");
        return a;
    }

    /// <summary>Ligne de commande lisible pour le journal : la licence n'y figure jamais (« -k &lt;…1234&gt; »).</summary>
    public string Describe()
    {
        var parts = Arguments().Select(x => x == LicenceKey?.Trim() && !string.IsNullOrEmpty(x) ? MaskedKey(x) : x.Contains(' ') ? "\"" + x + "\"" : x);
        return Executable + " " + string.Join(' ', parts);
    }

    /// <summary>« &lt;…1234&gt; » : les quatre derniers caracteres utiles de la cle.</summary>
    public static string MaskedKey(string key) => "<…" + KeySuffix(key) + ">";

    /// <summary>Quatre derniers caracteres de la cle, sans le chevron fermant.</summary>
    public static string KeySuffix(string key)
    {
        string k = key.Trim().TrimEnd('>').Trim();
        return k.Length <= 4 ? k.TrimStart('<') : k[^4..];
    }

    /// <summary>Signature du lancement : deux lancements de meme signature sont interchangeables (pas de redemarrage).</summary>
    public string Signature()
    {
        string key = string.IsNullOrEmpty(LicenceKey) ? "" : Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(LicenceKey.Trim())));
        return string.Join('|', Executable, string.Join(' ', PrefixArguments ?? Array.Empty<string>()), StsPath ?? "", StsSha256 ?? "", key, WebPort, LowLatencySamples, SampleRate, NiceTarget?.ToString(CultureInfo.InvariantCulture) ?? "", HomeDirectory ?? "",
            string.Join(',', (Environment ?? new Dictionary<string, string>()).OrderBy(e => e.Key, StringComparer.Ordinal).Select(e => e.Key + "=" + e.Value)));
    }
}

/// <summary>
/// Ce que le superviseur voit d'une instance de processeur : le vrai processus (<see cref="StereoToolProcess"/>) ou, dans les tests en temps
/// simule, un faux qui traite dans le meme processus. Ses horodatages (<see cref="StartedTicks"/>, ceux du lien) suivent l'horloge du superviseur.
/// </summary>
internal interface IStereoToolInstance : IDisposable
{
    StereoToolLaunch Launch { get; }
    ProcessorLink Link { get; }
    int? ProcessId { get; }
    long StartedTicks { get; }
    bool HasExited { get; }
    int? ExitCode { get; }
    string? LastStderr { get; }
    void Start();
}

/// <summary>
/// Une instance de stereo_tool_cmd : le processus, un thread qui ecrit l'entree (PCM float 32 bits entrelace) sur stdin, un thread qui lit la
/// sortie sur stdout, le journal de stderr. Les deux threads passent par <see cref="Link"/> (anneaux SPSC) : rien ne bloque le routeur, et
/// rien ne touche au thread audio. Aucune relance ici : c'est le superviseur (<see cref="StereoToolEngine"/>) qui decide.
/// </summary>
public sealed class StereoToolProcess : IStereoToolInstance
{
    private readonly StereoToolLaunch _launch;
    private readonly ILogger _log;
    private readonly ConcurrentQueue<string> _stderr = new();
    private Process? _process;
    private Thread? _writer;
    private Thread? _reader;
    private volatile bool _stopping;
    private volatile string? _ioError;
    private int _stderrLines;

    public StereoToolProcess(StereoToolLaunch launch, int channels = 2, ILogger? log = null)
    {
        _launch = launch;
        _log = log ?? NullLogger.Instance;
        Link = new ProcessorLink(channels, launch.SampleRate);
    }

    public StereoToolLaunch Launch => _launch;
    public ProcessorLink Link { get; }
    public int? ProcessId { get; private set; }
    public DateTime StartedUtc { get; private set; }
    public long StartedTicks { get; private set; }

    /// <summary>Dernieres lignes de stderr (diagnostic : version, avertissements, refus du preset ou de la licence).</summary>
    public IReadOnlyList<string> RecentStderr => _stderr.ToArray();
    public string? LastStderr => _stderr.LastOrDefault();

    public bool HasExited
    {
        get
        {
            if (_ioError is not null && _process is null) return true;
            try { return _process is null || _process.HasExited; } catch (Exception) { return true; }
        }
    }

    public int? ExitCode
    {
        get { try { return _process is { HasExited: true } p ? p.ExitCode : null; } catch (Exception) { return null; } }
    }

    /// <summary>Erreur d'entree / sortie (tube ferme) vue par un des threads.</summary>
    public string? IoError => _ioError;

    /// <summary>Demarre le processus ; leve si le binaire est introuvable ou refuse de demarrer.</summary>
    public void Start()
    {
        var (exe, args) = CommandLine(_launch);
        var psi = new ProcessStartInfo(exe)
        {
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
            CreateNoWindow = true,
        };
        foreach (var a in args) psi.ArgumentList.Add(a);
        if (_launch.Environment is not null) foreach (var (k, v) in _launch.Environment) psi.Environment[k] = v;
        if (!string.IsNullOrWhiteSpace(_launch.HomeDirectory))
        {
            try { Directory.CreateDirectory(_launch.HomeDirectory); } catch (Exception) { }
            psi.Environment["HOME"] = _launch.HomeDirectory;
            psi.WorkingDirectory = _launch.HomeDirectory;
        }
        Process p;
        try { p = Process.Start(psi) ?? throw new InvalidOperationException("le processus n'a pas démarré"); }
        catch (Win32Exception ex) { throw new InvalidOperationException($"{exe} : {ex.Message}", ex); }
        _process = p;
        ProcessId = p.Id;
        StartedUtc = DateTime.UtcNow;
        StartedTicks = Stopwatch.GetTimestamp();
        p.ErrorDataReceived += (_, e) =>
        {
            if (string.IsNullOrWhiteSpace(e.Data)) return;
            _stderr.Enqueue(e.Data);
            while (_stderr.Count > 30 && _stderr.TryDequeue(out string? _)) { }
            if (Interlocked.Increment(ref _stderrLines) <= 20) _log.LogInformation("stereo_tool_cmd : {Line}", e.Data);
            else _log.LogDebug("stereo_tool_cmd : {Line}", e.Data);
        };
        p.BeginErrorReadLine();
        var stdin = p.StandardInput.BaseStream;
        var stdout = p.StandardOutput.BaseStream;
        _writer = new Thread(() => WriteLoop(stdin)) { IsBackground = true, Name = "st-stdin", Priority = ThreadPriority.AboveNormal };
        _reader = new Thread(() => ReadLoop(stdout)) { IsBackground = true, Name = "st-stdout", Priority = ThreadPriority.AboveNormal };
        _writer.Start();
        _reader.Start();
        _log.LogInformation("Stereo Tool demarre (pid {Pid}) : {Command}", p.Id, _launch.Describe());
    }

    /// <summary>Executable et arguments effectifs : prefixe de test, puis /usr/bin/nice -n sous Linux si une priorite plus basse est demandee.</summary>
    internal static (string Exe, List<string> Args) CommandLine(StereoToolLaunch launch)
    {
        var args = new List<string>();
        args.AddRange(launch.PrefixArguments ?? Array.Empty<string>());
        args.AddRange(launch.Arguments());
        string exe = launch.Executable;
        if (launch.NiceTarget is int target && RuntimeInformation.IsOSPlatform(OSPlatform.Linux) && File.Exists("/usr/bin/nice"))
        {
            int increment = target - CurrentNice();
            if (increment > 0)
            {
                args.Insert(0, exe);
                args.InsertRange(0, new[] { "-n", increment.ToString(CultureInfo.InvariantCulture) });
                exe = "/usr/bin/nice";
            }
            // Pas de priorite temps reel pour Stereo Tool : le service radio-server a LimitRTPRIO=95 (pour son moteur), que l'enfant herite ;
            // stereo_tool_cmd passerait ses threads en SCHED_FIFO et preempterait le moteur d'antenne (mesure du 2026-09-29, ADR-0040).
            // prlimit (util-linux) abaisse la limite pour lui seul ; l'abaisser ne demande aucun privilege.
            if (File.Exists("/usr/bin/prlimit"))
            {
                args.Insert(0, exe);
                args.InsertRange(0, new[] { "--rtprio=0:0", "--" });
                exe = "/usr/bin/prlimit";
            }
        }
        return (exe, args);
    }

    /// <summary>Priorite (nice) du processus courant sous Linux, lue dans /proc/self/stat (champ 19) ; 0 si illisible.</summary>
    internal static int CurrentNice()
    {
        try
        {
            string stat = File.ReadAllText("/proc/self/stat");
            int close = stat.LastIndexOf(')');
            var fields = stat[(close + 2)..].Split(' ');
            // Apres « pid (comm) » : etat = champ 3, nice = champ 19, soit l'index 16 de ce tableau.
            return int.Parse(fields[16], CultureInfo.InvariantCulture);
        }
        catch (Exception) { return 0; }
    }

    private void WriteLoop(Stream stdin)
    {
        var buffer = new float[4096 * Link.Channels];
        try
        {
            while (!_stopping)
            {
                int n = Link.ReadFeed(buffer, 20);
                if (n == 0) continue;
                stdin.Write(MemoryMarshal.AsBytes(buffer.AsSpan(0, n)));
                stdin.Flush();
                Link.MarkFed(n);
            }
        }
        catch (Exception ex) when (ex is IOException or ObjectDisposedException or InvalidOperationException)
        {
            if (!_stopping) _ioError = "entrée de Stereo Tool fermée : " + ex.Message;
        }
    }

    private void ReadLoop(Stream stdout)
    {
        int frameBytes = Link.Channels * sizeof(float);
        var bytes = new byte[32 * 1024];
        int carry = 0;
        try
        {
            while (!_stopping)
            {
                int n = stdout.Read(bytes, carry, bytes.Length - carry);
                if (n <= 0) break;
                int total = carry + n;
                int usable = total - total % frameBytes;
                if (usable > 0) Link.WriteOutput(MemoryMarshal.Cast<byte, float>(bytes.AsSpan(0, usable)));
                carry = total - usable;
                if (carry > 0) Buffer.BlockCopy(bytes, usable, bytes, 0, carry);
            }
        }
        catch (Exception ex) when (ex is IOException or ObjectDisposedException or InvalidOperationException)
        {
            if (!_stopping) _ioError = "sortie de Stereo Tool fermée : " + ex.Message;
        }
    }

    /// <summary>Arrete le processus (tue l'arbre, attend sa fin) et les deux threads.</summary>
    public void Stop()
    {
        _stopping = true;
        Link.Wake();
        var p = _process;
        if (p is not null)
        {
            try { if (!p.HasExited) p.Kill(entireProcessTree: true); } catch (Exception) { }
            try { p.WaitForExit(3000); } catch (Exception) { }
        }
        try { _writer?.Join(1000); } catch (Exception) { }
        try { _reader?.Join(1000); } catch (Exception) { }
    }

    public void Dispose()
    {
        Stop();
        try { _process?.Dispose(); } catch (Exception) { }
        Link.Dispose();
    }
}
