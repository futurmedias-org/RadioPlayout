using System.Diagnostics;
using System.Globalization;
using Radio.Audio;
using Radio.Contracts;

namespace Radio.Server.Encoders;

/// <summary>
/// Encodeur en sous-processus FFmpeg : PCM f32le entrelace sur stdin, flux encode sur stdout, journal d'erreurs sur stderr.
/// MP3 / AAC / Opus au debit du profil ; FLAC sans perte (Ogg, 24 bits, debit ignore) pour alimenter un traitement externe (ADR-0040).
/// Optionnellement precede d'un processeur externe (PCM in -> PCM out, ex. Stereo Tool en ligne de commande).
/// Un processus par flux ; toute panne remonte par <see cref="Exited"/> et le pipeline redemarre.
/// </summary>
public sealed class FfmpegStreamEncoder : IDisposable
{
    private readonly string _ffmpeg;
    private readonly AudioFormat _format;
    private readonly StreamCodec _codec;
    private readonly int _bitrate;
    private readonly string? _processorCommand;
    private readonly string? _extraArgs;
    private readonly Action<ReadOnlyMemory<byte>> _onEncoded;
    private Process? _processor;
    private Process? _ffmpegProcess;
    private Stream? _pcmInput;
    private Thread? _pump;
    private Thread? _reader;
    private volatile bool _running;
    private volatile bool _draining; // fin propre en cours (Stop avec vidange) : les fils lisent jusqu'a la fin des sorties
    private long _bytesIn, _bytesOut;
    private string _lastStderr = "";

    public FfmpegStreamEncoder(string ffmpegPath, AudioFormat format, StreamCodec codec, int bitrateKbps, Action<ReadOnlyMemory<byte>> onEncoded, string? processorCommand = null, string? extraArgs = null)
    {
        _ffmpeg = ffmpegPath;
        _format = format;
        _codec = codec;
        _bitrate = bitrateKbps;
        _onEncoded = onEncoded;
        _processorCommand = string.IsNullOrWhiteSpace(processorCommand) ? null : processorCommand;
        _extraArgs = extraArgs;
    }

    public event Action<string>? Exited;
    public long BytesIn => Volatile.Read(ref _bytesIn);
    public long BytesOut => Volatile.Read(ref _bytesOut);
    public string LastStderr => _lastStderr;
    public bool IsRunning => _running && _ffmpegProcess is { HasExited: false };

    public static string ContentType(StreamCodec codec) => codec switch { StreamCodec.Aac => "audio/aac", StreamCodec.Opus or StreamCodec.Flac => "audio/ogg", _ => "audio/mpeg" };

    /// <summary>Vrai pour un codec sans perte (FLAC) : le debit du profil est ignore.</summary>
    public static bool IsLossless(StreamCodec codec) => codec == StreamCodec.Flac;

    /// <summary>Description lisible : « MP3 128 kb/s », « FLAC sans perte » (aucun debit affiche).</summary>
    public static string Describe(StreamCodec codec, int bitrate) => IsLossless(codec) ? "FLAC sans perte" : $"{codec.ToString().ToUpperInvariant()} {bitrate} kb/s";

    /// <summary>
    /// Debit servant a dimensionner files et tampons : celui du profil, ou le pire cas d'un codec sans perte (48 kHz stereo 24 bits = 2 304 kb/s ;
    /// la musique en FLAC tourne autour de 1 a 1,5 Mb/s).
    /// </summary>
    public static int NominalBitrateKbps(StreamCodec codec, int bitrateKbps) => IsLossless(codec) ? 2304 : bitrateKbps;

    /// <summary>
    /// Arguments FFmpeg (publics pour les tests et le diagnostic). FLAC : pas de -b:a (sans perte), -sample_fmt s32 = 24 bits par echantillon
    /// dans le flux FLAC de FFmpeg (ce qu'il choisit de lui-meme pour du f32le, fige ici), conteneur Ogg comme Opus.
    /// -probesize 32 : l'entree brute est entierement decrite par -f/-ar/-ac, rien a sonder ; sans lui, le FFmpeg 5.1 de Debian retient
    /// environ 1 s de PCM avant sa premiere trame (mesure du 2026-10-30 : premiers octets a 1 040 ms, 107 ms avec l'option).
    /// </summary>
    public static string BuildArguments(AudioFormat format, StreamCodec codec, int bitrateKbps, string? extraArgs = null)
    {
        string input = $"-hide_banner -loglevel error -nostdin -probesize 32 -f f32le -ar {format.SampleRate} -ac {format.Channels} -i pipe:0 -vn";
        string output = codec switch
        {
            StreamCodec.Mp3 => $"-c:a libmp3lame -b:a {bitrateKbps}k -f mp3 -write_xing 0 -id3v2_version 0",
            StreamCodec.Aac => $"-c:a aac -b:a {bitrateKbps}k -f adts",
            StreamCodec.Opus => $"-c:a libopus -b:a {bitrateKbps}k -vbr on -application audio -f ogg",
            StreamCodec.Flac => "-c:a flac -sample_fmt s32 -f ogg",
            _ => throw new ArgumentOutOfRangeException(nameof(codec)),
        };
        return string.Join(' ', new[] { input, output, extraArgs ?? "", "-flush_packets 1 pipe:1" }.Where(s => !string.IsNullOrWhiteSpace(s)));
    }

    public void Start()
    {
        if (_running) return;
        _running = true;
        _ffmpegProcess = Process.Start(new ProcessStartInfo(_ffmpeg, BuildArguments(_format, _codec, _bitrate, _extraArgs))
        {
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
            CreateNoWindow = true,
        }) ?? throw new InvalidOperationException("ffmpeg n'a pas démarré");
        _ffmpegProcess.EnableRaisingEvents = true;
        _ffmpegProcess.Exited += (_, _) => { if (_running) Exited?.Invoke($"ffmpeg terminé (code {SafeExitCode(_ffmpegProcess)}) {_lastStderr}".Trim()); };
        _ffmpegProcess.ErrorDataReceived += (_, e) => { if (!string.IsNullOrWhiteSpace(e.Data)) _lastStderr = e.Data; };
        _ffmpegProcess.BeginErrorReadLine();

        if (_processorCommand is not null)
        {
            var (exe, args) = SplitCommand(_processorCommand);
            _processor = Process.Start(new ProcessStartInfo(exe, args) { RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true, UseShellExecute = false, CreateNoWindow = true })
                ?? throw new InvalidOperationException("processeur externe non démarré");
            _processor.EnableRaisingEvents = true;
            _processor.Exited += (_, _) => { if (_running) Exited?.Invoke($"processeur externe terminé (code {SafeExitCode(_processor)})"); };
            _processor.ErrorDataReceived += (_, e) => { if (!string.IsNullOrWhiteSpace(e.Data)) _lastStderr = "[processeur] " + e.Data; };
            _processor.BeginErrorReadLine();
            _pcmInput = _processor.StandardInput.BaseStream;
            // processeur stdout -> ffmpeg stdin
            var from = _processor.StandardOutput.BaseStream;
            var to = _ffmpegProcess.StandardInput.BaseStream;
            _pump = new Thread(() => Copy(from, to, "processeur -> ffmpeg")) { IsBackground = true, Name = "enc-proc-pump" };
            _pump.Start();
        }
        else _pcmInput = _ffmpegProcess.StandardInput.BaseStream;

        var stdout = _ffmpegProcess.StandardOutput.BaseStream;
        _reader = new Thread(() =>
        {
            var buf = new byte[16 * 1024];
            try
            {
                while (_running || _draining)
                {
                    int n = stdout.Read(buf, 0, buf.Length);
                    if (n <= 0) break;
                    Interlocked.Add(ref _bytesOut, n);
                    _onEncoded(new ReadOnlyMemory<byte>(buf, 0, n));
                }
            }
            catch (Exception) { }
        })
        { IsBackground = true, Name = "enc-ffmpeg-read" };
        _reader.Start();
    }

    private void Copy(Stream from, Stream to, string what)
    {
        var buf = new byte[32 * 1024];
        try
        {
            int n;
            while ((_running || _draining) && (n = from.Read(buf, 0, buf.Length)) > 0) { to.Write(buf, 0, n); to.Flush(); }
            if (_draining) to.Close(); // fin propre : FFmpeg recoit la fin du traitement, puis la fin de son entree
        }
        catch (Exception ex) { if (_running) Exited?.Invoke($"{what} : {ex.Message}"); }
    }

    /// <summary>Ecrit un bloc PCM (thread du pipeline, jamais le thread audio).</summary>
    public void WritePcm(ReadOnlySpan<byte> pcm)
    {
        var input = _pcmInput ?? throw new InvalidOperationException("encodeur non démarré");
        input.Write(pcm);
        input.Flush();
        Interlocked.Add(ref _bytesIn, pcm.Length);
    }

    /// <summary>Arret immediat : ce que FFmpeg tient encore (fin de l'encodage) est jete. Voir <see cref="Stop(TimeSpan)"/>.</summary>
    public void Stop() => Stop(TimeSpan.Zero);

    /// <summary>
    /// Arrete l'encodeur. <paramref name="drain"/> &gt; 0 : fin propre (rotation du logger d'antenne) ; l'entree est fermee, FFmpeg encode et
    /// rend ce qu'il tient encore (son tampon d'entree, les trames en cours) et tout est livre a onEncoded avant le retour, chaque fil attendu
    /// au plus <paramref name="drain"/>. Sans vidange, la fin de l'encodage est jetee : un FFmpeg 5.1 qui n'a encore rien rendu laissait ainsi
    /// un fichier vide, et les octets lus pendant l'arret finissaient dans le fichier suivant.
    /// </summary>
    public void Stop(TimeSpan drain)
    {
        bool draining = drain > TimeSpan.Zero;
        _draining = draining; // avant _running : un fil de lecture ne voit jamais les deux faux pendant une fin propre
        _running = false;
        try { _pcmInput?.Close(); } catch (Exception) { }
        WaitOrKill(_processor);
        if (draining) _pump?.Join(drain); // la fin du traitement passe dans FFmpeg, puis son entree est fermee
        WaitOrKill(_ffmpegProcess);
        if (draining) _reader?.Join(drain); // FFmpeg est sorti : le lecteur arrive a la fin de sa sortie
        _draining = false;
        // Liberes apres la vidange : Dispose ferme les tubes que les fils lisaient.
        foreach (var p in new[] { _processor, _ffmpegProcess }) { try { p?.Dispose(); } catch (Exception) { } }
        _processor = null;
        _ffmpegProcess = null;
        _pcmInput = null;
    }

    private static void WaitOrKill(Process? p)
    {
        if (p is null) return;
        try { if (!p.WaitForExit(1500)) p.Kill(entireProcessTree: true); } catch (Exception) { }
    }

    public void Dispose() => Stop();

    private static int SafeExitCode(Process? p) { try { return p?.ExitCode ?? -1; } catch (Exception) { return -1; } }

    internal static (string Exe, string Args) SplitCommand(string command)
    {
        command = command.Trim();
        if (command.StartsWith('"'))
        {
            int end = command.IndexOf('"', 1);
            return end < 0 ? (command.Trim('"'), "") : (command[1..end], command[(end + 1)..].Trim());
        }
        int sp = command.IndexOf(' ');
        return sp < 0 ? (command, "") : (command[..sp], command[(sp + 1)..].Trim());
    }
}
