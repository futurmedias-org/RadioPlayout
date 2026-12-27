# ADR-0041 — Stereo Tool built into the on-air server, automatic raw fallback, broadcast outputs set from the studio app

**English** · [Français](0041-stereo-tool-integre.fr.md)

**Status**: Accepted (2026-10-03). **Supersedes** the external chain of ADR-0040 (FLAC to `/live-in`, web Stereo Tool pushing `/live`), which remains
documented as the historical mode and still works as long as the built-in processing is not enabled.

**Update of 2026-10-30** (ADR-0043): the `.deb` package, the nftables rule `deploy/stereotool/nftables-stereotool-ui.nft` and the files of
the external chain (installer, `stereotool.service` unit) are removed from the repository. The built-in processing described here remains the only chain shipped.
The `stereo_tool_cmd` binary is supplied by the operator (image build argument `STEREOTOOL_CMD_URL` or mounted volume,
`RADIO_STEREOTOOL_CMD`); licence and presets are sent from the studio app and kept on the data volume. The web interface (8091) is
closed to the network by the Helm chart's NetworkPolicy (Kubernetes) or by not publishing its port (Docker Compose); see `docs/kubernetes.md`.

**Context**: before the production beta of the first pilot station, the test server's chain (ADR-0040) has three defects for operations: Stereo Tool's
configuration is an INI edited by hand (service stopped), its web interface (8081) is open without a password, and **if
Stereo Tool goes down, the public stream goes down** (it is the one holding `/live`). The operator asks: "from the client, we should be able to set the ICECAST broadcast source (host) and supply the STS file and the Stereo Tool licence. We would also need a view of Stereo
Tool from the client, I think it is possible, and to be able to bypass the processing too." Thimeo supplies a console version,
`stereo_tool_cmd` 11.05, already downloaded on the test server (`/opt/stereotool/stereo_tool_cmd`, 29/09): raw PCM piped on stdin / stdout,
`-s preset.sts`, `-k "<key>"` (never kept: to be passed at each start), `-w port` (web interface), `-l frames` (bounded I/O latency).

## Decision

```
ON AIR bus ──tap──► SignalRouter (dedicated thread) ──stdin──► stereo_tool_cmd - - -b 32f -r 48000 -s preset.sts -k <key> -w 8091 -q
                          │  raw history (delayed)      ◄──stdout── processed PCM
                          ├──► "processed" encoders : processed, or aligned raw (bypass / fallback / startup), S-curve fade
                          └──► "raw" encoders       : raw, same delay (both signals stay aligned)
```

### Processing in the server, never in the audio thread

- **`SignalRouter`** (`Radio.Server.Encoders/Processing`): a dedicated thread (AboveNormal priority, never the audio thread) reads the "encoders" tap
  of the bus, keeps 5.4 s of raw history, gives each block to `stereo_tool_cmd` through an SPSC ring (10 s), rereads its output
  (8 s ring, 5.4 s history) and serves **each encoder its own tap** (SPSC ring, a single reader). Fix in passing: until now all the encoders
  read the same SPSC ring, two active encoders shared the blocks.
- **`StereoToolProcess`**: the process, a write thread on stdin, a read thread on stdout (whole frames only,
  NaN / infinite / absurd samples counted), the last 30 stderr lines (the first 20 in the log). Under Linux it is launched by
  `prlimit --rtprio=0:0 -- nice -n <n>`: **no real time** (the service has `LimitRTPRIO=95` for its engine, the child would inherit it and its
  SCHED_FIFO threads would preempt the engine, measurement of 29/09) and **nice 5** (behind the engine at −10). `HOME` =
  `/var/lib/radio-server/stereotool/<STATION>/home`.
- **Alignment** (replaced by the addendum of 2026-10-03 below: latency **calibrated by a sweep at the start** of each
  instance, never changed on the air; `-l` no longer passed; delay of 2000 ms): Stereo Tool's latency (in samples) was **measured
  without injecting anything**: correlation of the input / output envelopes
  (step of 32 samples, robust to compression, clipping, phase rotations) then correlation of the waveform around the peak
  (sample-accurate when the processing preserves it). 3 s window, delay searched up to 1 s, checked every 60 s; air
  too quiet: the last measurement for the same preset (in the database) is taken over after 15 s. Processed and raw both come out with a
  **common delay of 750 ms** (2000 ms since the addendum of 2026-10-03; `stereotool.delayMs`): the processed sample *m* is mixed with the raw one at the corresponding input index.
- **Switching**: S-curve fade (sum of gains 1) between two aligned signals: **300 ms** for a bypass or a return to processed, **40 ms** for a
  fallback. **80 ms lead guard**: if the processed output available in advance falls under 80 ms, the raw takes over *before* the gap;
  after a fallback, 1 s of good health is required before returning.

### Automatic raw fallback (the stream never stops because of Stereo Tool)

`StereoToolEngine` (supervisor, every 50 ms): process **stopped** (code, last stderr line), **stuck** (no output for
500 ms while input arrives), **silent** 10 s after its start, **unreadable output**, **binary absent**: 40 ms fade to the raw over
what remains of processed in advance, "processing" air incident (once, then at most every 5 min if the failure repeats), process
killed then relaunched with a backoff of 1, 2, 4… 30 s (reset to 1 s after 30 s without failure); binary absent: recheck every 10 s.
Return: new latency measurement, 300 ms fade, incident "Traitement Stereo Tool rétabli". A new preset, a new licence or
another port: fade to the raw, stop, relaunch, measurement, return (STARTING state, no incident). States: **TRAITÉ** (processed), **BYPASS**, **SECOURS
BRUT** (raw fallback), **DÉMARRAGE** (starting), **DÉSACTIVÉ** (disabled) (`ProcessingState`).

### Bypass

`POST S/stereotool/bypass` (administrator), the studio app's Stereo Tool window (confirmed), `radio-server stereotool bypass RADIO on|off`: aligned raw
with a 300 ms fade, **Stereo Tool keeps running** (immediate return). Persisted (`stereotool.bypass:RADIO`, survives restart),
audited (`stereotool.bypass`), written in the state.

### STS preset and licence from the studio app

- **Preset**: `POST S/stereotool/sts?fileName=` (raw body), **lenient** verification (`StsValidator`): refuses only what cannot
  be one (empty, over 16 MB, program, archive, PDF, audio, image, web page of a failed download); a text file without a
  "[ … ]" section or "key=value", an extension other than `.sts` or a binary file (protected preset?) pass with a warning: it is
  stereo_tool_cmd that judges at startup, and a preset it refuses puts the processing in raw fallback, never the air in silence. Kept under
  `/var/lib/radio-server/stereotool/<STATION>/sts/` (timestamped name, **last 10**, the active one never deleted, `index.json`: original name,
  upload, author, size, SHA-256), applied by a seamless restart. `GET S/stereotool/sts` downloads the active one,
  `GET S/stereotool/sts/history` and `POST S/stereotool/sts/activate?file=` allow going back.
- **Licence**: `PUT S/stereotool/licence` (write-only), form checked ("< … >", one line); stored in `licence.key` **0600** (like the TLS
  private key of ADR-0039; not in the database: database backups circulate), read only by the server to pass it to `-k` at each
  start. **Never returned**: the state says "Licence enregistrée (se termine par …1234)" or "Licence non enregistrée (Stereo Tool ajoute son
  annonce)"; the audit and the log write only its end (`-k <…1234>`).

### View of Stereo Tool from the studio app

- stereo_tool_cmd's `-w` opens the interface **on all interfaces, without a password** (no address option): port **8091** by default
  (`stereotool.webPort`, 0 = no interface), closed to the network by **`deploy/stereotool/nftables-stereotool-ui.nft`** (nftables rule: everything
  except `lo` rejected; iptables equivalent in the file).
- **Authenticated proxy** `/api/stations/{code}/stereotool/ui/*` (HTTP **and** WebSocket, outside the contract header) to `127.0.0.1:8091`.
  An embedded browser cannot set a token: the studio app asks for a **single-use ticket** (`POST S/stereotool/ui-ticket`, administrator,
  60 s), opens the URL `?ticket=…`, the proxy exchanges it for a **session cookie HttpOnly, Secure, SameSite=Strict, limited to the path** of the
  station (8 h sliding, in memory), then redirects without the ticket. Refused over plain HTTP outside loopback. HTML pages rewritten to
  work under the prefix (`base` tag, site "/x" links, and a script that does the same for `WebSocket`, `fetch`, `XMLHttpRequest`,
  `EventSource`); redirects and cookies of the interface brought back under the prefix; the session cookie never goes to Stereo Tool.
- **Studio app**: "Stereo Tool" window (Paramètres › Diffusion) with **WebView2** (Evergreen engine of Windows 10 / 11; absent: clear message,
  the rest of the window works). The API's self-signed certificate is accepted **only if its SHA-256 fingerprint is the pinned one** (TOFU,
  ADR-0039) for this host and port (`ServerCertificateErrorDetected`), navigation limited to the proxy prefix, new windows
  blocked. Header: state (TRAITÉ neutral; BYPASS, SECOURS BRUT, DÉMARRAGE in amber), preset and date, licence (amber if absent), latency,
  BYPASS (confirmed), "Envoyer un fichier STS…", "Télécharger le STS actif", "Licence…" (key masked).

### Broadcast outputs from the studio app (Icecast / SHOUTcast)

`GET/PUT S/outputs`, `DELETE S/outputs/{id}`, `POST S/outputs/test` (administrator, contract 1.7) on the existing encoder profiles (CLI
`radio-server encoder …` unchanged): name, type, host, port, mount point, user, **write-only password** ("•••• enregistré
", empty = unchanged; `GET /encoders` no longer returns it either), codec, bitrate, sample rate, titles, name / genre / site / directory, active, and
**processed or raw signal** (`SignalSource`, new column, default processed). Each save **restarts only the output concerned**
(immediate reload of the `StationEncoderRunner`), never the air; audited (`output.save` with "password changed", never its value;
`output.delete`, `output.test`). "**Tester la connexion**": the server connects, authenticates as a source, reads the response and closes without
broadcasting anything: password refused (401), mount point in use (403 "Mountpoint in use"), address not found (DNS), connection refused,
timeout, unexpected response; an output that is already broadcasting says so without trying. Live state: connected since, real bitrate
(`currentKbps`), reconnections, last error. **Icecast host** preset: Icecast 2, port 80, user `source`, MP3 128 kb/s; server,
mount point and password to be copied from the host's customer area.

### The state everywhere

Studio app status band: "TECHNIQUE OK" includes the processing; BYPASS, SECOURS BRUT and DÉMARRAGE are written in amber ("TRAITEMENT : SECOURS
BRUT"), the detail is in the tooltip. WebSocket: `stereotool` message. Health: "processing" check (fallback = degraded). OnAir log line:
"| traitement TRAITÉ (latence calibrée 52 ms)". `status.json` in the station folder, read by `radio-server stereotool status`.

### Activation and package

Disabled as long as neither `RADIO_STEREOTOOL_CMD` (path of the binary) nor `radio-server stereotool enable RADIO` enables it: deploying this server does not
change the sound. Enabled or disabled hot, the common delay goes from 0 to 2000 ms (750 ms before the addendum of 2026-10-03; or the reverse): the streams replay (or skip) once
750 ms. The package creates `/var/lib/radio-server/stereotool` (0700, radio) and ships the nftables rule in `/usr/share/doc/radio-server/`.

## What stereo_tool_cmd 11.05 cannot do (from the binary's help, nothing invented)

- **No listening address** for `-w`: the interface listens everywhere → firewall mandatory (rule shipped) or `stereotool.webPort` at 0.
- **No hot export**: `-x` / `-X` write an STS in file-processing mode, no command does it for a process on a pipe. Settings
  made in the web interface live in the process and **are lost at its restart** (new preset, licence, failure). Method:
  export from the interface if it offers it (a download from the embedded browser goes to the studio app's Downloads folder),
  otherwise "Télécharger le STS actif", modify, "Envoyer un fichier STS…".
- **Licence on the command line**: `-k` is the only way to pass it; it is therefore visible in `/proc/<pid>/cmdline` to the other
  accounts of the machine. Mount `/proc` with `hidepid=2` on the on-air machine to hide it.
- **Undocumented STS format**: the verification stays lenient. The real preset of the test server (`/srv/audio/presets/mon-preset.sts`)
  was not reread for this decision (instruction not to touch the test server): to be checked at the switch with
  `radio-server stereotool sts RADIO "/srv/audio/presets/mon-preset.sts"` (warnings written).
- **No state or latency measurement exported**: latency is calibrated by a sweep at the start of each instance (addendum of 2026-10-03), health deduced from the
  output rate.
- **Web interface not inspected** (binary not launched here): the proxy relays HTTP and WebSocket and rewrites absolute addresses; if a
  version uses an address it does not see (port hard-coded in a compiled script), the interface remains reachable through an SSH tunnel.

## Alternatives rejected

- *Keeping the external chain* (ADR-0040): Stereo Tool failure = public stream cut, INI configuration, open interface.
- *Stereo Tool library in the process*: a DSP crash would bring the air down; different licence.
- *`ProcessorCommand` per encoder* (ADR-0013): one process per stream, failure = encoder restarted (gap), no aligned bypass or fallback.
- *Injection of a measurement signal* (click, noise) for latency **during the air**: audible. Retained in the addendum of 2026-10-03
  in another form: a sweep given to a new instance **before** the air sound, whose output never reaches the encoders.
- *Web interface exposed with its own password protection*: no option in stereo_tool_cmd, and one more password to manage;
  the proxy reuses the API's accounts and audit.

## Consequences

- Latency of the processed stream: +2000 ms (common delay; 750 ms before the addendum of 2026-10-03), no effect for the Icecast listener; the titles delay of the outputs stays set per output.
- CPU: Stereo Tool runs in the `radio-server` cgroup (≈ 2 cores with a preset loaded), at nice 5 without real time. Watch the log's "audio:
  N overrun(s)" in the first week.
- Two processings for the duration of a switch from ADR-0040: short window to watch (procedure below).
- The "processing" incident appears in the studio app's history; "SECOURS BRUT" turns the technical status amber without cutting the sound.

## Switch from the ADR-0040 chain (test server, once)

Procedure followed once on the test server (removed from `docs/guide/administration/mise-en-antenne.md` on 2026-10-30 with the external chain). In brief: database backup; `radio-server migrate`
(`SignalSource` column with a default value: the old server continues) then package installation; nftables rule; `stereotool sts` and
`stereotool licence`; `stereotool enable RADIO`; test "processed" output on a control mount, listened to; then `systemctl disable --now
stereotool` and, in the Diffusion window, the output switched to `/live` (a few seconds without a source, listeners reconnect);
`stereotool-in` (FLAC `/live-in`) disabled, hidden mount removed from Icecast; finally the host's output (preset) tested and enabled.
Rollback: `systemctl enable --now stereotool` after disabling the `/live` output, then `encoder enable RADIO stereotool-in`.

## Tests

Fake `stereo_tool_cmd` (`tests/Radio.FakeStereoTool`: same command line, fixed delay, gain, blocking, crash, preset refused):
processed / raw alignment to the sample during a bypass fade (processed / raw ratio always between the gain and 1), crash, blocking and
absent binary (raw fallback, incident, relaunch, no 10 ms silent window), new preset without silence, preset refused at startup,
licence passed at each start and never logged, latency measurement on a clipped signal, STS verification. API: roles, bypass persisted
and audited, write-only licence (response, state, audit, `status.json`), presets and history, ticket / cookie / HTTP + WebSocket proxy
(dummy interface served at the root), outputs without a password applied hot (mini Icecast), connection test (success, password,
mount in use, refusal, DNS, timeout), new preset that relaunches the fake binary with the licence. Studio app: view-models of the Stereo Tool and
Diffusion windows, TECHNIQUE chip, Diffusion section of Paramètres, off-screen renderings.

## Addendum of 2026-10-03 — latency calibrated at start, never changed on the air (pilot station)

- **Finding** (test server, 03/10, real `stereo_tool_cmd` 11.05, a dance station's preset, music around 128 BPM): the periodic
  latency checks kept switching from one candidate to another ("latence passee de X a Y trames, realignement
  par le brut"). Values recorded at 48 kHz: 216, 221, 729, 710, 23,159, 23,350, 23,389, 46,195, 159, 45,824, 41,984, 41,258, 18,581
  frames. All are congruent modulo 22,600 to 22,800 frames or so (0.47 s): **one beat at 128 BPM**. The correlation latched onto a peak
  one or several beats away, with a correlation of only 0.6 to 0.79. Each "realignment" went through the raw and came back with
  another index offset: **a beat of music skipped or replayed** on the air. Once, the wrong estimate exceeded the output
  delay (750 ms then): SECOURS BRUT for several minutes. The test server has run since with `--delay 2000 --low-latency 0` (no
  `-l`); on a pipe, `stereo_tool_cmd` takes only 3 to 5% of a core.
- **Cause**: on very regular music, the input / output correlation has nearly equal peaks at each beat; heavy air processing
  (multiband compression, clipping, AGC) flattens what distinguishes the right peak. And the original design **changed the
  latency live** on the strength of this measurement.
- **Decisions**
  - **Calibration at the start of each instance, never on the air** (`LatencyCalibrator`). Before the air sound, the router gives
    the new process a calibration signal: 300 ms of silence, a **logarithmic sweep from 60 Hz to 8 kHz, −14 dBFS peak, 1.8 s**
    (20 ms rise and fall, identical on both channels), 300 ms of silence; 2.4 s, 115,200 frames at 48 kHz. It **replaces** the
    first 2.4 seconds of the air in Stereo Tool's input, which keeps the index tracking intact: the process's input index *i*
    is always the router's frame `StartInputIndex + i`, the air starts at `LiveInputIndex = StartInputIndex + 115,200`.
  - **The calibration output never reaches the encoders**: the router refuses any processed frame whose input is before
    `LiveInputIndex`, whatever the supervisor asks (tested with the processed requested from the first block). The encoders stay on the raw
    aligned at startup, as before, as long as the supervisor does not want the processed.
  - **Searching for the sweep**: the router thread keeps the first 6.4 seconds of output (signal + 4 s, in mono); the supervisor
    examines them outside the audio thread and the router with a **whitened matched filter (GCC-PHAT)**: FFT cross-correlation (2^19 points),
    each frequency from 60 Hz to 8 kHz reduced to its phase alone. Compression, clipping, equalisation and multiband processing
    change the amplitudes, not the position of the peak. First attempt at signal + 1 s of output (latencies up to about 1.3 s), last at
    signal + 4 s; the whole sweep must fit in the examined output, otherwise we wait. **Validation**: the peak must exceed the next peak by at least
    **3 times**, excluding ± 10 ms around it and the known harmonic images of a logarithmic sweep (clipping
    places them *before* the true peak, at T·ln(k)/ln(f1/f0): 255, 404, 509 ms…). A sweep has no periodicity: no competing peak at
    a musical beat. Result: *L* frames, output *j* corresponds to input *j − L*. An output already aligned in index (latency
    only in time) gives *L* ≈ 0; a negative latency is tolerated down to −150 ms. Measured on the fake binary with
    brutal processing (attack ×6, 8:1 compressor, hard clipping, gain wobbling by ± 50%): sample-exact, peak 18 to 300 times
    above the next; silent output or noise: ratio ≈ 1, refused.
  - **An instance's latency never changes.** The measurement on the music (`LatencyEstimator`) stays every 60 s as a
    **diagnostic**: log "verification sur la musique (diagnostic) : X trames contre L calibrees (ecart …) ; latence inchangee",
    counters `LatencyRechecks` / `LatencyMismatches` in the supervisor state. It can only request a **clean recalibration**
    (seamless restart, fade to the raw, as for a new preset), and only if **5 checks in a row** contradict it in the same way (± 2 frames),
    sample-exact, with a confidence of at least 0.9 (envelope and waveform), and with a difference **shorter than 250 ms**: a difference of 250 ms or more is a
    multiple of a plausible beat period (60 to 240 BPM), hence an ambiguity of the music, never a reason. At most one automatic recalibration every 10 min.
  - **Index tracking broken → immediate recalibration**: Stereo Tool's input saturated (`FeedDropped`) or output overflowed
    (`OutputDropped`): 40 ms fade to the raw, new instance, calibration. If nothing has come out yet, or if it recurs less than
    a minute later, it is a failure (relaunch with backoff, incident): never a loop of recalibrations. An unreadable output remains a
    failure (relaunch, hence calibration). After a calibration, the processed takes over only once the delayed output serves indexes
    after the calibration (2.4 s + latency − delay): normal wait, without a margin alert, even with a 5 s delay. **Conservation of samples**: the minimum of frames in flight (given − received) per 10 s window must stay stable;
    a drift of more than 250 ms over two consecutive windows means Stereo Tool adds (silence) or loses frames: incident
    "Stereo Tool rend plus de trames qu'il n'en reçoit (silence ajouté ?) … vérifier que -l (faible latence) n'est pas passé" and
    recalibration.
  - **Sweep not found**: a new attempt with a new process; then incident "Latence de Stereo Tool non calibrée : le signal de
    calibration reste introuvable dans sa sortie (deux essais) … " and measurement on the music accepted only if clear (envelope confidence
    ≥ 0.9) and confirmed by a second measurement (± 2 frames); otherwise, after 15 s, the last **calibrated** latency for this preset **and this
    `-l`** (`stereotool.latency:<STATION>` = "sha256/l0:frames"; the old form "sha256:frames" is ignored); otherwise the raw, with an
    incident after 30 s. A latency measured on the music is never saved as a reference.
  - **Production defaults**: common delay **2000 ms** (bounded to 100 – 5000, as before), **`-l` not passed** (`stereotool.lowLatency` =
    0). `-l` is **suspected** of letting Stereo Tool pad with silence when its input arrives late (behaviour of a real-time
    device): frames are added, the index correspondence slides and a gap is heard. Without `-l`, on a pipe,
    `stereo_tool_cmd` must keep exactly the number of samples; the conservation check verifies this in production. At 3 – 5%
    of a core, `-l` brings nothing under load, and its low latency is useless behind a 2 s delay.
  - **State**: "Traité par Stereo Tool (latence calibrée 52 ms, marge … ms)", OnAir line "| traitement TRAITÉ (latence calibrée
    52 ms)"; "latence non calibrée, mesurée sur la musique" or "latence reprise de la dernière calibration" otherwise. `radio-server
    stereotool status` also shows the low latency ("non (-l non passe, recommande)"). Startup: 2.4 s of signal + the latency + the
    computation, TRAITÉ about 4 to 5 s after Stereo Tool launches (aligned raw in the meantime).
- **Not verified on the real binary** (instruction not to touch the test server): that `stereo_tool_cmd` without `-l` does keep the number of
  samples on a pipe; how the station's preset handles a sweep at −14 dBFS (noise gate, fade at startup, silence detection that would cut the first second: a new attempt then the fallback cover it); the group delay of the preset's
  crossover filters (the peak could shift by a few samples, with no audible effect on a fade); the assumption about `-l`. To be checked at
  deployment: log "latence calibree … (balayage retrouve a N trames, pic X fois au-dessus du suivant)", no "derive" or
  "recalibration" line in the first hours, and the "diagnostic" line of the checks (differences of one beat are expected there).
- **Tests**: exact calibration (± 1 frame) under hard clipping, compression and wobbling gain for delays from 0 to 150,000 frames, and
  through the real pipe of the fake binary; destroyed or absent sweep refused; calibration output never served to the encoders, even
  with the processed requested from the first block; **ten simulated minutes** of a 128 BPM loop with heavy processing: the check
  on the music is wrong by one beat (22,500 frames, r ≈ 0.9: the old supervisor would have realigned), the calibrated latency does not move,
  never any raw, never any restart; sweep not found: a new attempt then measurement on the music with the incident; saturated
  input: recalibration on a new instance; fake processor that pads with silence when its input is late: seen by the conservation
  check, incident, recalibration. Extended fake binary (`FAKE_ST_DRIVE`, `FAKE_ST_CLIP`, `FAKE_ST_COMP_THRESHOLD`,
  `FAKE_ST_COMP_RATIO`, `FAKE_ST_WOBBLE`, `FAKE_ST_MUTE_FRAMES`, `FAKE_ST_PAD_LATE_MS`), shared processing with a simulated-time chain
  (`SimulatedStereoToolChain`: router step by step, fake processor in the same process, simulated clock).

## Addendum of 2026-11-04 — level reduction of the processed signal

A station found its processed stream too loud. Lowering the output in Stereo Tool's web interface does not hold: the setting is lost at the
next restart (see above). The server therefore applies a **reduction** itself to the sound coming out of Stereo Tool, before the
"processed" outputs.

- **Setting**: `stereotool.outputGainDb:<STATION>` in the database, from −24 to 0 dB in half-decibel steps (0 by default). It is entered as a positive
  reduction: "Niveau de sortie" in the Stereo Tool page of the administration (audited `stereotool.level`), or
  `radio-server stereotool reduce RADIO <dB>`. No amplification: Stereo Tool already outputs at its ceiling.
- **Where**: in the router (`SignalRouter.ProcessedGainDb`), on Stereo Tool's signal alone, before the fade with the raw. The raw keeps
  its level: "raw" outputs, bypass, fallback and startup. Calibration and latency verification read the unreduced history.
- **When**: the administration applies it immediately, the command line within 2 s (settings reread). The change goes through a
  linear ramp of 100 ms per gain difference of 1 (about 50 ms for 6 dB), never through a jump.
- **Seen**: Stereo Tool page ("Réduction"), `stereotool status`, OnAir line "traitement TRAITÉ (…), niveau −3.0 dB". The API contract does not
  change: the studio app does not show this setting yet.
- **Tests**: in simulated time, the processed / raw ratio goes from 0.5 to 0.25 in a monotonic ramp of about 50 ms, then equals the raw at
  its level during a bypass; in the administration, bounds, unreadable input, persistence, audit and immediate application to the router.

## Addendum of 2026-11-05 — the level applies to everything that goes out on the "processed" outputs

LUFS measurements on a real stream, with a reduction set to −20 dB: processed ≈ −29 LUFS, **raw during calibration ≈ −14.6 LUFS** (peak −1.2 dBFS), i.e. about
15 dB louder for 5 s at each restart. A click on bypass or a Stereo Tool failure gave the same jump. The "raw keeps its level" of the previous addendum is
abandoned for the "processed" outputs.

- **Where**: still in the router (`SignalRouter.ProcessedGainDb`), but after the processed / raw fade, on the buffer of the "processed" outputs alone. Processed and raw stay aligned and at the
  same gain during the fade. Startup, calibration, automatic fallback, bypass: the raw goes out at the set level. No allocation per block: this buffer already existed.
- **"Raw" outputs**: unchanged, they receive the bus intact (`EncoderSignalSource.Dry`). Calibration and latency verification still read the unreduced history.
- **When**: acquired immediately as long as nothing has gone out, no ramp from 1 at startup. The setting is read before the router's first block (startup order: ADR-0051, addendum
  of 2026-11-05). Afterwards, same ramp as before (100 ms per gain difference of 1), including on the raw during a bypass.
- **Processing disabled**: the setting applies too. Switching Stereo Tool off does not bring the sound back up all at once, the state says so ("réduit de 20 dB") and the card stays on the page. Putting it back to
  0 gives the bus as is.
- **Intended consequence**: the reduced raw is lower than the reduced processed (≈ −34.6 LUFS against −29 LUFS in the measurement above): never louder, even if a little more discreet during those
  few seconds.
- **Verified**: same conditions as the ADR-0051 addendum, fake Stereo Tool with gain 1.9, 20 dB reduction, momentary loudness after the server returns: raw **−22.9 LUFS** before the
  fix, **−43.0 LUFS** after, processed −37.3 LUFS in both cases. Simulated-time tests (`StereoToolOutputLevelTests`): −20 dB from the first frame, "raw" outputs identical
  to the bus to the sample, aligned and monotonic fade, failure at the set level, ramp in bypass, no allocation per block. **Not played**: the real Stereo Tool.

## Addendum of 2026-10-20 — settings moved to the server's web administration (studio app 0.3.4)

Request from management: "I no longer want to see the Stereo Tool site on the client". The **Stereo Tool** windows (WebView2, ticket,
pinned certificate in the embedded browser) and **Diffusion** leave the studio app, with the Paramètres › Diffusion section and the
`Microsoft.Web.WebView2` package. Bypass, preset, licence, Stereo Tool interface and outputs are set in the **web administration served by the
server** (`{API}/admin/`). The studio app only adds an entry "**Administration du serveur…**" (top bar and Paramètres ›
Administration, administrator only, greyed out with its reason otherwise) that opens this address in the **default browser**; a pinned
self-signed certificate (ADR-0039) is announced there in one sentence (the browser warns once). The status band keeps the state read-only
(TRAITEMENT : BYPASS / SECOURS BRUT / DÉMARRAGE, outputs BLOQUÉ, LOGGER COUPÉ). The API routes (`S/stereotool`,
`S/outputs`, proxy ticket) do not change; the typed clients `ApiStereoToolStore` and `ApiBroadcastOutputStore` stay in
`Radio.Client.Core` for the API integration tests.
