# radioaudio: native audio library of the studio app

**English** · [Français](README.fr.md)

A thin C library on top of [miniaudio](https://github.com/mackron/miniaudio), called through P/Invoke from
`src/Client/Radio.Client.NativeAudio` (Native AOT compatible). Decision and consequences: [ADR-0045](../../docs/adr/0045-audio-natif-miniaudio.md).

| File | Role |
|---|---|
| `radioaudio.h` | Narrow C API: context (system driver or null backend), enumeration, opening an interleaved float32 output or input, start / stop / close, negotiated format |
| `radioaudio.c` | Implementation; includes miniaudio in implementation mode, limited to devices (no decoding, no engine, no node graph) |
| `miniaudio.h` | miniaudio **0.11.26**, unmodified |
| `LICENSE-miniaudio.txt` | miniaudio licence: public domain (Unlicense) or MIT-0, your choice; copied next to the studio app executable |
| `build-windows.cmd`, `build-macos.sh`, `build-linux.sh` | Rebuild the committed binaries |

## Pinned miniaudio version

- Version: **0.11.26** (tag `0.11.26`, published on 2026-10-31), commit `877ea4a7c2601c7b0f2a44e83dfac42e6470fea6`
- `miniaudio.h`: SHA-256 `6b376c7fbb1352ba1e0e432ab66069b335ea9405e45cb6c30b97ef0f3c9c3e0e`
- Source: `https://github.com/mackron/miniaudio/blob/0.11.26/miniaudio.h`

Compiled backends: WASAPI (Windows), Core Audio (macOS, direct linking to the frameworks, `MA_NO_RUNTIME_LINKING`: no loading at
run time, compatible with signing and notarisation), PulseAudio then ALSA (Linux, loaded at run time), and the null backend everywhere
(miniaudio's software clock, for tests without a sound card). A system context never silently falls back to the null backend.

## Committed binaries

Copied flat next to the assemblies by `Radio.Client.NativeAudio.csproj` (build, publish, Native AOT). Published for one RID, the
studio app carries only the one for its system.

| RID | File (`src/Client/Radio.Client.NativeAudio/runtimes/<rid>/native/`) | Built with | SHA-256 |
|---|---|---|---|
| win-x64 | `radioaudio.dll` | MSVC (Visual Studio 2022), `/O2 /MT /Brepro`, depends only on `KERNEL32.dll` | `f5be298abf1f0ce11c69e8759bd56ed6ca142176e727ef5258ae0e1e0c1053c1` |
| osx-arm64 | `libradioaudio.dylib` | Apple clang 21, macOS 12 minimum, linker ad hoc signature, `@rpath/libradioaudio.dylib` | `495f2dc26a7f83a21286f24dfd98ad170657ef65dfd1fdd8f4dc1cd1ee87371c` |
| linux-x64 | `libradioaudio.so` | gcc 13 (Ubuntu 24.04), glibc 2.34 minimum; used for tests on the null backend (Linux CI) | `43ce2f744967bbd52eec72f0928b958d628e83c1557bffa592425b859989ba01` |

The Windows build is reproducible (same source, same binary). The final macOS application signs the library with its own identity
(outside this folder).

## Rebuilding

From the repository root:

```sh
native\radioaudio\build-windows.cmd     # Windows: Visual Studio C++ tools, found by vswhere
sh native/radioaudio/build-macos.sh     # macOS: Xcode command-line tools
sh native/radioaudio/build-linux.sh     # Linux: gcc (no audio development package required)
```

Each script puts its binary in `runtimes/<rid>/native/`. Then: `dotnet test tests/Radio.Client.NativeAudio.Tests` (null backend);
on a machine with a sound card, `RADIO_NATIVE_AUDIO_HARDWARE=1` adds the enumeration of the real driver and the opening of the default
output in shared mode, rendering only silence.

## Changing the version or the API

- **New miniaudio version**: replace `miniaudio.h` and `LICENSE-miniaudio.txt` with those of the wanted tag (exact bytes, LF line
  endings), update this file, the version in `HelpScreenViewModel.Licenses` (third-party licences of the studio app) and in the test
  `Library_reports_the_pinned_miniaudio_version`, rebuild the three binaries, run the tests again.
- **Change of the C API**: increment `RA_ABI_VERSION` (`radioaudio.h`) and `RadioAudioNative.AbiVersion` together; a library of a
  different version is refused at load time (the studio app falls back to the software clock and the log says so).
- The callback must never allocate, lock or write anything: it passes the driver buffer straight to the C# rendering.
