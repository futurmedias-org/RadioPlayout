using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Radio.Client.NativeAudio.Interop;

/// <summary>
/// P/Invoke de la bibliotheque C radioaudio (native/radioaudio/radioaudio.h), generes a la compilation : aucun marshalling par reflexion,
/// compatible Native AOT. Les pointeurs de contexte et de flux sont des <see cref="nint"/> opaques ; les chaines entrent en UTF-8 et sortent
/// par des tampons fixes (<see cref="RaDeviceInfo"/>, <see cref="RaStreamInfo"/>) ou des <c>const char*</c> statiques lus sans liberation.
/// </summary>
internal static unsafe partial class RadioAudioNative
{
    /// <summary>Nom de la bibliotheque : radioaudio.dll (Windows), libradioaudio.dylib (macOS), libradioaudio.so (Linux).</summary>
    public const string Library = "radioaudio";

    /// <summary>Version de l'interface binaire attendue (RA_ABI_VERSION).</summary>
    public const int AbiVersion = 1;

    public const int ContextNullBackend = 1;
    public const int ContextDenyExclusive = 2;

    public const int KindPlayback = 0;
    public const int KindCapture = 1;

    public const int IdMax = 512;
    public const int NameMax = 256;

    /// <summary>MA_SHARE_MODE_NOT_SUPPORTED : mode exclusif refuse.</summary>
    public const int ShareModeNotSupported = -202;

    /// <summary>MA_NO_DEVICE : peripherique absent.</summary>
    public const int NoDevice = -204;

    [LibraryImport(Library, EntryPoint = "ra_abi_version")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial int AbiVersionOf();

    [LibraryImport(Library, EntryPoint = "ra_miniaudio_version")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial byte* MiniaudioVersion();

    [LibraryImport(Library, EntryPoint = "ra_result_description")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial byte* ResultDescription(int result);

    [LibraryImport(Library, EntryPoint = "ra_context_create")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial int ContextCreate(int flags, nint* context);

    [LibraryImport(Library, EntryPoint = "ra_context_destroy")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial void ContextDestroy(nint context);

    [LibraryImport(Library, EntryPoint = "ra_context_backend")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial int ContextBackend(nint context);

    [LibraryImport(Library, EntryPoint = "ra_context_backend_name")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial byte* ContextBackendName(nint context);

    [LibraryImport(Library, EntryPoint = "ra_enumerate")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial int Enumerate(nint context, int kind, int withFormat, RaDeviceInfo* devices, int capacity, int* total);

    [LibraryImport(Library, EntryPoint = "ra_mix_format", StringMarshalling = StringMarshalling.Utf8)]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial int MixFormat(nint context, int kind, string? deviceId, int* channels, int* sampleRate);

    /// <summary><paramref name="render"/> : <c>delegate* unmanaged[Cdecl]&lt;void*, float*, uint, uint, void&gt;</c>.</summary>
    [LibraryImport(Library, EntryPoint = "ra_output_open", StringMarshalling = StringMarshalling.Utf8)]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial int OutputOpen(nint context, string? deviceId, int exclusive, int sampleRate, int channels, int periodMs, nint render, nint user, nint* stream);

    /// <summary><paramref name="capture"/> : <c>delegate* unmanaged[Cdecl]&lt;void*, float*, uint, uint, void&gt;</c>.</summary>
    [LibraryImport(Library, EntryPoint = "ra_input_open", StringMarshalling = StringMarshalling.Utf8)]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial int InputOpen(nint context, string? deviceId, int sampleRate, int channels, int periodMs, nint capture, nint user, nint* stream);

    [LibraryImport(Library, EntryPoint = "ra_stream_start")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial int StreamStart(nint stream);

    [LibraryImport(Library, EntryPoint = "ra_stream_stop")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial int StreamStop(nint stream);

    [LibraryImport(Library, EntryPoint = "ra_stream_is_started")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial int StreamIsStarted(nint stream);

    [LibraryImport(Library, EntryPoint = "ra_stream_info_get")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial int StreamInfo(nint stream, RaStreamInfo* info);

    [LibraryImport(Library, EntryPoint = "ra_stream_close")]
    [UnmanagedCallConv(CallConvs = new[] { typeof(CallConvCdecl) })]
    public static partial void StreamClose(nint stream);

    /// <summary>Chaine UTF-8 terminee par zero (statique ou tampon fixe) ; jamais liberee ici.</summary>
    public static string Utf8(byte* text) => text is null ? "" : Marshal.PtrToStringUTF8((nint)text) ?? "";

    /// <summary>Message d'un code de retour : « description (code) ».</summary>
    public static string Describe(int result) => $"{Utf8(ResultDescription(result))} ({result})";
}

/// <summary>ra_device_info : identifiant et nom en UTF-8, format de mixage partage (0 = inconnu).</summary>
[StructLayout(LayoutKind.Sequential)]
internal unsafe struct RaDeviceInfo
{
    public fixed byte Id[RadioAudioNative.IdMax];
    public fixed byte Name[RadioAudioNative.NameMax];
    public int IsDefault;
    public int Channels;
    public int SampleRate;
}

/// <summary>ra_stream_info : format cote callback et cote peripherique.</summary>
[StructLayout(LayoutKind.Sequential)]
internal unsafe struct RaStreamInfo
{
    public int SampleRate;
    public int Channels;
    public int PeriodFrames;
    public int DeviceSampleRate;
    public int DeviceChannels;
    public int DevicePeriodFrames;
    public int DevicePeriods;
    public int Exclusive;
    public fixed byte DeviceName[RadioAudioNative.NameMax];
}
