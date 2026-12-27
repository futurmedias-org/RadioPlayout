# The automation engine

**English** · [Français](automation.fr.md)

`Radio.Automation` decides what starts and when: playlist, backtiming, modes, fixed times, filler, recovery, cart wall, actions,
voice tracking. The server (`StationPlayoutService`) and the studio app in local studio mode (`ClientSession`) use it as is.

## The building blocks

| Block | Role |
|---|---|
| `Playlist` | Insertion, PLAY NEXT, removal, move (never in front of the current item), recycling, inserting an hour in its place, voice tracks. |
| `AutomationEngine` | AUTO segues at the segue point, ASSIST loads and waits, LIVE does nothing; fixed times; a missing file is skipped with an incident; recovery at the current time; voice-overs and ducking. |
| `Backtiming` | Projected times, announced conflicts (cut, gap, an item that will not start before the fixed time). The playlist order is authoritative. |
| `AirTime` | The common measure of the air time of a line (from its start to the start of the next one). |
| `PlaylistRetention` | Keeps the current local hour (at most 40 played lines). |
| `AutoTransportLock` | Refuses transport gestures in AUTO. |
| `ActionEngine` | Events and triggers, action lists. |
| `CartwallEngine` | One preloaded player per cart slot. |
| `VoiceTrackPlanner`, `VoiceTrackSession` | Plan of a voice track, state machine of the take. |
| `Remote` | Serial GPIO, DHD RM2200D console. |

## The life cycle of a line

1. **Waiting** in the playlist.
2. **Preloaded** in a player a few items before the air (6 s of decoded audio ahead); a fixed time is preloaded 30 s before at the latest; the upcoming
   hooks are assembled at that moment.
3. **On air**: starts at the segue of the previous one (armed in the player, to the sample), at its fixed time, or by a gesture.
4. **Played**, **skipped** (note "sauté : heure fixe 21:00" (skipped: fixed time 21:00)), or **in error**; written to the airing history.
5. **Purged** when the next hour begins.

Each line carries its **origin**: log, manual insertion, filler, other (contract 1.4). Manual insertions survive the passing of a fixed time.

## The fixed-time rules

- The first pending fixed time is a **barrier**: only what precedes it is preloaded; nothing goes past it in AUTO.
- A gap of at least 3 s expected in less than 30 s: the engine asks for a **filler** (`GapFiller`), inserted just before it, faded out.
- At the time: what is playing fades out, what waits in front is skipped (except manual insertions and later imposed times).
- With no free player, the farthest preloaded player is released (`ReclaimFor`), never the one of a fixed time nor a player armed less than
  300 ms before its segue.

See [Fixed times and the top at 00:00](../programmation/heures-fixes.md).

## The server around the engine

| Service | Role |
|---|---|
| `AirLockService` | On-air lock per station (database row, lease, concurrency token). |
| `StationPlayoutService` | The arbiter: on air, hot standby, recovery in less than lease + 1 s; backend of the API commands; purge every minute. |
| `PlaylistStore`, `DurableWriter` | Differential persistence of the playlist; playlist, history and incidents written with delay, replayed when the database comes back. |
| `LogLoader` | Loads the next hour 15 min before it starts (and on demand); marks the database before writing to the playlist. |
| `AirSafetyMonitor` | Silence → trigger, next item, fallback, 15 s steps; server AUTO only. |
| `AirFillService` | Sources and draw of the fillers and the fallback. |
| `StationActionsRunner` | Events and bindings reloaded every 60 s. |
| `AutoGenerationService` | Overnight generation of all lists up to D+14. |
| `StationEncoderRunner` | Encoders on the tap of the air bus, titles at the start of each item. |

## The studio app around the engine

`ClientSession` (remote control or local studio mode, heartbeat, reconnection, one air per session, closing refused while the studio app
holds the air), `LocalMediaCache` (copy of the next items), `OfflineAsRunQueue` (history pushed when the link comes back),
`LiveStationBinder` (server state projected onto the window, lines reconciled by identifier), `IAirController` (commands through the API or the local
engine).

## Testing without waiting

`AirSimulation` (tests) replays the air with the real engine, the real players and the real bus, on a manual clock and without a sound card:
one hour in about one second. A segue or fixed-time defect can thus be reproduced in a test before it is fixed.

Decisions: [ADR-0008](../../adr/0008-automation-partagee-et-verrou-antenne.md), [ADR-0011](../../adr/0011-programmation-musicale.md),
[ADR-0012](../../adr/0012-evenements-et-actions.md), [ADR-0015](../../adr/0015-securite-antenne-logger-reporting.md).
