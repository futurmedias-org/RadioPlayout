using System.Buffers.Binary;
using System.Globalization;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using NAudio.Dsp;
using NAudio.Wave;
using NAudio.Wave.Asio;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Recording;
using Radio.Client.Audio.Backends;
using Radio.Client.Audio.Capture;
using Radio.Client.Audio.Decoding;

string outDir = args[0];
Directory.CreateDirectory(outDir);
const BindingFlags Any = BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
int[] blocks = [480, 37, 1024, 960, 1, 512];

void Bytes(string name, byte[] v) => File.WriteAllBytes(Path.Combine(outDir, name), v);
void F32(string name, List<float> v) => Bytes(name + ".f32", MemoryMarshal.AsBytes(CollectionsMarshal.AsSpan(v)).ToArray());

// Meme signal que `signal` dans les tests Rust : une dent de scie et un bruit, sans fonction mathematique dont le dernier bit varie.
static float Signal(int frame, int channel)
{
    uint h = (uint)frame * 2654435761u + (uint)channel * 40503u;
    h ^= h >> 15; h *= 2246822519u; h ^= h >> 13;
    return ((frame * (3 + channel)) % 200 - 100) / 200f + ((h & 0xFFFF) / 65535f - 0.5f) * 0.25f;
}

// ---------------------------------------------------------------- reechantillonneur
foreach (var (feedInput, rin, rout, ch) in new[] {
    (true, 44100, 48000, 2), (true, 48000, 44100, 2), (true, 48000, 16000, 1), (false, 44100, 48000, 2), (false, 96000, 48000, 1), (false, 22050, 48000, 2) })
{
    var r = new WdlResampler();
    r.SetMode(true, 2, false); r.SetFilterParms(); r.SetFeedMode(feedInput); r.SetRates(rin, rout);
    var o = new List<float>();
    int pos = 0; const int total = 4000;
    foreach (int n in blocks)
    {
        int want = r.ResamplePrepare(n, ch, out float[] buf, out int off);
        int give = Math.Min(want, total - pos);
        for (int f = 0; f < give; f++) for (int c = 0; c < ch; c++) buf[off + f * ch + c] = Signal(pos + f, c);
        pos += give;
        int max = feedInput ? (int)Math.Ceiling(n * (double)rout / rin) + 64 : n;
        var res = new float[max * ch];
        int got = r.ResampleOut(res, 0, give, max, ch);
        o.Add(want); o.Add(got); o.AddRange(res.AsSpan(0, got * ch).ToArray());
    }
    F32($"resampler_{(feedInput ? "input" : "output")}_{rin}_{rout}_{ch}", o);
}

// ---------------------------------------------------------------- fichiers et decodeur
byte[] Wav(int tag, int bits, int ch, int rate, int frames)
{
    var data = Samples(tag, bits, ch, frames, bigEndian: false, signed8: false);
    var ms = new MemoryStream(); var w = new BinaryWriter(ms);
    w.Write("RIFF"u8); w.Write(36 + data.Length); w.Write("WAVEfmt "u8); w.Write(16);
    w.Write((short)tag); w.Write((short)ch); w.Write(rate); w.Write(rate * ch * bits / 8); w.Write((short)(ch * bits / 8)); w.Write((short)bits);
    w.Write("data"u8); w.Write(data.Length); w.Write(data);
    return ms.ToArray();
}
byte[] Aiff(int bits, int ch, int rate, int frames)
{
    var data = Samples(1, bits, ch, frames, bigEndian: true, signed8: true);
    var ms = new MemoryStream(); var w = new BinaryWriter(ms);
    void U32(uint v) { var b = new byte[4]; BinaryPrimitives.WriteUInt32BigEndian(b, v); w.Write(b); }
    void U16(ushort v) { var b = new byte[2]; BinaryPrimitives.WriteUInt16BigEndian(b, v); w.Write(b); }
    w.Write("FORM"u8); U32((uint)(46 + data.Length)); w.Write("AIFFCOMM"u8); U32(18);
    U16((ushort)ch); U32((uint)frames); U16((ushort)bits);
    int e = 31 - System.Numerics.BitOperations.LeadingZeroCount((uint)rate);
    U16((ushort)(16383 + e)); U32((uint)rate << (31 - e)); U32(0);
    w.Write("SSND"u8); U32((uint)(8 + data.Length)); U32(0); U32(0); w.Write(data);
    return ms.ToArray();
}
byte[] Samples(int tag, int bits, int ch, int frames, bool bigEndian, bool signed8)
{
    var o = new List<byte>();
    for (int f = 0; f < frames; f++) for (int c = 0; c < ch; c++)
    {
        float v = Signal(f, c);
        byte[] b = (tag, bits) switch
        {
            (3, 32) => BitConverter.GetBytes(v),
            (3, 64) => BitConverter.GetBytes((double)v),
            (_, 8) => [(byte)((int)(v * 127) + (signed8 ? 0 : 128))],
            (_, 16) => BitConverter.GetBytes((short)(v * 32767)),
            (_, 24) => BitConverter.GetBytes((int)(v * 8388607))[..3],
            _ => BitConverter.GetBytes((int)(v * 2147483520f)),
        };
        if (bigEndian) Array.Reverse(b);
        o.AddRange(b);
    }
    return o.ToArray();
}
var files = new (string name, byte[] bytes)[] {
    ("pcm8.wav", Wav(1, 8, 2, 48000, 2000)), ("pcm16.wav", Wav(1, 16, 2, 48000, 2000)), ("pcm24.wav", Wav(1, 24, 2, 48000, 2000)),
    ("pcm32.wav", Wav(1, 32, 2, 48000, 2000)), ("float32.wav", Wav(3, 32, 2, 48000, 2000)), ("float64.wav", Wav(3, 64, 2, 48000, 2000)),
    ("mono16.wav", Wav(1, 16, 1, 48000, 2000)), ("cd.wav", Wav(1, 16, 2, 44100, 2000)), ("mono96.wav", Wav(1, 24, 1, 96000, 4000)),
    ("pcm16.aiff", Aiff(16, 2, 48000, 2000)), ("pcm24.aif", Aiff(24, 2, 48000, 2000)), ("pcm32.aiff", Aiff(32, 1, 44100, 2000)) };
var durations = new StringBuilder();
var factory = new NAudioDecoderFactory();
foreach (var (name, bytes) in files)
{
    string path = Path.Combine(outDir, name);
    File.WriteAllBytes(path, bytes);
    foreach (var target in new[] { new AudioFormat(48000, 2), new AudioFormat(48000, 1) })
    {
        using var d = factory.Open(path, target);
        durations.Append(CultureInfo.InvariantCulture, $"{name} {target.Channels} {d.TotalDuration!.Value.Ticks}\n");
        var o = new List<float>();
        for (int k = 0; ; k++)
        {
            int n = blocks[k % blocks.Length];
            var buf = new float[n * target.Channels];
            int got = d.Read(buf, n);
            if (got == 0) break;
            o.Add(got); o.AddRange(buf.AsSpan(0, got * target.Channels).ToArray());
        }
        // Retour a 12,3456 ms, puis avant le debut.
        foreach (double ms in new[] { 12.3456, -5 })
        {
            d.Seek(TimeSpan.FromMilliseconds(ms));
            var buf = new float[300 * target.Channels];
            int got = d.Read(buf, 300);
            o.Add(got); o.AddRange(buf.AsSpan(0, got * target.Channels).ToArray());
        }
        F32($"decoded_{name.Replace('.', '_')}_{target.Channels}", o);
    }
}
File.WriteAllText(Path.Combine(outDir, "durations.txt"), durations.ToString());

// ---------------------------------------------------------------- conversions de sortie
var values = new List<float> { 0, 1, -1, 2, -2, 0.5f, -0.5f, 1e-9f, 0.99999994f, -0.99999994f, float.PositiveInfinity, float.NegativeInfinity };
for (int i = 0; i < 500; i++) { values.Add(Signal(i, 0)); values.Add(Signal(i, 1) * 2.5f); }
var formats = new (string name, WaveFormat f)[] {
    ("float32", WaveFormat.CreateIeeeFloatWaveFormat(48000, 2)), ("ext32", new WaveFormatExtensible(48000, 32, 2)),
    ("ext24", new WaveFormatExtensible(48000, 24, 2)), ("ext16", new WaveFormatExtensible(48000, 16, 2)), ("pcm16", new WaveFormat(48000, 16, 2)),
    ("pcm32", new WaveFormat(48000, 32, 2)) };
var provider = typeof(NAudioBackend).GetNestedType("RenderWaveProvider", Any)!;
byte[] Render(WaveFormat f, float[] v)
{
    object p = provider.GetConstructors(Any).First().Invoke([f, new Fixed(v), 16384]);
    var b = new byte[v.Length * f.BitsPerSample / 8];
    ((IWaveProvider)p).Read(b, 0, b.Length);
    return b;
}
foreach (var (name, f) in formats) Bytes($"render_{name}.bin", Render(f, values.ToArray()));
var layout = new StringBuilder();
foreach (var (name, f) in formats.Append(("ext8ch", new WaveFormatExtensible(96000, 24, 8))))
{
    var h = WaveFormat.MarshalToPtr(f);
    var b = new byte[18 + f.ExtraSize]; Marshal.Copy(h, b, 0, b.Length); Marshal.FreeHGlobal(h);
    layout.Append($"{name} {Convert.ToHexString(b)}\n");
}
File.WriteAllText(Path.Combine(outDir, "wave_formats.txt"), layout.ToString());

// ---------------------------------------------------------------- conversions ASIO
var selector = typeof(AsioOut).Assembly.GetType("NAudio.Wave.Asio.AsioSampleConvertor")!.GetMethod("SelectSampleConvertor", Any)!;
unsafe byte[] Asio(AsioSampleType type, int ch, float[] v)
{
    var convert = (Delegate)selector.Invoke(null, [WaveFormat.CreateIeeeFloatWaveFormat(48000, ch), type])!;
    int n = v.Length / ch, size = type switch { AsioSampleType.Int16LSB => 2, AsioSampleType.Int24LSB => 3, _ => 4 };
    var o = new byte[n * ch * size];
    fixed (float* src = v) fixed (byte* dst = o)
    {
        var channels = new IntPtr[ch];
        for (int c = 0; c < ch; c++) channels[c] = (IntPtr)dst + c * n * size;
        convert.DynamicInvoke((IntPtr)src, channels, ch, n);
    }
    return o;
}
foreach (var type in new[] { AsioSampleType.Int16LSB, AsioSampleType.Int24LSB, AsioSampleType.Int32LSB, AsioSampleType.Float32LSB })
    foreach (int ch in new[] { 2, 4 })
        Bytes($"asio_{type}_{ch}.bin", Asio(type, ch, values.ToArray()));

// ---------------------------------------------------------------- capture
var input = typeof(NAudioInputBackend).GetNestedTypes(Any).First(t => t.Name == "WasapiInput");
void Set(object o, string field, object? v) => input.GetField(field, Any)!.SetValue(o, v);
foreach (var (kind, sch, srate, dch, drate, offset, count) in new[] {
    (0, 2, 48000, 2, 48000, 0, 0), (0, 2, 44100, 2, 48000, 0, 0), (0, 1, 48000, 2, 48000, 0, 0), (0, 6, 48000, 1, 48000, 0, 0), (0, 6, 48000, 2, 44100, 0, 0),
    (0, 8, 48000, 2, 48000, 4, 2), (0, 8, 48000, 2, 48000, 5, 1), (0, 8, 96000, 1, 48000, 2, 2),
    (1, 2, 48000, 2, 48000, 0, 0), (2, 2, 48000, 1, 48000, 0, 0), (3, 2, 32000, 2, 48000, 0, 0) })
{
    int bits = kind switch { 0 or 1 => 32, 2 => 24, _ => 16 };
    var device = kind == 0 ? WaveFormat.CreateIeeeFloatWaveFormat(srate, sch) : new WaveFormat(srate, bits, sch);
    var sink = new Sink();
    object w = RuntimeHelpers.GetUninitializedObject(input);
    Set(w, "_callback", sink); Set(w, "_deviceFormat", device); Set(w, "_srcChannels", sch); Set(w, "_dstChannels", dch);
    Set(w, "_channelOffset", offset); Set(w, "_channelCount", count); Set(w, "_kind", Enum.ToObject(input.GetNestedType("SampleKind", Any)!, kind));
    Set(w, "_ratio", (double)drate / srate); Set(w, "_running", true);
    foreach (var name in new[] { "_decoded", "_mapped", "_resampled" }) Set(w, name, new float[8192]);
    if (srate != drate)
    {
        var r = new WdlResampler(); r.SetMode(true, 2, false); r.SetFilterParms(); r.SetFeedMode(true); r.SetRates(srate, drate);
        Set(w, "_resampler", r);
    }
    var raw = Samples(kind == 0 ? 3 : 1, bits, sch, blocks.Sum(), false, false);
    int at = 0;
    foreach (int n in blocks)
    {
        // Un reste de frame a la fin du bloc est ignore.
        var part = raw.AsSpan(at, n * device.BlockAlign).ToArray().Append((byte)7).ToArray();
        input.GetMethod("OnDataAvailable", Any)!.Invoke(w, [null, new WaveInEventArgs(part, part.Length)]);
        at += n * device.BlockAlign;
    }
    F32($"capture_{kind}_{sch}_{srate}_{dch}_{drate}_{offset}_{count}", sink.Got);
}

// ---------------------------------------------------------------- defauts du C#, constates ici et corriges en Rust
Console.WriteLine($"NaN en Int32 : {BitConverter.ToInt32(Render(new WaveFormatExtensible(48000, 32, 2), [float.NaN, 0]))}, ASIO : {BitConverter.ToInt32(Asio(AsioSampleType.Int32LSB, 2, [float.NaN, 0]))}");
string temp = Path.Combine(Path.GetTempPath(), $"reference-client-audio-{Environment.ProcessId}.aiff");
try
{
    void Try(string what, byte[] bytes)
    {
        File.WriteAllBytes(temp, bytes);
        try
        {
            using var d = factory.Open(temp, new AudioFormat(48000, 1));
            var buf = new float[8]; int got = d.Read(buf, 8);
            Console.WriteLine($"{what} : {got} frames, {string.Join(" ", buf.Take(got).Select(v => v.ToString("F3", CultureInfo.InvariantCulture)))}");
        }
        catch (Exception ex) { Console.WriteLine($"{what} : {ex.GetType().Name} {ex.Message}"); }
    }
    Console.WriteLine("attendu : " + string.Join(" ", Enumerable.Range(0, 8).Select(f => Signal(f, 0).ToString("F3", CultureInfo.InvariantCulture))));
    Try("AIFF 8 bits", Aiff(8, 1, 48000, 8));
    Try("AIFF 8 bits, 3 frames sans bourrage", Aiff(8, 1, 48000, 3));
    Try("AIFF 8 bits, 3 frames et bourrage", [.. Aiff(8, 1, 48000, 3), 0]);
}
finally { File.Delete(temp); }

sealed class Fixed(float[] v) : IAudioRenderCallback
{
    int _at;
    public void Render(Span<float> o, int frames) { v.AsSpan(_at, o.Length).CopyTo(o); _at += o.Length; }
}
sealed class Sink : IAudioCaptureCallback
{
    public readonly List<float> Got = [];
    public void Capture(ReadOnlySpan<float> s, int frames) { Got.Add(frames); Got.AddRange(s.ToArray()); }
}
