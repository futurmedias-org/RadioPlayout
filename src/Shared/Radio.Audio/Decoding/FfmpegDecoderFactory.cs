using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;

namespace Radio.Audio.Decoding;

/// <summary>
/// Decodeur universel par sous-processus FFmpeg (voir ADR-0003). Cross-platform, tous formats
/// (MP3, FLAC, OGG, Opus, AAC/M4A, WMA, WAV...). Un crash de FFmpeg ne touche pas le process de playout.
/// Sortie brute f32le au format du moteur, resamplee par FFmpeg si necessaire.
/// </summary>
public sealed class FfmpegDecoderFactory : IAudioDecoderFactory
{
    private static readonly HashSet<string> Extensions = new(StringComparer.OrdinalIgnoreCase)
    {
        ".wav", ".aiff", ".aif", ".mp3", ".mp2", ".m4a", ".aac", ".mp4", ".wma", ".flac", ".ogg", ".oga", ".opus", ".wv", ".ape", ".mka",
    };

    public FfmpegDecoderFactory(string ffmpegPath)
    {
        FfmpegPath = ffmpegPath;
    }

    public string FfmpegPath { get; }

    /// <summary>Cherche ffmpeg : variable RADIO_FFMPEG, dossier de l'application, tools/ du depot, puis PATH.</summary>
    public static string? Locate()
    {
        string exe = OperatingSystem.IsWindows() ? "ffmpeg.exe" : "ffmpeg";
        var candidates = new List<string>();
        if (Environment.GetEnvironmentVariable("RADIO_FFMPEG") is { Length: > 0 } env) candidates.Add(env);
        string baseDir = AppContext.BaseDirectory;
        candidates.Add(Path.Combine(baseDir, exe));
        candidates.Add(Path.Combine(baseDir, "ffmpeg", exe));
        string arch = RuntimeInformation.OSArchitecture == Architecture.Arm64 ? "arm64" : "x64";
        string rid = OperatingSystem.IsWindows() ? "win-x64" : OperatingSystem.IsMacOS() ? "osx-" + arch : "linux-" + arch;
        var dir = new DirectoryInfo(baseDir);
        for (int i = 0; i < 8 && dir is not null; i++, dir = dir.Parent)
            candidates.Add(Path.Combine(dir.FullName, "tools", "ffmpeg", rid, exe));
        foreach (var c in candidates)
            if (File.Exists(c)) return Path.GetFullPath(c);

        foreach (var p in (Environment.GetEnvironmentVariable("PATH") ?? "").Split(Path.PathSeparator, StringSplitOptions.RemoveEmptyEntries))
        {
            var full = Path.Combine(p, exe);
            if (File.Exists(full)) return full;
        }
        return null;
    }

    /// <summary>URL de flux (element « Flux », ADR-0030) : http(s), icecast, srt, rtmp, rtsp, udp.</summary>
    public static bool IsUrl(string path) =>
        path.StartsWith("http://", StringComparison.OrdinalIgnoreCase) || path.StartsWith("https://", StringComparison.OrdinalIgnoreCase) || path.StartsWith("icecast://", StringComparison.OrdinalIgnoreCase)
        || path.StartsWith("srt://", StringComparison.OrdinalIgnoreCase) || path.StartsWith("rtmp://", StringComparison.OrdinalIgnoreCase) || path.StartsWith("rtsp://", StringComparison.OrdinalIgnoreCase)
        || path.StartsWith("udp://", StringComparison.OrdinalIgnoreCase);

    public bool Supports(string path) => IsUrl(path) || Extensions.Contains(Path.GetExtension(path));

    public IAudioDecoder Open(string path, AudioFormat target)
    {
        if (!IsUrl(path) && !File.Exists(path)) throw new FileNotFoundException("Fichier audio introuvable.", path);
        return new FfmpegDecoder(FfmpegPath, path, target);
    }

    /// <summary>Duree d'un fichier via ffprobe (usage : scan de mediatheque, outils). Jamais sur le chemin de lecture.</summary>
    public static TimeSpan? ProbeDuration(string ffprobePath, string path)
    {
        var psi = new ProcessStartInfo(ffprobePath)
        {
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
            CreateNoWindow = true,
        };
        psi.ArgumentList.Add("-v"); psi.ArgumentList.Add("error");
        psi.ArgumentList.Add("-show_entries"); psi.ArgumentList.Add("format=duration");
        psi.ArgumentList.Add("-of"); psi.ArgumentList.Add("default=noprint_wrappers=1:nokey=1");
        psi.ArgumentList.Add(path);
        using var p = Process.Start(psi) ?? throw new InvalidOperationException("ffprobe n'a pas démarré.");
        string output = p.StandardOutput.ReadToEnd().Trim();
        p.WaitForExit(10_000);
        return double.TryParse(output, NumberStyles.Float, CultureInfo.InvariantCulture, out var seconds)
            ? TimeSpan.FromSeconds(seconds)
            : null;
    }

    private sealed class FfmpegDecoder : IAudioDecoder
    {
        private readonly string _ffmpeg;
        private readonly string _path;
        private Process? _process;
        private Stream? _stdout;
        private TimeSpan _start = TimeSpan.Zero;
        private bool _eof;
        private byte[] _bytes = new byte[8192 * sizeof(float)];

        public FfmpegDecoder(string ffmpeg, string path, AudioFormat target)
        {
            _ffmpeg = ffmpeg;
            _path = path;
            Format = target;
        }

        public AudioFormat Format { get; }

        /// <summary>Inconnue par construction : la duree vient de la base (scan). Le player lit jusqu'a EOF.</summary>
        public TimeSpan? TotalDuration => null;

        public void Seek(TimeSpan position)
        {
            _start = position < TimeSpan.Zero ? TimeSpan.Zero : position;
            KillProcess();
            _eof = false;
        }

        private void EnsureStarted()
        {
            if (_process is not null) return;
            var psi = new ProcessStartInfo(_ffmpeg)
            {
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                RedirectStandardInput = false,
                UseShellExecute = false,
                CreateNoWindow = true,
            };
            var a = psi.ArgumentList;
            a.Add("-nostdin"); a.Add("-hide_banner"); a.Add("-loglevel"); a.Add("error");
            a.Add("-threads"); a.Add("1");
            if (IsUrl(_path))
            {
                // Flux reseau : reconnexion automatique (coupure courte), delai de lecture borne ; pas de seek dans un direct.
                a.Add("-reconnect"); a.Add("1"); a.Add("-reconnect_streamed"); a.Add("1"); a.Add("-reconnect_delay_max"); a.Add("5");
                a.Add("-rw_timeout"); a.Add("15000000");
            }
            else if (_start > TimeSpan.Zero) { a.Add("-ss"); a.Add(_start.TotalSeconds.ToString("F3", CultureInfo.InvariantCulture)); }
            a.Add("-i"); a.Add(_path);
            a.Add("-vn"); a.Add("-sn"); a.Add("-dn");
            a.Add("-f"); a.Add("f32le");
            a.Add("-acodec"); a.Add("pcm_f32le");
            a.Add("-ar"); a.Add(Format.SampleRate.ToString(CultureInfo.InvariantCulture));
            a.Add("-ac"); a.Add(Format.Channels.ToString(CultureInfo.InvariantCulture));
            a.Add("-");

            _process = Process.Start(psi) ?? throw new InvalidOperationException("FFmpeg n'a pas démarré.");
            try { _process.PriorityClass = ProcessPriorityClass.AboveNormal; } catch (Exception) { /* droits insuffisants : sans importance */ }
            _stdout = _process.StandardOutput.BaseStream;
            // stderr consomme en asynchrone pour ne jamais bloquer ffmpeg sur un pipe plein.
            _process.ErrorDataReceived += (_, e) => { if (e.Data is not null) LastError = e.Data; };
            _process.BeginErrorReadLine();
        }

        public string? LastError { get; private set; }

        public int Read(Span<float> interleaved, int frames)
        {
            if (_eof) return 0;
            EnsureStarted();
            int bytesWanted = frames * Format.Channels * sizeof(float);
            if (_bytes.Length < bytesWanted) _bytes = new byte[bytesWanted];
            int total = 0;
            while (total < bytesWanted)
            {
                int n = _stdout!.Read(_bytes, total, bytesWanted - total);
                if (n <= 0) { _eof = true; break; }
                total += n;
            }
            if (_eof)
            {
                _process!.WaitForExit(5000);
                if (_process.ExitCode != 0 && total == 0)
                    throw new InvalidDataException($"FFmpeg a échoué sur '{_path}' (code {_process.ExitCode}) : {LastError}");
            }
            int floats = total / sizeof(float);
            MemoryMarshal.Cast<byte, float>(_bytes.AsSpan(0, floats * sizeof(float))).CopyTo(interleaved);
            return floats / Format.Channels;
        }

        private void KillProcess()
        {
            if (_process is null) return;
            try
            {
                if (!_process.HasExited) _process.Kill(entireProcessTree: true);
            }
            catch (Exception) { /* deja termine */ }
            finally
            {
                _process.Dispose();
                _process = null;
                _stdout = null;
            }
        }

        public void Dispose() => KillProcess();
    }
}
