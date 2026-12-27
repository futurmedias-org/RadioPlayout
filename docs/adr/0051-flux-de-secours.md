# ADR-0051 — Fallback stream: Icecast fallback, a process that never writes, relay of external outputs

**English** · [Français](0051-flux-de-secours.fr.md)

**Date**: 2026-11-05 · **Status**: Accepted · **Complements** ADR-0008 (resumption at the current time), ADR-0013 (encoders), ADR-0041 (Stereo Tool),
ADR-0043 (Helm chart), ADR-0049 (several stations). **Contract**: unchanged (1.19).

## Context

- The on-air server is a single instance (`Recreate`, on-air lock, ADR-0008). A `helm upgrade` cuts 11 to 13 s, then 5 s of raw sound, the time for Stereo Tool
  to calibrate. A crash also cuts for as long as the restart takes.
- Resumption at the position of the title already exists (ADR-0008 addendum of 2026-10-03): it avoids skipping the title, not the cut.
- The public stream may go to an external Icecast, with **a single source connection**: a fallback on the local Icecast does not protect it.
- Every tag change also recreated Icecast and MariaDB: `app.kubernetes.io/version` was in their pod templates, and so was `helm.sh/chart`, whose version follows that of the server.

## Decision

```
radio-server ─(MP3)─► local Icecast /<station>
                          │ fallback-mount /<station>-secours + fallback-override
radio-server secours ─(MP3, silence then music)─► /<station>-secours
local Icecast /<station> ─► ffmpeg relay -c copy ─► external Icecast
```

### Icecast and MariaDB no longer follow the tag
Pod templates without `app.kubernetes.io/version` **nor `helm.sh/chart`** (helper `radio-server.stablePodLabels`): with the removal of the version alone, the first chart version change
would still have restarted Icecast. The labels of the objects and the selectors do not move. The removal itself recreates these two pods **once**.

### Icecast fallback
`secours.enabled` and the list of stations (`secours.stations`, otherwise `stations.codes` in `all` mode, `station.code` in `single` mode): each mount point receives in `icecast.xml`
`<fallback-mount>/<station>-secours</fallback-mount>` and `<fallback-override>1</fallback-override>`; the fallback mount is `<hidden>1</hidden>`. Icecast has no pattern fallback: a
station created hot is covered only after being added to the list. `<sources>` counts two sources per station + 1 (otherwise Icecast refuses the second source). With `icecast.existingSecret`,
these blocks are added by hand (`docs/kubernetes.md`).

### Command `radio-server secours`
A separate process, stations from `--stations`, `RADIO_SECOURS_STATIONS`, otherwise those of `run` (`RADIO_STATIONS`, `RADIO_STATION`).

- **It never writes to the database.** All its contexts go through `RadioDbReadOnly`: `ReadOnlyCommandGuard` refuses any command that is not a read (MariaDB as well as SQLite, `SaveChanges`,
  `ExecuteUpdate`, `ExecuteDelete`, raw SQL, `SELECT … FOR UPDATE`) before it reaches the database, `ReadOnlySaveGuard` refuses `SaveChanges`. It uses neither `AirLockService`, nor `PlaylistStore`,
  nor `DurableWriter`, nor `LogLoader`: no on-air lock, no as-run, no incident, no sync version, no scan. It does not migrate (no init container).
- **Permanent encoder** to `/<station>-secours`: the `StreamEncoder` of the outputs (watchdogs, reconnection), on a switchable source (`SwitchablePcmSource`). With nothing plugged in, `PcmPump` gives
  silence at real pace: FFmpeg and the connection see only a continuous stream. Codec, bit rate, ffmpeg arguments, credentials and stream name are those of the local output. Local output = active output
  to the house Icecast (`RADIO_ICECAST_HOST`, port), preferably on `/<code in lower case>`. Sample rate: that of the engine (`--rate`, 48 kHz by default), like the server, which does not use
  the profile's rate to encode either.
- **Snapshot**: unfinished playlist, lock, outputs every second; stations every 3 s; template of titles and log hours not yet loaded (state 0, 3 h ahead) every 30 s. In
  memory: if the database disappears, it continues with what it has, and a short read (400 ms) is tried when the source is lost to get the position noted by a clean stop. Reads and decisions are in
  two loops: a frozen database does not delay detection.
- **Detection**: `/status-json.xsl` every 500 ms, one loop per Icecast whatever the number of stations. **A source exists only if its mount has `stream_start`**: one second after the loss, Icecast 2.4
  republishes the mount without a source, served by its fallback (`{"listeners":0,"listenurl":"…/radio"}`, `source_recheck_mounts`, seen on a real Icecast 2.4.4). Sticking to the presence of the mount would have made it
  look as if the source had come back. A mute Icecast is not a loss.
- **On loss**: a full engine for the time of the cut (`AudioEngine` with software clock, `AutomationEngine`) on an in-memory playlist copied from the snapshot, and `ResumeAfterRestart`, the server's
  resumption: same computation (cue-in + now − anchor), same refusals (end less than 3 s away — 1 s since the addendum of 2026-11-08 —, fixed time passed, file missing), same markers, gain, segues, voice-overs, fixed times. No subscriber writes. No
  command executor (a weekly grid action does not start from the fallback), no filler, no hook rendering.
- **On return**: `fallback-override` brings the listeners back as soon as the source connects; the server therefore connects only with sound to send (addendum of 2026-11-05), and the listeners stay on the fallback until then. The engine continues for 3 s (a source that drops again finds the current title), 1 s fade, silence.
- **Title**: follows the database on standby (the listener who moves to the fallback already has the right title), the engine during the cut; same rule as the encoders (`NowPlayingFormatter.Display`), never an export or a webhook.
- **Studio on the air** (client lease in progress): no resumption, the server's stream was already silence; the lease goes through the server, it expires quickly if it is dead, the fallback then takes over.
- **Probe**: `/healthz/live` (the loop runs; a missing database never restarts the pod) and `/healthz/ready` (the database answered once: a new pod without a snapshot does not replace the old one).

### Server shutdown
`StationHost.DisposeAsync` closes the outputs right after the engine stops, before the logger and Stereo Tool, and together (`StationEncoderRunner.CloseOutputsAsync`): as long as a source stays connected on a mute bus, Icecast
keeps the listeners on it, in silence, instead of moving them to the fallback.

### Relay
- Column `EncoderProfiles.RelayFromMount` (migration `RelayFromMount`; SQLite: column added by `migrate`). Outside the contract: `EncoderProfileRow.Apply` does not touch it, a modification of the output from the studio app
  keeps the relay. Administration (output sheet, field "Relayée depuis le montage local", i.e. "Relayed from the local mount"), command line (`encoder relay <station> <name> <mount|off>`).
- The server no longer launches this output (`GetServerEncodersAsync`). The fallback launches `ffmpeg -i http://<icecast>/<mount> -c copy … pipe:1`, and the bytes go out through the **same source connections** as the encoders
  (`IStreamSink`). **Accepted departure from "ffmpeg to the target"**: no `icecast://` in ffmpeg, because not all builds have libshout (the development workstation's has it, nothing guarantees it), because a password
  has no business on a command line, and because SHOUTcast works this way all by itself. A ffmpeg that stops is relaunched without closing the connection to the target; it opens only at the first bytes (a mute source does not take the mount).
- **Clear refusal if the format differs** (`RelayRules`): codec, bit rate, sample rate, channels, processed or raw signal, ffmpeg or processor arguments, MP3 and AAC only (an Ogg stream cannot be copied from one source to another). At
  the saving of the relay, at any saving of a relayed output or of its source, and by the fallback before launching the relay.
- **Titles**: the fallback knows them from the database. Reading those of Icecast was not suitable: without `charset`, Icecast 2.4 takes the title for Latin-1 ("BeyoncÃ©" in `status-json.xsl`) and a hidden mount does not appear there.
- The relay is a listener of the local mount: `ListenerPoller` removes it from the listener count.

### Chart
Deployment `<release>-secours`, **disabled by default**: its own `secours.image.tag`, **never taken from `image.tag`** (rendering fails if empty), stable labels, plain variables (no ConfigMap of the server). Rendering identical
whatever `image.tag`. `RollingUpdate`. "restricted" profile, library and data read-only, no Stereo Tool, no administrator secret. NetworkPolicy: no ingress, egress to the database and Icecast when
`networkPolicy.egress` is restricted; the database's NetworkPolicy opens to it. Mandatory affinity with the server's node (`secours.sameNodeAsServer`, RWO volume). The stream ingress in `all` mode excludes `-secours` from its expression.

### Sound
No Stereo Tool: the sound is less processed during a cut. `secours.gainDb` sets the level, −1 dBFS limiter included. The change is heard at the switch, in both directions.

## What the fallback does not cover
- **The node**: server and fallback are on the same one (RWO volume), Icecast too most of the time. **The local Icecast**: if it goes down, its listeners go down; the relays resume when it comes back.
- **Automation**: no filler (a gap stays a silence), no events, bindings or Command lines, no upcoming hooks, no air safety. ASSIST, LIVE and a server pause restart in AUTO.
- **Traces**: no as-run, no counters, no air-check recordings, no incident, no webhook during the cut. A row resumed by the server counts without the gap (rule of 2026-10-03); a row played entirely by the fallback does not exist in the report.
  The switch to fallback can be read only in the log of the fallback pod.
- **The return on another row**: if the title ends during the cut, the fallback chains on, and the server, when back, restarts the next row from its start (rule of the resumption): this part is heard again. On the same title, no skip.
  **Fixed** by the addendum of 2026-11-08: the server resumes the continuation where the fallback took it.
- **The studio app**: a relayed output has no state on the server side (contract unchanged), the studio app shows it without state.
- **The start**: silence of 0.3 to 0.9 s, the time to see the loss and to start decoding (measurements below).
- **Codecs**: no fallback for a local Opus or FLAC output. **`--rate`**: a server at another sample rate requires the same `--rate` here (`secours.extraArgs`).
- **Docker Compose**: not planned.

## Ruled out
- **Two servers in parallel, a master and a second one ready**: the on-air lock, the air-check recordings and the as-run assume a single instance; the fallback stays a read-only consumer, with nothing to arbitrate.
- **Decoding permanently to reduce the silence** to the detection alone: a few % of a core per station continuously to gain 0.2 s.
- **Polling shorter than 500 ms**: as many calls in Icecast's access log for under 250 ms on average.

## Verifications
Unit tests (`tests/Radio.Server.Tests/Secours`); `RADIO_TEST_ICECAST=host:port` and `RADIO_TEST_ICECAST_PASSWORD` enable a test with a real Icecast.

Played for real on 2026-11-05 on a Windows workstation: real `radio-server run` and real `radio-server secours`, real Icecast 2.4.4 (container), the xml rendered by the chart for the last pass and the same blocks written by hand before, MariaDB 10.11 and SQLite, a `curl` listener on `/radio`, one on the relayed
mount, files at a sliding frequency to read the position in the sound:

| Scenario | Database | Silence heard | Position after the cut | Relayed listener |
|---|---|---|---|---|
| Server killed (`Stop-Process -Force`) | SQLite | 0.56 to 0.60 s | the clock time, ±0.6 s | same silence, connection kept |
| Server killed | MariaDB | 0.34 to 0.64 s | same | same silence, connection kept |
| Clean stop (`--minutes`) | SQLite | 0.72 s | same | — |
| Database stopped, then server killed | MariaDB | 0.88 s (the 400 ms read included) | same | same silence, connection kept |

When the server comes back: no silence, no skip on the same title (without Stereo Tool: see the addendum of 2026-11-05). Icecast restarted: listeners lost (expected), everybody reconnects. Relay placed on an output that is broadcasting, from the command line: 4 s between the departure of the
server's source and the arrival of the relay with the lag of the time, 3 s at most now; the listeners of this output are disconnected (one source connection, no fallback on their side).

**Not exercised**: Kubernetes (`helm template` and `helm lint` only, no deployment), `libretime/icecast` (the same 2.4.4 version, another image), Stereo Tool, the stream ingress with the modified expression on a real controller, a real external Icecast, a real SHOUTcast for the relay (the tests' mini-server for Icecast only), a read-only NFS or SMB.

## Addendum of 2026-11-05 — return without silence

Real test on a station with a real Stereo Tool, server stopped then restarted, listener recorded on the local mount: 1.99 s at −91 dB just after the return. The test above, without Stereo Tool, could not see it, and the option "hold the server's connection until its first sound", ruled out on that measurement, is taken up here.

**Cause.** The router serves the sound with a common delay (2 s, ADR-0041). `StationEncoderRunner.StartAsync` launched the router and the encoders, then `StereoToolService.StartAsync` set this delay: the sound already served went 2 s back, over an empty history, hence zeros. The source had been connected from the start: `fallback-override` brought the listeners back from music that was playing to these 2 s of silence.

**Decision: an output takes its mount point when it has sound to send.**
- **Router** (`SignalRouter`): no tap receives anything as long as the delay has not elapsed and the bus stays under −60 dBFS (`FirstSoundLevel`). The bus's silence counts too: an engine that is starting its decoding or waiting for the lease has no sound to give. The first frame served is sound.
- **Encoder** (`StreamEncoder`): `Start` never blocks. On a tap without sound, FFmpeg, the pump and the connection wait in the background, state "connexion" ("connecting"), without an incident. The connection then waits for the first bytes of FFmpeg, 2 s at most (`FirstBytesTimeout`): without this, the listeners moved to a source that was not sending anything yet.
- **Order**: `StationHost` launches `StereoToolService` before `StationEncoderRunner`, and `StereoToolEngine.Configure` sets the delay right away. Delay and level are therefore in place before the router's first block. The engine runs since `service.StartAsync`: none of this holds it back.
- **Bound**: delay + 12 s (`FirstSoundGraceMs`), counted from the start of the encoder. It does not depend on Stereo Tool: absent, down or late, raw sound is there at the end of the delay. Past the bound (mute station, client lease), the taps open for good and the stream goes out in silence, as before. 12 s cover the wait for the lease (10 s): `instanceId: pod` no longer leaves silence on return, the listeners stay on the fallback in the meantime.
- **All outputs, with or without fallback**: without a fallback, the mount stays without a source during these seconds instead of serving silence. An output added or modified once the taps are open does not wait. An encoder stopped during the wait has started nothing: it stops right away.

**What does not change**: the server comes back with its 2 s delay, not the fallback. Deduced from the code, not measured: the switch makes about 2 s of the title heard again.

**Measurements.** Real Icecast 2.4.4 (container), real `radio-server run` and `radio-server secours`, SQLite, fake Stereo Tool (real process, calibration included), server killed (`Stop-Process -Force`) then restarted, `curl` listener decoded afterwards (silences of 20 ms and more under −50 dB):

| Scenario | Silence on return | Return source after the restart |
|---|---|---|
| Before the fix, fake Stereo Tool | **1.96 s** | 1.7 s |
| After, fake Stereo Tool | **none** | 3.7 s |
| After, binary absent (raw) | none | 4.0 s |
| After, without integrated processing | none | 1.7 s |
| After, other identity and a 1 s cut (lease still 9 s) | none | 11.7 s |

Tests: `tests/Radio.Tests/Encoders/OutputFirstSoundTests.cs` (router in simulated time, real FFmpeg and decoded stream, bound, stop during the wait) and `tests/Radio.Server.Tests/Hosting/OutputStartOrderTests.cs` (start order of a real station).

**Not exercised**: the real Stereo Tool, Kubernetes, a clean stop by SIGTERM, a real external Icecast.

## Addendum of 2026-11-05 — a fallback without a source says so

**Real incident.** The local output of a station was deactivated from the administration. The `/<code>` mount disappeared; the fallback process stayed two hours in `Waiting`, without an encoder, with a single information line per minute. The protection had disappeared and nothing told anybody.

**The server knows which stations are covered by the chart.** `secours.enabled` adds `RADIO_SECOURS_STATIONS` to the server's ConfigMap, the list that the fallback pod already receives in clear. The server never talks to the fallback (`secours.image.tag` aside, it may be older): it crosses this list with the outputs in the database (`SecoursWatch`, `SecoursReadiness.Evaluate`). Without `secours.enabled`, identical rendering and no extra query. Enabling the fallback now restarts the server once (its ConfigMap changes); the fallback pod and Icecast do not move for all that: checked by `helm template` before and after on all the sets of `ci/`.

**Can it take over?** It needs an active output to `/<code in lower case>`, on the local Icecast (`RADIO_ICECAST_HOST`, if the server knows it), encoded by the server (not a relay), in MP3 or AAC. This is stricter than the process (`SelectPrimary` falls back to another local output): the chart gives a fallback only to `/<code>`, another local output would not protect its listeners. A deactivated station asks for nothing: stopped, its fallback too.

**Where to read it.**
- **Broadcast and output sheet**: the one that feeds the fallback is marked ("ALIMENTE LE SECOURS", i.e. "FEEDS THE FALLBACK"). Deactivating it, deleting it or saving it otherwise (mount, codec, relay, box unticked) when it is the only one asks for a second gesture, a box that says the consequence. The server also refuses a form that lacks this gesture. An output relayed from this mount falls with it: the box names it. An action from the studio app (`PUT`, `DELETE S/outputs`, contract unchanged) or the command line has no second gesture: the alert and the dashboard follow.
- **Dashboard**: the station asks for attention, its sheet says "Secours inactif" ("Fallback inactive") and why, the health shows PRÊT ("ready") or INACTIF ("inactive"). The top sentence and the key of the station follow. The check stays outside `HealthReportDto`: it is a database read, and `/healthz` must never depend on it.
- **Alert** (ADR-0053): event `secours`, severity Warning, confirmation of 30 s.
- **Metric** (ADR-0052): `radio_station_secours_ready{station}`, per covered station.
- **Process log**: after one minute in `Waiting`, a `Warning` line that says the cause, once per episode, then an information line when the source comes back. The process still never writes to the database; a stopped server being unable to say anything any more, it is the only one that speaks at that moment.

**Not covered.** The server does not know whether the fallback process is running: pod stopped or failing, the metric stays at 1 (see `kube_deployment_status_replicas_available`). An `icecast.existingSecret` without the fallback block is not detected either. An automatic "web" output that is deleted comes back at the station's next start (ADR-0049): to do without it, deactivate it.

## Addendum of 2026-11-08 — on return, the server resumes the continuation where the fallback took it

**Real incident** (production, deployment of 08/11 at 21:30, logs of both pods). Clean stop at 21:30:47 in the last two seconds of "Your Loving" (3:18 broadcast). The fallback takes over: "not resumed (end too close, 0:01 left)", it immediately launches the sweeper (21:30:47.9), then the next title (21:30:50.6). The server comes back at 21:30:52: "not resumed (finished during the stop)", "Air resumption on "Sweeper court J" at +00:00", the next title restarts from its start at 21:30:54.8. Its source connects at 21:30:54.2 with the router's 2 s delay: the listeners heard the sweeper and the start of the title again, about 6 s according to the logs (the lag measured by ear, ~27 s, does not appear in the logs: downstream buffers, not explained here). A longer stop would have made everything the fallback had played heard again.

**Cause.** `AutomationEngine.Resume` projected the continuation from now: the interrupted row finished, nothing more is on the air and `Backtiming.Compute(list, now, …)` starts the first pending item now, at its start. This is the rule of the ADR-0008 addendum of 2026-10-03 ("the continuation starts at its start"), right when nobody hears anything during the stop, wrong since the fallback continues the playlist. On the fallback side, the same rule (3 s, `RestartResumeMinimum`) also made it move to the next one **before** the end of the title: an advance that the server, when back, could not know. The same title did not have this defect (position = cue-in + now − anchor, the clock), nor did a fixed time that fell during the stop (the continuation is projected from it).

**Decision: a single timeline, deduced from what the database contained at the stop, on both sides.** The server does not talk to the fallback and the fallback writes nothing: what it broadcast is **computed**, it follows the snapshot's playlist with the same engine. The timeline: the row on the air up to its segue (anchor + airtime), then the continuation chained according to `AirTime`, fixed times included.
- **Server** (`ResumeAfterRestart(…, scheduleContinued: true)`): if the interrupted row is not resumed, the continuation is projected **from its segue**, not from now. What went by there before now is noted "passé pendant l'arrêt (flux de secours)" ("went by during the stop (fallback stream)"), with no start nor as-run; the current row resumes at its position, with the short resumption fade (300 ms). A row with less than 3 s left also goes by (same rule as the interrupted row): the next one starts that much early, never late. Before a fixed time that fell during the stop, what **started** before it (cut by it if needed) is past and not "skipped" by it: a hand insertion played by the fallback is not replayed after the top (the leftovers rule kept it for after); what was starting after it follows the leftovers rule, as on the fallback at the top. As on the fallback, upcoming hooks (it has no rendering) and a missing file take no time in the projection ("not broadcast"). A Command row is never the resumed row: its time, or its turn (the start of the row that follows it), went by during the stop → past, not executed (the fallback executes nothing, no late replay); upcoming → pending, at its time if it has one (not at the start of the resumed row), otherwise at the start of the row that follows it.
- **When**: at the start of the station (`StationHost` → `SecoursWatch.HeldTheAirAsync` → `StationPlayoutOptions.SecoursCovers`), the station is in `RADIO_SECOURS_STATIONS`, has the local output that feeds the fallback (rule of `SecoursReadiness`), **and the fallback is running**: a source holds `/<code>-secours` on the local Icecast (its permanent encoder, silence on standby). The mount is hidden, absent from `status-json.xsl`: a listener request (`SecoursProbe`, 200 = a source, 1.5 s at most, the stream is not read). And no studio held the lock at the stop (the fallback is then silent); a lock still in the name of another server counts as the server's air: this is the case of `instanceId: pod` after an abrupt stop. In case of doubt (database unreadable, Icecast mute or off, no source on the fallback mount: pod stopped or failing, reactivated station that it has not yet picked up), the earlier rule remains: nobody heard anything, the continuation starts at its start.
- **Fallback**: same projection (`scheduleContinued: true`), and it no longer takes an advance on the end of the row: under **1 s** only (`SecoursOptions.RestartResumeMinimum`, 3 s before) it moves to the next one; between 1 and 3 s, it plays the end of the title and the continuation starts at its segue, where the returning server will look for it. The server keeps 3 s: without a fallback, relaunching an end of title after a silence brings nothing.
- **What is still heard again**: the router's common delay (2 s, ADR-0041). The listeners move to the server at its first sound, which is 2 s behind its engine: ~2 s, like on the same title (addendum of 2026-11-05). Facing a fallback from before this addendum, there is also the advance it took when less than 3 s were left in the title (1.4 s on 08/11, 3 s at most).

**Traces.** The fallback still writes nothing. A row that went by during the stop has no as-run: the server does not know it was broadcast (fallback pod stopped, local output down, database frozen), and declaring royalties on a supposition would be worse than a known omission. It can be read in its note (purged with the playlist) and, durably, in **one incident per row**, written to the database by the server, with its type and its planned time: "Passé pendant l'arrêt (flux de secours) : publicité « Annonceur – Spot 30 s », prévu à 21:30:49" ("Went by during the stop (fallback stream): ad "Advertiser – Spot 30 s", planned at 21:30:49"; an ad that went out on the fallback has no as-run, hence no proof of airing: the operator finds it there); the resumption incident summarises: "Reprise d'antenne sur « au commencement » à +00:02 (passé pendant l'arrêt : « Sweeper court J »)" ("Air resumption on "au commencement" at +00:02 (went by during the stop: "Sweeper court J")"). The row joined midway has **one** as-run row, the part broadcast by the server, note "repris à 0:02 après redémarrage (début pendant l'arrêt)" ("resumed at 0:02 after restart (start during the stop)") (same rule as the gap of a resumed row); the interrupted row keeps its own ("interrompu (redémarrage) : fini pendant l'arrêt", i.e. "interrupted (restart): finished during the stop"). A second restart during a joined row does not count its start played by the fallback either: the as-run duration of a resumed or interrupted row starts from the real start of this server, not from the anchor. No title counts twice for the reports nor for rotation (`PlayCount`, `LastPlayedAt` follow the as-run); not before either, but the replayed title went on the air twice. What the fallback played entirely does not count (unchanged).

**Ruled out.**
- **Asking the fallback what it is playing** (API, row in the database, Icecast metadata): it has no network input and never writes, its image may be older; Icecast publishes neither the hidden mount nor a position. The database is enough to compute it.
- **A fallback that holds something else during a short stop** (loop, imaging): a bed instead of music, and beyond a few seconds the playlist must be resumed anyway; it is the resumption that must follow.
- **Handing back at a safe boundary** (end of the fallback's title): `fallback-override` brings the listeners back as soon as the source connects; holding the server's connection until then assumes knowing what the fallback is playing.
- **Estimating the instant of the takeover** (stop + detection) to reproduce the advance of an old fallback: depends on its settings, ±0.3 s at best, wrong for an abrupt stop. Removing this advance from it is simpler and exact.
- **Projecting from the segue also without a fallback**: we would lose the start of a title that nobody heard.
- **Writing the as-run of the rows that went by**: see Traces.

**Compatibility and going live.** Contract unchanged (1.26), no migration, chart unchanged (`RADIO_SECOURS_STATIONS` is already in the server's ConfigMap when `secours.enabled`). The fix touches **the server and the fallback** (shared engine, `SecoursPlayout`).

| Server | Fallback | Title finished during the stop, when the server comes back |
|---|---|---|
| before | before | the continuation restarts from its start: heard again (the incident) |
| fixed | before (`f0e3f83`) | the server joins the continuation; + the advance of the old fallback if the title had less than 3 s at the loss |
| before | fixed | the continuation restarts from its start (the incident); the fallback plays the end of the title instead of moving to the next one |
| fixed | fixed | the server joins the continuation; ~2 s heard again (router delay) |

Order: `image.tag` first (the bulk of the fix, without risk facing the old fallback), then `secours.image.tag` alone, at a quiet moment (its restart briefly cuts the relays). Never both in the same `helm upgrade`. The reverse order breaks nothing either.

**Limits.** A file that is **present but unreadable**: the fallback skips it at opening, in an instant, the projection gives it its duration; the server comes back late by as much (up to the duration of the row), or onto it (opening fails, the next one at its start). Unpredictable without opening it. A gap before a fixed time stays a silence on the fallback (no filler), with no effect on the projection. A stop longer than the hours loaded in the playlist: the server resumes on what it has, as before (the fallback may have added log hours). A row finished at the stop without the next one having started (missed segue) is not an interrupted row: the continuation restarts from now. The fallback mount held **at restart** does not prove that it was held **during** the stop (pod restarted in the meantime, node down with the server then back): rare, and then the start of the current row is lost, like the gap of the same title. A row resumed twice (two restarts) counts in the as-run the first stop, which nothing keeps (unchanged, same title included). With `instanceId: pod` after an abrupt stop, the server waits for the old pod's lease to end (10 s, the listeners stay on the fallback) and the interrupted row has no server as-run (hot standby rule, unchanged).

**Tests.** `tests/Radio.Tests/Automation/RestartResumeTests.cs`: title finished during the stop with a fallback (the continuation joined, sweeper "passed", as-run of the joined row), without a fallback (unchanged: the continuation at its start), long stop (three rows passed), end under 3 s passed, usual case (same title, unchanged), fixed time during the stop with and without a fallback, hand insertion played before a fixed time, **old fallback** (earlier engine, 3 s, without continued continuation) facing the fixed server: never the sweeper, at most the advance taken. `tests/Radio.Server.Tests/Secours/SecoursPlayoutTests.cs`: the incident replayed, real `SecoursPlayout` then real `StationPlayoutService` on the same database (same row, same position to within 0.75 s); end of 1 to 3 s played by the fallback then the continuation at its segue; under 1 s, the continuation. `tests/Radio.Server.Tests/RestartResumeServerTests.cs`: service, deferred log, SQLite (note, incident, as-run of the joined row, no as-run for the sweeper), hot standby of a studio (no continued continuation). `SecoursCoverageTests`: covered and fed, off the list, output deactivated. Before the fix, the tests of the joined continuation and the replayed incident failed on "Sweeper court J" instead of the next title.

**Review of 2026-11-08.** An independent review, with a real fallback engine in real time facing the server, saw no difference on the usual cases (short rows in series, soft time, top during the stop), and found what is fixed above: a command could become the resumed row (fixed-time command executed right away then next title resumed at its start; command after a passed end loaded like a file, "Fichier illisible" ("Unreadable file"), never executed); upcoming hooks and missing files counted at their duration beyond the preloaded rows (3.84 s of delay measured for a 4 s row); hand insertion gone before a top and replayed after it; activation on configuration alone (fallback pod stopped, database unreadable "held as covered"); `instanceId: pod`; ad without a durable trace; second restart. Tests added (`RestartResumeTests`, `RestartResumeServerTests`, `SecoursCoverageTests` with a fake Icecast), each failing before its fix. The present but unreadable file remains a limit.

**Not exercised**: Kubernetes, real Icecast, real Stereo Tool, listening to the relayed output. To be observed at the next deployment that falls at the end of a title.

## Addendum of 2026-11-17 — free hour

The fallback follows the free hour rule (ADR-0011 addendum of 2026-11-17, decision 2): it reads the recent or upcoming free hours along with the log
hours (`SecoursPlan.FreeHours`, one more query every 30 s), and its playlist (`SecoursPlaylist`) sets the hour that follows an overrunning free hour on
the projected end of it, like the server's loader, at the take of the air then for each hour added during the cut. Nothing cuts a free
hour at the top; an hour already set by the server stays as it is. Still nothing written to the database, no action executed. Without a free hour, the fallback's
playlist is exactly what it was before. Deployment: server first, then the fallback image (`secours.image.tag`); an older fallback keeps
the old rule (the next hour not yet loaded starts at its top).
