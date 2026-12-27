# ADR-0049 — One server hosts all the active stations of its database

**English** · [Français](0049-hebergement-multi-stations.fr.md)

**Date**: 2026-11-04 · **Status**: Accepted · **Contract**: 1.15 · **Complements** ADR-0008 (on-air lock), ADR-0013 (encoders),
ADR-0042 / ADR-0043 (Kubernetes, Helm chart), ADR-0044 (web administration), ADR-0048 (synchronisation).

## Context

- "The administration can serve several radios, and everything must be managed automatically: deployment, Icecast…"
- Until now a process `radio-server run <code>` (or `RADIO_STATION`) held only **one** station: a single `StationRuntime`, and the API
  answered 404 "station not held by this server" for the others. The administration allowed creating stations in the database, but nothing
  ran them: a station created on the demo deployment showed "SERVEUR PERDU" ("SERVER LOST") on the studio app.
- A Kubernetes deployment per station (one chart, one database, one Icecast, one ingress each) cannot be managed "automatically" from the
  administration: it takes a human and `helm` for every new radio.
- Constraints: the real-time engine neither allocates nor locks on the render thread; a failing station must not cut the others;
  `run <code>` must stay exactly what it is; no path of an already installed station moves.

## Decision

### Hosting
- **Two modes** in the same binary:
  - `single`: `run <code>` or `RADIO_STATION` — one station, behaviour as before (the held station does not depend on its activation, the
    others answer `station_not_hosted`, `--gpio` and `--console` attach to it);
  - `all` / `list`: `run --all`, or `RADIO_STATIONS=*` (or `A,B`) — all the active stations of the database (or this list).
  - Reading order: `run <code>`, then `--all`, then a non-empty `RADIO_STATIONS`, then `RADIO_STATION`. An existing deployment never defines
    `RADIO_STATIONS`: it stays in single-station mode.
- **One `StationHost` per station**: its own `AudioEngine` (software clock, ON AIR bus), air service and lock, action engine,
  encoders, Stereo Tool, silence and air safety, air-check logger, health, log loading, automatic generation, purge of voice
  tracks, and its background loop. This is the content of the old loop of `run`, moved as is; single-station mode uses it too.
  No station waits for another: nothing is shared on the real-time path.
- **`StationHostManager`** (multi-station mode) re-reads the stations table every 3 s, and immediately when this process creates,
  modifies or deletes a station (in-memory signal `StationChanges`, raised by `StationAdminService`). A creation done by the command
  line in the pod (another process) is therefore seen within a few seconds, without depending on a connected studio app (ADR-0048 reads its table only
  when a studio app is listening, and a created station has no version yet).
  - created or activated → started hot; deactivated → stopped cleanly (WebSocket closed, engine stopped: position noted, encoders
    closed, on-air lock handed back); deleted → stopped then erased;
  - limit **`RADIO_MAX_STATIONS`** (10): beyond it, the station stays **pending** with the reason and starts as soon as a place frees up;
  - a station that does not start stays **in error** with the reason (the startup exception), without blocking the others; no automatic
    retry: the administration asks for it (Retry button, `POST /api/stations/{code}/retry`), or a deactivation then
    reactivation;
  - a station whose health stays "down" (frozen audio clock) for 60 s is restarted on its own; `/healthz/live` and the systemd watchdog
    report the process as down only if **all** its stations are.
- **States** (contract 1.15): `onAir`, `starting`, `stopping`, `stopped`, `pending`, `error`, with `stateReason` in French.
- **API**: each air entry point `/api/stations/{code}/…` and the WebSocket `/ws/stations/{code}` find the runtime by code
  (`IStationHosting.Get`). One `WsHub` per station, created at its start, closed (1001 `station_not_hosted`) before its stop. The 404 of a
  station whose air does not run here carries the stable code `station_not_hosted`, which the studio app tells apart from an outage.

### Files per station
- Air-check recordings (`RADIO_LOGGER_ROOT/<CODE>`), voice tracks (`RADIO_VT_ROOT/<CODE>/…`) and Stereo Tool presets (`RADIO_STEREOTOOL_DIR/<CODE>`) were
  already stored by code: nothing changes for an already installed station.
- Library: the scan roots stay in the database, per station. In multi-station mode, a station **with no root at all** receives
  `RADIO_MEDIA_ROOT/<CODE>` (created, music, recursive). A station that already has a root is never touched: the station installed in single-station
  mode keeps its own, even if it is the whole of `/srv/audio`.
- Isolation: a root can be neither that of another station, nor cover files already indexed by another station (clear refusal, command
  line included); the scan and the watching of a root skip the roots of other stations stored beneath it
  (`/srv/audio/AUTRE` under the `/srv/audio` of the installed station): neither indexed twice, nor marked missing.

### House Icecast
- Variables `RADIO_ICECAST_HOST`, `RADIO_ICECAST_PORT` (8000), `RADIO_ICECAST_SOURCE_PASSWORD`, `RADIO_ICECAST_SOURCE_USER` (source),
  `RADIO_ICECAST_PUBLIC_URL`, filled in by the chart when `icecast.enabled`.
- At the start of each hosted station (in both modes), if it has **no output to this Icecast** yet (same host, or its full name,
  and same port) **nor to its mount point**, a "web" MP3 128 kb/s output to `/<code in lower case>` is created
  ("web-auto" if the name is taken). A manually set output is never modified. The output created here, as long as nobody has
  edited it (save date noted in `icecast.autoEncoder:CODE`), follows a change of host, port or password; if deleted,
  it comes back at the next start (deactivate it to do without).
- Stream address of a station: `RADIO_ICECAST_PUBLIC_URL` + the mount point of its first active output to the house Icecast.

### Stereo Tool
- Single-station mode: unchanged (`RADIO_STEREOTOOL_CMD` enables processing).
- Several stations: `RADIO_STEREOTOOL_CMD` gives only the binary; each station is enabled separately (`stereotool enable CODE`,
  administration), about two cores per instance; default interface port `8091 + id − 1` (one per station), passed through the API
  proxy. The chart's direct Stereo Tool ingress targets only one port: in multi-station mode, only an administrator without station
  restriction gets in.

### Deleting a station
- Administration (code typed as confirmation) or `DELETE /api/stations/{code}?confirm=CODE`. The station stops first; then, in a
  transaction, all its rows leave the database, children first (without relying on a cascade: self-referencing categories and folders,
  SQLite); refused as long as a server or a studio holds its lock. The **files** are never erased. The audit keeps its rows.

### Helm chart
- `station.mode: single|all` (`single` by default: unchanged rendering), `stations.max`, `stations.codes`.
- Icecast: variables `RADIO_ICECAST_*` (password through the Secret), `<sources>` raised to `stations.max + 1` in all mode, `fileserve`
  disabled; checksum of the Icecast pod limited to what changes `icecast.xml` (publishing the ingress does not cut the listeners).
- `icecast.ingress`: public stream `https://<host>/<code>`; exact paths (`mounts`, or that of `station.code` in single mode), or in
  all mode the regular expression `/[a-z0-9][a-z0-9_-]*$` (anchored at the start by the controller; Kubernetes refuses a path that does not start with `/`) (ingress-nginx or NGINX Inc): neither `/admin/…`, nor `*.xsl`, nor `/`. Name adjustable to
  take over an existing Ingress without a cut.

## Consequences
- A single pod for several radios: a new radio is created in the administration, starts on its own, receives its stream and its folder.
  The pod's resources are sized for all of them (one engine, one encoder per output, the logger: about 0.2 to 0.3 core per station
  without Stereo Tool, to be measured); the limit protects the node.
- All the stations of a pod stop together at a `helm upgrade` or a pod restart (Recreate); a single station stops and
  restarts without touching the others.
- The studio app (contract 1.15) can tell "station stopped / pending / in error" apart from a server outage (`station_not_hosted`,
  `GET /api/stations`) instead of showing "SERVEUR PERDU".
- No schema change: no migration.
- The WebSocket now always finishes its closing (before: the cancelled read abandoned the connection without a close frame, at
  server shutdown as at the stop of a station).


## Addendum of 2026-11-05: the key of `PlaylistEntries`, and a refused write no longer blocks the queue

**Finding.** SQLite bench with 3 stations: "Base de données DÉGRADÉ, 7 écriture(s) en attente" ("Database DEGRADED, 7 write(s) pending"), left displayed, database in perfect health. Reproduced by a test (`Two_stations_can_number_their_lines_alike_in_one_database`), also run on a real MariaDB 10.11: **it is not specific to SQLite**.

**Cause.** Each playlist numbers its rows (`Playlist.NewId`, resumed after the largest identifier of the station), but the primary key of `PlaylistEntries` covered only `Id`. As soon as two stations use the same number, the row of the second is refused (duplicate). `DurableWriter` kept every failed operation at the head of the queue: nothing more went through for this station, neither playlist, nor as-run, nor incidents, and a restart lost the queue. The state said "database degraded", the alert "Base de données injoignable" ("Database unreachable") followed. The queue restarted only the day the other station purged its row of the same number.

**Decisions.**
- **Key `(StationId, Id)`**: migration `PlaylistEntryStationKey` (MariaDB; SQLite: table copied by `migrate`, rows and indexes included). **Indispensable**: the other solution, without a migration, was to reserve a range of identifiers for each station. Ruled out because `SecoursPlayout` and `PlaylistStore` advance their counter one by one up to the largest identifier read (`while (NewId() <= maxId)`): with identifiers of the order of 2^40, a fallback of an earlier version, which is not relaunched with the server (`secours.image.tag`), would stay frozen for hours at the first cut. The migration, for its part, changes no identifier: an older fallback reads the same rows in the same way, with no follow-up reading.
- **A write that the database refuses no longer waits indefinitely.** Duplicate, foreign key, required column, out-of-range value, vanished row (`DbErrors.IsRefusedWrite`): three close attempts, then discarded, written as an error in the log with its nature, counted in the "Base de données" ("Database") health check ("ok, 1 écriture(s) refusée(s)", i.e. "ok, 1 write(s) refused"). This is not an outage: the state stays up to date, no alert. Everything else (cut, timeout, lock, full disk, read-only) keeps waiting without a time limit: nothing is lost during a real outage.

**Limit.** Writes left in the queue before the fix are lost at the restart that installs it: as-run and incidents of the blocked station, since the blocking.
