# ADR-0013 — Stream encoders, DSP chain, metadata

**English** · [Français](0013-encodeurs-dsp-metadonnees.fr.md)

**Status**: accepted (2026-09-21)

**Decisions**:
- **Tapping the bus** (`MixBus.AddTap`): the audio thread writes each rendered block into a pre-allocated SPSC ring, and the encoder reads it at its own
  pace; if it falls behind, the block is lost and counted, and the rendering never waits. A bus carries up to four taps (encoders, on-air logger at
  milestone 10, PFL).
- **Post-master DSP chain** (`IDspStage`, `DspChain`) on the audio thread, with a strict RT contract: gain and peak limiter provided; a stage that
  throws puts the chain in bypass, the sound goes through raw, `DspFault` event. Multiband processing is not in the engine: it stays external (Stereo
  Tool on the command line through `ProcessorCommand`, PCM stdin → stdout, in front of FFmpeg), which matches the pilot station's existing chain. VST
  hosting is an `IDspStage` of the Windows client, not delivered in V1 (the server is Linux).
- **Encoding through an FFmpeg subprocess** (LGPL, already bundled): MP3 (libmp3lame), AAC (ADTS), Opus (Ogg), from f32le PCM at real-time pace. Muted
  bus (hot standby, output closed) → silence at real-time pace: the mount stays open, the listeners stay connected.
- **Servers**: Icecast 2 through HTTP/1.0 `SOURCE` + Basic (compatible 2.3 → 2.5, like libshout), SHOUTcast v1 (port + 1, password, `OK2`, `icy-*`
  headers) and v2 in compatible mode (`password:#id`). Reconnection with exponential backoff 1, 2, 4 … 60 s; the PCM pump and FFmpeg never stop during
  an outage, the byte queue is bounded (6 s, the oldest are dropped) and purged on reconnection to restart from the live signal.
- **Metadata** through a separate HTTP connection (`/admin/metadata`, `/admin.cgi`), never in the stream; mode `Off`, `Immediate` or `Delayed`
  (compensation for the encoder + player buffer, 8 s by default); a pending title is replaced by the next one; resent after reconnection. The title
  only changes for the allowed types (music by default): a jingle does not replace the title.
- **Now-playing**: text / JSON / XML files written atomically and a JSON webhook, same title rules.
- **Where the encoders run**: where the automation plays. The server holds them when it has the air and in hot standby (silence). A local studio that
  wanted to broadcast by itself would use the same code on its ON AIR bus, but not on the same mount at the same time: V1 recommends the remote
  control mode (the server plays and broadcasts) or an external encoder on the studio console.

**Alternatives rejected**: an in-process encoder (native LAME/Opus: per-platform dependencies, a risk for the air); `PUT` + `Expect: 100-continue` alone
(Icecast < 2.4.1 refuses it); in-band ICY metadata (impossible with Ogg, breaks players on reconnection); cutting the stream in hot standby (listeners
drop at every studio air takeover).

**Measurement**: see `tools/endurance.sh` (headless soak with a mini Icecast, throughput, reconnections, memory).

## Addendum of 2026-10-08 — dead outputs with no alert after 53 h 22 min (pilot station) and watchdogs

**Incident** (server 0.1.0-36, integrated Stereo Tool ADR-0041 active): service started on 03/10 at 23:07:15; on 06/10 around 04:29:50, the "icecast"
stream (MP3 128 to `/live` on the local Icecast, processed signal) **and** the on-air logger stop receiving sound at the same instant. At 04:30:00
Icecast disconnects the source ("socket timeout", `source-timeout` 10 s). radio-server sees nothing for more than two days: status "Streaming" with a
counter frozen at 3,002,265 KB, socket to 127.0.0.1:8000 in CLOSE-WAIT, no reconnection, no incident; the only symptom in the log, "métadonnées
refusées (HTTP 400)" at every title (Icecast: "metadata on non-existent source /live"); hourly air checks of 0 bytes from 06/10 05:00 to 08/10 12:00
(04.mp3: 27 MB, 30 min). The router, Stereo Tool (PROCESSED, margin 1724 ms) and the air were running; both FFmpeg processes were starved (empty
stdin). `systemctl restart` got everything going again.

**Cause (certain, reproduced)**: the real-time-paced PCM pumps of the stream and the logger computed the frames due as
`(now − start) × 48,000 / Stopwatch.Frequency`. On Linux `Stopwatch.Frequency` is 10⁹ (nanoseconds): the product exceeds 2⁶³ after
2⁶³ / 48,000 ns = **192,153.6 s = 53 h 22 min 33 s**, turns negative, and the pump believes forever that it is ahead: it no longer reads its tap and
writes nothing more into FFmpeg. Both pumps started with the service (the logger's does not restart at each file, only FFmpeg changes): simultaneous
stop, ~1.4 s after 03/10 23:07:15 + 53 h 22 min 33 s. The frozen FFmpeg had read 73,783,898,791 bytes = 192,146 s of stereo 48 kHz f32, just under the
threshold. On Windows (10⁷ ticks/s) it would have taken 222 days: no test could see it. Nothing flagged it because the network loop only detects an
outage by writing, and with no bytes it never writes; the counter, the router tap (ring full, losses counted silently) and the logger had no
monitoring.

**Fix**: `MonotonicClock` (Radio.Audio) converts any tick difference into frames or milliseconds by dividing before multiplying (exact, no overflow for
millions of years, clock injectable for tests); a common `PcmPump` (stream and logger) uses it, as do the router's fabricated silence and the taps'
`IsLive` (that of a router tap never written would have overflowed at 106 days of host uptime). No other counter involved: router index,
`FrameHistory`, SPSC rings and byte counters are monotonic `long`.

**Watchdogs** (never again a dead output in silence):

- **Stream** (`StreamEncoder`, every second): bytes sent while the stream is connected, and PCM bytes given to FFmpeg at all times (the pump gives
  silence when the bus goes quiet: nothing justifies a stop). More than **5 s** with no progress: warning, switch to reconnection with "BLOQUÉ : aucun
  octet envoyé depuis 6 s ; relance n° 1 (nouvel FFmpeg, nouvelle connexion)" ("BLOCKED: no byte sent for 6 s; restart no. 1 (new FFmpeg, new
  connection)") — the host raises the existing incident "Flux « icecast » coupé …", then "rétabli" —, connection remade immediately, new FFmpeg,
  pump pacing reset to zero and the tap backlog dropped (new pump thread if it is no longer running). A blockage outside a connection (FFmpeg no
  longer fed during a reconnection) raises its own incident. Restarts are spaced out (10, 20, 40, 60 s) as long as the blockage lasts, a single
  incident per blockage; the state carries `restarts` and `stalledSeconds` (contract 1.8). Bytes arriving during the grace period that follows a
  restart (end of the old FFmpeg) do not count as recovery.
- **Closing by the server**: a read stays pending on the source connection (Icecast and SHOUTcast send nothing on it); 0 bytes (FIN, CLOSE-WAIT) or
  reset → reconnection, immediate after a session of at least 5 s (otherwise the usual backoff, so as not to loop on a server that closes at once).
- **Refused titles**: an HTTP 400 / 404 refusal on the fed mount triggers a check — the server says "Source does not exist", or no more bytes leave
  within 1.5 s, or two refusals in a row in MP3 / AAC → reconnection. A title sent to another mount (ADR-0040) or an isolated refusal on an Ogg stream
  that is advancing cuts nothing; neither does 401 / 403 (administration credentials).
- **On-air logger**: the hour's file no longer advances for **10 s** (apart from the full-disk stop, already reported) → "logger" incident "Logger
  d'antenne BLOQUÉ : 05.mp3 n'avance plus depuis 10 s ; relance n° 1 de l'enregistrement", new FFmpeg on the same file (opened in append mode: the
  frames follow each other), pump reset; "Logger d'antenne rétabli …" when the file grows again.
- **Router taps**: a full output ring (muted reader) is written to the log at the start and end of the episode ("Routeur : la sortie « icecast » ne
  lit plus …") and in the health ("prise « icecast » saturée …").
- **Health, OnAir line, studio app**: the `encodeurs` check is degraded when a stream is blocked, reconnecting or down, or a tap is saturated;
  `logger` is degraded when it is blocked or stopped. OnAir line: "| flux : icecast BLOQUÉ (aucun octet depuis 12 s)", "| logger : BLOQUÉ (05.mp3
  immobile depuis 12 s, relance n° 1)". Studio app: the "icecast BLOQUÉ" or "LOGGER COUPÉ" chip replaces TECHNIQUE OK.
- **Mini Icecast**: `radio-server encoder listen --strict [--source-timeout 10]` disconnects a mute source and refuses the titles of a mount with no
  source, like Icecast, to see these watchdogs at work.

**Tests** (`OutputWatchdogTests`, `OutputHealthTests`, `AntennaRefonteTests`): conversions at 53 h and at ten years; pump, real stream (FFmpeg + mini
Icecast) and real logger with a Linux clock advanced past the overflow, watchdog off — all three fail with the old computation (no more bytes), pass
with the new one; a connected stream that no longer sends anything restarted with a new connection and counted; starved FFmpeg outside a connection
(one incident, not one per restart); a mute source closed by the server reconnected without any write; a title refused with "Source does not exist"
followed by a reconnection and the title being resent; logger frozen then restored (incidents, health); a stuck pump thread replaced without a double
read of the tap; router ring full reported then healed; health and status-band texts.

**Limits**: the health stays "degraded", never "down": the global watchdog (systemd watchdog at the time, liveness probe since ADR-0042) does not
restart the whole service for one output (the output's watchdog takes care of it); an FFmpeg that produced bytes without sound (live pump, wrong
content) is not detected.
