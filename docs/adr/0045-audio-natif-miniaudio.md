# ADR-0045 — Native audio on the studio app through miniaudio: WASAPI and Core Audio through an in-house C library, ASIO stays with NAudio

**English** · [Français](0045-audio-natif-miniaudio.fr.md)

**Status**: Accepted (2026-10-31). Supersedes ADR-0002 for the Avalonia studio app as far as WASAPI is concerned; the old studio app keeps NAudio as is.

**Context**: the Avalonia studio app targets Native AOT (no IL to decompile) and macOS Apple Silicon. Two blockers remained in the audio:

- **Windows under AOT**: NAudio opens WASAPI through the built-in COM interop (`[ComImport]`: `MMDeviceEnumeratorComObject`), absent in Native AOT.
  ILC warns "will always throw" and, at run time, the published studio app fell back to the software clock: no sound.
- **macOS**: no backend; the studio app ran on the software clock, with no device enumeration or microphone.

We needed a native, cross-platform, AOT-compatible output and input engine, without a commercial licence, that keeps the real-time contract
of the shared engine (`src/Shared/Radio.Audio/ARCHITECTURE.md`: in the render, zero allocation, no lock, no I/O, no exception
escaping) and the behaviour of the NAudio backend (identifiers, exclusive fallback, period, diagnostics).

## Decision

### miniaudio, behind a thin in-house C library

- **miniaudio 0.11.26** (public domain or MIT-0, your choice), a single header vendored in `native/radioaudio/miniaudio.h` without modification;
  version, commit, fingerprint and rebuild command in [native/radioaudio/README.md](../../native/radioaudio/README.md).
- **`radioaudio`** (`native/radioaudio/radioaudio.c` + `.h`): a narrow, stable C API rather than miniaudio's structures through
  P/Invoke (huge, full of unions, specific to each platform and each version). Context (system driver, or miniaudio's null backend
  for tests without a sound card), enumeration of outputs and inputs (UTF-8 identifier, name, default, channels and sample rate
  of the shared mix), opening of an output (device or default, shared or exclusive, sample rate, channels, period in ms) or an input,
  start / stop / close, reading of the format actually negotiated and of the block size. Callbacks go up to C# through a function
  pointer and a `void* user`. Interface version (`RA_ABI_VERSION`) checked at load.
- Backends compiled: **WASAPI** (Windows), **Core Audio** (macOS, direct linking to the frameworks: nothing is loaded at run time,
  compatible with signing and notarisation), PulseAudio then ALSA (Linux, tests), and everywhere the **null** backend. A system context
  never silently falls back to the null backend.
- **Precompiled binaries committed** in `src/Client/Radio.Client.NativeAudio/runtimes/{rid}/native/`: `radioaudio.dll` (win-x64, MSVC, static
  CRT, reproducible build), `libradioaudio.dylib` (osx-arm64, macOS 12+, `@rpath`), `libradioaudio.so` (linux-x64, for the CI).
  Copied flat next to the assemblies, at build as at publish, Native AOT included; published for a RID, the studio app only carries
  its own. Scripts: `build-windows.cmd`, `build-macos.sh`, `build-linux.sh`.

### Project `Radio.Client.NativeAudio` (net8.0, `IsAotCompatible`)

- `MiniaudioBackend : IAudioBackend` and its output `MiniaudioOutput : IAudioOutput, IAudioOutputDiagnostics`; `MiniaudioInputBackend :
  IAudioInputBackend` and `MiniaudioInput`; `MiniaudioContext` (one context shared by the outputs and the microphone); `ApiRoutingBackend`
  (composite that routes each opening through `AudioOutputSettings.Api`).
- Reflection-free interop: `[LibraryImport]` generated at compile time, `delegate* unmanaged[Cdecl]` callbacks to
  `[UnmanagedCallersOnly]` methods; the C# object is found again through a GC handle passed as `user` (freed only after the stream is closed, which
  guarantees that no callback runs any more).
- **Behaviour taken from NAudio**:
  - identifiers: under WASAPI, the identifier is that of the MMDevice endpoint (`IMMDevice::GetId`), the same as NAudio — verified
    on a real workstation (16 outputs and 16 inputs, identical sets, same default): `DeviceId`s already saved stay valid; under
    Core Audio, the device UID. Identical resolution: exact identifier, otherwise first part of a name, otherwise `ArgumentException`;
  - exclusive mode refused (device busy, format, mode forbidden): fallback to shared on the same device, `EffectiveApi` says so and
    `FallbackReason` gives the reason (the studio app writes it in the log);
  - period = `LatencyMs` bounded between 3 and 200 ms; miniaudio calls back in fixed-size blocks, `BufferFrames` is this real size;
  - `ObservedCallbackFrames`: size of the last blocks requested by the driver;
  - the render callback always fills the whole buffer: blocks of 4096 frames at most towards the C# render, silence if the render throws (counted)
    or if the output is stopped;
  - engine sample rate = sample rate of the device's shared mix (`GetSharedMixFormat`: `GetMixFormat` under WASAPI, nominal
    rate under Core Audio): no resampling on the render path; miniaudio only converts to the device's format (float to integer in exclusive,
    stereo to a multichannel card whose extra channels stay silent);
  - driver thread in MMCSS "Pro Audio" under Windows (like NAudio), Core Audio real-time thread under macOS;
  - the input delivers interleaved float32 in the requested format (miniaudio converts channels and sample rate), always in shared mode; ASIO refused.

### `AudioApi.CoreAudio = 4`

The only change in `src/Shared`. Settings stay shared between systems (`client.json`, default
"WasapiShared"): `Radio.Client.Core.AudioApiPolicy` reads them for the current system. Under macOS, any value (the old default included)
opens Core Audio and Paramètres only offers "Core Audio"; under Windows, shared WASAPI, exclusive WASAPI and ASIO, and "CoreAudio"
(settings coming from a Mac) opens shared WASAPI. `ClientConfig` validation accepts CoreAudio; label "Core Audio" in `Wording`.

### Avalonia studio app

- `Platform/PlatformAudio.cs` replaces `Platform/Windows/WindowsAudio.cs`: engine on `MiniaudioBackend` under Windows and macOS; under
  Windows, `ApiRoutingBackend` hands `Api == Asio` (and the enumeration of ASIO drivers, read from the registry) to `NAudioBackend`, everything
  else to miniaudio. Voice tracking microphone through `MiniaudioInputBackend` everywhere. Fallback NAudio decoder under Windows when FFmpeg is missing.
- Native library absent, of another architecture or another version: fall back to the software clock with one line in the log,
  as before. At startup, one line says the engine opened ("Audio : miniaudio 0.11.26 (WASAPI), ASIO par NAudio, moteur 48000 Hz ; PFL… ").
- `AudioHost.IsHardwareAudio` (instead of `IsWindowsAudio`); `PlatformChrome.HasAudioDrivers` is true under Windows and macOS.
- miniaudio's licence in "Aide › À propos › Licences tierces" and `LICENSE-miniaudio.txt` next to the executable.

## Alternatives rejected

- **WASAPI through generated COM** (`ComWrappers`, `[GeneratedComInterface]`): fixes AOT under Windows only, a lot of COM code to maintain,
  nothing for macOS.
- **miniaudio called directly from C#**: structures of several tens of kilobytes, unions and fields specific to each platform,
  which change from one version to the next; a layout error silently corrupts memory. The C layer fits in a few functions.
- **PortAudio**: heavier build (CMake, one library per backend), and its ASIO requires the Steinberg SDK; no gain over
  miniaudio for WASAPI and Core Audio.
- **BASS**: commercial licence per product (ADR-0002), unsuited to a product rented to several radios.
- **ASIO through miniaudio**: miniaudio does not handle ASIO; it stays with NAudio, under Windows only.

## Consequences

- The studio app published in Native AOT under Windows has sound (WASAPI through miniaudio); the smoke test `tools/aot-smoke.ps1` verified it in the log. ASIO
  still goes through NAudio (trimming warnings from NAudio.Asio at publish; not proven under AOT for lack of an ASIO driver).
- macOS has its outputs and microphone through Core Audio. On the build Mac, Core Audio enumeration and opening of the default
  output work; the callbacks could not be counted there over SSH (the system runs no audio I/O there, `afplay` of a silent
  file stays blocked too): to be proven from a Mac's graphical session.
- Tests: `tests/Radio.Client.NativeAudio.Tests` on the null backend (opening, repeated start / stop / close, format and period, buffer
  always filled, simulated exclusive fallback, no allocation on the driver thread or on the capture thread, engine bus rendered by
  miniaudio, input that delivers blocks); they skip themselves if the library is missing for the current RID. Tests on the real driver
  (enumeration, identifiers compared with NAudio, default output in shared mode that only renders silence) require `RADIO_NATIVE_AUDIO_HARDWARE=1`.
- Updating miniaudio or the C API: procedure in [native/radioaudio/README.md](../../native/radioaudio/README.md) (three binaries to
  rebuild, interface version to increment along with the C# code).
- Known limits: no exclusive mode ("hog mode") under macOS; an unplugged device stops the stream (`MiniaudioInput.IsRunning`
  becomes false) without a notification going up to the studio app; an output opened on the default device follows the system's default change
  (miniaudio).
