using System.Runtime.InteropServices;
using Radio.Audio;
using Radio.Client.NativeAudio.Interop;

namespace Radio.Client.NativeAudio;

/// <summary>
/// Un flux radioaudio ouvert (sortie ou entree) et la poignee GC de l'objet que son callback retrouve par le pointeur <c>user</c>.
/// Ordre de fermeture : le flux d'abord (au retour de ra_stream_close, plus aucun callback), la poignee ensuite.
/// </summary>
internal sealed unsafe class NativeStream : IDisposable
{
    private readonly MiniaudioContext _context;
    private nint _stream;
    private GCHandle _target;

    private NativeStream(MiniaudioContext context, nint stream, GCHandle target)
    {
        _context = context;
        _stream = stream;
        _target = target;
        RaStreamInfo info;
        int result = RadioAudioNative.StreamInfo(stream, &info);
        if (result == 0)
        {
            SampleRate = info.SampleRate;
            Channels = info.Channels;
            PeriodFrames = info.PeriodFrames;
            DeviceFormat = new AudioFormat(info.DeviceSampleRate, info.DeviceChannels);
            DevicePeriodFrames = info.DevicePeriodFrames;
            DevicePeriods = info.DevicePeriods;
            IsExclusive = info.Exclusive != 0;
            DeviceName = RadioAudioNative.Utf8(info.DeviceName);
        }
        else DeviceName = "";
        context.Track(this);
    }

    public int SampleRate { get; }
    public int Channels { get; }
    /// <summary>Taille fixe des blocs du callback (frames, frequence du client).</summary>
    public int PeriodFrames { get; }
    /// <summary>Format interne du peripherique (miniaudio convertit depuis ou vers le format du client).</summary>
    public AudioFormat DeviceFormat { get; }
    public int DevicePeriodFrames { get; }
    public int DevicePeriods { get; }
    public bool IsExclusive { get; }
    public string DeviceName { get; }

    /// <summary>Ouvre une sortie ; 0 = ouverte, sinon le code de miniaudio (rien ne reste ouvert).</summary>
    public static int TryOpenOutput(MiniaudioContext context, object target, string? deviceId, bool exclusive, AudioFormat format, int periodMs, nint render, out NativeStream? stream)
    {
        var handle = GCHandle.Alloc(target);
        nint s;
        int result = RadioAudioNative.OutputOpen(context.Handle, deviceId, exclusive ? 1 : 0, format.SampleRate, format.Channels, periodMs, render, GCHandle.ToIntPtr(handle), &s);
        return Complete(context, handle, result, s, out stream);
    }

    /// <summary>Ouvre une entree ; 0 = ouverte, sinon le code de miniaudio (rien ne reste ouvert).</summary>
    public static int TryOpenInput(MiniaudioContext context, object target, string? deviceId, AudioFormat format, int periodMs, nint capture, out NativeStream? stream)
    {
        var handle = GCHandle.Alloc(target);
        nint s;
        int result = RadioAudioNative.InputOpen(context.Handle, deviceId, format.SampleRate, format.Channels, periodMs, capture, GCHandle.ToIntPtr(handle), &s);
        return Complete(context, handle, result, s, out stream);
    }

    private static int Complete(MiniaudioContext context, GCHandle handle, int result, nint s, out NativeStream? stream)
    {
        if (result != 0 || s == 0)
        {
            handle.Free();
            stream = null;
            return result != 0 ? result : -1;
        }
        stream = new NativeStream(context, s, handle);
        return 0;
    }

    public bool IsStarted
    {
        get
        {
            nint s = Volatile.Read(ref _stream);
            return s != 0 && RadioAudioNative.StreamIsStarted(s) != 0;
        }
    }

    /// <summary>Demarre le flux ; leve avec le message de miniaudio s'il refuse.</summary>
    public void Start()
    {
        nint s = Volatile.Read(ref _stream);
        ObjectDisposedException.ThrowIf(s == 0, this);
        int result = RadioAudioNative.StreamStart(s);
        if (result != 0) throw new InvalidOperationException(RadioAudioNative.Describe(result));
    }

    /// <summary>Arrete le flux (synchrone : au retour, le callback ne tourne plus).</summary>
    public void Stop()
    {
        nint s = Volatile.Read(ref _stream);
        if (s != 0) _ = RadioAudioNative.StreamStop(s);
    }

    public void Dispose()
    {
        nint s = Interlocked.Exchange(ref _stream, 0);
        if (s == 0) return;
        RadioAudioNative.StreamClose(s); // plus aucun callback au retour
        if (_target.IsAllocated) _target.Free();
        _context.Untrack(this);
    }
}
