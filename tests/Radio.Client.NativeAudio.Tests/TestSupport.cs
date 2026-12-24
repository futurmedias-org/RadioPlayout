using System.Diagnostics;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Recording;
using Xunit;

namespace Radio.Client.NativeAudio.Tests;

/// <summary>
/// La bibliotheque native radioaudio est-elle livree pour ce systeme ? Sinon (CI sans binaire pour son RID), les tests natifs s'ignorent.
/// Les essais sur le vrai pilote (enumeration, sortie par defaut en silence) ne tournent qu'avec RADIO_NATIVE_AUDIO_HARDWARE=1.
/// </summary>
internal static class Native
{
    private static readonly Lazy<string?> Missing = new(() => MiniaudioLibrary.IsAvailable(out var reason) ? null : reason ?? "bibliothèque absente");

    public static void Require() => Skip.If(Missing.Value is not null, "radioaudio indisponible pour ce système : " + Missing.Value);

    public static void RequireHardware()
    {
        Require();
        Skip.IfNot(Environment.GetEnvironmentVariable("RADIO_NATIVE_AUDIO_HARDWARE") == "1",
            "essai sur le vrai pilote : poser RADIO_NATIVE_AUDIO_HARDWARE=1 (énumération, sortie par défaut en silence)");
    }

    /// <summary>Attend une condition (pas de sommeil fixe : on sonde toutes les 5 ms jusqu'au delai).</summary>
    public static bool WaitUntil(Func<bool> condition, TimeSpan timeout)
    {
        var sw = Stopwatch.StartNew();
        while (sw.Elapsed < timeout)
        {
            if (condition()) return true;
            Thread.Sleep(5);
        }
        return condition();
    }
}

/// <summary>
/// Rendu instrumente : a l'entree de chaque callback, note les octets alloues par le thread courant (GC.GetAllocatedBytesForCurrentThread,
/// sans allocation), le thread et la taille du bloc, dans des tableaux pre-alloues ; puis delegue au rendu reel ou rend du silence.
/// </summary>
internal sealed class RenderProbe : IAudioRenderCallback
{
    public const int Capacity = 512;
    private readonly IAudioRenderCallback? _inner;
    private int _count;

    public RenderProbe(IAudioRenderCallback? inner = null) => _inner = inner;

    public readonly long[] Allocated = new long[Capacity];
    public readonly int[] Threads = new int[Capacity];
    public readonly int[] Frames = new int[Capacity];
    public readonly int[] Samples = new int[Capacity];

    /// <summary>Lever une exception dans le rendu (sortie qui doit continuer en silence).</summary>
    public volatile bool Throw;

    /// <summary>Allouer a chaque bloc : temoin que la mesure voit bien une allocation sur le thread du pilote.</summary>
    public volatile bool Allocate;

    public int Count => Volatile.Read(ref _count);

    public void Render(Span<float> interleaved, int frames)
    {
        int i = _count;
        if (i < Capacity)
        {
            Allocated[i] = GC.GetAllocatedBytesForCurrentThread();
            Threads[i] = Environment.CurrentManagedThreadId;
            Frames[i] = frames;
            Samples[i] = interleaved.Length;
        }
        Volatile.Write(ref _count, i + 1);
        if (Allocate) GC.KeepAlive(new byte[64]);
        if (Throw) throw new InvalidOperationException("rendu en panne (test)");
        if (_inner is not null) _inner.Render(interleaved, frames);
        else interleaved.Clear();
    }
}

/// <summary>Capture instrumentee : meme principe que <see cref="RenderProbe"/>, plus la plus grande valeur absolue recue.</summary>
internal sealed class CaptureProbe : IAudioCaptureCallback
{
    public const int Capacity = 512;
    private int _count;
    private float _peak;

    public readonly long[] Allocated = new long[Capacity];
    public readonly int[] Threads = new int[Capacity];
    public readonly int[] Frames = new int[Capacity];
    public readonly int[] Samples = new int[Capacity];

    public volatile bool Throw;

    public int Count => Volatile.Read(ref _count);
    public float Peak => Volatile.Read(ref _peak);

    public void Capture(ReadOnlySpan<float> interleaved, int frames)
    {
        int i = _count;
        if (i < Capacity)
        {
            Allocated[i] = GC.GetAllocatedBytesForCurrentThread();
            Threads[i] = Environment.CurrentManagedThreadId;
            Frames[i] = frames;
            Samples[i] = interleaved.Length;
        }
        float peak = _peak;
        foreach (float v in interleaved) peak = Math.Max(peak, Math.Abs(v));
        Volatile.Write(ref _peak, peak);
        Volatile.Write(ref _count, i + 1);
        if (Throw) throw new InvalidOperationException("callback de capture en panne (test)");
    }
}

/// <summary>Decodeur en memoire : « const:0.25:96000 » = 96000 frames a 0,25 sur tous les canaux.</summary>
internal sealed class ConstantDecoderFactory : IAudioDecoderFactory
{
    public bool Supports(string path) => path.StartsWith("const:", StringComparison.Ordinal);

    public IAudioDecoder Open(string path, AudioFormat target)
    {
        var parts = path.Split(':');
        return new Constant(target, float.Parse(parts[1], System.Globalization.CultureInfo.InvariantCulture), long.Parse(parts[2], System.Globalization.CultureInfo.InvariantCulture));
    }

    private sealed class Constant : IAudioDecoder
    {
        private readonly float _value;
        private readonly long _total;
        private long _position;

        public Constant(AudioFormat format, float value, long total) { Format = format; _value = value; _total = total; }
        public AudioFormat Format { get; }
        public TimeSpan? TotalDuration => Format.DurationFromFrames(_total);
        public void Seek(TimeSpan position) => _position = Format.FramesFromDuration(position);

        public int Read(Span<float> interleaved, int frames)
        {
            int n = (int)Math.Min(frames, _total - _position);
            if (n <= 0) return 0;
            interleaved[..(n * Format.Channels)].Fill(_value);
            _position += n;
            return n;
        }

        public void Dispose() { }
    }
}
