# ADR-0015 — On-air safety, on-air logger, health and reporting

**English** · [Français](0015-securite-antenne-logger-reporting.fr.md)

**Status**: accepted (2026-09-21). **Update of 2026-10-30** (ADR-0043): the `deploy/radio-server.service` unit and the `.deb` package are removed
from the repository. In a container, the `/healthz/live` liveness probe (ADR-0042) applies the same rule as the old systemd watchdog: it only fails if
the health is down (frozen audio clock), and Kubernetes then restarts the pod. The decisions on the logger, health and reporting remain valid.

**Decisions**:
- **Silence detection outside the audio thread**: a bus-tap consumer (`SilenceDetector`) measures the peak per block, declares silence after 10 s below
  −50 dBFS (adjustable) and the return after 1 s of signal; an output that has rendered no blocks for one second is also a silence. Nothing is added to
  the RT path.
- **Bounded, explicit escalation** (`AirSafetyMonitor`) when the server holds the air in AUTO: 1) `Silence` trigger of the actions engine (the operator
  decides first), 2) after a 5 s grace: next item, or resume if nothing is playing, 3) empty playlist: fallback fill (category
  `--emergency-category`, otherwise the least recently aired tracks), 4) a new step every 15 s as long as the silence lasts. Each step is an incident;
  the return of sound logs the duration of the gap. In ASSIST / LIVE or when a studio holds the air: incident only, never an action (the human is in
  control).
- **On-air logger** (`AudioLogger`) on the same tap as the encoders: one 64 kb/s MP3 per local hour (`<racine>/<station>/<aaaa-MM-jj>/<HH>.mp3`,
  ~28 MB/h), rotation at the hour boundary without loss (the tap buffers while FFmpeg restarts), 62 days of retention (the legal obligation in France
  is two months: a minimum of one month of storage, so we keep a wide margin), suspension with an incident if the disk space falls below 2 GB.
- **Health and watchdog** (`HealthMonitor`, `SystemdNotifier`): named checks (audio advancing, database degraded, silence, encoders, logger); the
  systemd watchdog is only fed if no check is down. `deploy/radio-server.service` unit (`Type=notify`, `WatchdogSec=60`, `Restart=always`, GC bounded
  to 2 heaps, gen0 32 MB): a server whose audio no longer renders blocks is restarted by systemd and resumes at the current time (persistent
  playlist, resumption already in place since milestone 3). sd_notify is implemented with Unix datagrams with no native dependency; no-op on Windows
  or outside systemd.
- **Reporting** (`ReportService`): as-run crossed with the library (author, composer, publisher, label, ISRC: `Author` / `Composer` fields added,
  migration `Reporting`, never overwritten by a scan), generic CSV and XML exports, and SACEM / SABAM / SUISA royalty reports as semicolon-separated
  UTF-8 BOM CSV with fixed columns (documented in `docs/reporting.md`); summary with a count of tracks lacking rights data.
- **Endurance**: scripts `tools/endurance.ps1` / `.sh` (N hours, mini Icecast, memory per minute, report) ready; run at milestone 13 as agreed.

**Alternatives rejected**: a silence detector in the DSP chain (an RT constraint that is useless for a 100 ms measurement); automatic action in ASSIST
/ LIVE (the presenter may want a silence); unlimited or immediate escalation (the configured actions must have time to act); logger in WAV (700
MB/h); hard-coded "official" templates of the rights societies (they change and differ by portal: pure, tested rendering, easy to adjust).

**Addendum of 2026-09-24 — downloadable air checks and adjustable retention**: the on-air logger becomes the source of the **air-check recordings**
requested by management ("record every hour on the server, be able to download them from the client, 30-day retention adjustable from the client").
- **Retention**: 30 days by default (the legal minimum in France; the 62 days of the initial decision stay reachable, up to 365), carried by a
  persistent server setting (`ServerSettings`, key `logger.retentionDays:<STATION>`) read at startup. `--logger-days` initialises the key at first
  launch and, if passed, takes precedence for that launch without overwriting it. `AudioLogger.RetentionDays` can be changed live (thread-safe) and is
  read by each purge: a change applies at the **next rotation** (round hour), never mid-hour, to leave time to correct an entry that is too short
  before it deletes files.
- **Quality** (same day, management feedback: the air check downloaded at 64 kb/s is "poor"): 128 kb/s by default, persistent server setting
  `logger.bitrateKbps:<STATION>` among 64 / 96 / 128 / 160 / 192 / 256 / 320 (no free value), `--logger-bitrate` with the same rules as
  `--logger-days`; `AudioLogger.BitrateKbps` can be changed live and is read at each rotation for the new file's encoder: the current hour keeps its
  bitrate throughout, nothing is re-encoded, the client sets both values in a single send and shows the estimated size.
- **Catalogue** (`AircheckCatalog`) separate from the logger: it reads the tree without writing anything, marks the current hour (the file still being
  written, never downloadable: 409), declares incomplete a finished hour under 1 MB (~2 min: server restarted mid-hour), and measures the usage. It
  exists even with `--no-logger` (the files of earlier launches stay listable).
- **API**: `GET S/airchecks`, `GET S/airchecks/{date}/{heure}` (file with HTTP ranges for resumption and direct playback, name
  `RADIO_2026-09-23_21h.mp3`), `GET/PUT S/airchecks/settings`. List and download at the **Host** role (the presenter retrieves their air check),
  retention at the **Programmer** role; downloads (start only, not the resume ranges) and retention changes are audited.
- **Client**: "Piges" ("Air checks") window (Ctrl+G), one column: status, days, 24-hour grid, downloads (two at a time, `.part` resumed through
  `Range`), retention. No file is read on the server other than through the API: no network share to mount for the air checks.

**Alternatives rejected (addendum)**: immediate purge on saving the retention (irreversible: a typo would erase a month of air checks); downloading the
current hour (a truncated, moving MP3: we wait for the round hour); cutting an excerpt on demand (one file per hour is enough for the legal use and for
listening back; a player that seeks uses the HTTP ranges); retention on the command line only (it must be set from the studio app, without a
restart); Observer role for the list (the air check is a document of the station, not an on-air state).

**Addendum of 2026-09-29 — fallback resumption without shows or beds** (test server log: the fallback resumption started "LA VOYANCE EM03P1", a
one-hour show, at 18:33; the fill took `--emergency-category`, otherwise **the whole library**, least recently aired first, hence the never-aired
items: beds, shows, off-air categories).
- **Source**: the fallback category — `--emergency-category` of the launch, otherwise the server setting `emergencyCategory:<STATION>` (live,
  `radio-server station set <STATION> --emergency-category CODE`) —, then the long fillers (`filler.longCategories:<STATION>`, default: the music of
  the current hour), then all the music. Same service as the fillers before a fixed time (`AirFillService`, ADR-0011 addendum of the same day) and the
  same rules: *Music* items only, **7 min at most** (never a show), never a bed / jingle / voicetrack / ad / stream / command, never the trash nor an
  unconfigured "> " or "Z_" category, the station's rotation (separations and penalties of the generation, as-run and playlist included), no line
  already pending. A fallback category that contains only shows gives nothing: music takes over. The inserted items carry the note "secours :
  catégorie de secours SECOURS"; log "Secours : 5 titre(s) de …".
- **Rejected**: a "longest possible" fallback to last a long time (that is what picked the show); keeping the whole library as a last resort (music is
  enough and never surprises the air).
- **Tests**: fallback with no configuration (music only, neither "Z_" nor "> "), fallback category as a setting then launch option taking priority,
  fallback category of shows (falling back on music), server assembly with a fallback category of jingles.
