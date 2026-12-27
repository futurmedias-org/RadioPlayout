# ADR-0008 — Shared automation, leased on-air lock, takeover by the server

**English** · [Français](0008-automation-partagee-et-verrou-antenne.fr.md)

**Status**: accepted (2026-09-21)

**Decisions**:
- The automation (playlist, backtiming, AUTO / ASSIST / LIVE, fixed times, resumption) lives in a shared `Radio.Automation` project, used as is by the
  server (`StationPlayoutService`) and by the client in local studio mode (`ClientSession`). Same logic on both sides: switching between server and
  studio does not change the on-air behaviour (same reasoning as ADR-0001 for the audio engine).
- The on-air lock is one row per station in the database (`AirLocks`), with a lease renewed by heartbeat and a concurrency token. **The server is the
  default holder**: a studio takes the air from it with no formality (the server goes into hot standby with a fade). Taking the air from *another*
  studio requires a forced takeover (admin role, traced as an incident).
- Client lease 5 s by default: with no heartbeat for 5 s, the server takes the air back at the current time with a fade-in (measured 1.2 s after the
  client disappeared in a test, lease reduced to 1 s). Only one air at a time: if the studio comes back, it learns at the next heartbeat that it has
  lost control and cuts its local sound.
- Losing the database never releases the lock and never stops the automation: the playlist is in memory, and writes (playlist, as-run, incidents) go
  through `DurableWriter` (a queue replayed on return).
- `ResumeAtCurrentTime`: items whose projected time has passed are skipped, and the item that should theoretically be on the air starts at its elapsed
  position. A fixed time overrun by more than its own duration is not played late: it is skipped and reported. Before the first command (PlayNext /
  Resume), the engine is passive: it is the resumption that decides what to skip, not a clock tick.
- Auto float (backtiming), in both directions: a floating item that would overrun a fixed time by more than 50% of its duration is moved after it;
  below that, it will be cut and the conflict is announced in advance. A gap before a fixed time is filled by the floating items that follow it and
  fit entirely inside (never a fixed time played early). An item already started is never moved. The residual gap stays a displayed conflict.

**Alternatives rejected**: a lock in the server's memory (lost at restart, invisible to the other studio apps); WebSocket heartbeat alone (the lease in
the database survives a server restart and can be read from any studio app); starting a fixed time early to fill a gap (a news flash at 59:40 is worse
than a 20 s silence covered by the milestone 10 anti-silence).

## Addendum of 2026-09-22 (pilot station)
- **STOP / FADE of a deck** only cleared the deck on the client side: connected to a station, the state came back from the server and the button
  seemed refused (feedback from the operator in ASSIST). Added `AutomationEngine.StopEntry(id)` / `FadeEntry(id, fade)` (this line only, no effect if
  it is not on the air), the `StopEntry` / `FadeEntry` API commands (audited, refused if the line is not on the air) and
  `IAirController.StopEntryAsync` / `FadeEntryAsync` (remote control → API, local studio → local engine). In ASSIST / LIVE nothing restarts after a
  STOP; in AUTO the usual rule after a cut applies. General STOP / FADE unchanged.
- **Phantom slot** (cross review of 2026-09-22): a STOP or FADE received before the audio thread had confirmed the start (player loading, slow file)
  would never have produced a `PlayerStopped` event: the line stayed "on the air" at 0:00, the player lost, and resumption after a gap was
  impossible in AUTO. `CutSlot` immediately ends a slot whose player is not playing yet (`Cut` event, slot freed); used by general STOP / FADE and per
  line. Test with a decoder whose opening blocks for 700 ms.

## Addendum of 2026-09-23 (pilot station: "I have had the playlist since midnight")
- **Retention of played lines**: the live playlist only keeps the current local hour (station time zone; `PlaylistRetention.HourStartUtc` subtracts
  the time elapsed since the start of the local hour, so it is insensitive to the ambiguous hours of the clock change and correct for non-integer
  offsets). Shared rule `Radio.Automation.PlaylistRetention.Apply`: removes the finished lines (played, skipped, in error) whose end — otherwise their
  start, otherwise the scheduled time; with no timestamp at all: old — precedes the start of the hour, then caps the remaining finished lines at 40
  (constant `DefaultMaxPlayed`, `PlayedRetention` option of the service; no CLI option: the need expressed is "the hour", not a duration). Never a line
  on the air, preloaded or pending (`Playlist.RemovePlayed` filters on `IsDone`). The server applies it in the arbiter loop (once a minute,
  `StationPlayoutService.PrunePlayed`), the local studio in the heartbeat loop of `ClientSession` (same period, studio app time zone): same behaviour
  on both sides, like the rest of the automation.
- **Persistence**: `PlaylistStore` now deletes from `PlaylistEntries` any line that has disappeared from memory, finished or not (before: the finished
  ones were kept, and `LoadAsync` reloaded the last 50 — the purge would have resurrected the previous hour at restart). Nothing else reads the
  finished lines of `PlaylistEntries`: reporting and counters go through the as-run and `MediaItem` (`SchedulingService` only reads the pending
  lines; the voice track purge also looks at `LogEntries`). At restart, the last 50 finished lines still in the database are reloaded, then reduced to
  the current hour within the minute. For this first purge to really delete them from the database, `LoadAsync` seeds the persistence diff with the
  state read (position and fingerprint of each reloaded line): a line reloaded and then gone is detected like the others, and a line reloaded as is
  is not rewritten. Finished lines beyond this window of 50 would never be reloaded, hence never seen by the diff: `LoadAsync` deletes them in
  passing (a one-time cleanup of earlier leaks on the test server).
- **Explicit commands**: `ClearPlayed` (presenter role, no confirmation, the as-run keeps everything) and `ClearPending` (`Playlist.ClearPending`,
  music scheduler role because emptying what follows commits the grid; accepted in AUTO with the message "playlist vide : la catégorie de secours
  prendra le relais" ("playlist empty: the fallback category will take over") rather than refused: the ADR-0015 anti-silence is there precisely for
  this). Audited; accepted when a studio holds the air (playlist editing, like Remove / Recycle). Client: `IAirController.ClearPlayedAsync /
  ClearPendingAsync` (default members "unavailable" for old controllers and test doubles), "Retirer les joués" ("Remove played") / "Vider la
  playlist…" ("Clear the playlist…") buttons and the playlist's right-click menu; in demo mode, applied locally.
- **Rejected**: a retention by duration ("the last 60 minutes") — the operator thinks in grid hours, like mAirList; keeping the finished lines in the
  database "just in case" — they are of no use and would come back on screen.

## Addendum of 2026-09-27 (pilot station: hourly tops skipped, late or early) — cross-reference

Detail and tests in the **ADR-0011 addendum of 2026-09-27** ("Fixed times and hour insertion"). What changes here:
- **Auto float removed** (in both directions): backtiming no longer moves anything around a fixed time; it announces what will not start before it. A
  gap before the fixed time is filled by a filler (short fills, music of the hour, fallback: ADR-0011 addendum of 2026-09-29), cut with a fade at the
  time; the leftovers still in front of it at the time are skipped (manual insertions go after). The alternative rejected above (never a fixed time
  played early) still holds.
- **Resumption at the current time** (`ResumeAtCurrentTime`, hence also the fallback resumption of the on-air safety and the server resumption after
  losing the client): a fixed time already due is authoritative (what precedes it is treated as at its start, the air resumes inside it or after it);
  a fixed or soft time still to come is **never** started: the engine waits for its time (preloading, filler, start at the exact time). The fallback
  resumption of 25/09 started the 20:00 top at 19:59:53.

## Addendum of 2026-10-01 — AUTO locks the transport, 2026-10 (operator request, studio app 0.3.1)

- **Finding** (the operator): "AUTO = we disable PLAY NEXT, FADE and STOP (even on player A / B), a safety measure." In AUTO, the automation holds the
  air on its own; a Space, an F12 or a fader closed by mistake cut the current track. To act, the presenter first switches to ASSIST or LIVE (Ctrl+2 /
  Ctrl+3, unchanged).
- **Shared rule** `Radio.Automation.AutoTransportLock`: in AUTO, the public transport commands `PlayNext`, `Fade`, `Stop`, `StopEntry`, `FadeEntry`,
  `Pause`, `Unpause`, `Resume` (resumption at the current time: it cuts the current player to restart elsewhere) and `PlayNow` are refused with "Refusé
  en AUTO (sécurité) : passez en ASSIST ou LIVE" ("Refused in AUTO (safety): switch to ASSIST or LIVE"). Everything else goes through in AUTO: mode,
  `MakeNext`, `Remove`, `Move`, `Insert`, `Recycle`, `SetCues`, `SkipNext`, `ClearPlayed`, `ClearPending`, `LoadNextHour`.
- **Server** (`AirCommands.ApplyAsync`, after the "studio holding the air" refusal): the rule applies to every on-air command of the API, hence also to
  a studio app of an older version or a direct call. Each transport refusal is audited (`air.<command>`, failure), PLAY NEXT and FADE included;
  when accepted, these two are still not audited (too frequent in ASSIST).
- **Local studio** (`LocalAirController`): same rule on the local engine, same sentence.
- **Studio app**: in AUTO, PLAY NEXT, FADE, STOP, ON (line button, right-click) and, on each deck, PLAY, PAUSE / REPRENDRE ("Resume"), FADE and STOP
  are disabled (the base's disabled style, STOP neutral rather than a dimmed red), with the tooltip and a help line under the decks "Désactivé en AUTO
  (sécurité) : passez en ASSIST (Ctrl+2) ou LIVE (Ctrl+3)". The Space, F10, F12 and Ctrl+Enter keys (and their remapped gestures) go through key
  commands that are always wired when the studio app holds the air: in AUTO, nothing starts and the sentence is written in the last information line
  (no dialog box). ON is locked like PLAY NEXT: it cuts the current track in the same way. Still active: PFL, cart wall and STOP CARTS, modes, "Jouer
  ensuite" ("Play next"), "Retirer" ("Remove"), "Recycler" ("Recycle"), "Monter" / "Descendre" ("Move up" / "Move down"), "Charger l'heure suivante"
  ("Load the next hour"), "Retirer les joués", "Vider la playlist" (with its confirmation), cue, mix, voice track. Switching to ASSIST / LIVE
  re-enables everything as soon as the mode arrives (immediately in demo and local studio mode, on return of the server state in remote control).
- **DHD console** (`ConsoleService`): in AUTO, the transport rules (a deck's PLAY and its release STOP / FADE, PLAY NEXT, FADE, STOP;
  `ConsoleRule.IsTransport`) are ignored and logged ("Console : « Fader 1 ouvert » ignoré en AUTO — activé → Deck A : PLAY …"); PFL, cart wall, modes
  and the server trigger stay active.
- **What is not locked**: the engine itself. The segue at the mix point, the fixed times, the filler, the on-air safety's fallback resumption
  (`ServerAirSafetyActions.PlayNext / Resume`), the server resumption after losing the client (`StationPlayoutService`), the scheduled action lists
  (`ServerActionHost`: PlayNext, Fade, Stop of an event or a trigger, including the console's server trigger) call `AutomationEngine` directly, never
  `AirCommands`. The simulated AUTO of the demo also segues through an internal path.
- **Known limit**: an air paused in ASSIST then switched to AUTO stays paused (REPRENDRE is locked like PAUSE); switch back to ASSIST to resume.
- **Rejected**: locking in the engine (would block the on-air safety, fixed times and scheduled actions); a confirmation "Cut the air in AUTO?" (one
  more dialog on the air path, and a reflex Space would confirm it); leaving ON active (same effect as a PLAY NEXT: the current track fades out);
  leaving REPRENDRE active (requested locked together with PAUSE); changing the mode keys.
- **Tests**: `AutoTransportLockTests` (shared rule; the engine obeys in AUTO through the internal paths), `ApiServerTests` (each command refused in
  AUTO, accepted in ASSIST / LIVE, refusals audited), `AutoTransportLockViewModelTests`, `LocalAirControllerAutoLockTests`, `DeckTests`,
  `DeskFeaturesTests`, `ConsoleServiceTests` / `MainViewModelConsoleActionsTests`, smoke test `AutoTransportLockSmokeTests` (air in AUTO, 1600 × 900,
  Studio Dark, PNG "antenne-auto-verrou-1600x900.png").

## Addendum of 2026-10-03 — a restart no longer skips the track on the air (before the production beta)

- **Finding** (test server, 01/10): every restart of `radio-server` (`apt-get install --reinstall` whose postinst restarts the unit,
  `systemctl restart`, a crash restarted by systemd) skipped the track on the air. "Zaoui – Toxic et Chic" was playing, 1:53 remaining; after the
  restart the server started the next one, "Måneskin – Beggin'"; a second restart 15 s later skipped "Beggin'" for "MONSTA X – heal". Two tracks lost
  and a 4:47 gap before the 19:45:00 fixed time, filled by the filler.
- **Cause**: `PlaylistStore.LoadAsync` marked the line left "on the air" (`Playing`) by the shutdown as played ("interrompu (redemarrage)"
  ("interrupted (restart)")); resumption at the current time then projected what follows from now and started the next line at its beginning. The
  interrupted line also had **no** as-run row (it was written at its end, which never came).
- **Decisions**
  - **State persisted at every transition, robust to a hard stop.** Two optional columns on `PlaylistEntries` (migration `AirResume`):
    `AirAnchorUtc`, the instant at which the cue-in of the on-air line would have been heard (real start timestamped by the audio thread minus the
    resumption offset; position = now − anchor), and `AirStoppedAtUtc`, the instant of a clean stop. The anchor is set at the start (same write as the
    `Playing` status and `StartedAtUtc`), readjusted at the end of a pause and at the clean stop; everything goes through the existing deferred
    journal (one transition = one rewritten row, never a periodic write). With the line's identifier and its cue-in, that is all it takes to resume.
    An older server ignores these columns; a line written by it (with no anchor) resumes at the time elapsed since `StartedAtUtc`, from the first
    deployment of this version.
  - **Loading**: the `Playing` line **stays** so (preloaded → pending, unchanged); nothing is rewritten before the air is taken, so a second stop
    finds it as it was.
  - **First air takeover of the process** (`StationPlayoutService.TakeAir` → `AutomationEngine.ResumeAfterRestart`): the most recent "on the air"
    line with no player (during a segue, the one entering) resumes at cue-in + (now − anchor), with a 300 ms fade
    (`AutomationOptions.RestartResumeFade`), if: no fixed time fell during the stop; at least 3 s (`RestartResumeMinimum`) remain before its segue
    **and** before the next fixed time; its file is there. Log and incident "Reprise après redémarrage : « Titre » à 2:13 (arrêt de 6 s)" ("Resumed
    after restart: "Title" at 2:13 (6 s stop)"), line note "reprise après redémarrage à 2:13 (arrêt de 6 s)". Otherwise (and for any other line left
    `Playing`): line finished as "interrompu (redémarrage)[ : reason]" ("fin trop proche, reste 0:01", "heure fixe 19:45 passée pendant l'arrêt",
    "heure fixe 19:45 imminente", "fichier introuvable : …"), incident "Redémarrage : « Titre » non repris (…)", then the usual resumption at the
    current time: what follows starts at its beginning, a due fixed time is authoritative (leftovers rule of the ADR-0011 addendum of 2026-09-27), an
    upcoming fixed time is never started early. Only the on-air line is resumed: lines already passed stay skipped. A start never confirmed by the
    audio thread (nothing had come out) goes back to pending.
  - **Duration of the stop**: clean stop → `AirStoppedAtUtc`; hard stop → the last renewal of the lock lease still in our name (lease end − 10 s,
    renewed every 3.3 s on the air since ADR-0054); otherwise "durée d'arrêt inconnue" ("stop duration unknown"). In passing, the restarted server
    takes back the token of its own lease instead of failing at renewal ("Renouvellement du bail serveur refuse") until it expires.
  - **Honest as-run, one row per airing**: the resumed line keeps its original `StartedAtUtc`, hence its key (`serveur:ligne:départ`), and is only
    written at its end, duration played **without** the stop gap, note "repris après redémarrage (arrêt de 6 s)" ("coupe ; …" if it is cut).
    Nothing is written for it at the stop. A line not resumed is written at resumption (new `EntryEventKind.Interrupted`, end = instant of the stop,
    duration played so far, note "interrompu (redémarrage)"): before, it disappeared from the report; unless a studio held the lock at startup (the
    previous process was in hot standby: the studio wrote its own as-run). `Interrupted` does not trigger the "end of item" bindings (that would be a
    late replay, ADR-0012). The reports (`docs/reporting.md`) count as-run rows: a track cut by a restart then resumed counts once.
  - **Clean stop**: SIGINT (the unit's `KillSignal`) and now SIGTERM (`PosixSignalRegistration`: `kill`, Docker, system shutdown) go through the same
    path; `StationPlayoutService.PrepareShutdown()` stops the engine **before** the encoders close: the on-air line is not marked played, its exact
    position and the instant of the stop are noted (`AutomationEngine.Stop`); a line at the end of its life (fade requested, segue passed) is finished
    with its as-run and will not come back; a voice-over that was speaking is cut (as-run of the voice). `TimeoutStopSec=20` kept: bounded steps
    (generation in progress 5 s, engine 2 s, journal 2 s) and position written within the second.
  - **Air handed back by a studio** (checked in testing): the server's hot standby follows the playlist in real time, but its resumption started the
    next line **on top of** what it was playing (two tracks at once). The server resumption after a studio (handed back or lost) passes
    `continueOnAir`: what the standby is playing continues as it is (note "reprise : déjà à l'antenne"), nothing starts on top. The `Resume` command,
    actions and fallback resumption keep the earlier behaviour. In the other direction (a studio takes the air), the studio always starts the next
    line: the server's track is not in its cache and the server fades it out (known limit).
  - **Stream title**: the first air takeover may happen before the encoders subscribe; `run` publishes the current title as soon as the encoders are
    ready (before: no title until the next item).
- **Known limits**: a pause (ASSIST / LIVE) followed by a hard stop resumes as if the line had continued (a clean stop in pause, however, notes the
  frozen position); a relayed stream resumes live (no seeking in a stream); "upcoming hooks" assembled in `/tmp` (`PrivateTmp`, emptied at restart)
  do not resume (file not found: what follows starts); a voice-over already spoken is not replayed; the 300 ms fade-in adds to the restart gap (a few
  seconds).
- **Rejected**: a local state file written at every transition (a second truth to reconcile with the playlist in the database, which stays the
  reference and follows the same write order); a periodic write of the position (useless: position = now − anchor between two transitions); resuming
  "where the sound stopped" by shifting everything that follows (the grid and fixed times stay on time, only the gap is lost); also resuming when a
  studio takes the air (no cached file, the server's fade at the same time).
- **Tests**: `RestartResumeTests` (real engine, shifted clock: restart mid-track resumed at the right position, end too close → next and interruption
  noted, fixed time fallen during the stop → it is authoritative, imminent fixed time → no resumption and top at the exact time, double restart a few
  seconds apart → same line, hard stop → resumption from the last transition, line with no anchor from an old server, a single as-run end and
  duration without the gap, line fading at the stop never returned, unconfirmed start put back to pending, air handed back with no track on top);
  `RestartResumeServerTests` (service, deferred journal, real lock and SQLite: clean stop then resumption, a single as-run row "repris après
  redémarrage (arrêt de 3 s)", line not resumed written "interrompu", line left by a closed hot standby with no server as-run);
  `PlaylistStoreTests` (the on-air line stays on the air on reload, anchor and stop re-read in UTC).

## Addendum of 2026-11-08 — with the fallback stream, what follows resumes where it is — cross-reference

Detail in the **ADR-0051 addendum of 2026-11-08**. What changes here: when the fallback stream covers the station (and could take over) and the
interrupted line does not resume, "what follows starts at its beginning" no longer holds: what follows is projected from the interrupted line's
segue, what passed during the stop is not replayed (note "passé pendant l'arrêt (flux de secours)", no as-run) and the current line resumes at its
position. Without a fallback, nothing changes.

## Addendum of 2026-11-15 — guards on live editing of the on-air playlist (slice A)

- **Finding**: operators remove and move lines of the on-air playlist live (`Remove`, `Move`, `MakeNext`, `SkipNext`). Nothing prevented removing the
  next line already armed a few milliseconds before the segue: the audio thread may have started it while it is no longer in the playlist. Nothing
  prevented moving a fixed time or cutting an ad break in two either, and the audit of a removal only kept the command's JSON (impossible to say which
  spot, of which campaign, had gone).
- **Shared rule** `Radio.Automation.PlaylistEditRules` (shared by the server and the studio app, which depends only on `Playlist`, `PlaylistEntry` and
  the contract):
  1. a line **committed** by the engine (`AutomationEngine.IsCommitted`: its player has started, or it is armed behind a fading player, whose segue
     is missed or falls in less than 300 ms), or whose **estimated start** falls in less than 20 s (`ImminentGuard`, the guard of "Régénérer la
     suite" ("Regenerate the rest")), cannot be removed, skipped (`SkipNext`) or moved, and nothing goes in front of it. Beyond 20 s, removing the
     next line stays allowed (Q12): the automation rearms the next one at every turn;
  2. a fixed-time line does not move (`Move`, `MakeNext`) when the engine fires fixed times, nor does a soft-time line when it segues on its own: its
     time decides its place (Q11). In LIVE, or in ASSIST without firing of fixed times, "Jouer ensuite" on a top then PLAY NEXT stays allowed, as
     before (review 2). Removal stays allowed;
  3. a move that would land in the middle of a break (consecutive lines of the same `Screen`) is **brought back to the edge**: before the break when
     going up, after it when going down, also after when the break has already started. A spot can be freely reordered within its own break;
  4. nothing slips in just in front of a fixed time that starts in less than 45 s (the `HardGuard` of "Régénérer la suite").

  A gesture that moves nothing ("play next" on the next line, a move to its own place) is never refused.
- **Start estimate** (`AutomationEngine.EditContext`): segue from the end of the on-air line, **in AUTO only and outside a pause**; nothing on the air
  in AUTO once the air has started, the next one starts at the next turn (start "now", protected). A fixed time only counts if the engine will really
  fire it (AUTO, or ASSIST with `HardTimesFireInAssist`, once the air has started) and if it is not overrun beyond its tolerance (its duration, at
  least 1 s: the engine then skips it); otherwise it protects nothing and is no barrier (review 1: a 14:00 flash still pending at 14:10 in LIVE
  blocked the whole playlist). A "Commande" line never takes the air: it has no start to protect, does not shift the estimate of what follows and is
  no barrier.
- **Sentences** (`accepted: false`, same HTTP 200 code as the other refusals of these commands): "« X » est déjà en train de partir à l'antenne : il
  ne peut plus être retiré." (or "sauté", "déplacé"), "« X » part dans moins de 20 secondes : il ne peut plus être retiré.", "« X » … : plus rien ne
  peut passer avant lui.", "« X » est calé à heure fixe : c'est son heure qui décide de sa place, il ne se déplace pas.", "L'heure fixe « X » part
  dans moins de 45 secondes : plus rien ne peut se glisser juste avant elle.". A readjustment is accepted with the message "ramené au bord de l'écran
  « … » : un écran ne se coupe pas" (`Move`) or "placé après l'écran « … » …" (`MakeNext`).
- **Server**: `AirCommands.ApplyAsync` passes `Remove`, `Move` and `MakeNext` through `PlaylistEditRules.Apply`, which **judges and applies under the
  playlist lock**: no other modification (hour load, filler, another studio app) slips in between the judgement and the applied index. `SkipNext`
  judges the next line with the same guard as removal, then asks the engine for the skip. `PlayNow`, `Insert`, `Recycle` and the internal
  automation (fixed times, filler, hour loading) do not go through the rule: a clock, a LOG or a playlist with no operator gesture plays exactly as
  before.
- **Races that remain** (the engine does not write under the playlist lock at the time of the start, and the skip goes through the engine queue):
  `StartSlot` marks the line "on the air" outside the lock, at the loop turn; the judgement reads the slots' state without a lock. A line judged "not
  committed" can therefore start in the millisecond that follows, before being removed. In AUTO with something on the air, the 20 s margin makes this
  case impossible (the next one is protected well before its start). In AUTO **with nothing on the air**, the next one starts at the next turn: it is
  now protected as soon as the air has started; what remains is the line added in the same millisecond as that turn (a window of one loop turn, a
  line that starts while it has just been removed from the list). Fixing it entirely would require the engine to take the playlist lock at every
  start: rejected, the start is on the real-time path. `SkipNext` is judged on the playlist then executed later by the engine loop (command queue, at
  the next turn): in between, the next line may change (hour loaded, another studio app) and it is then the new first pending line that is skipped,
  without having been judged. A window of one loop turn; judging at execution time would require putting the rule in the engine, rejected for this
  slice.
- **Pause in ASSIST then switch to AUTO**: the air stays paused (REPRENDRE is locked in AUTO, addendum of 2026-10-01), nothing segues on its own: the
  estimate counts no segue and the next line is not protected by the 20 s delay (it does not start). A line armed behind a frozen player less than 300
  ms from its segue stays "committed".
- **Studio holding the air**: the remote control command applies to the server's playlist. The server's engine is then in **hot standby**
  (`StationPlayoutService.GoStandby`: the current line fades out, the automation keeps following the playlist in its mode, nothing is broadcast); the
  guards are judged on that engine, which follows the same playlist at about the same instant as the studio but is not what goes on the air. The
  studio's air is protected by the same rule in its local engine (slice B, `LocalAirController`).
- **Audit**: `air.Remove`, `air.Move` and `air.Insert` are always traced, `air.MakeNext` when it is refused or readjusted, `air.SkipNext` when it is
  refused, with a readable text that names the line and keeps its identifier: "Retrait de « Titre » de Artiste (spot) · écran « Écran pub H15 » ·
  campagne « Campagne » · ligne n° 42" (the campaign is read from the "PUB · …" note set by the generator), "Déplacement de … , avant « Suivant »" (or
  "vers la position N", counted from 1, for a refusal), "Insertion de … " (only the lines added by hand for this item, not those the engine adds at the
  same time), followed by "— refusé : motif" or the readjustment message.
- **Studio app** (slice B): the same rule in `LocalAirController` when the studio holds the air, the gesture greyed out with its reason.
- **Tests**: `PlaylistEditRulesTests` (pure rule: 20 s, committed line, ASSIST, pause, fixed and soft time, fixed time overrun in LIVE and fired
  fixed times, fixed-time command, skip, break in both directions and started break, imminent fixed time, `Apply` under the lock; real engine in
  simulation: removal of the armed next line requested at 25 s, 20.5 s, 19.5 s, 200 ms and 20 ms from the segue, accepted then applied or refused,
  with no silence or track removed from the air; AUTO with nothing on the air; LIVE and AUTO not started with an overrun flash), `ApiServerTests`:
  `Live_edits_of_the_air_playlist_are_guarded_and_audited_by_name` (refusal, readjustment, removals, insertion, named audit of a spot) and
  `Live_edits_are_refused_on_a_line_that_leaves_within_20_s_or_is_committed_on_the_real_automation` (the server's real automation: "20 s" and
  "committed" refusals of `Remove`, `SkipNext` and `MakeNext`, distant removal accepted, audit).

## Addendum of 2026-11-15 (continued) — insertion goes through the live guards

- **Finding** (probe on the real engine, review of slice B): the `Insert` command escaped the guards. A on the air, B committed: inserting X at the
  first upcoming place made X play before B. Inserting after a line of a break cut the break: music fell between two spots.
- **Rule** (`PlaylistEditRules.EvaluateInsert`, same shared file): the requested index (counted in the whole list, never before the first pending
  line) is **readjusted towards the end**, never refused, until nothing moves any more:
  1. if a committed line, or one that starts in less than 20 s (same conditions as the rest), remains at that index or after it, the line goes
     **just after the last** of them: "placé après « B », qui est déjà en train de partir à l'antenne" or "…, qui part dans moins de 20 secondes";
  2. an index **in the middle of a break** (previous line and next line of the same break, the break started or not) goes **after the break**:
     "placé après l'écran « … » : un écran ne se coupe pas". The index at the start of a break (in front of its first spot, not yet started) does not
     move;
  3. an index just in front of a fixed time **that the engine will fire** and that starts in less than 45 s goes after it: "placé après l'heure fixe
     « … », qui part dans moins de 45 secondes". A "Commande" line does not count.

  The readjustment is safe: it only advances the index, nothing that was in the playlist moves, and the inserted line starts after what is already
  committed. The acceptance message states the last readjustment (null otherwise).
- **Atomicity**: `PlaylistEditRules.ApplyInsert` chooses the index and inserts under the playlist lock through the new shared method
  `Playlist.InsertAt(entry, place)`.
- **Server**: the `Insert` command (`AirCommands`, `ServerActionHost.InsertByOperatorAsync`) goes through the rule, at the given index (library item)
  as well as at the `Top`, `Next` and `End` positions. The insertions of scheduled action lists, of hours (`InsertHour`, `InsertHourNext`), of the
  filler and of the fallback do not go through it: they play as before.
- **Recycle** (review of `d22a36b`): putting back as next the copy of an item already played is an operator insertion at the first upcoming place. The
  `Recycle` command therefore goes through the same rule and the same readjustment (`Playlist.RecycledCopyOf`, a new shared method, then
  `PlaylistEditRules.ApplyInsert`): never in front of the committed next line, never between two spots of a started break. `Playlist.Recycle` remains,
  with no guard, for the other callers.
- **Context read at the right time**: `ServerActionHost.InsertByOperatorAsync` receives `engine.EditContext` (a function) and reads it only once,
  after reading the item in the database and just before inserting under the lock: the air state judged is not as old as the request.
- **Deliberate choices, outside the guards**: `PlayNow` ("ON": the line becomes next and starts at once, locked in AUTO) and "Charger une heure"
  ("Load an hour", `LoadHour`, `Playlist.InsertHourNext`: the hour starts as next, in front of what remains) **deliberately** put lines in front of
  the next one. These are explicit transport or scheduling gestures, which replace what follows instead of slipping into it: readjusting them would
  empty them of their meaning. The already armed next line is then released or cut by the engine as before (`ReclaimFor`, PLAY NEXT fade). The
  insertions of hours (`InsertHour`), of the filler, of the fallback and of action lists do not go through the rule either.
  `ServerActionHost.InsertMediaAtAsync` (shared `IActionHost` interface) no longer has a remote control caller: it remains, with no guard, documented
  as such.
- **Audit**: `air.Insert` keeps its text, followed by the readjustment message ("Insertion de « … » …, avant « … » — placé après l'écran « … » : un
  écran ne se coupe pas").
- **Tests**: `PlaylistEditRulesTests` (insertion in front of a committed line or one less than 20 s away → just after it, distant insertion
  unchanged, middle of a break → after the break, start of a break unchanged, started break, imminent fired fixed time → after it; real engine:
  insertion at the first place requested 200 ms from the segue → after B, B starts at 30 s then X, with no silence; at 5 s → in front of B);
  `ApiServerTests` (`An_insertion_never_splits_a_screen_and_the_audit_says_where_it_went`, and on the server's real automation: insertion in front of
  the starting next line → just after it). Both API tests fail without the fix.
- **Tests (review of `d22a36b`)**: `PlaylistEditRulesTests.A_recycled_copy_goes_through_the_insertion_guards` (copy readjusted after the committed
  next line, after a started break), `ApiServerTests.Recycling_never_drops_the_copy_between_two_spots_of_a_started_screen` (fails without the fix),
  `ServerActionHostTests.An_operator_insertion_reads_the_air_state_after_the_database_and_just_before_inserting`.

## Addendum of 2026-11-16 — voice-overs placed by the operator, recycle audit, action lists

- **Voice track placed in the on-air playlist** (`POST S/voicetracks` with `playlistEntryIdBefore` or `playlistEntryIdAfter`): it bypassed the guards
  (`AirCommands.InsertAfter` / `InsertBefore`) and could go in front of the committed next line, or in front of a line starting in less than 20 s. A
  voice is **bound to its neighbour** (it announces B, or follows A while revising its markers): readjusting it would detach it from what it
  announces. It is therefore **refused**, not readjusted, wherever an insertion would be readjusted: in front of a committed line or one starting in
  less than 20 s, in the middle of a break, just in front of a fixed time fired in less than 45 s, after a line already passed. New shared method
  `PlaylistEditRules.BoundInsertRefusal` (the studio app copies it). The server pre-judges before saving the WAV (409 "voice track non posé", nothing
  is written), then judges again under the playlist lock at placement: if the air moved on during the upload, 409 as well, the voice stays in the
  library and nothing is inserted (nor the previous line's markers revised). Both refusals are audited as failed `vt.register`, with the reason. A
  voice aimed at an unknown line, or "before" a line that has already left, behaves as before (added at the end, or only recorded).
- **Recycle audit**: `air.Recycle` is audited like the other editing gestures ("Recyclage de « … » … · ligne n° N, copie ligne n° M, avant « … » —
  placé après …"), refusals included.
- **Deliberate choice, outside the guards**: **action lists triggered by hand** (studio app button, shortcut, GPIO input) insert their lines without
  going through the rule, like scheduled action lists. These are automatisms prepared in advance by the radio, whose effect must be the one that was
  configured (a jingle at this place, a stream as next): a silent readjustment would change the meaning. Whoever prepares an action list chooses
  where it inserts.
- **Tests**: `PlaylistEditRulesTests.A_voice_track_is_refused_where_an_insertion_would_be_moved`;
  `ApiServerTests.A_voice_track_is_refused_in_the_middle_of_a_screen_and_posed_in_front_of_it`, the voice in front of the starting next line on the
  server's real automation (`Live_edits_are_refused_…`) and the recycle audit (`Recycling_never_drops_…`): all three fail without the fix.

## Addendum of 2026-11-06: changing air within the same process — studio app side

The studio app changes station and mode from its title bar, without going back through the login. Closing a session in local studio mode first hands
the air back to the server (`ClientSession.ReleaseAirAsync`): the server resumes at the current time without waiting for the end of the lease. The new
session is prepared before the old one closes, and changing station always opens in remote control. An air is therefore never taken, nor lost,
without a confirmed gesture.

## Addendum of 2026-11-15: live playlist editing from the Antenne screen (studio app)

Presenters want to touch up the playlist during the air without changing page. **No toggled edit mode**: the gestures are always available and are
protected by the guards of the shared rule, the transport lock in AUTO and the confirmation of destructive gestures.

- **Ajouter un élément…** ("Add an item…") (Insert, the line menu, a single discreet "+" button in the playlist bar): a library search on top of the
  air screen (`PlaylistAddPickerViewModel`, modelled on the sound picker of the cart wall; the server searches, one page arrives). The item goes
  **just after the line chosen** at opening, at the end of the playlist with no line chosen, through the existing insertion (`InsertAtAsync`, `Insert`
  command with `Index`). Under the search, Space, Del, Insert and Ctrl+↑ ↓ do not act on the playlist; FADE, STOP, carts and modes go through. A typed
  search that has not come back yet inserts nothing.
- **Ctrl+E from the Antenne screen edits the line's markers**, no longer those of the library item: `PlaylistLineCueStore` reads the waveform and the
  automatic markers of the item, shows what the line plays, and saves through the `SetCues` command. The item details (`PUT /api/media/{id}/cues`)
  are only written if "Enregistrer aussi dans la médiathèque" ("Also save to the library") is ticked (unticked at every opening); a refusal of the
  line writes nothing into the library. The mix editor is put forward in the line menu ("Enchaînement avec la suivante" ("Segue with the next one")).
- **Guards**: the `PlaylistEditRules` rule (shared file) judges each gesture. The studio app applies it twice: in `MainViewModel` to grey out the
  gesture and say why (button and menu tooltip, banner when the key is pressed, a "Dépôt refusé : …" ("Drop refused: …") label on the targeted line
  during a drag, then a banner on release), and in `LocalAirController` when the local studio holds the air (refusal by the studio app's engine,
  `AutomationEngine.IsCommitted` included). Connected to the server, it is the server that decides; the studio app only announces, with a start
  estimate (backtiming displayed), the refusal the server would give. The local studio judges and applies under the playlist lock
  (`PlaylistEditRules.Apply`, like the server since review 1). The studio app's pre-judgement gives the rule the real nature of each line (a Commande
  makes neither a start nor a barrier) and the start time already advanced from the anchor. `HardTimesFire`: true in AUTO once the air has started,
  false in LIVE; in ASSIST, the setting of the engine holding the air (local studio, demo); connected to the server, the contract does not carry it:
  the studio app then pre-judges nothing and shows the server's reason (`MainViewModel.AssistHardTimesProbe`). "Jouer ensuite" and moving a fixed
  time are only refused if it is fired, a soft time only in AUTO once started; the skip of the next line refused by the server is shown with its
  reason like any refused command.
- **Review 1 (2026-11-15)**: insertion follows the rule's insertion guard (`EvaluateInsert` for the pre-judgement of "Ajouter un élément…",
  `ApplyInsert` under the lock in `LocalAirController`, same rule as the server): never refused, readjusted after the line that starts, after a
  break, after an imminent fired fixed time; the readjustment notice (the server's or the engine's, otherwise the studio app's) is written in the
  banner (`IAirController.LastNotice`). The studio app only believes itself "started" if a line is on the air; **PRÊT** ("Ready") is only displayed
  when the studio app knows its decks (`HoldsAirProbe`); the guards are computed in one pass (a single playlist judged, only the nearby lines judged:
  1 ms for 420 lines, against 41 ms).
- **On-air status chip** on the upcoming line, in capitals and always written: **PART** ("Leaving": committed, or estimated start in less than 20 s:
  neither removal nor move), **PRÊT** (loaded on a deck), **SUIVANT** ("Next": the next one, not loaded yet).
- **Rejected**: a toggled edit mode (one more step under pressure, and a forgotten open mode); an extra editing toolbar (the page stays readable: a
  single "+"); a shortcut for "Recharger" ("Reload") (slice D).
