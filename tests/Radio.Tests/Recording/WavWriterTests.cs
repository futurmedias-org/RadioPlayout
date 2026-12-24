using System.Buffers.Binary;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Audio.Recording;
using Xunit;

namespace Radio.Tests.Audio.Recording;

/// <summary>WavWriter : en-tete relisible, echantillons fideles, nombre de frames, renommage atomique.</summary>
public sealed class WavWriterTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-wav-" + Guid.NewGuid().ToString("N"));

    public WavWriterTests() => Directory.CreateDirectory(_dir);

    public void Dispose()
    {
        try { Directory.Delete(_dir, recursive: true); } catch (Exception) { }
    }

    private static float[] Ramp(int frames, int channels)
    {
        var buf = new float[frames * channels];
        for (int f = 0; f < frames; f++)
            for (int c = 0; c < channels; c++)
                buf[f * channels + c] = (float)Math.Sin(2 * Math.PI * 440 * f / 48000.0) * (c == 0 ? 0.5f : -0.25f);
        return buf;
    }

    [Theory]
    [InlineData(WavSampleFormat.Pcm16, 16, 1, 44, 1e-4)]
    [InlineData(WavSampleFormat.Pcm24, 24, 1, 44, 1e-6)]
    [InlineData(WavSampleFormat.Float32, 32, 3, 58, 0)]
    public void Written_file_has_a_valid_header_and_exact_samples(WavSampleFormat sf, int bits, int tag, int headerBytes, double tolerance)
    {
        var fmt = new AudioFormat(48000, 2);
        string path = Path.Combine(_dir, $"test-{sf}.wav");
        var data = Ramp(3000, 2);

        using (var w = new WavWriter(path, fmt, sf))
        {
            w.HeaderBytes.Should().Be(headerBytes);
            w.Write(data.AsSpan(0, 1000 * 2), 1000);
            w.Write(data.AsSpan(1000 * 2), 2000);
            w.FramesWritten.Should().Be(3000);
            File.Exists(path).Should().BeFalse("le fichier final n'apparait qu'a la fermeture");
            File.Exists(path + ".tmp").Should().BeTrue();
        }
        File.Exists(path).Should().BeTrue();
        File.Exists(path + ".tmp").Should().BeFalse("renommage atomique");

        var bytes = File.ReadAllBytes(path);
        int blockAlign = 2 * bits / 8;
        bytes.Length.Should().Be(headerBytes + 3000 * blockAlign);
        System.Text.Encoding.ASCII.GetString(bytes, 0, 4).Should().Be("RIFF");
        BinaryPrimitives.ReadUInt32LittleEndian(bytes.AsSpan(4)).Should().Be((uint)(bytes.Length - 8));
        System.Text.Encoding.ASCII.GetString(bytes, 8, 4).Should().Be("WAVE");
        System.Text.Encoding.ASCII.GetString(bytes, 12, 4).Should().Be("fmt ");
        BinaryPrimitives.ReadUInt16LittleEndian(bytes.AsSpan(20)).Should().Be((ushort)tag);
        BinaryPrimitives.ReadUInt16LittleEndian(bytes.AsSpan(22)).Should().Be(2);
        BinaryPrimitives.ReadUInt32LittleEndian(bytes.AsSpan(24)).Should().Be(48000);
        BinaryPrimitives.ReadUInt32LittleEndian(bytes.AsSpan(28)).Should().Be((uint)(48000 * blockAlign));
        BinaryPrimitives.ReadUInt16LittleEndian(bytes.AsSpan(32)).Should().Be((ushort)blockAlign);
        BinaryPrimitives.ReadUInt16LittleEndian(bytes.AsSpan(34)).Should().Be((ushort)bits);
        int dataPos = headerBytes - 8;
        System.Text.Encoding.ASCII.GetString(bytes, dataPos, 4).Should().Be("data");
        BinaryPrimitives.ReadUInt32LittleEndian(bytes.AsSpan(dataPos + 4)).Should().Be((uint)(3000 * blockAlign));

        // Relecture des echantillons.
        for (int i = 0; i < data.Length; i++)
        {
            int p = headerBytes + i * bits / 8;
            float v = sf switch
            {
                WavSampleFormat.Pcm16 => BinaryPrimitives.ReadInt16LittleEndian(bytes.AsSpan(p)) / 32767f,
                WavSampleFormat.Pcm24 => ((bytes[p] | (bytes[p + 1] << 8) | (bytes[p + 2] << 16)) << 8 >> 8) / 8388607f,
                _ => BinaryPrimitives.ReadSingleLittleEndian(bytes.AsSpan(p)),
            };
            if (Math.Abs(v - data[i]) > tolerance) throw new Xunit.Sdk.XunitException($"Echantillon {i} : {v} attendu {data[i]}");
        }
    }

    [SkippableFact]
    public void Ffmpeg_can_decode_the_written_file()
    {
        var ffmpeg = FfmpegDecoderFactory.Locate();
        Skip.If(ffmpeg is null, "ffmpeg introuvable");
        var fmt = new AudioFormat(48000, 2);
        string path = Path.Combine(_dir, "ffmpeg.wav");
        var data = Ramp(48000, 2);
        using (var w = new WavWriter(path, fmt, WavSampleFormat.Pcm24)) w.Write(data, 48000);

        using var dec = new FfmpegDecoderFactory(ffmpeg!).Open(path, fmt);
        var read = new float[48000 * 2 + 4096];
        int total = 0, n;
        while ((n = dec.Read(read.AsSpan(total * 2, Math.Min(4096, read.Length / 2 - total) * 2), Math.Min(4096, read.Length / 2 - total))) > 0) total += n;
        total.Should().Be(48000);
        for (int i = 0; i < 2000; i++) read[i].Should().BeApproximately(data[i], 1e-4f);
    }

    [Fact]
    public void Abort_leaves_no_file_and_close_is_idempotent()
    {
        string path = Path.Combine(_dir, "abort.wav");
        var w = new WavWriter(path, new AudioFormat(48000, 1), WavSampleFormat.Pcm16);
        w.Write(new float[100], 100);
        w.Abort();
        File.Exists(path).Should().BeFalse();
        File.Exists(path + ".tmp").Should().BeFalse();
        w.IsOpen.Should().BeFalse();
        w.Close(); // sans effet
        w.Dispose();
        var act = () => w.Write(new float[10], 10);
        act.Should().Throw<ObjectDisposedException>();
    }

    [Fact]
    public void Existing_file_is_replaced_atomically_and_missing_directory_is_created()
    {
        string path = Path.Combine(_dir, "sub", "dir", "replace.wav");
        using (var w = new WavWriter(path, new AudioFormat(44100, 1), WavSampleFormat.Pcm16)) w.Write(new float[10], 10);
        long first = new FileInfo(path).Length;
        using (var w = new WavWriter(path, new AudioFormat(44100, 1), WavSampleFormat.Pcm16)) w.Write(new float[500], 500);
        new FileInfo(path).Length.Should().Be(first + 490 * 2);
    }
}
