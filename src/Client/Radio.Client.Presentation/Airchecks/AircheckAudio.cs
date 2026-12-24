using System.Buffers.Binary;
using Radio.Client.Core;

namespace Radio.Client.Presentation.Airchecks;

/// <summary>Fichier d'ecoute d'une pige sur ce poste : chemin local, duree lue dans le fichier, pige synthetisee (demonstration) ou reelle.</summary>
public sealed record AircheckListenFile(string Path, int DurationMs, bool IsSimulated);

/// <summary>
/// Ou le poste trouve le son d'une pige pour l'ecouter au casque : le serveur (copie dans le cache du poste, reprise d'un fichier partiel) ou
/// la demonstration (heure synthetisee une fois). L'ecoute ne part jamais a l'antenne : le fichier est joue sur le bus PFL.
/// </summary>
public interface IAircheckListenSource
{
    /// <summary>Prepare l'heure (telechargement ou synthese) et rend le fichier ; <paramref name="progress"/> recoit 0..1.</summary>
    Task<AircheckListenFile> PrepareAsync(DateOnly date, int hour, string fileName, long sizeBytes, IProgress<double>? progress = null, CancellationToken ct = default);
}

/// <summary>
/// Ecoute d'une pige du serveur : l'heure est copiee dans le cache du poste (dossier des reglages, « cache/piges »), reutilisee si elle y est
/// deja avec la meme taille ; les copies les plus anciennes sont effacees au-dela de <see cref="MaxFiles"/> (une heure pese ~58 Mo a 128 kb/s).
/// </summary>
public sealed class CachedAircheckListenSource : IAircheckListenSource
{
    public const int MaxFiles = 4;
    private readonly IAircheckStore _store;
    private readonly string _dir;

    public CachedAircheckListenSource(IAircheckStore store, string cacheDir)
    {
        _store = store;
        _dir = cacheDir;
    }

    public async Task<AircheckListenFile> PrepareAsync(DateOnly date, int hour, string fileName, long sizeBytes, IProgress<double>? progress = null, CancellationToken ct = default)
    {
        Directory.CreateDirectory(_dir);
        string path = System.IO.Path.Combine(_dir, fileName);
        if (!(File.Exists(path) && sizeBytes > 0 && new FileInfo(path).Length == sizeBytes))
            await _store.FetchForListeningAsync(date, hour, path, progress, ct);
        progress?.Report(1);
        try { File.SetLastWriteTimeUtc(path, DateTime.UtcNow); } catch (Exception) { }
        Trim(path);
        int duration = await Task.Run(() => AircheckMedia.DurationMs(path), ct);
        return new AircheckListenFile(path, duration, IsSimulated: false);
    }

    private void Trim(string keep)
    {
        try
        {
            var old = new DirectoryInfo(_dir).GetFiles().Where(f => !string.Equals(f.FullName, System.IO.Path.GetFullPath(keep), StringComparison.OrdinalIgnoreCase) && !f.Name.EndsWith(".part", StringComparison.OrdinalIgnoreCase))
                .OrderByDescending(f => f.LastWriteTimeUtc).Skip(MaxFiles - 1);
            foreach (var f in old) { try { f.Delete(); } catch (Exception) { } }
        }
        catch (Exception) { }
    }
}

/// <summary>
/// Ecoute de demonstration (sans serveur) : une heure d'antenne synthetisee une fois sur le poste (top horaire, virgules, nappes d'accords qui
/// changent toutes les 8 s), 8 kHz mono : on entend vraiment la position avancer, reculer, et l'extrait exporte. Meme fichier pour toutes les
/// heures de la demonstration.
/// </summary>
public sealed class DemoAircheckListenSource : IAircheckListenSource
{
    public const int Rate = 8000;
    public const int HourSeconds = 3600;
    public const string FileName = "pige-demonstration.wav";
    private readonly string _dir;
    private Task<string>? _build;

    public DemoAircheckListenSource(string dir) => _dir = dir;

    public async Task<AircheckListenFile> PrepareAsync(DateOnly date, int hour, string fileName, long sizeBytes, IProgress<double>? progress = null, CancellationToken ct = default)
    {
        string path = await (_build ??= Task.Run(() => Build(progress)));
        progress?.Report(1);
        return new AircheckListenFile(path, HourSeconds * 1000, IsSimulated: true);
    }

    private string Build(IProgress<double>? progress)
    {
        Directory.CreateDirectory(_dir);
        string path = System.IO.Path.Combine(_dir, FileName);
        long expected = 44 + (long)Rate * HourSeconds;
        if (File.Exists(path) && new FileInfo(path).Length == expected) return path;
        // Blocs d'une seconde, frequences entieres : ils se raboutent sans claquement.
        var chords = new[]
        {
            Block(new[] { 131.0, 165, 196, 262 }), Block(new[] { 110.0, 131, 165, 220 }),
            Block(new[] { 87.0, 110, 131, 175 }), Block(new[] { 98.0, 123, 147, 196 }),
        };
        var jingle = Arpeggio(new[] { 523.0, 659, 784, 1047 }, 4);
        var pips = Pips(6);
        string tmp = path + ".part";
        using (var fs = new FileStream(tmp, FileMode.Create, FileAccess.Write, FileShare.None, 1 << 16))
        {
            fs.Write(WavHeader(Rate, 1, 8, Rate * HourSeconds));
            for (int s = 0; s < HourSeconds; s++)
            {
                int minute = s / 60, sec = s % 60;
                if (minute == 0 && sec < 6) fs.Write(pips, sec * Rate, Rate);
                else if (minute % 4 == 0 && sec < 4) fs.Write(jingle, sec * Rate, Rate);
                else fs.Write(chords[(s / 8) % chords.Length]);
                if (s % 300 == 0) progress?.Report(s / (double)HourSeconds);
            }
        }
        File.Move(tmp, path, overwrite: true);
        return path;
    }

    private static byte Sample(double v) => (byte)Math.Clamp(128 + v * 110, 0, 255);

    private static byte[] Block(double[] notes)
    {
        var b = new byte[Rate];
        for (int i = 0; i < Rate; i++)
        {
            double t = i / (double)Rate, v = 0;
            foreach (var f in notes) v += Math.Sin(2 * Math.PI * f * t);
            double pulse = 0.75 + 0.25 * Math.Sin(2 * Math.PI * 2 * t); // deux battements par seconde
            b[i] = Sample(v / notes.Length * 0.55 * pulse);
        }
        return b;
    }

    private static byte[] Arpeggio(double[] notes, int seconds)
    {
        var b = new byte[Rate * seconds];
        for (int i = 0; i < b.Length; i++)
        {
            double t = i / (double)Rate, v = 0;
            for (int n = 0; n < notes.Length; n++)
            {
                double local = t - n * 0.22;
                if (local >= 0) v += Math.Sin(2 * Math.PI * notes[n] * local) * Math.Exp(-local / 0.9);
            }
            double fade = Math.Min(1, (seconds - t) / 0.3);
            b[i] = Sample(v * 0.35 * fade);
        }
        return b;
    }

    private static byte[] Pips(int seconds)
    {
        var b = new byte[Rate * seconds];
        for (int i = 0; i < b.Length; i++)
        {
            double t = i / (double)Rate;
            int s = (int)t;
            double inSec = t - s;
            bool on = s < 5 ? inSec < 0.1 : inSec < 0.5;
            b[i] = Sample(on ? Math.Sin(2 * Math.PI * 1000 * t) * 0.5 : 0);
        }
        return b;
    }

    internal static byte[] WavHeader(int rate, short channels, short bits, long dataBytes)
    {
        var h = new byte[44];
        "RIFF"u8.CopyTo(h);
        BinaryPrimitives.WriteInt32LittleEndian(h.AsSpan(4), (int)(36 + dataBytes));
        "WAVE"u8.CopyTo(h.AsSpan(8));
        "fmt "u8.CopyTo(h.AsSpan(12));
        BinaryPrimitives.WriteInt32LittleEndian(h.AsSpan(16), 16);
        BinaryPrimitives.WriteInt16LittleEndian(h.AsSpan(20), 1);
        BinaryPrimitives.WriteInt16LittleEndian(h.AsSpan(22), channels);
        BinaryPrimitives.WriteInt32LittleEndian(h.AsSpan(24), rate);
        int block = channels * bits / 8;
        BinaryPrimitives.WriteInt32LittleEndian(h.AsSpan(28), rate * block);
        BinaryPrimitives.WriteInt16LittleEndian(h.AsSpan(32), (short)block);
        BinaryPrimitives.WriteInt16LittleEndian(h.AsSpan(34), bits);
        "data"u8.CopyTo(h.AsSpan(36));
        BinaryPrimitives.WriteInt32LittleEndian(h.AsSpan(40), (int)dataBytes);
        return h;
    }
}

/// <summary>
/// Lecture et decoupe des fichiers de piges, sans decodeur ni FFmpeg (portable, compatible Native AOT) : MP3 (trames MPEG Layer III lues une a
/// une : duree exacte, debit constant ou variable, balise ID3v2 et trame d'information Xing / Info ignorees) et WAV PCM (morceau « data »).
/// Un extrait garde le format de la pige : trames MP3 entieres recopiees telles quelles (aucune perte), echantillons WAV a l'octet pres.
/// </summary>
public static class AircheckMedia
{
    private static readonly int[] BitratesV1L3 = { 0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0 };
    private static readonly int[] BitratesV2L3 = { 0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0 };
    private static readonly int[][] SampleRates = { new[] { 11025, 12000, 8000 }, Array.Empty<int>(), new[] { 22050, 24000, 16000 }, new[] { 44100, 48000, 32000 } };

    /// <summary>Une trame MP3 : position dans le fichier, longueur, debut et duree (ms).</summary>
    public readonly record struct Mp3Frame(long Offset, int Length, double StartMs, double DurationMs);

    public static bool IsWav(string path)
    {
        using var fs = File.OpenRead(path);
        Span<byte> head = stackalloc byte[12];
        return fs.Read(head) == 12 && head[..4].SequenceEqual("RIFF"u8) && head[8..12].SequenceEqual("WAVE"u8);
    }

    /// <summary>Duree du fichier en millisecondes (0 si illisible).</summary>
    public static int DurationMs(string path)
    {
        try
        {
            if (IsWav(path)) return ReadWav(path) is { } w ? (int)(w.DataBytes * 1000 / Math.Max(1, w.ByteRate)) : 0;
            double end = 0;
            foreach (var f in Mp3Frames(path)) end = f.StartMs + f.DurationMs;
            return (int)Math.Round(end);
        }
        catch (Exception) { return 0; }
    }

    /// <summary>Extension a garder pour un extrait (« .mp3 », « .wav »).</summary>
    public static string ExtensionOf(string path) => IsWav(path) ? ".wav" : ".mp3";

    /// <summary>
    /// Ecrit [<paramref name="startMs"/>, <paramref name="endMs"/>[ de la pige dans <paramref name="target"/> (ecriture atomique : « .part » puis
    /// renommage) ; rend la duree reellement ecrite (ms, au plus pres des trames).
    /// </summary>
    public static int WriteExcerpt(string source, int startMs, int endMs, string target)
    {
        if (endMs <= startMs) throw new ArgumentException("la fin de l'extrait doit suivre son début");
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(target))!);
        string tmp = target + ".part";
        int written;
        using (var input = File.OpenRead(source))
        using (var output = new FileStream(tmp, FileMode.Create, FileAccess.Write, FileShare.None, 1 << 16))
        {
            if (ReadWav(source) is { } wav)
            {
                long from = Align((long)startMs * wav.ByteRate / 1000, wav.BlockAlign);
                long to = Math.Min(wav.DataBytes, Align((long)endMs * wav.ByteRate / 1000, wav.BlockAlign));
                long count = Math.Max(0, to - from);
                output.Write(Header(wav, count));
                input.Position = wav.DataOffset + from;
                Copy(input, output, count);
                written = (int)(count * 1000 / Math.Max(1, wav.ByteRate));
            }
            else
            {
                double first = -1, last = 0;
                foreach (var f in Mp3Frames(source))
                {
                    double mid = f.StartMs + f.DurationMs / 2;
                    if (mid < startMs) continue;
                    if (mid >= endMs) break;
                    if (first < 0) first = f.StartMs;
                    last = f.StartMs + f.DurationMs;
                    input.Position = f.Offset;
                    Copy(input, output, f.Length);
                }
                written = first < 0 ? 0 : (int)Math.Round(last - first);
            }
        }
        File.Move(tmp, target, overwrite: true);
        return written;
    }

    private static long Align(long value, int block) => block <= 1 ? value : value / block * block;

    private static void Copy(Stream from, Stream to, long count)
    {
        var buffer = new byte[Math.Min(1 << 16, Math.Max(1, count))];
        while (count > 0)
        {
            int n = from.Read(buffer, 0, (int)Math.Min(buffer.Length, count));
            if (n <= 0) break;
            to.Write(buffer, 0, n);
            count -= n;
        }
    }

    // ------------------------------------------------------------------ WAV

    private sealed record WavInfo(byte[] Fmt, long DataOffset, long DataBytes, int ByteRate, int BlockAlign);

    private static WavInfo? ReadWav(string path)
    {
        using var fs = File.OpenRead(path);
        var head = new byte[12];
        if (fs.Read(head, 0, 12) != 12 || !head.AsSpan(0, 4).SequenceEqual("RIFF"u8) || !head.AsSpan(8, 4).SequenceEqual("WAVE"u8)) return null;
        byte[]? fmt = null;
        var chunk = new byte[8];
        while (fs.Read(chunk, 0, 8) == 8)
        {
            uint size = BinaryPrimitives.ReadUInt32LittleEndian(chunk.AsSpan(4));
            if (chunk.AsSpan(0, 4).SequenceEqual("fmt "u8))
            {
                fmt = new byte[size];
                if (fs.Read(fmt, 0, (int)size) != size) return null;
                if ((size & 1) == 1) fs.Position++;
            }
            else if (chunk.AsSpan(0, 4).SequenceEqual("data"u8))
            {
                if (fmt is null || fmt.Length < 16) return null;
                long bytes = Math.Min(size, fs.Length - fs.Position);
                return new WavInfo(fmt, fs.Position, bytes, BinaryPrimitives.ReadInt32LittleEndian(fmt.AsSpan(8)), BinaryPrimitives.ReadInt16LittleEndian(fmt.AsSpan(12)));
            }
            else fs.Position += size + (size & 1);
        }
        return null;
    }

    private static byte[] Header(WavInfo wav, long dataBytes)
    {
        var h = new byte[12 + 8 + wav.Fmt.Length + 8];
        "RIFF"u8.CopyTo(h);
        BinaryPrimitives.WriteInt32LittleEndian(h.AsSpan(4), (int)(h.Length - 8 + dataBytes));
        "WAVE"u8.CopyTo(h.AsSpan(8));
        "fmt "u8.CopyTo(h.AsSpan(12));
        BinaryPrimitives.WriteInt32LittleEndian(h.AsSpan(16), wav.Fmt.Length);
        wav.Fmt.CopyTo(h.AsSpan(20));
        int at = 20 + wav.Fmt.Length;
        "data"u8.CopyTo(h.AsSpan(at));
        BinaryPrimitives.WriteInt32LittleEndian(h.AsSpan(at + 4), (int)dataBytes);
        return h;
    }

    // ------------------------------------------------------------------ MP3

    /// <summary>Trames MPEG Layer III du fichier, dans l'ordre ; la balise ID3v2 et la trame Xing / Info sont sautees.</summary>
    public static IEnumerable<Mp3Frame> Mp3Frames(string path)
    {
        using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite, 1 << 16);
        long pos = 0, length = fs.Length;
        var h = new byte[10];
        if (fs.Read(h, 0, 10) == 10 && h[0] == 'I' && h[1] == 'D' && h[2] == '3')
        {
            int size = (h[6] & 0x7F) << 21 | (h[7] & 0x7F) << 14 | (h[8] & 0x7F) << 7 | (h[9] & 0x7F);
            pos = 10 + size + ((h[5] & 0x10) != 0 ? 10 : 0);
        }
        double t = 0;
        bool first = true;
        var frame = new byte[40];
        while (pos + 4 <= length)
        {
            fs.Position = pos;
            int read = fs.Read(frame, 0, frame.Length);
            if (read < 4) break;
            if (!TryHeader(frame, out int frameLength, out double ms, out int sideInfo))
            {
                // Synchronisation perdue (octets parasites) : on cherche la trame suivante.
                pos++;
                continue;
            }
            if (first)
            {
                first = false;
                int tag = 4 + sideInfo;
                if (read >= tag + 4 && (frame.AsSpan(tag, 4).SequenceEqual("Xing"u8) || frame.AsSpan(tag, 4).SequenceEqual("Info"u8)))
                {
                    pos += frameLength;
                    continue;
                }
            }
            yield return new Mp3Frame(pos, (int)Math.Min(frameLength, length - pos), t, ms);
            t += ms;
            pos += frameLength;
        }
    }

    private static bool TryHeader(ReadOnlySpan<byte> b, out int frameLength, out double durationMs, out int sideInfo)
    {
        frameLength = 0; durationMs = 0; sideInfo = 0;
        if (b[0] != 0xFF || (b[1] & 0xE0) != 0xE0) return false;
        int version = (b[1] >> 3) & 0x3;   // 0 : MPEG 2.5, 2 : MPEG 2, 3 : MPEG 1
        int layer = (b[1] >> 1) & 0x3;     // 1 : Layer III
        if (version == 1 || layer != 1) return false;
        int bitrateIndex = (b[2] >> 4) & 0xF, rateIndex = (b[2] >> 2) & 0x3, padding = (b[2] >> 1) & 0x1;
        if (rateIndex == 3) return false;
        int kbps = (version == 3 ? BitratesV1L3 : BitratesV2L3)[bitrateIndex];
        if (kbps == 0) return false;
        int rate = SampleRates[version][rateIndex];
        bool mono = ((b[3] >> 6) & 0x3) == 3;
        int samples = version == 3 ? 1152 : 576;
        frameLength = (version == 3 ? 144 : 72) * kbps * 1000 / rate + padding;
        durationMs = samples * 1000.0 / rate;
        sideInfo = version == 3 ? (mono ? 17 : 32) : (mono ? 9 : 17);
        return frameLength > 4;
    }
}
