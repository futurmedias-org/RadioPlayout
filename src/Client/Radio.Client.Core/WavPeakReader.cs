using System.Buffers.Binary;
using Radio.Audio.Analysis;
using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// Pics d'un fichier WAV lisible localement (la prise de voice tracking, PCM 16 / 24 / 32 bits ou flottant 32 bits, mono ou multi),
/// au format de la base (un octet par colonne de 20 ms, echelle racine carree de <see cref="WaveformBuilder"/>) : apres le STOP,
/// l'onde de la prise dessinee a la volee pendant l'enregistrement est remplacee par des pics propres calcules sur le fichier.
/// Lecture en flux par blocs, sans decodeur externe. null si le fichier n'est pas un WAV PCM lisible : la vue garde l'onde en direct.
/// </summary>
public static class WavPeakReader
{
    private const int FramesPerBlock = 4096;

    public static WaveformDto? TryRead(string path, int msPerColumn = 20)
    {
        if (string.IsNullOrEmpty(path) || msPerColumn <= 0) return null;
        try
        {
            using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite, 1 << 16);
            return Read(stream, msPerColumn);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or InvalidDataException or NotSupportedException)
        {
            return null;
        }
    }

    /// <summary>Lit un flux RIFF/WAVE positionne au debut ; null si l'en-tete n'est pas exploitable.</summary>
    public static WaveformDto? Read(Stream stream, int msPerColumn = 20)
    {
        ArgumentNullException.ThrowIfNull(stream);
        Span<byte> header = stackalloc byte[12];
        if (!Fill(stream, header) || !header[..4].SequenceEqual("RIFF"u8) || !header[8..12].SequenceEqual("WAVE"u8)) return null;

        int channels = 0, sampleRate = 0, bits = 0, formatTag = 0;
        Span<byte> chunk = stackalloc byte[8];
        while (Fill(stream, chunk))
        {
            uint size = BinaryPrimitives.ReadUInt32LittleEndian(chunk[4..]);
            if (chunk[..4].SequenceEqual("fmt "u8))
            {
                var fmt = new byte[size];
                if (!Fill(stream, fmt)) return null;
                formatTag = BinaryPrimitives.ReadUInt16LittleEndian(fmt);
                channels = BinaryPrimitives.ReadUInt16LittleEndian(fmt.AsSpan(2));
                sampleRate = BinaryPrimitives.ReadInt32LittleEndian(fmt.AsSpan(4));
                bits = BinaryPrimitives.ReadUInt16LittleEndian(fmt.AsSpan(14));
                if (formatTag == 0xFFFE && size >= 26) formatTag = BinaryPrimitives.ReadUInt16LittleEndian(fmt.AsSpan(24)); // WAVE_FORMAT_EXTENSIBLE : le sous-format
                if ((size & 1) == 1) stream.ReadByte();
                continue;
            }
            if (chunk[..4].SequenceEqual("data"u8))
            {
                if (channels <= 0 || sampleRate <= 0) return null;
                bool isFloat = formatTag == 3;
                if (!(formatTag == 1 && bits is 16 or 24 or 32) && !(isFloat && bits == 32)) return null;
                return ReadData(stream, size, channels, sampleRate, bits, isFloat, msPerColumn);
            }
            // Autre chunk (LIST, fact...) : saute
            Skip(stream, size + (size & 1));
        }
        return null;
    }

    private static WaveformDto ReadData(Stream stream, uint dataBytes, int channels, int sampleRate, int bits, bool isFloat, int msPerColumn)
    {
        int bytesPerSample = bits / 8;
        int frameBytes = bytesPerSample * channels;
        var builder = new WaveformBuilder(sampleRate, channels, msPerColumn);
        var bytes = new byte[FramesPerBlock * frameBytes];
        var floats = new float[FramesPerBlock * channels];
        long remaining = dataBytes == 0 || dataBytes == uint.MaxValue ? long.MaxValue : dataBytes; // taille absente (fichier non finalise) : jusqu'a la fin
        while (remaining > 0)
        {
            int want = (int)Math.Min(bytes.Length, remaining);
            int read = stream.Read(bytes, 0, want);
            if (read <= 0) break;
            remaining -= read;
            int frames = read / frameBytes;
            if (frames == 0) break;
            Decode(bytes.AsSpan(0, frames * frameBytes), floats, bytesPerSample, isFloat);
            builder.Process(floats, frames);
        }
        var wave = builder.Build();
        return new WaveformDto(wave.DurationMs, wave.MsPerColumn, wave.Peaks);
    }

    private static void Decode(ReadOnlySpan<byte> src, float[] dst, int bytesPerSample, bool isFloat)
    {
        int n = src.Length / bytesPerSample;
        for (int i = 0; i < n; i++)
        {
            var s = src.Slice(i * bytesPerSample, bytesPerSample);
            dst[i] = bytesPerSample switch
            {
                2 => BinaryPrimitives.ReadInt16LittleEndian(s) / 32768f,
                3 => ((s[0] << 8 | s[1] << 16 | s[2] << 24) >> 8) / 8388608f,
                _ => isFloat ? BinaryPrimitives.ReadSingleLittleEndian(s) : BinaryPrimitives.ReadInt32LittleEndian(s) / 2147483648f,
            };
        }
    }

    private static bool Fill(Stream stream, Span<byte> buffer)
    {
        int done = 0;
        while (done < buffer.Length)
        {
            int n = stream.Read(buffer[done..]);
            if (n <= 0) return false;
            done += n;
        }
        return true;
    }

    private static void Skip(Stream stream, long count)
    {
        if (stream.CanSeek) { stream.Seek(count, SeekOrigin.Current); return; }
        Span<byte> scratch = stackalloc byte[256];
        while (count > 0)
        {
            int n = stream.Read(scratch[..(int)Math.Min(scratch.Length, count)]);
            if (n <= 0) return;
            count -= n;
        }
    }
}
