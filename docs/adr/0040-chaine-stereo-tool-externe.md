# ADR-0040 — External Stereo Tool chain: FLAC to an input Icecast mount, Stereo Tool pushes the public stream

**English** · [Français](0040-chaine-stereo-tool-externe.fr.md)

**Status**: **superseded by ADR-0041** (2026-10-03, Stereo Tool built into the server); kept as the historical mode, still usable as long as the built-in processing is not enabled. Accepted on 2026-09-25; chain verified on the test server (Debian 13, Stereo Tool 11.05, `/live` input → Stereo Tool →
`/live-st` test mount, sound checked) before the switch to `/live-in` → `/live`.

**Removal of 2026-10-30** (ADR-0043): the files of this chain (`deploy/stereotool/install-stereotool.sh`, `stereotool.service` unit,
`nftables-stereotool-ui.nft` rule), the `.deb` package and the server's systemd unit are removed from the repository; this mode is no longer shipped nor
documented for installation. The `MetadataMount` profile field (`--metadata-mount`) remains available in the server for any Icecast
mount where titles must go to a different mount point than the one being fed. This document remains as a historical record.

**Context**: until now the test server's chain was *on-air server → FFmpeg MP3 encoder → Icecast `/live`*: the sound left without multiband
processing. The operator wants to put it through **Stereo Tool** with their `.sts` preset, in the **web version** (binary `stereo_tool_gui_64` launched
`--no-gui -p <port> -w <CIDR whitelist>`, its only options; no `--help`): a separate process on the same machine, whose web interface
is used to adjust, load the licence and monitor. This version does not read stdin: its "Stream or file (via FFmpeg)" input goes through an external
`ffmpeg` that reads a URL, its streaming output is built in (libshout, LAME, fdk-aac). ADR-0013 had planned Stereo Tool on the command line
(`ProcessorCommand`, PCM stdin → stdout in front of FFmpeg): no web interface, DSP tied to the on-air process.

**Decision**: the server pushes a **lossless stream** to a hidden intermediate Icecast mount; Stereo Tool reads it as input, processes it and
pushes the public stream itself.

```
ON AIR bus ──FfmpegStreamEncoder FLAC──► Icecast /live-in (hidden, burst 0) ──► Stereo Tool (FFmpeg input → DSP → built-in Icecast output) ──► Icecast /live ──► listeners
      └── titles: /admin/metadata?mount=/live ───────────────────────────────────────────────────────────────────────────────────────────┘
```

- **`StreamCodec.Flac = 3`**: `-c:a flac -sample_fmt s32 -f ogg` (24-bit Ogg FLAC, what FFmpeg chooses by itself for f32le, frozen),
  no `-b:a`: the profile bitrate is ignored and shown as "FLAC sans perte"; `Content-Type: audio/ogg`; `ice-audio-info` without bitrate;
  the encoder's bounded queue sized for the worst case (2,304 kb/s). Measured: pink noise at −6 dBFS ≈ 1 Mb/s, music 1 to 1.5 Mb/s.
- **Titles on the public mount**: Icecast ignores `/admin/metadata` on an Ogg mount, and the stream listeners hear is held by
  Stereo Tool. New profile field **`MetadataMount`** (`--metadata-mount /live`, `MetadataMount` column, migration of the same name, contract
  1.2): `IcecastSink.UpdateMetadataAsync` targets this mount with the source credentials, null = the mount being fed. A FLAC profile with titles
  (`MetadataMode` ≠ `Off`) without a public mount is **refused** at save time, with an explicit message. Stereo Tool does not send metadata.
- **Listeners**: `ListenerPoller` counts on `MetadataMount ?? Mount`: `/live-in` has a single listener (Stereo Tool), the public is on `/live`.
- **Air logger**: refuses FLAC (compressed air-check recordings: disk sizing and plausible hour threshold); `AircheckCatalog` nevertheless knows
  `.ogg` / `audio/ogg` for this codec. **SHOUTcast**: neither Opus nor FLAC; `--metadata-mount` only makes sense for Icecast.
- **Stereo Tool on the machine** (verified): binary in `/opt/stereotool/stereo_tool`, system user `stereotool`, `HOME=/var/lib/stereotool`
  ; Debian 13 dependencies `libasound2t64 libx11-6 libxfixes3 libxpm4 ffmpeg` (ffmpeg in the PATH for the input) and, for the built-in streaming
  output (otherwise "Streaming is disabled"), `libmp3lame0 libmp3lame-dev` (it opens `libmp3lame.so` without a version), `libshout3`, `libfdk-aac2`
  (**non-free**: component to add in `debian.sources`). Unit `deploy/stereotool/stereotool.service`: `Restart=always`, `Nice=5`,
  `CPUWeight=50`, no real-time priority (addendum of 29/09 below), no CPU limit;
  consumption observed with the default preset ≈ 210% CPU (two cores) and 420 MB.
- **Configuration = an INI file** `~/.stereo_tool.rc` (sections `[Name]`, `Key=value`), written by Stereo Tool at shutdown and regularly:
  **service stopped before any edit**. Keys of the chain: `[Soundcard - Input]` `Device ID=FFmpeg`, `Stream URI=http://127.0.0.1:8000/live-in`,
  `Sample rate=48000`, `Number of active input channels=2`; `[Output stream]` (first of the eight outputs) `Enabled=1`, `Connection=Icecast`,
  `IP address=127.0.0.1`, `Port=8000`, `Mount point=/live`, `Login name=source`, `Password=…`, `Codec/format=MP3`, `Bitrate=128`, `Public=1`,
  `Name=Ma radio`, `Stream via=Built-in`; `[Stereo Tool Dynamic Settings]` `Poll STS Enabled=1`, `Poll STS File name=/var/lib/stereotool/presets/live.sts`,
  `Poll STS Load all settings=1` (Stereo Tool reloads the preset dropped there: this is how the operator supplies theirs); `[Stereo Tool Configuration]`
  `Registration key=` (licence), `Port=` / `Whitelist=` (overridden by `-p` / `-w`), `Password protection on=0` (to be enabled from the interface,
  gear menu, before exposing the port outside the LAN, or restrict `-w`). `deploy/stereotool/install-stereotool.sh` (idempotent) does everything:
  non-free repositories, dependencies, user, folders including `presets/`, binary download (ELF / size check), unit, **first
  start then stop** so that Stereo Tool writes its complete `.rc`, idempotent Python patch of the keys above (Icecast password through
  `ICECAST_SOURCE_PASSWORD`), restart.

**Alternatives rejected**:
- *Stereo Tool as `ProcessorCommand`* (command-line version): no web interface; a processor crash restarts the encoder; coupled
  to the on-air process. Remains available for processing without an interface.
- *Stereo Tool library in the on-air process* (`IDspStage`): a DSP crash would bring the air down, different licence, headless Linux server.
- *Opus / MP3 to the input*: loss before processing, refused. *16-bit FLAC* (≈ 40% less): rejected to stay strictly lossless
  from the post-limiter floating-point bus; bitrate does not matter on a local loop.
- *Local pipe / FIFO between the two processes*: web Stereo Tool reads URLs; a FIFO recouples the lifecycles and loses the observability of `status-json.xsl`.
- *Generating a minimal `.stereo_tool.rc`*: Stereo Tool expects its complete file (hundreds of keys); we let it write it once, then touch
  only the keys of the chain.

**Consequences**:
- Added latency: Ogg pages of the encoder (under a second) + Icecast `/live-in` without burst + Stereo Tool's input buffer: set the profile's
  `--delay` so that the title follows the sound.
- The as-run and the now-playing do not change: titles leave the server (`StationEncoderRunner` → `EncoderManager` → `/admin/metadata`)
  towards `/live`; now-playing files / webhook unchanged.
- Two processes to monitor: `radio-server` (health, watchdog) and `stereotool` (`Restart=always`, no sd_notify); `status-json.xsl` must
  show two sources (`/live-in` radio-server source, `/live` Stereo Tool source). `journalctl -u stereotool` log very chatty (ffmpeg at
  `-loglevel debug`): "FFmpeg command: …" = the input starts; "FFmpeg has not returned any samples" transient at startup, **in a loop =
  input mount absent**. The server keeps pushing `/live-in` when Stereo Tool is stopped (Icecast keeps the source).
- Sizing: two cores and 512 MB more on the on-air machine.
- **Gapless** switch: 1) deploy radio-server with the FLAC profile to `/live-in` (MP3 `/live` profile still active), 2) point Stereo Tool's input at
  `/live-in`, 3) `radio-server encoder disable RADIO icecast` then Stereo Tool output on `/live` (Icecast accepts only one
  source per mount; Stereo Tool retries by itself). Rollback: `systemctl stop stereotool` then `encoder enable RADIO icecast`.
- Contract 1.2: extended enum and optional field; the studio app does not read the profiles, only `EncoderStatusDto.Format` (text).

**Procedure**: removed from `docs/guide/administration/mise-en-antenne.md` on 2026-10-30. Test server profile:
`radio-server encoder add RADIO stereotool-in --host 127.0.0.1 --port 8000 --mount /live-in --codec flac --password … --metadata-mount /live`.

**Tests**: `BuildArguments` FLAC (no `-b:a`, `-f ogg`, `-c:a flac`), `ContentType` / `Describe`, real Ogg FLAC stream to the mini Icecast
(`OggS` + `fLaC`, `audio/ogg`, `ice-audio-info` without bitrate), titles sent to the public mount, CLI options → profile → SQLite → reread,
validations (FLAC without public mount, unknown codec, SHOUTcast), `.ogg` catalogue, logger that refuses FLAC, listeners on the public mount.

## Addendum 2026-09-29: Stereo Tool goes behind the on-air engine

Measurement on the test server: with real-time priority (`CAP_SYS_NICE`, SCHED_FIFO threads), Stereo Tool's threads preempted the
on-air engine (SCHED_OTHER, nice −10): about 11 render-time overruns per hour, max render 90 ms, max gap 381 ms,
load 5.4. Without real time, `Nice=5` and `CPUWeight=50` for Stereo Tool, `CPUWeight=1000` for `radio-server`: 3 overruns in
one hour, max render 27 ms, max gap 197 ms, load 2.0. It is the on-air engine that keeps the clock of the whole chain; Stereo Tool
reads a buffered Icecast stream and can bear being served second. Both shipped units carry these settings.
