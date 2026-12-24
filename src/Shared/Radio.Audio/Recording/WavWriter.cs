using System.Buffers.Binary;
using System.Runtime.InteropServices;

namespace Radio.Audio.Recording;

public enum WavSampleFormat
{
    Pcm16 = 16,
    Pcm24 = 24,
    Float32 = 32,
}

/// <summary>
/// Ecriture en flux d'un fichier WAV (RIFF) a partir de float32 entrelaces. Le fichier est ecrit dans
/// <c>&lt;chemin&gt;.tmp</c> puis renomme atomiquement a la fermeture, apres finalisation de l'en-tete : un lecteur ne
/// voit jamais un fichier incomplet au chemin final. Thread unique (celui de l'ecriture disque), jamais le thread RT.
/// </summary>
public sealed class WavWriter : IDisposable
{
    private const int ChunkFrames = 4096;

    private readonly FileStream _stream;
    private readonly byte[] _scratch;
    private readonly int _bytesPerSample;
    private readonly long _dataSizePos;
    private readonly long _factFramesPos; // -1 si pas de chunk fact
    private long _frames;
    private bool _open;

    public WavWriter(string path, AudioFormat format, WavSampleFormat sampleFormat = WavSampleFormat.Pcm24)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(path);
        if (format.SampleRate <= 0 || format.Channels <= 0) throw new ArgumentException("Format invalide.", nameof(format));
        if (!Enum.IsDefined(sampleFormat)) throw new ArgumentOutOfRangeException(nameof(sampleFormat));

        Path = System.IO.Path.GetFullPath(path);
        TempPath = Path + ".tmp";
        Format = format;
        SampleFormat = sampleFormat;
        _bytesPerSample = (int)sampleFormat / 8;
        _scratch = new byte[ChunkFrames * format.Channels * _bytesPerSample];

        var dir = System.IO.Path.GetDirectoryName(Path);
        if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
        _stream = new FileStream(TempPath, FileMode.Create, FileAccess.ReadWrite, FileShare.None, 1 << 16);
        _open = true;

        try
        {
            WriteHeader(out _dataSizePos, out _factFramesPos);
        }
        catch
        {
            _stream.Dispose();
            TryDelete(TempPath);
            throw;
        }
    }

    public string Path { get; }
    public string TempPath { get; }
    public AudioFormat Format { get; }
    public WavSampleFormat SampleFormat { get; }
    public bool IsOpen => _open;

    /// <summary>Frames ecrites jusqu'ici (lecture possible depuis un autre thread).</summary>
    public long FramesWritten => Volatile.Read(ref _frames);

    public int BlockAlign => Format.Channels * _bytesPerSample;

    /// <summary>Taille de l'en-tete en octets (position du premier echantillon).</summary>
    public int HeaderBytes => SampleFormat == WavSampleFormat.Float32 ? 58 : 44;

    private void WriteHeader(out long dataSizePos, out long factFramesPos)
    {
        bool isFloat = SampleFormat == WavSampleFormat.Float32;
        Span<byte> h = stackalloc byte[64];
        int p = 0;
        Ascii(h, ref p, "RIFF");
        BinaryPrimitives.WriteUInt32LittleEndian(h[p..], 0); p += 4;             // taille RIFF, finalisee a la fermeture
        Ascii(h, ref p, "WAVE");
        Ascii(h, ref p, "fmt ");
        BinaryPrimitives.WriteUInt32LittleEndian(h[p..], isFloat ? 18u : 16u); p += 4;
        BinaryPrimitives.WriteUInt16LittleEndian(h[p..], isFloat ? (ushort)3 : (ushort)1); p += 2; // WAVE_FORMAT_IEEE_FLOAT / PCM
        BinaryPrimitives.WriteUInt16LittleEndian(h[p..], (ushort)Format.Channels); p += 2;
        BinaryPrimitives.WriteUInt32LittleEndian(h[p..], (uint)Format.SampleRate); p += 4;
        BinaryPrimitives.WriteUInt32LittleEndian(h[p..], (uint)(Format.SampleRate * BlockAlign)); p += 4;
        BinaryPrimitives.WriteUInt16LittleEndian(h[p..], (ushort)BlockAlign); p += 2;
        BinaryPrimitives.WriteUInt16LittleEndian(h[p..], (ushort)(int)SampleFormat); p += 2;
        factFramesPos = -1;
        if (isFloat)
        {
            BinaryPrimitives.WriteUInt16LittleEndian(h[p..], 0); p += 2;         // cbSize
            Ascii(h, ref p, "fact");
            BinaryPrimitives.WriteUInt32LittleEndian(h[p..], 4); p += 4;
            factFramesPos = p;
            BinaryPrimitives.WriteUInt32LittleEndian(h[p..], 0); p += 4;         // frames, finalise
        }
        Ascii(h, ref p, "data");
        dataSizePos = p;
        BinaryPrimitives.WriteUInt32LittleEndian(h[p..], 0); p += 4;             // taille data, finalisee
        _stream.Write(h[..p]);
    }

    private static void Ascii(Span<byte> dst, ref int p, string tag)
    {
        for (int i = 0; i < 4; i++) dst[p + i] = (byte)tag[i];
        p += 4;
    }

    /// <summary>Ecrit <paramref name="frames"/> frames entrelacees (conversion et clip vers le format cible).</summary>
    public void Write(ReadOnlySpan<float> interleaved, int frames)
    {
        if (!_open) throw new ObjectDisposedException(nameof(WavWriter));
        int ch = Format.Channels;
        if (frames < 0 || interleaved.Length < frames * ch) throw new ArgumentException("Bloc plus court que frames * canaux.", nameof(interleaved));
        int done = 0;
        while (done < frames)
        {
            int n = Math.Min(ChunkFrames, frames - done);
            var src = interleaved.Slice(done * ch, n * ch);
            var dst = _scratch.AsSpan(0, n * ch * _bytesPerSample);
            Convert(src, dst);
            _stream.Write(dst);
            done += n;
        }
        Volatile.Write(ref _frames, _frames + frames);
    }

    private void Convert(ReadOnlySpan<float> src, Span<byte> dst)
    {
        switch (SampleFormat)
        {
            case WavSampleFormat.Float32:
                if (BitConverter.IsLittleEndian) MemoryMarshal.AsBytes(src).CopyTo(dst);
                else for (int i = 0; i < src.Length; i++) BinaryPrimitives.WriteSingleLittleEndian(dst[(i * 4)..], src[i]);
                break;
            case WavSampleFormat.Pcm24:
                for (int i = 0, j = 0; i < src.Length; i++, j += 3)
                {
                    int v = (int)MathF.Round(Math.Clamp(src[i], -1f, 1f) * 8388607f);
                    dst[j] = (byte)v; dst[j + 1] = (byte)(v >> 8); dst[j + 2] = (byte)(v >> 16);
                }
                break;
            default:
                for (int i = 0; i < src.Length; i++)
                    BinaryPrimitives.WriteInt16LittleEndian(dst[(i * 2)..], (short)MathF.Round(Math.Clamp(src[i], -1f, 1f) * 32767f));
                break;
        }
    }

    /// <summary>Finalise l'en-tete, ferme le flux et renomme le fichier temporaire vers le chemin final.</summary>
    public void Close()
    {
        if (!_open) return;
        _open = false;
        try
        {
            long dataBytes = _frames * BlockAlign;
            long riffSize = _stream.Length - 8;
            Span<byte> four = stackalloc byte[4];
            _stream.Position = 4;
            BinaryPrimitives.WriteUInt32LittleEndian(four, (uint)Math.Min(uint.MaxValue, riffSize));
            _stream.Write(four);
            if (_factFramesPos >= 0)
            {
                _stream.Position = _factFramesPos;
                BinaryPrimitives.WriteUInt32LittleEndian(four, (uint)Math.Min(uint.MaxValue, _frames));
                _stream.Write(four);
            }
            _stream.Position = _dataSizePos;
            BinaryPrimitives.WriteUInt32LittleEndian(four, (uint)Math.Min(uint.MaxValue, dataBytes));
            _stream.Write(four);
            _stream.Flush(flushToDisk: true);
        }
        finally
        {
            _stream.Dispose();
        }
        File.Move(TempPath, Path, overwrite: true);
    }

    /// <summary>Abandonne : ferme et supprime le fichier temporaire, rien n'apparait au chemin final.</summary>
    public void Abort()
    {
        if (!_open) return;
        _open = false;
        _stream.Dispose();
        TryDelete(TempPath);
    }

    private static void TryDelete(string path)
    {
        try { File.Delete(path); } catch (Exception) { }
    }

    public void Dispose() => Close();
}
