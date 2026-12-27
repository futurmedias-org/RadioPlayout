# ADR-0054 — Frugality of the on-air server: no busy waiting, no forced GC, an empty station no longer loops

**English** · [Français](0054-sobriete-du-serveur-d-antenne.fr.md)

**Date**: 2026-11-05 · **Status**: Accepted · **Origin**: server optimisation pass, measurements taken in production on three stations
(one on the air with Stereo Tool and two outputs, two empty) before changing anything.

## Context
The server was holding up without trouble (0.28 core, 750 MB), so the question was not to save it but to know where it spent for nothing. Measurements:
CPU time of each thread over 30 s (`/proc/1/task/*/stat`), one minute of MariaDB's general log sorted by query shape, log volume
per message.

- `NullAudioOutput`, the software clock: 75% of the process CPU, as much on a mute station as on the station on the air. It slept
  in 1 ms slices then busy-waited for the last millisecond.
- `GC.GetTotalMemory(true)` every 5 min, to write one log line: a full blocking collection in a loop on an on-air server,
  although the measurement is useful only for endurance tests.
- A station without music: every 15 s, a full pass of the catalogue (about twenty queries) and an incident line. 13,585 of the
  14,168 incidents in the database after two days were this same message (already noted by ADR-0047, 2,259 incidents).
- The on-air lock: three queries per second and per station, one of them a write (and an `fsync`), for a 10 s lease.
- The status line every 5 s, plus a re-read of the actions logged every minute: 46 MB of log per day, barely one day
  of history with Kubernetes' default rotation (5 files of 10 MB).

## Decisions

### One sleep per block, never busy waiting
`NullAudioOutput` sleeps once per block, until the deadline rounded down to the millisecond. The deadline is absolute: leaving up to
1 ms early does not drift, and the render never falls behind because of it. Nothing downstream depends on sub-millisecond precision: the
bus takes have several blocks of margin and the outputs go through a common 2 s delay. **Ruled out**: keeping the busy wait for
tests. A clock that behaves differently in test than in production no longer tests production.

### A full GC only when asked for
Without `--gc-minutes`, the "Memoire" line gives the heap of the last GC (`GC.GetGCMemoryInfo`) and triggers nothing. With `--gc-minutes`
(`tools/endurance.*`), the full collection remains: it is the only reliable measure of a leak. The line says which of the two it gives.

### An empty station waits, and says so once
When the playlist is empty and nothing can be drawn, the tries space out by doubling (30 s, 60 s, then 2 min at most). One incident at the first
failure, then a reminder per hour. A row that arrives in the playlist does not wait: it is served on the next turn (1 s). Music
added to the library is found 2 min later at the latest. The log follows: one line "rien de tirable" ("nothing drawable") when the sources change, otherwise
one per hour. **Ruled out**: trying nothing more on an empty station, because nothing would warn of the moment it stops being empty.

### The lease is written at a third of its duration, the lock is always re-read every second
The re-read does the arbiter's useful work (seeing a studio take the air, a lost lease) and stays at 1 s. The write goes to 3.3 s, and
becomes a single statement without a prior read: holder and token are checked by the database in the write itself, which makes the concurrency
token unnecessary here. Two renewals can be lost before expiry.

Accepted consequence: after an **abrupt** stop, the last sign of life read in the lease is accurate to within 3.3 s instead of 1 s, so the resumption can
replay up to 3.3 s of the title. A clean stop, the usual case, notes the exact instant on the row and is not concerned.

### The status line goes to one per minute
Each title already has its "ON AIR" line, each state change of an output too, and real time goes through the API and `/metrics`. The re-read
of the actions now writes only when its numbers change.

## What we did not do, and why
- **`ConnectionReset=false`**: half of the queries seen are the `SET NAMES` that follows the reset of a pool connection. But MySqlConnector
  then replaces this reset with a ping (`ConnectionIdlePingTime`, 0 by default): same round trip, and a session state that is no longer
  reset. Nothing to gain.
- **`-filter_threads 1` on FFmpeg**: 12 fewer threads, but an FFmpeg's own memory is 10 MB in both cases. The 52 MB shown are
  mostly libraries shared among all, and the extra threads sleep.
- **ReadyToRun publishing**: the server is on the air one second after its launch; nothing to gain for a heavier image.
- **Indexes**: those that the real queries use already exist.
- **The 1 s re-reads of the fallback stream** (playlist, outputs, lock): they let it stay in step; this is its function, on a database
  busy at 1% of a core. Changing them would also require restarting the fallback, therefore briefly cutting the relays it carries.
- **Air-check recordings of empty stations**: 1.3 GB of silence per day and per station. They fall under the retention obligation, and an air-check recording of silence
  is precisely the proof of a silence: not recording depending on what is playing would be a decision to take station by station. A station that is not
  operated is deactivated, and its air-check recording stops with it.

## Consequences
The behaviour on the air does not change. What changes for the operator: an empty station that has just been filled restarts within 2 min at most through the
library alone (still in 1 s through the playlist), and the incidents of this station no longer fill the page.
