# ADR-0011 — Music scheduling: clocks, weekly grid, rotation, hourly LOG

**English** · [Français](0011-programmation-musicale.fr.md)

**Status**: Accepted (2026-09-21)

**Decisions**:
- **Model**: a *clock* is an ordered series of slots (`Pick` = one item from a source, `Item` = a fixed item, `Template` = the slots of a
  music template, `Marker` = fixed time / soft time at an offset, `Fill` = fill up to the next marker). A *source* = a category (with
  subcategories) and/or a virtual folder (with its subtree) + year, energy, genre and mood filters. The *weekly grid* assigns one clock per
  weekday × local hour; *date exceptions* (whole day or a specific hour) take priority. Hours are walked in UTC: the day of a clock change
  counts 23 or 25 hours with no special case.
- **Rotation**: among the candidates that pass the hard filters (dayparts, dates, maximum duration), we keep those that respect the
  title / artist / album separations, the energy flow (never two slow tracks in a row; interleaved imaging does not count) and the
  per-category cap, then we draw at random among the N % **least recently aired**. If nothing passes, the rules are relaxed in fixed steps
  (energy → album → artist ½ → title ½ + artist ¼ → everything), and **every step used is a conflict written down** in the report and on
  the line. The history includes the air-check log (as-run), the already scheduled LOG (before *and* after the generated hour) and the pending playlist.
- **Filling**: up to the next marker within the tolerance; if no item fits, we take the one that overruns the least rather than leave a gap
  (a soft marker shifts, a fixed time cuts: never any silence).
- **Hourly LOG** in the database (`LogHours` / `LogEntries`, a frozen copy of the fields, like the playlist) with a JSON conflict report
  per hour. The loader (`LogLoader`) pushes hours into the playlist 2 h ahead, marking the database **before** writing to the playlist (no
  duplicate if the database goes down). A loaded hour is locked: it is edited in the playlist.
- **Editor**: replace (a new draw in the slot's source, rules checked against the rest of the LOG), remove, insert, move, regenerate an
  hour; the fixed time stays attached to the position, not to the moved item. Every edit recomputes the projected times and the duration conflicts.

**Rejected alternatives**: generating directly into the playlist (impossible to review or to regenerate hour by hour); "hard" rules with no
relaxation (an empty hour as soon as a small category runs out); silent relaxation (the air keeps running but nobody knows the separations
are no longer held); purely random selection (uneven rotation) or purely LRU (predictable).

**Measurement**: 20,300 tracks, 24 h generated and persisted in 1.2 s on SQLite (target < 10 s).

## Addendum of 2026-09-23 — readable conflicts (feedback: "we can't make sense of the errors / alerts")

- **Finding**: the conflicts were written for the developer. "RuleRelaxed #29 TWINSBFIT - Strong and Ready : toutes les règles
  ignorées : piste à 60 min (fenêtre 180 min, pénalité 20), titre à 60 min (fenêtre 180 min, pénalité 20), artiste à 60 min (fenêtre 120 min,
  pénalité 35) (1 éligible(s))", "Trou de 2:07 avant l'heure souple 21:46:40 UTC (silence à l'antenne)": jargon (raw kind, step,
  window, penalty), times in UTC in a studio in Paris, and never a word about what to do. The counter "0 erreur(s), 1
  avertissement(s)" did not help either.
- **Decision: three parts per conflict, everywhere.** (1) a short **label** that names the problem, taken from a **single catalogue**
  (`ScheduleConflictText` in Radio.Contracts, by kind × severity: "Rotation assouplie" / "Règles ignorées" / "Écart accepté"
  for `RuleRelaxed` depending on the severity, "Heure trop courte" / "Écran incomplet", "Heure déjà à l'antenne" / "Heure conservée"…);
  (2) a **sentence** written by the server: what happened, in the **station's local time** (never UTC: `HourTiming.Apply`
  receives the time zone, `LogGenerator.Local`), durations in m:ss, tracks named, source named (`MediaCatalog.Describe`: "la catégorie MUSIQUE",
  never "cat 42"); (3) an **advice** (`Advice`): what to do and in which tab, specialised when the server knows more (name of the
  source, kind of marker, ad break), otherwise the catalogue's. The figures (windows, penalties, step, eligible count, offsets, tolerance)
  survive in `Detail`, shown in a tooltip with the raw kind for support. Severities in operator words: **À CORRIGER** ("to fix"; the air
  will have a problem), **À VÉRIFIER** ("to check"; it will play, less well than requested), **INFO** (for the record); `IsError` / `IsWarning`
  unchanged.
- **Contract**: `ScheduleConflictDto(Kind, Severity, HourStartUtc, Position, Message, Advice = null, Detail = null)` — additive, an old
  client ignores the two fields, an old server does not write them and the client takes the catalogue's advice. Two kinds added
  (numeric on the wire, so nothing breaks): `ManualEdit` for the audit notes "Heure modifiée à la main" / "Voice track inséré à
  la main" (which used to pass for "accepted offsets") and `ScreenFull` for the full ad break (which used to pass for a "heure trop longue").
  `PickOutcome` carries the kind of failure (`FailureKind`) instead of a string prefix, and two texts: `Violations` in words
  ("même artiste il y a 34 min (minimum 1 h)", "même titre 20 min plus tard (minimum 3 h)" thanks to the signed `SeparationIndex.NearestOffset`,
  "deux titres lents de suite", "plafond de 2 par heure déjà atteint") and `Detail` in figures; the steps are spelled out in words
  ("séparations réduites : titre de moitié, artiste au quart", no more ½ / ¼). The line's note takes the short readable form.
- **Client**: a single `ConflictRow` view for the Programmation window and the report of the Générer dialog (badge, label + "#n",
  sentence, "→ advice", tooltip); the report is **grouped by label** ("Rotation assouplie ×14", things to fix first, long groups
  collapsed, "Tout déplier") instead of 150 flat lines; summary "24 heures générées, 933 éléments · 2 problèmes à corriger · 5 points à
  vérifier · 1,2 s"; the list of hours shows "1 à corriger · 1 à vérifier" (nothing when the hour is clean); a **"?"** button → `ConflictHelpWindow`,
  the full vocabulary for learning the labels. CLI: label + sentence + advice per conflict, grouped by hour.
- **Rejected**: translating on the client side only (the server knows the source, the marker, the campaign: the sentence has to come from it);
  keeping the figures in the sentence "for experts" (that is exactly what made the text unreadable: they live in the detail);
  a message table per language (a studio has a single language, the catalogue is already the single point); hiding INFO (a conflict
  is never hidden: original ADR).
- **Tests**: a catalogue covering every kind (smoke), generator texts (local time, no "UTC", advice and detail always
  present, sentences for markers and hours), `Explain` in words and in figures, groups and summary of the Générer dialog, row / help /
  group rendered off-screen with the themes.

## Addendum of 2026-09-27 — fixed times and hour insertion (feedback: "the top-of-hour jingles configured at a fixed time must start the playlist at 00:00")

- **Finding** (test server, 25/09, the 17:00, 18:00 and 19:00 UTC hours with a *Hard* top at position 0, loaded at H:55 behind the leftovers
  of the current hour): it was not the scheduling, it was the automation around the fixed time.
  1. **Top never played** (20:54:37 "Durban", 367 s, overruns; 21:00:12 "heure fixe 19:00:00 depassee"): the fixed time was never
     preloaded. At the time, `FireHard` found it outside any player, moved it up to the head, looked for a free slot (A on the air, B and C
     preloaded: none) and started over at every tick until the delay exceeded the top's duration (12 s): skipped.
  2. **Next hour played before its top** (19:58:52 → 19:59:24, eight jingles from positions 2+; "Better Days", end of the hour, never
     played): the backtiming *auto float* (ADR-0008) filled the gap before the fixed time with the short items that followed it and
     moved the item that would have overrun to after it; `FireHard` also re-placed after the top everything that was left in front of it, which
     shifted the whole next hour ("Angèle" at 20:00:05 instead of position 1).
  3. **Top launched 7 s too early** (19:59:46 SILENCE, 19:59:53 "Reprise d'antenne sur TopHoraireReseaux"): the air-safety step
     (`AirSafetyMonitor` → `ServerAirSafetyActions.Resume` → `ResumeAtCurrentTime`) took the fixed time as the "item that should theoretically be on the air"
     (projected time in the future, hence position 0) and started it right away.
  4. **Soft tops** (7 clocks out of 8 imported from mAirList with `StartOfHour Timing="Soft"`): they wait for the current track to end
     (09:01:55); and PLAY NEXT, a file error or the resume could launch a soft hour before its time.
  5. "à venir 0" at the end of the hour and ~17 s of silence before the fallback resume: consequences of points 1 to 3.
- **Decisions**
  - **A. The top starts at the exact time.** The next pending fixed time is preloaded into a player at the latest 30 s before
    (`AutomationOptions.HardPreloadLead`). With no free player, the preloaded player (not yet started) whose item is furthest down the
    list is released for it: its item becomes "pending" again, nothing is lost; never a player that holds a fixed time, nor an armed
    player whose segue falls within 300 ms (it may already be starting). At the time: fade of what is playing (`HardFade`)
    and start. The engine loop wakes at the exact instant (sleep, then busy-wait of less than 40 ms, once per fixed time);
    `StartedAtUtc` is the audio thread's timestamp brought back onto the engine clock. Measured in test: start within ±20 ms of HH:00:00 (audio
    period of 10 ms). "No player" no longer leads to "fixed time overrun": at the time, a player is taken (released, or a fade cut dry
    at the next tick if all three are playing). During a segue, the item "on the air" is the one coming in, not the one going out.
  - **B. Nothing after a pending top plays before it.** The first pending fixed time in the list is a barrier: only what precedes
    it (and it) is preloaded; neither the segue, nor the resume after a gap, nor the resume at the current time (hence the server's fallback
    resume), nor PLAY NEXT in AUTO start a fixed or soft time before its time. PLAY NEXT in AUTO in front of a top not yet
    due cuts the current item and lets the filler fill in; in ASSIST / LIVE, PLAY NEXT stays free and takes priority (unchanged).
    **End of the auto float**: `Backtiming` no longer reorders anything, the playlist order is authoritative; it announces what will not start
    before the fixed time (`Overflow` conflict: "il sera sauté à l'heure" or "inséré à la main, il passera juste après") and the cut of the
    last item started before it (`Truncation`), in the station's local time (`BacktimingOptions.TimeZone`).
  - **C. Gap before the fixed time: a filler, not silence.** As soon as a gap of at least 3 s (`GapFillMinimum`) is foreseen and starts
    in less than 30 s, the engine asks `AutomationEngine.GapFiller` for an item, inserts it just before the fixed time (origin
    "bouche-trou", note "bouche-trou avant l'heure fixe 21:00", incident "Trou de 0:42 avant l'heure fixe 21:00 : bouche-trou « … » ")
    and segues it like a normal item; the fixed time cuts it with a fade. On the server side, the source is **that of the fallback fill**:
    `ServerAirSafetyActions.PickGapFillerAsync` → `ServerActionHost.PickGapFillerAsync`, the same pool as `InsertFromSource` and as
    the anti-silence (`SourcePoolAsync`: `--emergency-category`, otherwise the whole library, least recently aired, excluding pending
    lines); the shortest that covers the gap, otherwise the longest (the engine asks again, eight at most per fixed time) — **source
    replaced on 2026-09-29** (short fillers, music of the hour, music only: see the addendum below). A filler that
    was not used is removed at the time. A gap under 3 s: a short silence is accepted. AUTO only; in local studio mode, no source: the
    gap stays a silence, but the top never starts early.
  - **D. Leftovers from the previous hour: skipped.** At the fixed time (and at resume when it is already due), the lines still pending
    in front of it are skipped (skipped status, note "sauté : heure fixe 21:00" in local time, skip event, one summary incident)
    instead of being re-placed after it. Exceptions, which pass just after the fixed time in their order: **manual insertions**
    (new marker `PlaylistEntry.Origin` = `Manual`, set by the `Insert` command and by a studio app's drag and drop, the drop of a voice
    track, recycling, insertions in local studio mode) and lines with a later imposed time. "Commande" lines stay (they
    run at the start of the fixed time). The marker (`Origin`: other, LOG, manual, filler) and the original LOG hour
    (`LogHourUtc`) are persisted (`PlaylistEntries`, migration `PlaylistOrigin`) and exchanged (contract 1.4, optional fields `origin`,
    `logHourUtc`): a studio that takes the air keeps the manual insertions.
  - **E. The loaded hour is inserted in its place.** `Playlist.InsertHour` (used by `LogLoader`, hence also by "Charger l'heure
    suivante"): before the first pending line scheduled later (later LOG hour, or an imposed time outside the LOG from the end
    of the hour), otherwise at the end of the list, never in front of what is playing or has played; the lines with no time already pending (insertions, fallback)
    stay in front; an event with an imposed time inserted early within the hour is filed among its lines at its time (otherwise rule D
    would skip the half hour that precedes it). Idempotent: state in the database, hour already present in the playlist (same `LogHourUtc`), and only one
    load at a time (button and periodic load go through the same gate). Default horizon raised to **15 min**
    (`--horizon`, `LogLoader.DefaultHorizon`): the next hour arrives around H:45 (instead of H:55, ADR-0020), well before the preload.
  - **F. Start-of-hour soft = Hard in the playlist.** At load time (`SchedulingMapping.ToPlaylistEntry(ligne, heure)`), a *Soft* item
    whose imposed time is the start of the LOG hour becomes *Hard*: the top starts at 00:00. Clocks and LOG in the database unchanged
    (log file: "repère souple du début d'heure joué comme heure fixe"). *Soft* items within the hour keep their meaning (after the current
    track) but never start before their time.
- **Rejected**: launching the top early to fill the gap (already rejected by ADR-0008: a top at 59:40 is worse than a gap); keeping
  the auto float "within the hour" (it is what moved the next hour's jingles forward; a filler is explicit, marked, cut at the
  time); re-placing the leftovers after the top (shifts the whole next hour, which stays late until the next top); a player reserved
  for the top (does not fix two-player studios and hides the problem); converting the *Soft* items in the imported clocks (the operator talks
  about the air, not the clocks; the conversion at load time can be undone in one line).
- **Tests**: the three test-server failures replayed on the real engine (shifted clock, null audio backend) and checked **failing on the
  code from before** ("heure fixe 21:00:00 depassee"; "Sweeper 1" at 20:59:58 before the top; top at 20:59:57.85 on a fallback resume), then
  green; start within ±20 ms, release of the preloaded player, top inserted at the last moment with both players busy, leftovers skipped with
  note and manual insertions kept, filler cut at the time (a single request, even during the segue), short gap without
  filler, PLAY NEXT in AUTO / ASSIST, Soft within the hour never early, three hours in a row (too long, too short, too
  long) with three tops at HH:00:00 ±20 ms and no line of an hour before its top; insertion in its place, idempotence, button /
  timer race, 15 min horizon, start-of-hour Soft converted, marker persistence, filler source. Fixed-time tests in a
  collection without parallelism (20 ms measurements).

## Addendum of 2026-09-29 — filler source (feedback: "lone beds and an hour-long show to plug a gap")

- **Finding** (test-server log, 27 to 29/09): the filler and the fallback resume drew from the same pool,
  `--emergency-category` if passed, **otherwise the whole library**, "least recently aired" first. With nothing configured
  on the test server, never-aired items came first: 8 fillers out of 12 were instrumental "Bed" items at −15 dB
  ("Bed - CUT 005 CAGE (reggaeton) -15db", category "2 HABILLAGE POUR VT") aired on their own; a 39:40 gap before 19:00 was
  "filled" by "LA VOYANCE EM01P2", a 58 min spoken show (kind *Other*); the fallback resume launched "LA VOYANCE EM03P1"
  (1 h) at 18:33.
- **Decisions**
  - **Sources configurable per station, live** (server settings `ServerSettings`, read on every request, like
    `logger.retentionDays:RADIO`): `filler.shortCategories:<STATION>` (comma-separated codes; gaps and gap leftovers under
    60 s), `filler.longCategories:<STATION>` (default: **the music of the current hour**) and `emergencyCategory:<STATION>` (fallback;
    `--emergency-category` of `run` still takes priority). Command-line setting: `radio-server station set <STATION>
    [--filler-short CODES|default] [--filler-long CODES|default] [--emergency-category CODE|default]`, read back with `station show`, summary
    at `run` startup. Default for the short ones: **none** — there is no "filler" kind: `Category.Kind = 4` is *Ad* (Pub),
    mAirList's fillers are filed under the PUB root (folder no. 4); they are configured explicitly.
  - **Music of the hour**: categories of the *Music* lines of the main LOG of the gap's hour (and of the playlist lines that came from
    that hour); with no LOG, categories of the slots of its clock (own source, sequence of the slot or of the grid cell).
    Only categories of kind *Music* count (a clock's imaging is not one).
  - **Selection rules** (filler as well as fallback): *Music* items only — except in a configured short category, where any
    playable item (excluding streams and commands) is accepted —; never Bed, Jingle, Id, Other, Voicetrack, Pub, Flux, Commande; **7 min at
    most** (never a show); never the recycle bin, duplicates or missing files (outside the catalogue); never a category
    whose name or code starts with ">" or with "Z" followed by a separator or a second Z ("Z_HORS_DIFFUSION_COMBLAGE",
    "Z ARCHIVES"; "Zouk" stays airable), subcategories included, **unless it is explicitly configured**; never a line already
    pending in the playlist.
  - **Rotation**: the draw is the scheduling one (`RotationSelector`: track / title / artist / album separations, penalties,
    relaxation steps) over the generation history (as-run, scheduled LOG, pending playlist: `SchedulingService.LoadRotationAsync`),
    completed by the in-memory playlist; every chosen track is entered in the history, the next ones respect their own separations.
    The last step (all rules ignored) is accepted only on the last source ("all the music"), rather than a silence.
  - **As exact as possible, several tracks** (`GapFillPlanner`): at each step, in source order, the shortest that covers the rest
    of the gap ("closest" draw to the remaining duration among the least penalised, the station's random window); failing that, a track
    from the source, and so on until the top: only the last one is cut with a fade by the fixed time. Source order: a leftover under
    60 s goes first through the short ones; then the long ones (setting or music of the hour), the fallback category, all the music.
  - **Engine**: `AutomationEngine.GapFiller` receives `GapFillRequest(Gap, GapStartUtc, HardTimeUtc)` and returns `GapFill(Entries, Source)`;
    the series is inserted in order just before the fixed time (note "bouche-trou avant l'heure fixe 19:00"). If it does not cover the whole
    gap (source exhausted), the engine **asks again** when the remainder approaches (30 s before, eight requests at most per fixed time). Log file and
    incident: "Bouche-trou (musique de l'heure : 2 Superhit / 3 Hit, 12 titres) avant l'heure fixe 19:00 : trou de 39:40 (« … », « … », …) ".
- **Rejected**: keeping "the whole library" as the default while excluding only the beds (shows, voicetracks and out-of-air
  categories would remain possible); a "filler" kind deduced from the category name (fragile: "COMBLAGE" is also in
  Z_HORS_DIFFUSION_COMBLAGE); a single long item cut at the top for a big gap (a 58 min show for 39 min); drawing at random
  without the separations (the same track could come back within the hour); excluding every name starting with "Z" (it ruled out "Zouk").
- **Tests**: the three test-server cases replayed on a library that reproduces them (never-aired bed ruled out, long show ruled out,
  39:40 gap filled by twelve tracks of the hour's music of which only the last one passes the top), short gap → configured filler as
  exact as possible (35 s for 20 s) then two fillers in a row for 50 s, music of the hour drawn from the LOG then from the clock, rotation respected
  (as-run tracks ruled out, the next source completes), settings picked up live (including a configured "Z_" category), pending
  lines never taken again, naming ">" / "Z_"; real engine: series of three tracks segued in order and only the last cut at
  the time, partial series completed by a new request during the first track.

## Addendum of 2026-09-29 — effective air time (feedback: "the hours end before the top, you can hear the filler")

- **Finding** (test server, ~46 h of air until 29/09): 13 gaps, from 9 s to 2:13 ("Trou de 0:13 avant l'heure fixe 17:00", "Trou de
  2:13 avant l'heure fixe 18:00"…), filled by the filler (decision C of 27/09), audible since the end of the auto float. In the
  hours in the database, the sum of the lines' `AirLengthMs` equals `PlannedMs` (08:00 +30 s, 09:00 +24 s, 10:00 +22 s, 11:00 −10 s,
  13:00 −27 s): the generator believed its hours were full.
- **Measurement**: deterministic replay of the air (`AirSimulation`, tests) — the real engine, the real players and the real bus, on a manual
  clock locked to the rendered audio, with no sound card (`AudioEngineOptions.ManualEventPump`, `AutomationEngine.StartStepped` / `Step`,
  internal); an hour replays in ~1 s. Hours generated by the real generator on a realistic station (varied markers: segue and
  fade, no segue, no cue-out, shifted cue-in, segue stuck to the cue-out; jingles with segue at the end, "over the intro", no segue; tops;
  electro tracks of 6 to 10 min), run through the air path (LOG line, playlist line, `InsertHour`).
  1. **The engine does not segue earlier than the plan.** Each line starts at the start of the previous one plus its air time (segue,
     otherwise cue-out; the exit fade starts at the segue and shifts nothing) within one step (20 ms), with no accumulation, whatever the marker
     profile. Actual end = planned end within 0.5 s.
  2. **The offset is in the plan.** The filling stopped as soon as it was within the station's tolerance (30 s) of its target, and
     when the last track did not fit, took "the closest", even if it overran by several minutes. Measured before the fix:
     six hours in a row +1:36.6, **−0:12.1** (12 s gap, the order of magnitude of the test server), +1:30.8, +0:24.6, +1:22.9, +1:12.1;
     single hours "journée" +1:16.9, "électro" +4:22.4, "habillage" +2:00.2, "musique" +0:08.3. A short hour leaves a gap
     before the top; a long hour skips its leftovers at the top (decision D).
  3. **Two engine delays** (never early): a segue reached with no next item ready (three players taken by fade-outs after several short
     items in a row) made the next one wait until the end of the line (+0.5 s to +7 s measured); a soft marker due
     between the segue and the cue-out started at the end of the line (+5 s measured) instead of at its time.
  4. **The studio app projected differently**: "duration − 3 s" (default mix point) for every line, soft markers ignored: its offset from the
     fixed point matched neither the generator nor the engine.
  5. A 2:13 gap is not explained by duration: the engine plays the plan. Lines must be missing from the hour (missing or
     unreadable file skipped, upcoming hooks not mounted, line interrupted by a restart or a resume: the rest of the track is lost);
     to check in the incidents of 28/09 around 17:57.
- **Decisions**
  - **A. A single truth: `AirTime` (Radio.Automation).** `NextStartMs` (segue, otherwise cue-out, otherwise end of file, bounded; never a
    default mix point), `LineMs` (from the cue-in to the start of the next one, 0 for a "Commande"), `NextStartAt` (start of the next one:
    segued, at its fixed time — anchor included —, or at the earliest at its soft time), `Effective` (start of the next one − start of the line).
    Used by `PlaylistEntry.NextStartMs` / `AirLength` (hence the start point set in the player, the remaining time displayed, the filler),
    `Backtiming`, `MixTransition`, `Candidate.AirLength` (generator), `PlannedEntry.From(ligne)` (the air time is recomputed from
    the markers, never taken from the `AirLengthMs` column), `HourTiming.Apply`, the start of the lines in `LogGenerator`, and the studio app.
  - **B. The generator aims for 60:00 at −5 s / +10 s** (`LogGenerator.FillEarlyMs` / `FillLateMs`), in effective air time, preferably
    a little long: a slight overrun is cut with a fade by the top, a gap calls for a filler. "−5 s" becomes the station's
    tolerance if it is tighter (ad break at 2 s). Same measure for all the filling targets ("up to", next marker, end of the hour),
    minus what the slots that follow the filling will occupy before the marker (fixed items: their air time; hooks: nominal duration;
    draws: median of their source). Far from the end, normal draw; as soon as the remainder is no longer covered whatever track is drawn
    (coverage estimated by the 1st and 9th deciles of the air times of the following sources in the cycle), each draw is chosen,
    **rotation rules respected first** (`PickRequest.AirLengthOk`, `MaxRelaxLevel` 0):
    1) an item that ends 0 to 10 s after the target, otherwise just before, from the turn's source then from the other sources of the block (a jingle
    in place of the last track); 2) a track that leaves a remainder the following sources can finish; 3) if the smallest track of the turn
    would overrun by a lot, a shorter item from another source; 4) the same thing while relaxing the rules (always written down),
    then the track whose end falls closest to +5 s. Within 10 s or less of the target with nothing that ends in the window: stop
    (the filler covers 10 s at most). Measured on 4 clocks × 3 seeds × 96 hours (realistic station): **all hours within
    the window** (−5.0 to +10.0 s, average +4 s), no rule relaxed over the test's 72 hours × 4 clocks; even with jingles
    impossible to separate (120 min for 40 jingles drawn 27 times per hour), all within the window (jingle rules relaxed,
    written down). Generating 24 h over 20,300 tracks: 9.8 s before, 9.9 s after.
  - **C. The engine follows the rule when the next one is not ready at the segue.** A segue reached with no armed next item (event
    `SegueReached` with no player started, in AUTO, outside a requested fade) marks the line; the next one starts as soon as it is due and loaded
    (resume after a gap widened), without waiting for the end of the line: a soft marker starts at its time, an item blocked by busy
    players starts as soon as a player is freed. A fixed time remains a barrier (decision B of 27/09).
  - **D. The studio app (client 0.2.10) projects like the engine**: air time of each line through `AirTime`, soft time awaited,
    fixed time at its time (anchor included); HORLOGES tab (duration of a fixed item, average of a category) and cue editor at the
    same air time. In demonstration with no server, the simulation keeps its mix point 3 s before the end.
  - **E. Hours already generated: no automatic regeneration.** The change applies to hours generated after the deployment;
    the hours in the database keep their lines (±30 s as before, gaps filled by the filler). For future hours, on the
    test server, after deploying the server:
    `radio-server program generate RADIO 2026-09-30 48 --keep-manual` (48 hours from 30/09 at 00:00 Paris time; without `--keep`,
    which would keep all existing hours; `--keep-manual` keeps the hours edited by hand). For the rest of the current
    day: `radio-server program generate RADIO 2026-09-29 24 --keep-manual`. Effect on the hours already loaded into the playlist:
    **none** — they are locked (warning "déjà chargée dans la playlist d'antenne : elle n'a pas été regénérée") and
    end as planned; past hours not loaded are regenerated with no effect (never loaded). The ad breaks (`--list`) are
    regenerated the same way if needed.
- **Rejected**: restoring the auto float (it hid the plan's error by playing the next hour early); a default mix point of
  3 s on the engine side (with no segue, nothing must overlap); tightening only the tolerance to 5 s (the "closest" still overran by
  several minutes); a fourth player (changes the studio app's decks, does not fix the plan); regenerating the hours in the database automatically
  (never change the scheduling behind the operator's back).
- **Known remainder**: an item blocked by three busy players starts as soon as a player is freed (end of the first fade), not at the exact
  segue; upcoming hooks count their nominal duration (8 s per track) until they are mounted; a file shorter than its cue-out
  ends before its segue (library data, not a duration issue).
- **Tests**: `AirTimeSimulationTests` — an hour generated then replayed by the real engine for four clocks (music only, music and
  jingles, electro with long tracks, chained imaging): actual end = plan within 1 s and within the top's window, each line within
  1 s of its time; **six hours in a row** with loading at H−15: no gap over 10 s before a top, no delayed top
  (+20 ms, one step), actual end = plan; missed segue (the next one starts at 17.3 s instead of 24.3 s); soft marker during the outro (65 s instead of
  70 s). **Checked failing on the code from before** (offsets above), green after. `AirTimeTests` (rule), generator (window
  over 72 hours × 4 clocks with no relaxed rule, segue rather than cue-out, reserve for the closing jingle, same rule as
  backtiming), selector (air-time filter and relaxation cap), studio app (projection at the segue, soft marker awaited,
  offset from the fixed point; duration of an item in the clock editor).

## Addendum of 2026-09-30 — complete hour, ad breaks included (feedback: "playlists that stop at 52, we really need 1 h of total airing")

- **Finding** (test server, 22 to 30/09): three causes combined, none in the track durations.
  1. **Ad breaks never generated**: the separate lists `PUB15` ("Ecran pub H15", target 95 s) and `PUB45` (80 s) only had hours for
     22 and 23/09. The Programmation window and `program generate` only generated the main list (until 30/11):
     since 24/09, at every :15 and :45, "InsertList : liste « PUB15 » inconnue ou sans heure planifiée" and no ad break on the air.
  2. **Main hours full without the ad breaks**: planned at 60:00 (17:00 → 60:10, 18:00 → 60:01) without reserving their place; with
     the ad breaks inserted, the hour would have run ~63 min and the top would have cut the last track; any reservation with no ad break inserted left
     a gap ("Trou de 2:46 avant l'heure fixe 18:00", filled by the filler).
  3. **Nothing generated by itself**: a 5-day gap (26 → 30/09) left the air with no LOG.
  And on screen, the last line of the hour could start at H:52 ("Freeze", Kygo, 7:55, start 01:52:00) with no column saying
  it ended at 01:59:54: hence "the hour stops at 52".
- **Decisions**
  - **A. "Générer une période" = all the lists**: service (`GenerationOptions.AllLists`), API (`GenerationRequestDto.AllLists`;
    when absent, the main list means all the lists: a 0.2.10 studio app benefits), CLI `program generate` except `--list X`, studio app
    "GÉNÉRER LA JOURNÉE" on the main list and "Toutes les listes (écrans puis principale)" in Générer…. Order: the ad breaks
    first (list order), then the main list, which reads their freshly generated hours. `--keep` / `--keep-manual` apply to
    all of them. Report: totals and detail per list (`GenerationReportDto.Lists`), conflicts of an ad break prefixed with its name. `--list MAIN`: the
    main list alone. An ad break generated alone (`--list PUB15`, ad break shown in the window, edit of an ad-break hour) **recomputes the
    duration of the main hours** planned in the period (`RetimeMainHoursAsync`: projected times, duration, offset, duration conflicts;
    neither the lines nor the version change).
  - **B. The main list reserves the place of the ad breaks; the event is authoritative** (`ScreenPlanner`, `ScreenBreak`). A list is inserted at
    hour H if one of its active events (action `InsertList`, direct or in a list called by `RunList`) has a nominal time
    in H: that is the hour the action reads. Reserved duration: the planned duration (`AirTime`) of the ad break's hour if it exists (empty =
    nothing inserted, 0), otherwise the list's target `TargetMs` if its grid has a clock at H (ad break not yet generated). Instant: the firing of the
    event (lead included); at a fixed time (`timing=Hard`), the nominal time plus the offset. A list with no event at all is
    never reserved; if it has a non-empty planned hour, the main list says so (new kind `ScreenNotInserted`, "Écran non
    inséré", À VÉRIFIER). An ad break inserted by a "Commande" line of the clock is not reserved (known limit).
  - **C. Each ad break in its place, as on the air.** `InsertList` in Next position inserts the ad break **after the line that follows** the one that is
    playing at the firing (the next one is already preloaded); in Top position, right after the one that is playing; at a fixed time, at its time (what is playing is
    cut). The projection (`HourTiming.Apply(…, screens)`) and the generator apply this rule line by line: the end of the hour reserves
    all the ad breaks (60:00 − 1:35 − 1:20 ≈ 57:05 of main), a marker or an "up to" only those that will pass before it (an
    ad break drawn during the last line before a marker passes after the marker: counting it would make the marker wait in silence). The
    −5 s / +10 s window applies to the **total**; `PlannedMs` and `DeltaMs` count the ad breaks, `LogHourRow.ScreensMs` (migration
    `HourScreens`, contract `LogHourDto.ScreensMs`) keeps the reserved share; conflicts "L'heure planifiée, écrans compris, dépasse 60:00".
  - **D. Engine: an insertion in front of preloaded items takes a player.** Measured on the replay: the ad break inserted at :15 waited
    for the end of a fade (the third player held the next line, already preloaded) and started 3.4 s late, and the whole hour with it:
    +11.1 s at the top instead of the planned +7.6 s. The preloaded player whose item passes latest is now released for the one that
    passes before it (never a fixed time, nor a player armed within 300 ms of its segue; `AutomationEngine.ReclaimFor`). Along the way,
    `InsertList` links the ad break's lines to the real playlist identifiers (it recorded those of the pre-insertion copies: 0).
  - **E. Empty or absent ad break at insertion**: nothing is inserted (empty hour, list with no hour); the reserved place becomes a gap before
    the next top, **filled by the existing filler** (decision C of 27/09, sources of 29/09) and written to the studio app ("trou de 1:35
    comblé par le bouche-trou"). An actual duration different from the reservation (ad break regenerated after the main list) is caught up by the
    recomputation of decision A; an hour already loaded no longer moves.
  - **F. Automatic generation** (`AutoGenerationService`, in `radio-server run`, a background task outside the air loop): every
    night at 03:30 station time, all the lists, from the next hour to the end of D+N (N = 14), **without touching existing
    hours** (`--keep`); logged report (summary, "À CORRIGER" problems one per line); at startup, immediate catch-up if
    the planned horizon is under N days; incident in the studio app (`RaiseIncident`, kind "programmation") if the horizon drops under 7 days (once
    a day) or if a generation fails (retry every 15 min, 8 at most per day). Horizon = end of the main list
    **with no gap** from the next hour (a gap in the middle counts: that was the case from 26 to 30/09). Server settings read on every
    round: `scheduling.autoGenerate.enabled|time|days|alertDays:<STATION>`, `radio-server station set RADIO --auto-generate on|off
    --auto-generate-at 03:30 --auto-generate-days 14 --auto-generate-alert 7` ("default" to go back to the default), read back with
    `station show`; `run --no-autogenerate` for one launch.
  - **G. One generation at a time** (`GenerationLock`): a `scheduling.generationLock:<station id>` row in the server settings,
    created on acquisition (the primary key refuses the second one), deleted at the end; one-hour lease (process stopped in the middle of a generation).
    Studio app: 15 s wait then 409 "génération en cours"; CLI: 2 min; automatic generation: no wait, retry later.
  - **H. Studio app (client 0.2.11)**: **Fin** column (start + air time) and a summary line "Fin de l'heure 01:59:54 · top
    02:00:00" under the last line of the hour (before each top, and under the last loaded line when it ends less than 15 min before the
    top of its LOG hour), completed by the gap ("comblé par le bouche-trou" in AUTO on the server, "avant le top" otherwise) or by the
    overrun "coupé en fondu", in amber outside the top's window.
- **Rejected**: reserving a flat duration per hour (wrong as soon as an ad break is empty or longer); generating the ad breaks in the main
  LOG (ADR-0020: their own edit cycle and reporting); subtracting at each marker the ad breaks drawn before it, without looking at where they
  will pass (first version: wrong when the ad break starts during the last line before a soft marker, the hour waited for the marker); regenerating the main hours
  automatically when the ad breaks arrive (never change the scheduling behind the operator's back: their duration is recomputed, the operator
  regenerates); a system cron (the generation must see the same settings and the same lock as the
  studio app, and raise its incidents in the studio app).
- **Measurements**: 4 clocks × 3 seeds with two ad breaks (95 + 80 s): main between 57:00 and 57:15, total within the window; without ad breaks,
  60:00 within the window. Engine replay of the hour with the ad breaks inserted at :15 and :45 like `InsertList` (JOURNEE, MUSIQUE, HABILLAGE):
  actual end = plan within 0.1 s (+7.7 s, +0.5 s, +2.2 s), each line within 20 ms of its projected time ad breaks included, top at +20 ms; before
  decision D: +3.4 s late per ad break, +11.1 s at the top.
- **Tests**: `HourCompleteTests` (57:05 reservation and 60:00 total ± window, hour with no ad break, ad break generated with no reservation, placement
  Next / Top / fixed time in the projection; `ScreenPlanner`: ad-break hour then target, empty ad break, ad break with no event, lead, fixed
  time, `RunList`, disabled event; engine: ad break inserted in front of a preloaded line started at the segue; replay of three clocks),
  `HourCompleteServiceTests` (all the lists in order and reservation, target then recomputation after an ad break generated alone, ad break not
  inserted, lock taken then released, expired lease taken over; automatic generation on a manual clock: catch-up at startup, nothing at 03:29 and
  run at 03:30, retouched hour kept, horizon incident once a day, lock taken → incident then retry, settings picked up
  live), studio app `HourEndTests` (Fin column and summary line, gap / overrun / window, rendering off-screen in the three themes, PNG).
- **Going live**: section "Heures complètes et écrans dans l'heure" of `docs/guide/administration/mise-en-antenne.md` (ad breaks generated, future main hours
  regenerated with `--keep-manual`).

## Addendum 2026-09-30: an hour always starts at its top

Finding on the test server: the "Start de l'heure" marker had been removed from the "FLUX - General sans info" clock. The hours generated
afterwards had a top with no fixed time (normal `Timing`); when the server restarted at 16:57, the resume launched the 17:00 top three
minutes early. Rule added at load time into the playlist: **the first line of an hour of the main list starts at 00:00 as a
strict fixed time** when the clock gives it no marker (like the start-of-hour soft marker since 27/09). The clocks and
the LOG in the database do not change. Intended consequence: an item that overruns from one hour into the next (an exactly one-hour DJ mix, for
example) is cut with a fade by the next top.

## Addendum of 2026-09-30 — ad breaks in the hour (feedback: "when I generate a day, I don't get the H15 and H45 ad breaks")

- **Finding** (test server): in mAirList, the "FLUX - General sans info" template carries its ad breaks as lines of the hour
  (`AllFromSubPlaylist SubPlaylist=1 Duration=110` after block 1, `SubPlaylist=2 Duration=100` after block 2), filled by the templates
  "PUB - H15" / "PUB - H45": they can be seen ahead of time in the hour and in the playlist. On our side (ADR-0032 import), `AllFromSubPlaylist`
  was only a time reservation and the ad break only appeared at :15 / :45, inserted by its event. The operator then put two **AdBreak** slots
  in the main clock (main list, no label, 15:00 and 45:00 at a fixed time): an AdBreak of the main list only draws the spots reserved for it — none
  (all the campaigns have been over since 21/03/2026) — so nothing.
  Rereading the generator along the way: an empty slot did not set a fixed time, but **a fixed-time slot that produces several
  items gave its time to each of them** (three spots of an AdBreak at 15:00: all at 15:00, each cutting the previous one; same for a
  sequence block or a filling at a fixed time).
- **Decisions**
  - **A. "Écran (liste séparée)" slot** (`ClockSlotKind.ListInsert` = 7, `ClockSlot.LogListId`, migration `ScreenSlots`, contract 1.5):
    when a main hour is generated, the lines of that list's hour — generated just before (all the lists, ad breaks first) —
    are copied to this place, in order, each marked with its list and the group name (`LogEntryRow.ScreenListId` / `ScreenName`,
    `SourceLabel` kept). The first takes the slot's time (Hard: the ad break starts on time, what is playing is cut with a fade; Soft: not
    before); with no time, it follows the previous line (like the mAirList container after the music block). Only in a clock of the
    main list, once per list (explicit refusal otherwise; also a refusal for a slot with no list, which is what a 0.2.11 studio app would send).
  - **B. The ad break's hour is integrated** (`LogHourRow.State` = 2): the `InsertList` event at :15 / :45 does not insert it a second time
    — it counts the ad break's lines already in the main hour (same hour) and returns that number with no error; a state 2 with no copy
    (inconsistent) is inserted as before. `ScreenPlanner` no longer reserves an integrated ad break and no longer calls it "not inserted". A main
    hour regenerated without the slot (or imported) gives the ad break back to its event (state 0).
  - **C. Copies follow their ad break**: an ad break regenerated alone (`--list PUB15`, main hours kept by `--keep` / `--keep-manual`)
    or edited updates its copy in the planned main hour (in place of the first copy, same fixed time), without changing its
    other lines or its version (`RetimeMainHoursAsync`); ad break gone, empty or already past: copies removed without carrying their fixed time
    over to another line (conflict "Écran non généré"). An ad-break line cannot be replaced, removed or moved in the main
    hour ("modifiez-la dans la liste de l'écran"); an insertion in the middle of an ad break goes after it. Deleting a list removes
    its copies and its slots.
  - **D. Time of the hour**: the copied lines are lines of the hour (`AirTime`), the target stays 60:00 at −5 s / +10 s in total.
    A bounded filling ("Bloc 1 jusqu'à 14:30") immediately followed by an Écran slot at a later fixed time (15:00) **aims for the ad break's
    time** (otherwise a gap stayed in front of it); a filling's reserve counts a chained ad break that follows it. Ad break not generated at
    this hour: warning ("Écran non généré"), empty hour: information ("Écran vide", new kind `ScreenMissing` = 14);
    the ad break then keeps its event reservation.
  - **E. A slot's time for its first item only**: an AdBreak, a sequence block, a filling or an ad break at a fixed time
    gives its time to its first item, the following ones segue. An empty slot (AdBreak with no reservation, absent ad break) sets
    no time on any line (never an orphan marker that would cut the current track in the middle of the hour); it remains a target for the
    filling that precedes it (the blocks keep their structure). Advice for the empty main-list AdBreak at a fixed time: use an
    "Écran (liste séparée)" slot.
  - **F. Air**: the loader brings the ad breaks' lines along with the time (note = the list's code like `InsertList`, `Screen` field =
    name of the ad break on the playlist line, persisted) and loads the ad break's hour (state 1, each line linked to its playlist line:
    the as-run goes up to the ad break). `InsertList` also sets `Screen`: ad breaks inserted by event are grouped the same way in the studio app.
  - **G. Studio app (client 0.2.12)**: LOG tab and air playlist, lines of an ad break grouped under a non-playable band "ÉCRAN PUB H15 ·
    1:35" (primary text, bar and rule in the ad colour, ad rule on each line of the group); hour summary "2 écrans intégrés
    02:55"; REMPLACER / RETIRER / DÉPLACER greyed out on an ad-break line with a reminder of where to edit it; "INTÉGRÉ" state of an
    ad-break hour; HORLOGES tab: "+ Écran (liste séparée)", list chosen in the row, estimate = the ad break's target duration, the block
    before aiming for the ad break's fixed time as in the generator.
  - **H. Test server**: `radio-server clock screens RADIO [--from-mairlist --source …] [--dry-run]` (`ScreenSlotConverter`) converts the AdBreak
    items of the main list with no campaign into Écran slots pointing to the list of their minute (in the pilot station's database 15 → PUB15, 45 → PUB45; mapping adjustable since 2026-10-30, see
    `docs/migration-mairlist.md`; time and timing kept) and,
    with the original mAirList database, adds to the imported clocks with no Écran slot a chained slot after the block that preceded each
    `AllFromSubPlaylist`; the other slots and the clocks already equipped do not change; line-by-line report. Procedure: `docs/migration-mairlist.md`.
- **Rejected**: generating the ad breaks' spots directly in the main list (ADR-0020: edit cycle, filling and reporting
  specific to ad breaks; campaigns reserve an ad break); keeping the reservation alone and "displaying" the ad break in the studio app with no line (the
  air playlist would still not have it ahead of time); disabling the ad-break events automatically (a clock with no slot, or an ad break
  generated after the main one, still go through them, and they never double); converting every main-list AdBreak without looking at
  the campaigns (a reserved AdBreak is intended); giving the time of an empty slot to the next item (that is the orphan marker).
- **Tests**: `ScreensInHourTests` (copied lines in the right place, first at exactly 15:00, block before aiming for 15:00, total within the
  window for three seeds; chained ad break behind the block; ad break not generated / empty; ad break already past not copied; empty AdBreak at a
  fixed time with no orphan marker; spots of a reserved AdBreak chained; `ScreenPlan` with no reservation nor "not inserted" for an
  integrated ad break; copies refreshed with no orphan time; **engine replay**: ad break at 15:00 and 45:00 within 20 ms, next top at HH:00:00),
  `ScreensInHourServiceTests` (all the lists: copies, state 2, 60:00; list with no slot → event and reservation; ad break regenerated or
  edited alone → copy up to date; clock with no slot → ad break given back to its event; ad-break lines not editable, insertion after the group,
  import; loader: group, note, ad-break hour loaded and linked; clock validation; deletion of a list; `clock screens` on
  the test server's clocks and a simulated mAirList database, simulation, rerun with no duplicate, AdBreak kept if campaigns reserve the
  main list), `ServerActionHostTests` (InsertList does not double an integrated ad break, state 2 with no copy inserted and grouped, action engine with no
  error), `MairListImporterTests` (`AllFromSubPlaylist` → Écran slot), studio app `ScreenGroupsTests` (headers of the LOG tab, commands and
  reminder, INTÉGRÉ state, grouped playlist and server 1.4 with no group, clock editor: add / edit / save / remove / refusal,
  time counter; three-theme smoke and PNG `log-ecran-h15-1600x900.png`, `log-ecran-h45-1600x900.png`, `playlist-ecran-1600x900.png`).

## Addendum 2026-10-01: "Charger l'heure suivante" never skips days

Finding on the test server: on 26/09, during the scheduling gap from 26 to 30/09, the "Charger l'heure suivante" button loaded the
first planned hour, the one of 01/10 at 00:00. Marked as loaded, it was ignored by the regeneration and then by the automatic
load when its time came: 11 s of silence and a fallback resume at midnight on 01/10. The button now only loads the next hour or
the one after (at most two hours ahead of the current hour) and answers "aucune heure planifiée dans les deux prochaines heures" otherwise.

## Addendum 2026-11-04: an empty hour is regenerated (feedback: "if an hour is empty, it should bring automatic generation back")

Finding on a station created before the import of its mAirList database: the automatic generation run at its creation wrote 14 days of
**empty** main hours (no clock in the grid at that moment). Since the night generation and the load "never overwrite an
existing hour", these empty hours blocked the scheduling for good. On the air, the current hour was empty, and the "Charger
l'heure suivante" button took the hour after the one that was expected.

- **Generation without overwriting** (night, catch-up, `--keep`): an hour of the main list with **no line at all**, neither loaded nor edited
  by hand, counts as missing. It is regenerated if the grid now gives it a clock or a template; otherwise it is not
  touched (no "no clock" error every night for an hour deliberately left empty). The log file says "dont N heure(s) vide(s)
  regénérée(s)".
- **Loading** (H:45 horizon and button): an empty main hour in the window to load is regenerated from the grid just before
  entering the playlist, all lists (ad breaks first), with a 5 s wait lock. One try per hour; if a generation is already running
  elsewhere, retry on the next pass.
- **Not touched**: hours edited by hand, hours already loaded, hours that carry voices. The horizon alert still counts an
  empty hour as planned.

## Addendum 2026-11-04: clear the playlist and load the wanted hour (feedback: "a bulk action to clear and load the hour we want, and the current hour at the current time")

- **Clear** (`ClearPending`, music scheduler): everything still to come goes, the item on the air runs to the end. The **upcoming** hours
  removed this way (no more of their lines in the playlist) go back to "to load": they come back at their time (H:45) instead of
  being lost. The current hour and past hours stay loaded: they are put back with "Charger une heure".
- **Load an hour** (`LoadHour`, music scheduler, contract 1.16): the chosen hour of the main list, loaded or not. An empty hour
  is first regenerated from the grid; nothing is removed from the playlist until the requested hour is playable.
  - **The current hour replaces everything still to come** (feedback: "when we load the current hour, it must override what is already
    in place"): the item on the air runs to the end, then the hour follows. The upcoming hours removed this way come back at H:45.
  - **Another hour** goes next, in front of what is still to come, and replaces only its own lines still to come: never twice
    the same hour pending.
  - **In full**: all its lines, **without fixed times** (out of its place, a top would make things wait or skip); it follows right away.
  - **Aligned on the hour** (`atCurrentTime`): same rule as a mid-hour resume, a line expires when the next one should already have
    started, **at the instant the item on the air gives way** (its start, or its resume, plus its air time; now
    if there is none). Expired lines arrive in the playlist as "skipped" with the note "expiré": visible, never played,
    recyclable. The hour picks up at the line planned at that instant, which starts right away; fixed times further into the hour are
    kept. An hour entirely in the past is refused ("chargez-la en entier").
- The LOG lines follow: loaded (1), expired (3); the hour becomes loaded. The log file says "chargée à la demande (calée sur
  l'heure | entière)" with the number of items replaced.

## Addendum 2026-11-05: remove a whole hour (feedback: "being able to remove a whole hour from the main playlist")

`RemoveHour` (music scheduler, contract 1.17): the **upcoming** lines of the chosen LOG hour leave the playlist, in a single
change; the line on the air runs to the end, the history stays. The other lines (other hours, manual insertions, filling) do not
move.

Unlike "Vider", **the hour does not come back by itself**: it stays marked as loaded. A gesture aimed at a specific hour only makes
sense if it sticks: given back to the automatic load, a nearby hour would reappear within 30 s. The filling covers its slot, and
`LoadHour` puts it back at any time. Nothing to come for that hour: written refusal, nothing moves.

## Addendum 2026-11-05: finishing a block does not bring the same tracks back

Finding on a real station: over 14 planned days, three tracks of a 261-track category aired 64, 54 and 40 times, against 4 on average, always
at the same minute of the hour. Near the end of a block, the generator first took a track that ends exactly within the window: the duration filter
left only the few long tracks, and only the separation (3 h) stopped them.

- **Decision.** To finish the block right away, the track must also be in the least recently aired half of the pool (`LogGenerator.FitOldestShare`).
  Otherwise the block continues normally, with a track that leaves a reachable remainder. The track that ends exactly but has just aired is now only used as a last resort within the rules.
- **Effect.** The hour's precision does not change (window, filler). The last places in a block are spread over the whole pool.

- **Regenerating an ad break.** Its old copies in the main hours no longer count in the separation: they are going to be replaced. Otherwise, every regeneration wrongly reported "Règles ignorées" on ad breaks that do follow the rules.

## Addendum 2026-11-08: regenerate the rest of a loaded hour ("being able to regenerate the current hour, currently a message prevents us from doing it")

**Context.** An hour loaded into the air playlist was read-only in the LOG ("lecture seule ici, elle se modifie dans la playlist
d'antenne"): after fixing a clock, a sequence, a category or the rules, there was no way to let the current hour benefit from the
fix, short of redoing everything by hand in the playlist. "Charger une heure" reloads the LOG as it is; it does not draw it again.

**Decision**: "Régénérer la suite" (contract 1.26, `POST S/log/hours/{hour}/regenerate-loaded`), for a **loaded** main hour, current
or upcoming. Two permissions on the station: `programmation.generer` (it is a generation) **and** `antenne.heures` (the result goes into the air
playlist, like "Charger une heure"); audit `log.regenerate-loaded`, refusals included.

**Principle: the air comes first.** The gesture covers the simple, safe path. As soon as a case falls outside it, **nothing is replaced** and the refusal says what to do,
rather than adding fragile logic. Reducing what gets regenerated is acceptable; a wrong replacement is not.

- **What never moves.** The item on the air, everything already past, and the upcoming lines of this hour, each with its reason:
  - **already preloaded** into a player (status `Loaded`). The engine preloads the following lines into all its free players, not only
    in the last seconds: with three players, the two lines that follow the item on the air, often several minutes. The replay
    (`RegenerateLoadedHourAirTests`) measures it: at 10:12, the rest can only start at 10:20. These lines are never removed from a player;
  - that start in less than 20 s (`LoadedHourRegeneration.ImminentGuard`), or a fixed time within 45 s (`LoadedHourTail.HardGuard`):
    its player preloads it 30 s before and gives it up to no one;
  - **"upcoming hooks"** (ADR-0029) whose editing the engine has started (note "extraits : …", then preloaded edit), **and the tracks
    they announce**, whether the hooks are upcoming, on the air or already past: otherwise the announcement would lie. As long as the edit has not
    started, the line and the tracks are regenerated, and the edit will take the new tracks; skipped hooks announced nothing;
  - what the presenter **added** (insertion, recycling, free voice track: origin "à la main") or **moved** (the LOG order is broken: the
    longest run of lines that stayed in LOG order is kept, the others moved);
  - a line with **retouched markers** (mix editor, VT placed after it: its markers differ from its LOG line), a **recorded
    voice** (voice track line, voice-over) and its **two neighbours** (the voice is set on the end of one and the start of the other);
  - an **ad break already started** or straddling a kept line; an **ad break inserted by its event** (`InsertList`, outside the hour's LOG);
    a line the LOG does not know; the fillers; the **other hours**.

  This is the rule of `ClearPending` / `LoadHour` (the line on the air runs to the end), extended to the presenter's gestures and to what the engine already holds.
- **What is replaced: a single block, up to the stop line.** The rest is the upcoming lines of the hour, coming from the LOG
  (`LogEntryRow.PlaylistEntryId` links each LOG line to its playlist line), that follow one another from the first replaceable one. As soon as
  a line of the hour remains to come after this block, it **stops at the first upcoming line that follows it**, whatever its time (a kept
  line of the hour, a manual addition, a track from another hour slipped into the middle) and whatever has already passed between the two (a
  command at a fixed time executed at its time, a skipped line: with no air time). This is the **stop line** (`LoadedHourTail.StopEntry`):
  it and everything that comes after it in the hour keep their place **and their time**; the preview says so ("La suite s'arrête à 12:41:10,
  avant « … » (ajouté à la main) : les 6 éléments de l'heure qui suivent ne changent pas"). With no line of the hour after the block, a manual addition or a line from a preceding hour that follows it also stops it; a line from a following hour lets it run to the end of the hour.
  *Why*: the first version kept the lines in the middle "at their rank" and drew the clock up to 60:00; a kept line then took
  its time **in addition to** the drawn rest (hour ended at 11:07:03 instead of 11:00:01, two :40 jingles, a fixed-time flash kept and
  drawn a second time). The second version only stopped in front of a line of the hour or an addition stuck to the block: a track from the next
  hour slipped into the middle, or a command already executed between two upcoming lines, let the rest run up to 60:00 over the
  kept lines (end of hour 11:03:53 → 11:39:44). Reserving the time of each kept line in the generator required knowing which
  slot each one answers (a manual insertion has none): not retained.
- **The rest lands right before the stop line, otherwise nothing is replaced.** It starts at the instant when what is playing, and what is kept in front,
  gives way (`LoadedHourTail.ResumeUtc`), and stops at the planned start of the stop line (`UntilUtc`), or at the end of the hour. The
  generator unrolls the clock from the top **dry** up to the start (`ResumePoint.AtMs`: the lines that would start before are the past,
  neither placed, nor counted, nor written in the history), draws the rest, and **stops** at `ResumePoint.UntilMs`: a filling aims for the stop
  if it falls before its marker; nothing starts at the stop or after, **nor overruns it by more than 10 s** (`ResumePoint.StopLateMs`), whether it comes
  from a filling, a Tirage slot, a sequence or an item. Then the rest is put in place in a copy of the playlist: if
  it ends more than 15 s before the stop line or more than 10 s after (`LoadedHourTail.StopShift`, `StopEarly`, `StopLate`), **refusal**:
  "la suite tirée ne tombe pas juste avant « … » (12:24:45) : elle finirait 0:35 avant elle : rien n'a été remplacé. Retirez ou déplacez
  cette ligne gardée, ou régénérez une fois qu'elle sera passée". A clock made of Tirage slots with no filling before the stop line
  is therefore often refused: it cannot adjust its duration. Before a stop, the ad breaks to come by their event are not subtracted from the
  time to fill: the stop is a projection of the playlist that does not count them yet (they will shift everything the same way, old or
  new rest). With no stop, the rest keeps their time for the ad breaks that their event will **still** insert (firing from now on,
  `ResumePoint.NowMs`); an ad break that fires before the resume, during what is playing or the preloaded lines, takes its place at the resume: it
  will pass before the rest, which must leave it its time (otherwise the last track of the hour was cut by the top by 2 minutes). The fixed times
  and soft times of the clock land in their place whatever the actual duration of what has already played.
- **Fixed times; hour played before its time.** An upcoming hour of which nothing has passed yet is drawn from its top and **keeps its top at
  a fixed time**, even with a clock that has no marker at :00 (clocks imported from mAirList, "TOP HORAIRE" as the first item): its first drawn
  line starts at its top at a fixed time, as at load time (the drawn lines are numbered after those of the LOG, the loader's "first line of the
  hour" rule does not see them). In a started hour, only a fixed time **strictly earlier** than the start of the rest (spot or ad break that reopens it)
  loses its time and starts in its turn, without cutting; an upcoming fixed time keeps its own. An hour that plays (or will play) **before its time**
  (loaded "next", without its fixed times) is **refused**: regenerating it would bring it back to its top and its markers and the air would
  wait for the planned time ("l'heure de 13:00 passe avant son heure … : rien n'a été remplacé. Laissez-la jouer telle quelle, ou retirez
  ses lignes à venir et rechargez-la à son heure").
- **Spots, news, ad breaks: never lost, never twice.** The spots and news of the hour's LOG (outside ad breaks) are recognised by their
  **item and their rank** among the occurrences of that item in the hour (the same flash at :00 and at :30: ranks 0 and 1), not by their
  clock slot (slots are recreated each time the clock is saved). Those of the rest must be placed again: not yet
  aired, they are never left "in the past" by the dry unrolling (they open the rest). If the new draw does not place one:
  - the new clock places it **for sure** (fixed item of a slot, spot reserved by a campaign) but not before the stop: a second
    draw keeps its time before the stop (`ResumePoint.StopReserveMs`); if it is still missing, **refusal** ("« Spot » de la suite ne retrouve
    pas sa place avant « … » (12:24:45), la ligne gardée qui arrête la suite : rien n'a été remplacé. Retirez ou déplacez cette ligne gardée…");
  - the new rest places **another spot or another news item of the same category, drawn in the category** in its place (Tirage slot of a
    spot category, rotating promo): that is the category's rotation, not a loss, no refusal;
  - otherwise the new clock **no longer provides for it** (clock modified, or another clock in the grid, without it): **refusal**, with or without a
    stop line ("« Sponsor » de la suite n'a plus de place dans ce qui reste de l'heure (la nouvelle horloge ne le prévoit plus) : rien n'a
    été remplacé ; retirez de la playlist d'antenne ce qui ne doit plus passer, ou vérifiez l'horloge"). Never a spot removed silently.

  All the others (already aired, even ahead of their planned time, on the air, skipped, kept, removed from the playlist) **are never
  drawn a second time** (`ResumePoint.AlreadyThere`, taking no time). An ad break of the hour entirely within the rest is copied
  at its slot (its list is authoritative) and its list lines are linked to the **new** playlist lines (as-run → original list); if the
  new clock no longer copies it (no Écran slot), refusal "ne le prévoit plus"; if it copies it but not before the stop, refusal
  "ne retrouve pas sa place avant…". The separations count what was **really** aired (played or on the air: never a skipped
  or expired line) and what remains in the playlist; the per-category cap (`MaxPerHour`) only counts what passes in the hour; the
  replaced lines leave the history.
- **Preview, token, confirmation.** `confirmed: false` writes nothing and says everything: from when and up to where, how many lines, with which
  clock, what stays in place and why (common sentences `LoadedHourRegeneration.Question` / `Detail`), and a **preview token**
  (`previewToken`, "first replaced line-fingerprint"). The fingerprint covers the hour, the version of its LOG, the clock and the sequence of the
  grid, the end of the rest, the stop line and the lines of the hour after the start of the rest that are kept by a gesture or a rule (addition,
  move, retouch, voice; with their "gesture" reason, even once preloaded). What the mere passing of time moves (line on the
  air, preloaded or imminent lines in front of the rest, hook editing, ad break started) does not enter it. The studio app sends this token back
  with the confirmation, which is refused (`LoadedHourRegeneration.PreviewChanged`), nothing moves, if the fingerprint has changed (line retouched,
  added or moved, clock saved again) **or if the rest read again starts before the first replaced line of the preview**: an insertion
  in front of the rest (by hand, or an ad break that fires between the preview and the confirmation) makes the engine give back the player of a preloaded line,
  which becomes replaceable again; a line shown as "kept" in the preview is never replaced at confirmation. Only a shift toward the
  back (a segue: the rest starts later) is accepted, and the confirmation restarts from the instant read again (`Splice` always checks
  the playlist read again). With no token (direct API call): no comparison. The preview does not run the draw (no lock, no wait): a
  rest that does not land right, or a spot that does not find its place, are only discovered at confirmation, refused in plain words.
- **Locks and instant.** The read is done under the loader's lock (`LogLoader._gate`), "now" read again **once the lock is taken**. The
  draw is done **outside this lock** (the station's loop, H:45 load and fillings, does not wait for a draw) and under the generation lock
  (5 s wait, 409 otherwise: never together with the night generation or another studio app). The replacement takes the loader's lock again,
  reads "now" again, rechecks that no studio has taken the air, and only happens if nothing has moved: the hour's LOG at the same version and
  still loaded, the rest still in the same place with the same lines, each still pending (not preloaded in the meantime) and
  **identical** (fingerprint: item, file, markers, fade, voice-over, ducking, imposed time, origin, LOG hour; edit note for
  hooks), same stop line (the same first upcoming line after the rest), nothing slipped in front, no hook editing started in front of
  the rest, same line on the air, start of the rest shifted by 2 s at most (`LoadedHourTail.MaxShift`). Otherwise refusal, nothing has changed. The
  replacement removes and adds **in a single change** of the playlist.
- **The playlist, then the LOG, with no cancellation between the two.** Once the playlist is modified, the LOG is written whatever happens to the request
  (`CancellationToken.None`), and even if a playlist subscriber throws an exception: replaced lines removed, rest loaded (state 1,
  linked to its playlist line; empty voice track slot removed as at load time, with its incident), order = what is no longer to come
  in the previous order, then what is to come in playlist order; version +1, author and studio app (ADR-0031), clock and sequence of the
  grid, conflicts of the rest and a note "Suite de l'heure régénérée le … par …", **added** to the conflicts already written: the conflicts of the
  played or kept lines stay, renumbered; those of the replaced lines and the duration are removed; among the conflicts with no line, only
  the notes (manual gestures, previous regenerations) stay, the hour diagnostics (campaign not placed, ad break not inserted, empty
  source…) that may concern the replaced rest are removed and recomputed by the new draw for what remains of the hour. The **duration** of
  the hour (`PlannedMs`, `DeltaMs`, overrun or shortfall conflict) is that of the **playlist** as it will play, kept lines
  included, with the ad breaks that their event will still insert at the instant of the replacement (an ad break fired between the read and the replacement
  is already in the playlist: it does not count twice) **placed at their firing instant** like InsertList (at the first end of line after the
  firing; a soft marker absorbs what passes before it, a fixed time does not move; the AfterNext and AtTime placements are projected like
  AfterCurrent: the order may differ by one line, not the duration), and not that of the drawn plan. A LOG that cannot be written afterwards is
  reported (message) without undoing anything on the air: the air is authoritative. The audit is written in a `finally`, failures included.
- **Remote control and local studio mode.** The regenerated playlist is the server's. When a studio holds the air, its playlist is on its studio app
  (copy taken when it took the air, never fed again by the server): the server refuses, in plain words ("l'antenne est tenue par le studio « X » :
  … Rendez l'antenne au serveur, puis régénérez."), whether the studio is this studio app or another — like `LoadHour`; checked before the draw **and**
  at the replacement. Server with no automatic load (`--no-autoload`): written refusal.
- **Studio app.** In Programmation › LOG, the "Régénérer l'heure" button becomes "Régénérer la suite" on a loaded hour that is not past;
  it asks for the preview, shows the confirmation (red) written by the server, sends back the preview token, then reads the hour again; a server
  refusal is displayed as is. Greyed out, with the reason: without the "Générer" permission or without the permission to load hours (the missing permission is
  named), or facing a server older than 1.26 ("ce serveur est trop ancien…").

**Known limits, accepted.**
- A kept line in the middle of the hour stops the rest; preloaded lines delay its start by a few minutes; a clock with no
  filling before the stop is often refused. Remove the kept line, or regenerate once it has passed.
- Rank of spots and news: if the new clock adds an occurrence of the same item **earlier** in the hour (one more flash at :05
  when the hour had one at :00, already past, and one at :30, to come), the ranks shift: the added occurrence, before the resume, takes the
  rank of the :30 flash and opens the rest, then the :30 one passes too. The same flash then passes **twice** in the rest (never an
  already aired line). Rare case (clock modified mid-hour); the preview does not draw and cannot announce it: check the hour's LOG
  after a regeneration that follows a clock change of this kind.
- A spot already aired and skipped by the rest may leave a short gap before a soft marker (the filling that precedes it had kept its
  time for it); the automation's filler covers it.
- The preview is a read: between the preview and the confirmation, the air moves on. If the rest has only slid in time (same lines,
  same order, same clock), the token stays valid and the draw restarts from the instant read again.

**Consequences.** Contract 1.26 on the server side and the studio app side (`LoadedHourRegenerationRequest(Confirmed, PreviewToken)`, `LoadedHourRegenerationDto`
with `UntilUtc`, `Untouched`, `PreviewToken`, `LoadedHourRegeneration.Permissions`). Server: `LoadedHourTail` (read of the playlist, stop,
fingerprints, `StopShift` and replacement, pure), `LogGenerator.GenerateHour(…, resume)` with `ResumePoint(AtMs, MustKeep, Counts, UntilMs,
AlreadyThere, StopReserveMs, NowMs)`, `HourTiming.Apply(…, startMs, measureEnd)`, `SchedulingService.PlanLoadedTailAsync` (and `GridForHourAsync` with
the clock fingerprint), `LogLoader.RegenerateLoadedHourAsync` (clock passed as a function, read again under lock; studio read again at the replacement).
`LogLoader.HandoverUtc` takes the **incoming** line during a segue (two lines "on the air"): an aligned "Charger une heure"
benefits. Tests: `LoadedHourTailTests` (generator resume and stop, nothing in the past in the separations, spot never lost, read of the
playlist and stop, preloaded, upcoming hooks, moved line, ad breaks, replacement, air that moved), `RegenerateLoadedHourTests`
(item on the air, played, manual addition and next hour intact, rest aligned on :20 and :40, LOG and audit, second regeneration, retouched
lines, imminent line, refusal, upcoming hour, per-category cap), `RegenerateLoadedHourReviewTests` (first review: end of hour of
the playlist with kept lines, kept fixed time not removed, top of an upcoming hour, fixed time at the head of the rest, same item in two
slots, skipped line, retouch during the draw, cancellation after replacement), `RegenerateLoadedHourSecondReviewTests`,
`RegenerateLoadedHourEventScreenTests` and `RegenerateLoadedHourStopGeneratorTests` (second review: Tirage slots that overran, track
from another hour and command executed in the middle of the hour, spot followed by a kept line, spot aired early, ad break to come before a
stop, hour played before its time, clock saved again between preview and confirmation, subscriber that throws, studio taken during the draw), `RegenerateLoadedHourThirdReviewTests` (third review, real engine: top
of an upcoming hour with a clock with no marker at :00, event ad breaks fired during the preloaded lines and duration written to the LOG,
spot drawn in a category, token across a segue, conflicts kept, successive regenerations),
`RegenerateLoadedHourFourthReviewTests` (fourth review: fixed spot that the new clock no longer provides for, rest never widened in front of
the preview by an insertion or an ad break, line kept by a gesture that gets preloaded, hour diagnostics recomputed, duration with the ad breaks),
`RegenerateLoadedHourAirTests` (real engine: preloaded intact, segue onto the drawn rest, next top on time),
`ScreensInHourServiceTests` (ad breaks copied and linked to the new lines), API (two permissions, preview with no trace, token, local studio, audit,
station's shared loader). Studio app: `LoadedHourRegenerationTests` (gesture, permissions, server too old, preview, token sent back, confirmation,
refusal, past hour) and `RegenerateLoadedHourTests` (headless: button, confirmation in the window, re-read, API store in front of a fake
server 1.25 / 1.26).

## Addendum 2026-11-09: long generation followed as a background task ("the studio app gives up after 15 s and shows "refusée" while the server is generating")

**Finding.** On 09/11 around 12:28, Programmation › Générer, all the lists from 09/11 to 30/11 (22 days, 515 hours to regenerate, "Écraser les
heures planifiées" and "Garder les heures modifiées à la main"). After 15 s, the studio app wrote in red "Génération refusée : The request was
canceled due to the configured HttpClient.Timeout of 15 seconds elapsing.". The server, for its part, generated everything: 1545 hours (515 × 3 lists) in 64 s,
`log.generate` audit "ok" ("toutes les listes … : 1545 h, 271 erreur(s)"). The message is false and pushes people to run it again.

**Cause.**
- The studio app's API client has a global timeout of 15 s (`ApiClient`, `_http.Timeout = timeout ?? 15 s`); `ApiLogStore.GenerateAsync` made an
  ordinary call on `POST S/log/generate`, which generates the whole period **inside the request**. Past 15 s, HttpClient cancels, and
  `GenerateViewModel.RunAsync` wrote "Génération refusée :" in front of any exception, this English message included.
- The server carried on by chance: the route did not pass `RequestAborted` to `SchedulingService.GenerateAsync` and the audit was written afterwards.
  Nothing guaranteed it or said so. A second generation started during the first one waited 15 s for the generation lock, i.e. the studio app's
  timeout: the studio app would again have written "délai dépassé" instead of "génération en cours".
- A proxy can cut a long request: our Traefik has no read limit, but an ingress-nginx cuts at 60 s by default. A
  synchronous request cannot carry a generation of several minutes, whatever the studio app's timeout.

**Decision: generation followed as a background task (contract 1.27).** Chosen over a simple long timeout, because only it survives a
proxy that cuts, a closed or offline studio app, and gives a true progress.
- **Server** (`GenerationJobs`, like the scans): `POST S/log/generate/jobs` takes the generation lock (5 s wait at
  most, less than a studio app's timeout), starts the generation and returns **202** with its state (`GenerationJobDto`) without waiting for the end.
  `GET S/log/generate/jobs/{id}` reads it again; `GET S/log/generate/jobs/current` returns the one running, otherwise the last one finished (kept one hour),
  **204** with nothing. `jobToken` (chosen by the studio app): the same request sent again returns the same generation (lost response, replay), never a second one.
- **True progress**: hours done over hours to do (hours of the period × lists), current list ("Écran pub H15 (1/3)"), last
  hour drawn, step: read of the grid, the library and the history, **hour by hour** draw, writing of the list (one transaction
  per list, the longest step after the draw), recomputation of the duration of the kept main hours. `SchedulingService.GenerateHeldAsync`
  (lock already held) and `GenerationOptions.Progress`; `GenerateAsync` takes the lock then calls it, nothing changes for the night or the CLI.
- **Never tied to the request**: only the server stopping interrupts it. The current list is then not written (transaction), the lists
  already finished stay, and the error says so ("« Écran pub H15 », « Écran pub H45 » ont été écrites, « Liste principale » n'a pas été modifiée").
  The `log.generate` audit is written by the generation at its end, successful or not (same text as before, duration added).
- **One generation at a time, clear and immediate refusal**: 409 with the stable code `generation_busy` (`ApiErrorCodes.GenerationBusy`) and
  `TrackedGeneration.Busy`: "Une génération est déjà en cours pour cette station : lancée par admin (10.1.2.3) à 12:28:03, 412 heures sur 1545
  (Liste principale). Attendez qu'elle se termine : elle se suit dans Programmation › Générer." For a lock held by the night or the command
  line, the lock's sentence ("génération automatique depuis 03:30:02 UTC"). Same refusal, right away, on `POST S/log/generate`,
  "Régénérer l'heure" (whose lock is now waited for 5 s instead of 15) and the confirmation of "Régénérer la suite".
- **Old route** (`POST S/log/generate`): same queue as the followed generation; a studio app older than 1.27 waits for the end inside the request and
  receives the same report, but the generation runs to the end if it cuts.
- **Studio app**: `ILogStore.TracksGenerations`, `RunGenerationAsync`, `CurrentGenerationAsync`, `FollowGenerationAsync`. `ApiLogStore` starts with a
  token, reads the state again every second (in-memory read), resumes the link when it drops ("Liaison perdue avec le serveur : la génération
  continue de son côté, nouvel essai…") for 10 min, sends the same request again when the response to the launch is lost (1 min). The Générer
  dialog shows a **measured bar** with the list and the hour, can be **closed** without stopping anything (the LOG says so, and reads again at the end), and
  **finds again** on reopening a generation in progress (started by this studio app before a cut or by another), otherwise recalls the last one.
  A 409 during a generation followed by another studio app: it follows it and shows its report ("Génération lancée par mael à 12:28:03, terminée :
  … "), without starting anything again. The LOG's "Générer la journée" follows the same way, in the LOG's bar.
- **What the studio app says**: at the end, the real report (hours generated, grouped conflicts), then the LOG reads the hours again. "Génération refusée"
  only for a server refusal (nothing was started: 409, permissions, invalid request). A generation stopped on the way: "Génération
  interrompue sur le serveur : …" with what is written. When the studio app does not know (no response, link lost for too long, server
  restarted, session expired): never "refusée", an orange message (`TrackedGeneration.Unknown`, `Lost`, `SessionLost`: "Le serveur n'a pas
  répondu à temps : il continue peut-être la génération de son côté. Les heures sont relues ; vérifiez-les dans un instant avant de relancer.")
  and an automatic re-read (LOG hours, dialog preview).
- **Compatibility**: studio app 1.27 facing a 1.26 server: the old route, with a 30 min timeout instead of 15 s (`LegacyGenerationLimit`),
  indeterminate progress; no response, cut or 502 / 504 from a proxy: the "maybe" message above; 409: refusal. Studio app 1.26
  facing a 1.27 server: the old route works as before (same report, same audit), the refusal of a second generation arrives right away,
  and a cut no longer stops anything.

**Rejected alternatives.**
- Only a timeout specific to the call, an indeterminate bar and a correct message: does not survive a proxy that cuts at 60 s nor a closed studio app,
  does not say where the generation stands, and a second generation does not know who holds the station. Kept as a fallback facing a 1.26 server.
- Progress through the station's WebSocket: a generation is followed from Programmation even when this studio app does not link to the air, and
  polling every second (in-memory read) is enough, survives cuts and asks nothing more of the WebSocket. At the end, the `sync`
  message (ADR-0048) already makes the other studio apps read the LOG again.
- Generation state in the database: a generation does not survive a process restart (transaction per list); the in-memory state is enough,
  as for the scans. The lock in the database (one-hour lease) remains the protection between processes.
- Cancelling the generation when the request drops: a generation cut in the middle leaves some lists written and others not. It only stops
  with the server.
- Queueing a second generation: it would start later without anyone seeing it; clear refusal instead.
- "Arrêter" button: not requested, and a stopped generation leaves a half-drawn period. Rejected for now.

**Other long studio app calls, reviewed the same day.**
- "Régénérer l'heure": one hour, fast, but the lock was waited for 15 s: immediate refusal during a followed generation, otherwise 5 s; with no
  response within the timeout, the hour is read again (`GenerationOutcome.HourUnknown`), never "refusée".
- "Régénérer la suite": 5 s lock and no cancellation after the replacement (already the case); a confirmation with no response reads the hour again
  (`GenerationOutcome.TailUnknown`).
- Voice track (multipart upload): no more 15 s timeout, 10 min bound (`ApiClient.MultipartLimit`): an upload recorded just after the timeout
  was reported as failed, then uploaded again as a duplicate.
- Without this default: adding files (streams with no global timeout, progress), downloads (air-check recordings, media, CSV export: streams, resume), scans
  (web administration, background task), import and export of an hour, copy of a day, deletion and filing of media (one transaction, a few seconds).

**Known limits.**
- Server restarted during a generation: its state is lost, the studio app says it no longer knows it and reads the hours again; a lock left
  by a killed process blocks until its lease (1 h), as before.
- SQLite database (tests, small installations): the generation holds the single writer during each list; MariaDB does not have this limit.

**Consequences.** Contract 1.27 on the server side and the studio app side (`GenerationRequestDto.JobToken`, `GenerationJobDto`, `GenerationJobState`, `GenerationStep`,
`TrackedGeneration`, `ApiErrorCodes.GenerationBusy`). Server: `GenerationJobs`, `SchedulingService.GenerateHeldAsync` and `Holder`,
`GenerationOptions.Progress`, `GenerationStepReport`, `RegenerateHourAsync(…, lockWait)`, three routes (`OldRoleRoutes` table), generation log in the
server's log file. Studio app: `GenerationProgress`, `GenerationInProgressException`, `GenerationInterruptedException`,
`GenerationOutcomeUnknownException`, `GenerationOutcome`, `ApiLogStore` (follow-up, 1.26 fallback), `DemoLogStore` (same follow-up), `GenerateViewModel`
(`OpenAsync`, measured bar, orange message, last generation), closable dialog, LOG.
Tests: server `GenerationJobsTests` (hour-by-hour progress, cut request, immediate refusal, token, lock held elsewhere, server stopped on the way) and `GenerationJobsApiTests` (202 then
read, 409 `generation_busy` on the three routes, studio app 1.26, studio app that gives up at its timeout, 404, permissions); studio app
`LongGenerationTests` (the 09/11 case in front of a fake server, which failed before the fix with the exact message, 1.26 server mute or
cut, 1.27 hour-by-hour follow-up, link lost, unknown generation, launch response lost, another's generation followed, night
lock, interrupted generation, reopening, regenerate the hour with no response, other long writes, headless dialog).

**Review of 2026-11-09 (before merge).**
- **Server stop in the middle of a list.** A new hour does not touch the database before the list is written: the stop was only seen at the
  `SaveChangesAsync` at the end of the list (probe: 115 hours still drawn after the stop order). In production (515 hours, about twenty seconds
  per list), the stop wait left the generation "in progress" and the lock in the database for its one-hour lease: generations refused with 409
  although nothing was running, night generation failing, filling of empty hours before load blocked. Now the loop over the hours
  (and the one for recomputing the main hours) checks cancellation at every hour; the API stops the generations **before** Kestrel, so that
  the old route that waits for a generation answers right away; if a generation is still slow beyond 5 s (`GenerationJobs.StopWait`),
  it is declared interrupted and its lock is released anyway. Measurements: 18 to 20 ms to stop a generation in the middle of a list, 13 to 14 ms for
  the full API stop with a generation in progress and a 1.26 studio app waiting for it. After the recomputation is written, the integration marks of the
  ad breaks run to the end (a stop at that point would leave an ad break inserted twice).
- **Range of hours in a single generation.** "From 06:00 to 10:00 for 7 days" made one generation per day, which kept starting the following
  days after the window was closed, with no trace, and stopped with no trace if the studio app quit. `GenerationRequestDto.HourFrom` / `HourTo` (station
  local hours, end included): a single generation on the server side for the whole request. Facing a 1.26 server (which does not know the range), the studio app
  keeps one request per day; closing the window lets the current day finish, does not start the following ones and says so in the LOG's bar.
- **One dialog per generation.** Reopening "Régénérer…" during a generation finds the same dialog: a single poll of the server,
  whatever the number of closings.
- **Another generation held the station.** The studio app still follows it to its end, but no longer presents its report as the
  user's: "Votre génération n'a pas été lancée (une autre était en cours) : relancez-la si besoin. Génération lancée par … , terminée : … ",
  then the preview is recomputed.
- **Refusal during follow-up.** A 403 during follow-up (phone code asked again, permission withdrawn) refused nothing: orange message ("Le serveur ne
  laisse plus ce poste suivre la génération (…) : elle continue peut-être de son côté… ") and a re-read, never "refusée".
- **Bound.** 62 days at most per generation started by a studio app (`TrackedGeneration.MaxDays`): 400 with `TrackedGeneration.TooLong` on
  `POST S/log/generate/jobs` and `POST S/log/generate`; the dialog greys out the preview and the generation beyond that and says so. The night generation and the
  command line do not go through this bound (they have their own).
- **Token.** The same token is only matched with an identical request: the same token with another request starts (or is refused) another
  generation, never the old one. The demonstration no longer leaves a generation "in progress" forever when it fails.
- Tests: `GenerationJobsTests` (stop in the middle of a 120-hour list: no hour drawn after the order, lock released, nothing written, stop in under
  a second; slow generation: lock released anyway; range of hours; 62 days; token and request), `GenerationJobsApiTests` (full
  API stop during a generation; 400 beyond 62 days on both routes); studio app: `LongGenerationTests` (403 during follow-up,
  another's generation, range of hours in one request, day by day facing a 1.26 server then window closed, 62 days, demonstration failing,
  dialog reopened during the generation).

## Addendum 2026-11-11: free hour ("custom hour", "if the show ends at 21:20, it must play the sound of 21:20 and not the top of the hour")

**Finding.** An hour made by hand for a long show: top, promo, track, promo, then the 59:15 show that starts at +04:05 and ends
at +63:20. The load of the next hour (H:45) gives it its top at a fixed time: at the exact hour, the engine cuts the show with a fade and plays the top,
then the whole next hour. Neither a soft top (the filler is only requested in front of a fixed time, the next hour would start on its top with
three minutes' delay), nor a postponement of the top to the projected end gives what is requested: the next hour must pick up **aligned on
the hour**, on what it planned at the instant the show ends.

**Decision: the free hour, an explicit gesture on a planned hour (slice 1, contract 1.29).**
- **Model.** `LogHours.IsFree` (non-null, default 0, main list only; migration `LogHourFree` and its SQLite counterpart). Never set by
  the server. No new hour state.
- **Mark** (`SchedulingService.SetHourFreeAsync`, `PUT S/log/hours/{hour}/free`, permission `programmation.log`, audit `log.hour.free`): planned
  hour only (409 loaded or past; marking a loaded hour will come in slice 3). The free hour starts at its top; its internal fixed
  and soft times (lines with index 1 and up) are removed when marked, again after any edit (import included, `EditAsync`) and
  at load time for safety. Unmarked, it becomes ordinary again, the removed times do not come back; "Régénérer l'heure" recreates the `LogHours`
  row, so `IsFree` falls back to false. Its "hour too long" conflict becomes information (`HourOverrun`, severity Info,
  `FreeHourRules.Overrun`: "Heure libre : elle dure 63:20 et passera en entier. L'heure suivante reprendra à 21:03:20, sur ce qui est prévu à cet
  instant."), in `EditAsync` and `RetimeMainHoursAsync`. A free hour shorter than 60:00 keeps its conflict: the next top starts on time.
- **Air: a single gate, `LogLoader.LoadCoreAsync`** (automatic load at H:45, "Charger l'heure suivante", return after "Vider").
  Free hours that count: those of the lines on the air or pending, and those loaded in the same pass (one query, only when there is
  an hour to load). None: the path from before, nothing else runs. Otherwise, for the hour Y to load, the playlist is projected
  (`ProjectBeforeHour`) from the instant the line on the air gives way, line by line with `AirTime.NextStartAt`, up to the first line
  planned after Y (the predicate of `Playlist.InsertHour`): end of the last line of a free hour placed before Y, and `resumeAt`, end of everything that
  passes before Y. **The rule only applies if the free hour itself must end after Y:00** (offset from the plan, see below) and `resumeAt > Y:00`:
  - **Ordinary Y**: aligned on `resumeAt`. Lines whose next one would already have started (`FreeHourRules.ExpiredCount`, the cold-resume rule)
    go to state 3 with the note "non diffusé : heure libre de 20 h jusqu'à 21:03:20", are never inserted, and a `programmation`
    incident names them, spots included ("Heure libre de 20 h jusqu'à 21:03:20 : l'heure de 21 h reprend à 21:03:20 sur « Titre » ; ne passent
    pas (2) : « Top », spot « Annonceur — Spot » "). The line planned at that instant starts next, from the beginning of its file: any imposed time already
    past at `resumeAt` is removed (the implicit top of position 0 and the postponed time of an empty voice track slot included); the fixed
    and soft times further on stay. **Fully covered hour** (a 2 h show): all its lines go to state 3, nothing is inserted,
    its integrated ad breaks are marked, the hour after is aligned in turn.
  - **Y free as well**: loaded in full, next, its first line with no imposed time, nothing expires.
  - **No silence**: the resume line is an ordinary line, the next one in the playlist from H:45, preloaded and segued onto the show's segue,
    to the sample.

  New code behind `freeHours.Count > 0` (`LoadAfterFreeHourAsync`) and `hour.IsFree` (one line, `StripFreeHourTimes`, in the ordinary path):
  the cold-resume block, `SchedulingMapping`, `Playlist.InsertHour`, `LoadHourAsync`, `Radio.Automation` and `Radio.Audio` do not change.
  The resume time in the notes and the incident is rounded to the nearest second.
- **"Régénérer la suite"** refuses a free hour (it passes as is) and the hour that follows a free hour still on the air (its rest
  would put its top back, which would cut the show).
- **Remove an ad break from an hour** (for all planned hours, not only free ones; ADR-0026 addendum of the same day):
  `SchedulingService.RemoveScreenFromHourAsync`, `DELETE S/log/hours/{hour}/screens/{listId}`: the ad break's hour is emptied **in its list**;
  the rest follows through the existing code. Emptying only the copies in the main hour is not enough: `ApplyIntegrationAsync` gives the ad break back to its
  event, which inserts it again, and a partial copy is redone at the next recomputation.
- **Fallback and restart**: the hour loaded at H:45 is persisted as transformed (`PlaylistEntries.Timing`); the fallback stream (even an
  older image) and `ResumeAfterRestart` replay the same chronology. A restart during the overrun resumes the show at its position:
  no fixed time fell during the stop.

**Exact rule when loading the next hour, and offset from the plan.** The plan applied the rule as soon as a free hour was on the air or
pending, and aligned Y as soon as `resumeAt > Y:00`. With a long horizon or "Charger l'heure suivante" during the free hour, the hour after (Y+1)
still saw the free hour in the playlist: an aligned hour Y that overruns a little (resume on a line started earlier, caught up only by
a fixed time) would have made Y+1 aligned in turn, without its top, whereas at an ordinary load (Y:45, free hour finished) it keeps it. The rule
retained also requires that **the last line of a free hour placed before Y end after Y:00**; thus only the hour that the free hour
overruns (or the hours it covers) is aligned, and an ordinary hour follows exactly the path from before in all other cases.

**Projection, limits of slice 1.**
- Projection that changes after the load (engine pause, line retouched or added, upcoming hooks shorter or longer than their nominal
  duration, commands): later end, the resume comes later, with no cut or silence (only an internal fixed time of Y can cut if the
  delay exceeds the gap up to it); earlier end, the resume comes early and the next fixed marker realigns. Realignment guard: slice 2.
- The resume line starts from the beginning of its file: hour Y has the delay of that line until the next fixed marker (a fixed time may
  cut it by that delay, soft markers do not catch up).
- An event at a fixed time during the free hour (the :15 ad break inserted by its event, for example) cuts as today; an ad break of
  the next hour inserted by its event during the overrun passes after the show. The "Retirer l'écran de cette heure" gesture is for that.
- Server stopped before H:45 and still stopped at the top: the fallback stream loads the next hour with the old rule (it does not know the free hour).
- A generation that overwrites the free hour ("Régénérer l'heure", generation over a period without "keep the hours edited by hand") makes it
  ordinary: protection in slice 2.
- Deployment: server first (migration), then the fallback stream image (`secours.image.tag`).

**Rejected.** Soft top (no filler in front, the next hour would start on its top late); fixed top moved to the projected end (the next
hour would pick up on its top, not on what it planned at that instant); "do not cut" flag in the engine (would touch the shared engine and the
studio app, and would not say where to resume).

**Consequences.** Contract 1.29 on the server side and the studio app side (`LogHourDto.IsFree`, `FreeHourRequest`, `FreeHourRules`). Server: migration `LogHourFree`,
`SetHourFreeAsync`, `RemoveScreenFromHourAsync`, `LogLoader.LoadAfterFreeHourAsync` and `ProjectBeforeHour`, two refusals of "Régénérer la suite",
two routes (`OldRoleRoutes`), audits `log.hour.free` and `log.screen.remove`. Tests: `FreeHourAirTests` (real engine in simulated time: real case,
show never cut, resume at +63:20 ±50 ms on the line planned at that instant, no mute block, next top on time; 58 min, 2 h, two free
hours, resume line at a fixed time, at position 0, on an empty slot, long horizon, "Charger l'heure suivante", "Vider"), which fail
with the previous loader; `FreeHourCharacterizationTests` (ordinary hour: path from before, identical on main); `FreeHourRestartTests`;
`FreeHourServiceTests`; `ScreensInHourServiceTests`; `ServerActionHostTests`; `FreeHourApiTests`; `MariaDbTests`; `FreeHourRulesTests`.
Studio app: "Heure libre" button, state and banner, "Retirer l'écran de cette heure" (studio app, same addendum).

## Addendum 2026-11-11 (review): realigning the next hour when the end of the free hour changes

**Finding of the independent review.** Slice 1 computed the resume only once, when the next hour was loaded (H:45). Replayed on the
real engine: the operator stops the show at H:50 (PLAY NEXT); the next hour, aligned on 21:03:20, starts thirteen minutes early, arrives
early on its soft marker at :20 and the air waits **in silence** for ten minutes (a soft marker has no filler). Conversely, a track
added after H:45 to a 58-minute free hour was cut by the top, the next hour having been loaded with its top. The ad breaks that their
event still inserts into the free hour were not counted, and the resume could land in the middle of an integrated ad break (end of ad break with no
opening).

**Decision: a realignment guard on the server side** (`LogLoader.RealignAfterFreeHoursAsync`, called by the station at each pass of the loader and
after each change of the playlist; never when paused, outside AUTO, nor when a studio holds the air). With no free hour in the playlist, an
in-memory read and nothing else (true since the second review, below): ordinary hours trigger nothing. For the hour that follows a free hour, already loaded:
- **not yet started** (made precise by the second review, below: the guard starts from the playlist, not from the LOG): realigned on the projected end of
  the free hour, in both directions.
  Later end: it becomes aligned (top and past imposed times removed, more lines skipped), even if it had been loaded ordinary with
  its top. Earlier end: the skipped lines come back (read again in the database, state restored) to resume at the line planned at the real end, or at its top on
  time if the free hour ends before (the filler fills the gap in front of the top). Never within the 20 s that precede the resume (`RealignGuard`,
  current resume as well as wanted); never to put back a top that is past or within 20 s; nothing when the free hour is no longer on the air (what plays
  before the hour is no longer it); a single grouped replacement of the playlist, the kept lines remaining the same playlist lines (a preloaded
  line stays so); the LOG follows (states, notes, integrated ad breaks) and an incident says what no longer passes or passes again;
- **already started earlier than planned** (PLAY NEXT during the show: the engine segues the line that followed right away): the skipped lines
  planned from the real end come back right after the line that is playing; the top at its time if the real end precedes the hour. The line that started
  early does not play again.
- **Safety net against silence**: a soft marker of this hour that the air would reach early loses its time and starts next. Nothing in the
  shared engine: the guard removes the soft time in the playlist. An internal fixed time keeps its time (the filler fills the gap in front of it).

**Other fixes from the review.**
- The end projection counts the ad breaks that their event will still insert into the free hour (`SchedulingService.ScreensToComeAsync`, same placement
  as the hour's duration: after the line that is playing, or after the next one); a non-LOG line that follows the free hour (manual addition, inserted ad break)
  extends it; the projection stops at the first line of the next hour.
- `FreeHourRules.ResumeIndex`: the resume never cuts an integrated ad break; if it falls inside an ad break, the ad break replays in full from its opening.
  Same rule in the studio app's banner.
- A non-LOG line at a fixed time between the start of the next hour and the resume loses its time: it passes at the resume instead of cutting the free hour.
- "Vider": the lines skipped because of the free hour are given back without their note; a return through the ordinary path keeps no trace of
  the free hour; an incident is never written twice.
- Marking an hour whose next one is already loaded ("Charger une heure" in advance): **refused**, rather than realigning an hour that the operator
  placed themselves; the sentence says to remove the next hour from the playlist first.
- Removal of an ad break from a loaded hour: refusal with an accurate sentence depending on whether the ad break is integrated (its lines are already in the playlist) or inserted
  by its event.

**What is guaranteed, exactly.** A free hour is cut by nothing that the scheduling planned: neither the top nor the fixed times of the next
hour, nor its own internal fixed times (removed). The next hour resumes at the real end of the free hour, on the line planned at that
instant, as long as the end changes at least 20 s before the resume; a more abrupt stop (PLAY NEXT, removal within the last 20 seconds) makes
the line that followed start, then the lines planned from the real end come back right after. Never a wait in silence on a soft marker after
a free hour; in front of a fixed time, the gap is filled by the filler as always (a gap under 3 s remains a short silence). Remaining
outside the guarantee: an event at a fixed time during the free hour (ad break inserted by its event in "fixed time" position) still cuts it; a
generation that overwrites the hour makes it ordinary; server stopped at the moment the end changes: the fallback stream follows the playlist as it was.

**Tests.** `FreeHourRealignAirTests` (real engine in simulated time, loader every 30 s, guard after each change, the station's filler):
PLAY NEXT at H:50, closing line removed, track added after H:45 to a 58 min free hour, 3 min pause, :50 ad break inserted by its
event, resume inside an integrated ad break, ordinary hour (the guard does nothing), night of the autumn clock change. With the loader of
slice 1 and an empty guard, 6 of the 8 fail (silence, cut, shifted resume); the ordinary hour and the clock change already passed.
`FreeHourServiceTests` (marking refused when the next hour is loaded), `FreeHourAirTests` (non-LOG line at a fixed time, "Vider" then return through
the ordinary path).

## Addendum 2026-11-11 (second review): the guard respects the playlist, the database first, no lock without a free hour

**Findings.** The guard rebuilt the next hour from its LOG and replaced all its pending lines: a line removed by the operator
came back, a moved line took its LOG place again, a jingle inserted between two lines ended up after them. It modified the playlist then
wrote the database while swallowing the error: a failure left the playlist and the LOG in disagreement (duplicate lines on the next pass). Finally, it took
the loader's lock at every change of the playlist, even with no free hour, and waited for it from the station's loop.

**Decisions.**
- **The playlist is authoritative.** The guard starts from the lines of the next hour present in the playlist, in their order: a LOG line absent from the
  playlist was removed by the operator and never comes back; a line added by hand (non-LOG) or moved keeps its place. The guard decides
  only what passes around the resume instant: what does not pass is counted over the planned hours of the LOG (`FreeHourRules.ResumeIndex`, over
  the present lines and the restorable lines, in LOG order; never in the middle of an integrated ad break). Later end: the lines planned
  before the resume leave the playlist (state 3, note "non diffusé : heure libre…"). Earlier end: **only** the lines that the guard or the
  load skipped (state 3 and this note) come back, in front of the first present line of the hour. Imposed times: the LOG's (top included)
  as long as it is not past at the resume; a time set by hand on a line stays its own (unless past at the resume); then the safety net
  (soft marker reached early, on the real order of the playlist, manual additions included).
- **The database first, the playlist afterwards** (like the load): the LOG is written (skipped lines, restored lines, integrated ad breaks), then the
  playlist is modified in one go if it has not moved since the read (otherwise the LOG is put back as before and the guard passes again). A write that
  fails does not touch the playlist and the hour is not retried before 30 s (`RealignRetry`): never a try at every round. Same rule for the
  lines restored after an early start. During this wait, only the safety net against silence (playlist alone) passes.
- **No lock without a free hour.** The presence of a free hour is decided in memory before any lock: the loaded hours are known from the
  load (a single read for an hour that arrived another way, then in memory; the memory empties with old hours or those given back by
  "Vider"). With no free hour known in the playlist: nothing, no wait, no query. With a free hour, the loader's lock is never waited for
  from the station's loop: held (load, a studio app's gesture), the guard hands back (`RealignBusy`) and passes again on the next round.
- **AUTO only.** The guard does nothing in ASSIST, in LIVE, on pause, when a local studio holds the air, nor on the fallback stream: the next
  hour then stays as it was aligned (at load or at the last pass in AUTO), and the guard resumes on returning to AUTO.

**What happens, exactly, in two edge cases (judged acceptable).**
- **PLAY NEXT during the show**: the engine segues right away the line that followed in the playlist, that is, the resume line planned at
  the projected end, and not the one planned at the real instant of the stop. The guard then puts right after it the skipped lines planned from the
  real end: the hour thus plays first the resume line, then the lines that preceded it in the LOG, then the rest. If the stop happens before
  the hour, the top returns to its time, the filler fills the gap. The lines planned before the real instant of the stop do not play.
- **End brought forward to less than 20 s from now** (line removed, show stopped just before its end, PLAY NEXT): the guard no longer touches
  the next hour (its resume line is preloaded and armed); the resume line therefore starts earlier than the LOG foresees, then the lines
  planned from the real end come back right after it, as for PLAY NEXT, if it still lasts at least 20 s (otherwise they do not play).
  An end that moves back (track added, even a few seconds before the end) pushes the resume away: the guard realigns normally.

**Tests.** `FreeHourRealignAirTests` (real engine in simulated time), added: removal, move and jingle inserted by the operator in the next
hour then realignment after a pause (order kept, removed line never put back, only the lines skipped by the free hour carry its note);
LOG write failing before the start of the hour and after an early start (playlist unchanged, one to three tries in a minute, realignment once
the database is back, no duplicate); with no free hour, no query or wait; lock held by a load, the guard returns `RealignBusy` without
waiting. All five fail with the first review's guard.

## Addendum 2026-11-12: mute block in the replay after PLAY NEXT (main pipeline)

**Finding.** On the loaded runner, `Play_next_during_the_show_before_the_hour_never_leaves_silence…` heard a silence at 10:53:40.98 (end of the
resume line started at H:50, gap until the top put back by the guard). Reproduced locally under load (4 failures out of 36, then 2 out of 42, one of them on the
top of the hour after, an ordinary hour): the filler is requested on time (30 s before the gap, `HardPreload`) but the replay receives its answer
16 s to more than a minute and a half of simulated air later. The engine draws the filler on the thread pool and receives the answer through its command queue; the replay
advances one block per step as fast as the machine allows: a saturated thread pool costs a few hundred real milliseconds, hence
tens of simulated seconds. The guard, for its part, is awaited by the replay and has nothing to do with it.

**On the air.** No silence: the guard only puts a fixed time back if the line on the air still lasts at least 20 s (`RealignGuard`, station
loop every second), and the engine asks for the filler as soon as the gap starts in less than 30 s: it has at least some twenty real
seconds to answer (a database read). A silence would only exist if the filler draw took more than this margin (blocked
database), for the duration that exceeds it; that is the exposure of any filler in front of a fixed time, unrelated to the free hour (the silence
detector and the fallback resume remain the safety net).

**Fix (tests only).** After each engine step, `AirSimulation` waits for a requested filler to have answered and its answer to be in the
engine's queue: it arrives at the next step, whatever the thread scheduling. No change to the shared engine. Test added: the same
case with a filler that answers in 300 real ms; without the wait it fails every time, exactly like the pipeline (silence at 10:53:40.98);
with it, the `FreeHour*` tests pass 56 times out of 56 in 14 parallel batches.

## Addendum 2026-11-11: "Condition" slot, content depending on the day and the hour ("Système de conditionnel")

**Request.** Being able to say, at a place in the clock: "on weekdays from 06:30 to 09:15, this jingle; on Friday evening, a track from such a category;
the rest of the time, nothing". Until now it took one clock per case and as many grid cells, or date exceptions. The request specifies
that the times are given **to the minute**, and that three contents are enough: a specific item, a track drawn from a category, or nothing.

**Decision: a new slot type, `Condition` (9), which carries an ordered list of cases (contract 1.30).**
- **A case** = weekdays (7 bits, bit n = `System.DayOfWeek` n, bit 0 Sunday), a range in minutes of the day (`FromMinute` included,
  `ToMinute` excluded, 1440 = midnight at the end of the day) and a content: fixed item, track drawn from a source (category, folder, filters), or
  nothing. A single range per case: two ranges make two cases.
- **The first matching case wins.** Overlaps are allowed; a case entirely covered by those above it is never reached,
  the server accepts it and the studio app flags it (`ClockConditions.Hits`).
- **The last case is always "Sinon"** ("Otherwise"), with no flag: it is the always-true case (every day, from 00:00 to midnight), which the server adds
  with the content "nothing" if it is missing. There is therefore always a retained case.
- **The slot keeps its place, its fixed or soft time and its label**; its other fields are emptied when saved. 12 cases at most,
  "Sinon" included.

**Judgement rule: the planned position of the slot in the clock, not the time when it really starts.** This is the point that commits the air.
- **Judged instant.** The clock is walked in order; the last reference point met before the slot gives its position, in
  milliseconds from the start of the hour:
  1. the slot has a fixed or soft time: that time;
  2. otherwise, a marker or a slot with a stated time precedes it: the time of that one;
  3. otherwise, a filling precedes it: its end, that is its "up to", or, with no bound, the next marker or slot with a stated time (failing that the
     end of the hour, or the target duration of an ad break) **minus 1 ms**: the slot still belongs to what ends there (a jingle placed after the
     last filling of the 07:00 hour is judged at 07:59:59.999, not at 08:00);
  4. otherwise: 0, the top.

  The duration of the items never counts. A slot with a stated time remains a reference point even when it places nothing (ad break with no campaign, "nothing"
  case, integrated ad break). The instant is "start of the hour in UTC + position", **then** converted to the station's local time: never
  "local time + position".
- **Why not the real start time.** It depends on the draw (the duration of the preceding tracks). The case would then depend on chance, and
  above all the preceding filling reserves the slot's time **before** drawing its tracks: it would reserve for one case and the slot would place
  another, hence an hour too short or too long. "Régénérer la suite" of a loaded hour would not find the same case again either. Judged
  on the structure, the condition is resolved **once, before unrolling the hour**; the generator then unrolls an ordinary slot (fixed item
  or drawn track) that keeps the identifier, place and time of the Condition slot. Target and reserve of a filling, fixed times,
  resume: everything reads the same resolved list (`HourPlan.Slots`), and nothing changes in those rules.
- **Accepted limit.** A slot **chained** behind several tracks is judged at the time that opens its block, not at the minute when it passes: after
  a 2 or 5 minute track placed at the top, it is judged at the top in both cases. A filling capped in number of tracks is judged as if it
  went up to its target. To judge a slot at its own minute, give it a **soft time** (validated by the requester on 2026-11-11): it
  is then judged at that time, even if it starts a few seconds later (a soft marker waits for the end of the current track). The studio app shows the
  judged position of each slot ("jugé à +30:00") and warns when the estimated start deviates from it enough to change the case.
- **Midnight.** A range whose end precedes the start crosses midnight and **belongs to the day where it starts**: "Friday 23:00–02:00" means
  Friday from 23:00 and Saturday before 02:00; it does not mean Friday at 01:00. An end entered as "00:00" is saved as 1440.
- **Clock change.** Nothing special, because the judged instant is a real instant that is converted: the night of October, the 02:00 hour passes
  twice and the same case is retained twice; the night of March, no hour carries 02:00–03:00 and no instant is judged there. A clock
  set by a date exception is judged the same way, on the real hour.

**What the generator does.**
- **Case with content**: the slot behaves exactly like a Fixed item or Drawn track slot at the same place (same draw with an equal
  seed, checked by test). The line produced carries the case's label, failing that the slot's.
- **"Nothing" case**: no line, no conflict. At a stated time, the rule is that of the ad break with no campaign: the slot remains the target of the
  filling that precedes it (the block keeps its structure) and **sets no time** on the next item, never an orphan marker that would
  cut a track in the middle of the hour.
- **Never a mute condition.** A Condition slot with no case at all in the database, with no "Sinon" when no case matches, or whose retained case
  has unreadable content (drawn track with no source: it would draw from the whole library) invents nothing: it places nothing and writes it as an
  **error** in the hour ("Le créneau « Flash » (condition) n'a aucun cas : rien n'a été programmé pour ce créneau."). The cases are loaded with
  their slot by the model (`AutoInclude`): no read path can forget them, which tests prove for generation,
  simulation, "Régénérer la suite" and the reading of clocks.
- **Conflicts of the content**: they are those of ordinary slots (item unavailable, missing file, empty source, no possible track, relaxed
  rule), with in the detail the case they come from and the judged instant ("condition : cas 1 (lun–ven 06:30–09:15), jugée lun. 21/09 à
  07:00:00 (à +00:00 de l'heure)").
- **"Régénérer la suite"**: what the clock "places for sure" is read from the hour's resolved list. A flash coming from a case, not yet
  yet aired, is placed again by its slot whatever the resume point; if it does not find its place before the kept line that stops the
  rest, it is "missing" (second draw, then a refusal that names that line), never "no longer planned by the clock".
- **"Remplacer" a line** coming from a "drawn track" case: new draw in that case's source, filters included, as long as the clock has not
  been saved since the generation (its slots are recreated on each save); otherwise in the line's category, as before.
- **Not touched**: the filler and the fallback (`AirFillService` only reads Track, Filling and Sequence slots), the engine, the automation.

**A single decision code.** `ClockConditions`, in `Radio.Contracts`, carries the whole rule: `JudgedOffsetsMs` (judged position), `LocalAt`
(conversion), `Covers` / `Match` (retained case), `Resolve` (judgement of an hour), `Effective` (effective slot), `Hits` (hours of the week
taken by each case), `Normalize` and `Problem` (saved form, refusal in operator words), `Describe` ("lun–ven 06:30–09:15"). The server
calls it to generate and to validate; the studio app for the editor and the preview. The two cannot diverge.

**Storage.** Child table `ClockSlotBranches` (migration `20261112140902_ClockSlotBranches`, table creation only, cascading foreign key
to `ClockSlots`; SQLite counterpart in `InitializeSchemaAsync`). A table and not JSON because five reference checks are queries
on these columns and now see what a case cites: deletion of a media item (fixed item of a case), of a category, of a virtual folder
(source of a case), purge of voice tracks, question asked before a move that would empty a case's source. No case identifier in the
contract: slots, hence their cases, are recreated on each save of the clock.

**Compatibility (contract 1.30).**
- **Studio app older than 1.30 facing this server.** It reads the clock (the slot reaches it with kind 9, without it reading the cases) and would
  send it back without the cases, or without the slot. Two guards: `Validate` refuses (**400**) a Condition slot with no case or invalid;
  `SaveClockAsync` refuses (**409**, "Cette horloge contient un créneau « Condition » que ce poste ne sait pas enregistrer…", nothing is written)
  the saving, by a caller announcing less than 1.30, of a clock that contains a Condition slot in the database **or** in the upload
  (duplication included). Everything else works for this studio app: the other clocks, the grid, generation, the LOG (the lines produced are
  ordinary), deletion of the clock.
- **Studio app 1.30 facing an older server.** That server would accept kind 9, lose the cases and ignore the slot without saying anything: the
  studio app does not offer the kind (`ClockConditions.TooOldServer`) and reads the clock again after saving it.
- **Server rollback.** The table stays in the database, but an image from before 1.30 ignores Condition slots **silently** (no
  line, no conflict): do not roll back as long as clocks contain them, or remove them first.

**Rejected for this version.**
- A 168-hour mask per case (the ADR-0028 format): it cannot say "06:30", the request is to the minute.
- Other contents in a case: sequence block or filling (the musical colour per hour is already the sequence of the grid cell),
  ad break, spots, voice track, hooks, marker, condition inside a condition.
- Dates in a condition: a specific date goes through a date exception of the grid.
- A condition on every ordinary slot, or cases filed as child slots in `ClockSlots`.
- Judging at the real start of the slot (see above).

**Left as is, worth knowing.** The mAirList re-import **replaces** the clocks it writes, that is its contract: a clock with the same
code loses its Condition slots. The mAirList import does not produce a Condition slot.

**Consequences.** Contract 1.30 on the server side and the studio app side (first written as 1.29; the free hour, merged before, took 1.29) (`ClockSlotKind.Condition`, `ClockSlotDto.Branches`, `ClockSlotBranchDto`, `JudgedCondition`,
`ClockConditions`). Server: entity `ClockSlotBranch`, migration, `SchedulingMapping` (cases outbound and inbound), `SchedulingService`
(`Validate`, contract guard of `SaveClockAsync`, resolved list for "Régénérer la suite", case source for "Remplacer"),
`LogGenerator.ResolveConditions` and `HourPlan.Slots`, the five reference checks, deletion of a station, `program clocks`.
Tests: `ClockConditionsTests` (rule, the same file on the server side and the studio app side), `LogGeneratorConditionTests`, `ClockConditionServiceTests`,
`ClockConditionGenerationTests`, `ClockConditionReferenceTests`, `ClockConditionApiTests`, replay on the real engine in
`AirTimeSimulationTests`, a MariaDB test. **Deployment with migration**: the table is created at startup of the new server, with no data migration.

## Addendum 2026-11-12 (review): "Condition" slot, main list only; guards under lock

**Finding.** Independent review. A condition placed in the clock of an ad break (separate list) was judged at the
**start** of the hour (`ResolveConditions` started from `HourStartUtc`), whereas the ad break's hour passes at the insertion minute of its list
(`InsertList` event, a minute known only to the event): a 09:45 ad break with a "09:00–09:30" case played that case. The contract guard
("does the clock in the database contain a condition?") was a read done outside the write transaction.

**Decision.**
- **Main list only**, like the voice track. `Validate` refuses (**400**) a Condition slot in an ad-break clock, with the sentence
  of the contract `ClockConditions.MainListOnly` ("Une condition se pose dans l'horloge de la liste principale, pas dans celle d'un écran : l'écran
  passe à sa minute d'insertion, et la condition y serait jugée au début de l'heure.") followed by the slot number; `ClockConditions.ListProblem`
  gives it to the studio app before sending. A database that already contains this case is never mute: when an ad-break hour is generated, the slot plays
  nothing and a conflict in error says so (same sentence, "Rien n'a été programmé pour ce créneau.", advice to remove it from the ad break's clock).
  The contract does not change (1.30): the refusal concerns a combination that this server never generated correctly. An ad-break clock already in the
  database with a condition can only be fixed from a 1.30 studio app (remove the slot, then save): a 1.29 studio app gets 409 (`TooOldPoste`)
  even if it removes the slot, since the clock in the database contains one. It can be deleted from everywhere (studio app of any version, API).
- **Guards under lock.** `SaveClockAsync` reads the clock in the database under the lock of its row, in the write transaction, before reading it
  to write it (`StoredConditionAsync`: MariaDB `FOR UPDATE` then slots `LOCK IN SHARE MODE`; SQLite: neutral write that takes the
  database lock), for the caller older than 1.30. A studio app that places a condition on the same
  clock at the same moment makes the older caller wait, who sees it then is refused. (Correction from the second review:
  in the order written here, the reverse did not wait, there was a deadlock; see the next addendum.)
- **`program clocks`**: `JudgedOffsetsMs` assumes a 60 min hour there; that is the duration of the main list (the only one that carries a
  condition now), the position shown is the generation's.

**Tests.** `LogGeneratorConditionTests` (condition in an ad break's clock: nothing is played, conflict in error; failed before: the 09:00 case
was played in the 09:45 ad break), `ClockConditionApiTests` (400 refusal of the PUT, creation and modification, the same clock passes in the main
list), `MariaDbTests` (rewrite by an old caller while a studio app places a condition without having validated: it waits, then is
refused; failed with the old check outside the transaction).

## Addendum 2026-11-12 (second review): a single lock order to save a clock

**Finding.** On MariaDB, a studio app's save batch deletes the clock's slots then updates its row; the guard of the previous addendum
took the row (`FOR UPDATE`) then read the slots (`LOCK IN SHARE MODE`), in the reverse order. Two callers
saving the same clock at the same moment could deadlock: MariaDB cancelled one of them (error 1213, in 32 ms in the reviewer's probe), the
retry strategy replayed its batch, which then refused as it should. No overwrite, but a deadlock in the log and a replayed
batch. The sentence "the reverse waits too" of the previous addendum was false.

**Decision.** `SaveClockAsync` takes, for **every** caller (up-to-date studio app included), the row of the existing clock (`FOR UPDATE`, by its key)
right after the lock of the cited sequences, before any read of the clock and before its write batch; the guard then reads the slots under
that row. Two saves of the same clock follow one another on that row, the second reads the committed state; none takes the slots before the
row, there is no longer a cycle between two saves of the same clock. The clock is located by its number before the transaction
(`ExistingClockIdAsync`): the row is taken by its primary key, with no gap lock on the clocks table, and no ordinary read freezes
the transaction's snapshot before the lock. A new clock has nothing to lock; if it appears between the locating and the transaction,
the guard reads it after the load. Cost: one locating query and one locked row per clock save on MariaDB. SQLite
unchanged (neutral write for the guards alone, the database has a single writer). (Correction from the third review: the deletion of an ad-break
list did take the clocks' row after their slots, hence a cycle; see the next addendum, which lists the writes
covered.)

**Tests.** `ClockLockMariaDbTests`: an up-to-date studio app stopped just before its batch (slots deleted, row updated), a second, older caller who asks for
the row, then the studio app released: the second waits, is refused, the studio app's condition stays, no failed command and the row is requested only
once (no replayed batch). Failed before the fix: row requested twice (batch replayed after the deadlock). The MariaDB test of the previous
addendum (studio app in raw SQL, no overwrite) still passes.

## Addendum 2026-11-12 (third review): deleting an ad-break list and a station take the clocks first

**Finding.** `DeleteListAsync` (deletion of an ad-break list) deletes slots of all the station's clocks, then brings their list back
to the main one (`UPDATE Clocks`). A clock save already holds its clock's row before its batch: the two orders crossed,
MariaDB cancelled one (13 ms in the reviewer's probe) and the save was replayed. The sentence of the previous addendum, "no cycle with
them", was false.

**Decision.** On MariaDB, a write that touches the slots or lines of several clocks first takes the station's `Clocks` rows,
`FOR UPDATE` by their key, in number order (`SchedulingService.LockStationClocksAsync`: numbers read, then rows taken by primary
key, with no gap lock on the clocks table). Common rule, followed by the writes below: **sequences, then clock rows,
then slots and cases**. Writes covered:
- `SaveClockAsync`, all its callers (studio app through `PUT S/clocks`, mAirList import, screen conversion, default scheduling): cited sequences, row of the existing clock, then
  slots deleted and rewritten, row updated;
- `DeleteListAsync`: rows of all the station's clocks (number order), then LOG rows, the list's Écran slots, grid,
  the list's hours, clocks' list brought back to the main one;
- deletion of a station (`StationAdminService.DeleteAsync`): the station's sequences (number order, like `LockTemplatesAsync`), then
  the rows of its clocks, at the start of the transaction; then cases, slots, clocks, sequences;
- `DeleteClockAsync`: deletes the clock's row, slots and cases go by the database cascade (row then children);
- `DeleteTemplateAsync`: takes the sequence, then reads slots and clocks shared, without taking a clock row exclusively.
No other write modifies the `Clocks`, `ClockSlots` or `ClockSlotBranches` tables (the reference checks read, or refuse).
SQLite unchanged: the database has a single writer.

**Residual cases, known and left (fourth review).** The rule does not remove every deadlock. A rare case remains, between an exceptional
administration operation and a clock write:
- a **new** clock saved during `DeleteListAsync`: its row does not exist yet when the deletion locks the station's
  clocks; the deletion of the Écran slots takes a gap lock on `ClockSlots`, which the insertion of the new clock's slots waits for, while the deletion's
  `UPDATE Clocks … WHERE StationId …` waits for the not yet committed row of that clock;
In this case MariaDB detects the deadlock and cancels one of the two transactions, `EnableRetryOnFailure` replays it in full, and the final state
is correct: nothing is overwritten or lost. Decision: do not extend the locks for them (each extra lock touches every clock
write); a deadlock in the log in these circumstances is expected.

**Tests.** `ClockLockMariaDbTests`: a clock save stopped just before its batch (row taken), the deletion of an ad-break list
launched at the same time waits, then both succeed; no failed command, the clock's row requested once by the save and
the list deleted once (no replay). Failed before the fix: "… to be 1 because l'enregistrement n'est pas rejoué, but found 2".

## Addendum 2026-11-17: editing an hour taken in a transaction

Every edit of a planned hour (`EditAsync`: replace, remove, insert, move, import, free hour, removal of an ad break) takes
the hour through a conditional update in a transaction, `UPDATE LogHours SET Version = Version + 1 WHERE Id = @id AND State IN (0, 2)`,
before reading and writing it; the edit of an integrated ad-break hour also takes the main hour and copies the ad break into it in the same commit.
Details, refusals and limits: ADR-0026, addendum of the same day.

## Addendum 2026-11-17: free hour, continued (hour already loaded, fallback stream, fixed-time events)

**Finding.** After slice 1 and its reviews, three cases remained outside the guarantee: an hour could no longer be marked once loaded (around H:45), even
long before its top; the fallback stream loaded the next hour with its top at a fixed time ("it does not know the free hour"); an event at a
fixed time (ad break "at a fixed time", PlayNext of an action list) still cut the free hour.

**Decision 1: marking (or unmarking) an already loaded hour, as long as it has not started (contract 1.31).** Same route (`PUT S/log/hours/{hour}/free`).
`SchedulingService.SetHourFreeAsync` throws `LoadedHourFreeException` on a loaded hour; the API then hands over to the station that holds the playlist in
this process (`StationRuntime.SetLoadedHourFree` then `LogLoader.SetLoadedHourFreeAsync`, under the loader's lock, file `LogLoaderFreeHourOnAir.cs`);
without it, the 409 from before.
- **Started** = one of its lines has started, on the air or skipped; one of its lines is committed by the engine (`AutomationEngine.IsCommitted`, edit
  context of the live gestures); or its first line starts in less than 20 s (`FreeHourOnAirRules.ImminentGuard`, the guard of
  `PlaylistEditRules`), start projected as for the resume (an hour loaded "next" starts before its time). Also refused: no more line to
  come, next hour already loaded (as for a planned hour: we do not realign an hour that the operator placed themselves), local studio that holds
  the air, past hour.
- **Rule**: on its pending lines, any fixed or soft time is removed, except that of its first LOG line (its top). Nothing that is playing is
  its own, nothing committed is touched (refusal). The LOG follows: mark, times of lines 1 and up, projected duration of the playlist (`ProjectHour`, ad breaks to come
  included) and its information "Heure libre : elle dure…", version, author, note "Passée en heure libre une fois chargée…". **The database first, the playlist
  afterwards**, in one go, if the hour's lines have not moved (no start, no order change, no committed line in the meantime); otherwise the database is put back as before
  and the refusal says so (same atomicity as "Régénérer la suite"). Unmarking does not put the removed times back (as for a planned hour).
- **Realignment**: the mark is set in the guard's memory (`_freeKnown`); the next hour, loaded afterwards (H:45), resumes aligned on the end
  (`LoadAfterFreeHourAsync` reads the mark again in the database) and the guard follows it like an hour marked in the planning. The hour that follows a free hour still on
  the air, already aligned (during the overrun), can be marked in its turn as long as its resume line has not started: the guard puts its skipped
  lines back, with no imposed time, and it passes in full next (like two free hours in a row).

**Decision 2: the fallback stream follows the same rule.** The fallback reads the recent or upcoming free hours (`SecoursPlan.FreeHours`, from H-4, one
more query every 30 s) and marks the LOG hours it loads (`SecoursLogHour.IsFree`, internal fixed times removed as at load time). Its
playlist (`SecoursPlaylist`) applies the loader's rule without a database (`LogLoader.ApplyFreeHoursOffline`) when taking the air, then to the hours added
during the outage only: same projection (`ProjectBeforeHour`, without the ad breaks that their event would insert: the fallback executes no action), same
`ResumeIndex` (never in the middle of an ad break, an ad break's lines recognised by its name), same removal of past imposed times, same safety net (soft marker
reached early), same non-LOG lines that pass at the resume. An hour already aligned by the server stays as it is (same projection, nothing to
remove); an hour already started, or already in the fallback's playlist, is never realigned (the fallback realigns nothing, like the server outside AUTO). A fully
covered hour is removed and the next read of the LOG does not put it back. Nothing is written to the database (the fallback never writes). With no free hour:
exactly the path from before. Limit lifted from slice 1: "server stopped before H:45: the fallback loads the next hour with the old rule".

**Decision 3: a fixed-time event never cuts a free hour.** Choice: **shift the insertions, skip the cuts, and say so.** The actions
of an event **fired at its time** (`ActionEngine.EventFired`: the event's flow is marked by an `AsyncLocal`) go through `FreeHourEventHost`, which
`StationActionsRunner` places in front of the server's host. While a free hour is on the air (the line that is playing belongs to a free hour, or is non-LOG
following a free hour: inserted ad break, manual addition; `LogLoader.FreeHourOnAirAsync`, in memory in the current case; never during a filler, which fills the gap after a finished free hour):
- **fixed-time insertion** (`InsertList` of an ad break "at a fixed time", `InsertMedia`, `InsertFromSource`, `InsertHook` with `timing=Hard`): inserted at its
  position **with no fixed time**; it passes after the line on the air, like an "after the line" ad break (an "end" position becomes "after the line on
  the air", review below). During the overrun, when the free hour ends on a single-file show, the line on the air is that
  show: the ad break therefore passes at the resume. If other lines of the free hour follow it (closing track, jingle) or if a line was added by
  hand after its end, the ad break passes after the line that is playing, before those lines: the end of the free hour moves back by as much. In all cases, the guard counts it
  in the end of the free hour (the next hour resumes after it). During the free hour itself, it passes as close as possible to its time without cutting anything,
  like the "after the line" ad breaks of the free hour (already counted);
- **PlayNext, Fade, Stop, SkipNext, Resume**: **skipped** (they would cut or skip a line of the free hour);
- the rest passes as is: insertions with no fixed or soft time (they cut nothing), `SetMode` (a switch to live is intended), `Log`, carts.

Each adaptation is written as a `programmation` incident: "Événement « Écran PUB15 » de 20:15 pendant l'heure libre de 20 h : l'écran « PUB15 » passe sans
heure fixe, à sa place dans la playlist (après la ligne à l'antenne) : il ne coupe pas l'heure libre.", "… : « PlayNext » n'est pas exécuté : il couperait
l'heure libre, qui passe en entier.". Why shift rather than skip an ad break: a sold spot passes (the royalty report counts it) and the next hour takes it
into account; an ad break that must not pass is removed from the hour ("Retirer l'écran de cette heure"). Why not "at the resume" in the strict sense (in front of the
first line of the next hour): during the free hour, that would send a :15 ad break to the end of the show; "after the line on the air" gives the
resume during the overrun and the nearest instant during the free hour, with a single rule. What is not touched: a button, a shortcut,
GPIO, the API ("fire now") and the Commande lines of the playlist are intended gestures and pass as is; the fallback stream executes no
action. A read that fails lets the action pass as before. Nothing in the shared action engine (`Radio.Automation`).

**What is guaranteed, exactly.** Nothing that the scheduling, its fixed-time events or the fallback stream planned cuts a free hour;
the next hour resumes at its end, on the line planned at that instant, on the server as on the fallback. Remaining outside the guarantee: an operator gesture (PLAY
NEXT, a button that cuts); a non-LOG line at a fixed time placed by hand in the free hour itself (the guard and the fallback only remove the time of such
a line between the start of the next hour and the resume).

**Tests.** `FreeHourOnAirTests` (real engine in simulated time, loader and guard like the station): loaded hour marked at H-12 min (real case, internal fixed time
removed, resume at +63:20 ±100 ms, no silence); restart during the overrun after this marking (the show resumes, the resume follows);
refusals (under 20 s, started, committed line, next hour loaded: neither the database nor the playlist changes); next hour marked during the
overrun (it passes in full next); three events fired at their time (fade at :30, "at a fixed time" ad break at :50, fixed-time jingle at :01
during the overrun): nothing cut, ad break after the show, resume after the ad break and the jingle; ordinary hour: the same events cut as
before. `FreeHourSecoursTests` (fallback resumed for real, no filler): takeover at H:30 (next hour not loaded), at H:50 (aligned by the
server), at P:40 (free hour not yet loaded); with no free hour, the top cuts as before. `FreeHourEventHostTests` (real action engine: button and
"fire now" intact, no question without a cutting action, read failing), `ServerActionHostTests` (station assembly),
`FreeHourOnAirApiTests` (route, station in the process, audit). Without the fix: marking a loaded hour was refused; on the fallback, the H:30 and P:40
cases cut the show at the top; without the events guard, the :30 fade cuts the show.

## Addendum 2026-11-17 (review): free hour half applied, stale read, "end" position, bounded question

**Findings of the independent review.**
- Marking a loaded hour writes the database, then the playlist, whose write to the database is deferred. A restart between the two, or a database
  restore that fails after a refusal, leaves the database "free" and the playlist with its imposed times. A new try answered "already free" without
  applying anything.
- `KnownFreeAsync` reads the mark outside the lock, then wrote it to memory: a read done before a marking could erase that marking.
- An ad break inserted by its fixed-time event in "end" position was filed, with no fixed time, behind the already loaded next hour: it passed very
  late, or its spots were skipped at a top.
- The events' "free hour on the air?" question could wait for a database read with no limit, on the actions thread.

**Decisions.**
- **Idempotent repair** (`LogLoader.RepairFreeHourTimes`). On a loaded hour that is free in the database, any fixed or soft time still set on its pending
  lines is removed, except its top as long as it has not started. Never on a preloaded line, committed by the engine, or whose fixed time falls
  in less than 45 s. Two paths:
  - a new try of the gesture on an hour already free in the database repairs instead of answering "nothing to do", and updates the guard's memory;
  - the realignment guard repairs by itself each active free hour, at each pass, in AUTO. This is the case after a restart, when the studio app
    already shows "Rendre ordinaire" and the operator does not redo the gesture.

  An hour marked in the planning has nothing to repair: with no imposed time, nothing changes.
- **The guard's memory never goes backwards**: the value read outside the lock is only added if the hour is still unknown (`TryAdd`). Load and
  marking remain the only ones to write it.
- **"End" position** of a fixed-time insertion during a free hour: it becomes "after the line on the air", like the other positions.
  The ad break passes at the end of the free hour, and the guard counts it in the resume.
- **Question bounded** to 1.5 s (`FreeHourEventHost.DefaultLookupTimeout`). With no answer within this delay, the action passes as is, as before:
  - a loaded free hour, marked by a studio app or already seen by the guard is always known in memory, with no read;
  - only a still unknown hour (arrived through "Charger une heure" or after a restart, before the guard's first pass) requires a read;
  - a station with no free hour must play exactly as before.

  The actions thread never waits more than 1.5 s per action.

**Tests.** Added to `FreeHourOnAirTests`:
- marking half applied after a restart, repaired by a new try, or by the guard alone (real engine, the show passes in full);
- database restore failing, then a new try that applies the rule to the playlist;
- stale read by the guard during a marking.

Added to `FreeHourEventHostTests`: "end" position; question with no answer, with the action executed in under 2 s.

Added to `FreeHourSecoursTests`: the server comes back during the overrun after the fallback. It resumes the show where the fallback carried it, and the next
hour resumes at its end.

The first five fail without the fix. The test of the question with no answer was not run without the fix: it would never have finished.

## Addendum 2026-11-17 (review, pass 2): the top of a free hour recognised as at load time

The repair recognised the top as "the first line of the hour in the playlist, at a fixed time at :00:00"; load and marking keep the
line at **position 0 of the LOG**, whatever its time (top at :00:05) or its place (line moved in front of it). The guard therefore removed the fixed time of the top
of a free hour marked in the planning as early as H:45: it no longer started at its time. It now recognises the top by position 0 of the LOG
(`LogLoader.TopEntryId`, an empty voice track slot at the head handing over to the next line, as at load time), read again in the LOG of each active
free hour. At station startup, the mark of the hours already loaded enters memory in one read (`WarmFreeHoursAsync`): a free hour
loaded before a restart is known right away, in ASSIST too, with no read at the time of an event. Tests: the guard changes nothing with a soft
top (played at a fixed time at :00, already well handled), a top at :00:05 and a line moved in front of the top (the last two fail without the fix);
memory loaded at startup (one read, none at the time of an event); the test of the question with no answer has a 10 s limit.

## Addendum 2026-11-17: bulk removal of LOG lines

**Finding.** In Programmation › LOG, only one line can be removed at a time. Emptying the end of an hour, or making room for a show,
takes as many gestures (and as many writes, versions and "modifiée à la main" notes) as there are lines.

**Decision.** A bulk-removal route, `POST S/log/entries/remove` (contract 1.32), and a per-line rule shared by the server, the studio app
and its demonstration (`LogBulkRemoval` in the contract):
- each requested line is judged **alone**, in this order: hour loaded in the air playlist, line of an integrated ad break (it is
  removed with the ad break or in its list), line already past or started (server time, planned start at the latest now), recorded voice
  (voice track, filled slot, voice-over during the line). A protected line stays, with its reason; **the others go**. A
  still empty slot has nothing recorded: it goes;
- the lines that go follow the "Retirer" rules (`SchedulingService.RemoveLine`, extracted from `RemoveEntryAsync` without changing its
  behaviour): markers given back to the previous one from a filled slot, fixed time carried over to the next line if it has none. The lines
  of an hour are removed in the hour's order: the top of a line removed with its neighbour goes to the first line that remains;
- **one write per touched hour**, through the path of every edit (`EditAsync`: version + 1, author, studio app, conflicts recomputed, integrated
  ad breaks followed): an hour is removed in full or not at all. An hour of which no line can go is not written (neither version nor
  note). A transaction spanning several hours would have required rewriting `EditAsync` (draw context and conflicts per hour, integration
  of the ad breaks after the write); the request allows one transaction per hour if the whole remains consistent and every refusal is stated: that is the case, the
  response says hour by hour what went and what stayed;
- the hours are done one after the other **to the end**, even if the studio app cuts (only the initial read follows the request): the summary
  returned, and the audit, are always accurate. An hour loaded between the read and the write is refused in full, its lines come back with the
  reason "heure déjà chargée";
- **a single audit line** `log.entries.remove` for the request: the totals first (the audit cuts at 2048 characters; the server's log file
  keeps the whole line), then the lines removed hour by hour and the kept ones with their reason.

**Removal of a single line.** Unchanged, through the old route: it refuses neither a past line nor a recorded voice (its confirmation names the
line). The two new protections only apply to bulk removal, where the operator does not reread each line one by one.

**Moving several lines: not retained for now.** `MoveEntryAsync` moves one line while leaving the fixed time at its position and brings back
any position outside an integrated ad break. For a group, we would have to decide what becomes of several fixed times, a non-contiguous selection,
a selection straddling two hours (a line does not change hour), a drop in the middle of the selection or of an ad break, and the studio app's drag and drop
only carries one line. It is neither simple nor safe in one route; to be taken up separately if the need is confirmed.

**Compatibility.** Contract 1.32 (provisional number, renumbered at merge). An older studio app removes line by line. A 1.32 studio app facing
an older server greys out the removal of several lines, with its reason, and keeps the removal of one line (see the studio app's ADR).

**Tests.** `BulkRemovalServiceTests` (two hours, one write each, top carried over a removed line; each protection and its
reason, unknown line; hour not written when nothing goes; empty or too large request; single-line removal unchanged),
`BulkRemovalApiTests` (real Kestrel: response, one audit line, 403 without the permission, audited 400), `LogBulkRemovalTests` (rule and sentences).

## Addendum 2026-11-17 (review): bulk removal, a failure in the middle no longer cuts the request

**Finding of the review.** Only refusals (`InvalidOperationException`, `ArgumentException`) were classified. A database failure on the
second hour (lock, `DbUpdateException`) or the concurrent write of another studio app (`DbUpdateConcurrencyException`) bubbled up as a 500: the
first hour stayed written, with no audit line or summary.

**Decision.** Every exception is caught hour by hour. The requested lines are read again from the database, and each is classified according to what it
really contains: gone (the write happened, even if a following step failed), or kept. An hour where nothing was written is
**replayed once** from the database read again (case of another studio app or a transient lock); if it fails again, its lines are kept with
"erreur du serveur pendant l'écriture (réessayez)". If even the re-read fails: "erreur du serveur, état incertain (relisez l'heure avant de
réessayer)". The other hours continue, the response is an exact summary and the audit line is always written. A failure before any write
(initial read of the lines) is audited "échec avant toute écriture" before the 500.

**Confirmation.** "en une seule fois" disappears (it is one write per hour), and "les lignes suivantes avancent d'autant" becomes "les
lignes qui suivent partent plus tôt, jusqu'à la prochaine heure fixe": a hard fixed time stops the realignment.

**Tests.** `BulkRemovalServiceTests`: forced failure on the second hour (replayed once, exact partial summary, hour intact); concurrent write
of another studio app then removal replayed (version + 2). `BulkRemovalApiTests`: real SQLite failure (trigger on the second hour's row),
partial response and one audit line.

## Addendum 2026-11-17 (second review): knowing whether our write happened

After a failure, "the line is no longer in the database" does not prove that this removal removed it: another studio app may have done so, and then our write
failed (line already deleted). The server now looks at the hour read again: the version, author and instant that this attempt set there. Write
done: the absent lines were removed by us. No write: the hour is replayed once (a line already absent becomes
"introuvable"), then, on the second failure, each absent line is "introuvable", each present line "erreur du serveur (réessayez)".
All the requested lines are classified, even if the failure comes before their sorting (read of the hour, draw context).
Tests: another studio app removes X during our removal of X and Y, with no simulated failure (X introuvable, Y replayed and removed); failure before the sorting.

## Addendum 2026-11-17: the end of a block keeps the sequence's alternation

**Finding.** A sequence alternates music and stream jingle (pop, jingle, rock, jingle, electro, jingle; jingles of 2 to 4 s). In the LOG, the end
of two blocks stuck two tracks together: pop then rock in front of the :15 ad break, pop, electro, pop in front of the :45 one. Everywhere else, the alternation
held.

**Cause.** `LogGenerator.PickToFit` → `FinishAny` (and step 3, "a shorter item from another source"): near the end, at the jingle's turn,
it looked for an item that ends within the window "in the turn's source, then in the other sources of the block". A 3 s jingle never
finishes a 3-minute remainder; a track from another source does. It took the jingle's place, and the next turn (a track) followed it. On the
test station (blocks at :15 and :45, end-of-hour ad break), it was **every block**: 144 music-music pairs over 48 hours, for each seed.

**Decision.**
- **At the turn of an imaging item, only another imaging source can replace it** (`StandsIn`). An imaging source is a source
  whose items airable during the hour include no music track (jingle, top, sweeper…). At a track's turn, nothing changes:
  another track or a jingle can always replace it, it never sticks two tracks together. The adjustment is therefore done by choosing the next turn's
  track (any music source of the block, as before), or by a shorter or longer jingle; never by skipping the jingle.
- **Last resort.** If, at the jingle's turn, a track from another source was refused and nothing fits while respecting the sequence, the jingle
  passes anyway and the next track turn finishes the block as closely as possible (track of the turn whose end falls closest to +5 s), without slipping
  another jingle in front of it. If the block then ends outside its window (−5 s / +10 s), it is written, like the other adjustments: note on the
  last line of the block ("alternance de la séquence gardée : fin du bloc +0:13 par rapport à 08:16:39") and an information conflict (gap or
  overrun on the marker). A short gap is still covered by the filler, a slight overrun is cut with a fade by the marker.
- The cycle can still stop (at 10 s or less from the target with nothing that ends); the window and the rotation rules apply as before.

**Identity of the draw.** A sequence with no imaging never has an imaging turn, a filling on a single source has no other source: the
draw goes through no new branch (no random call more or less). LOG fingerprints (lines, starts, fixed times, notes,
conflicts) computed on `bf9a2fe` and pinned: 4 clocks (the finding's clock with a pop, rock, electro sequence and integrated ad breaks; music
only with three sources and reserved ad breaks; fillings on a single category; standard clock) × seeds 11, 23, 37 × 12 to 24 hours:
identical after the fix.

**Measurements** (the finding's clock, 5 seeds × 48 hours): 0 music-music pairs (144 before, per seed); all hours within the window
(−4.8 to +9.9 s); blocks in front of the :15 and :45 ad breaks from −4.1 to +10.0 s. Replay on the real engine (`AirSimulation`, two hours): alternation
held on the air, no mute block, tops and fixed-time ad breaks started on time.

**Known remainder (earlier, unchanged).** With a music category whose durations are almost all equal (200 to 206 s), some targets leave a
remainder that no track can finish: the block then fills with jingles before stopping 10 s from the target. Measured on 901 targets: 244 outside
the window before, 247 after, same long runs of jingles. To be taken up separately if a real station meets it.

**Tests.** `FillSequenceAlternationTests`: alternation over 48 hours × 5 seeds (ad breaks at :15 and :45, end-of-hour ad break); window of each
hour and of each block in front of an ad break, or offset written; last resort (jingle kept, next track ending at +13 s, note and conflict);
engine replay of two hours; fingerprints with no imaging. The alternation, last-resort and replay tests fail on `bf9a2fe`.

## Addendum 2026-11-17 (review): alternation, only for short imaging and only if an ending remains possible

**Findings of the review** (probes over 10 seeds × 24 hours, clock with :15 and :45 ad breaks and clock with soft markers):
- **Blocking.** A source with no tracks but with long items (talk segment as a 1 to 3 min voice track) counted as imaging. The
  segment was kept, then the next track overran the fixed-time ad break by more than 2 minutes; in the engine replay, it was cut
  after 17.5 s. Pop, rock, talk-segment sequence: blocks outside the window 11 → 44, hours outside the window 0 → 4.
- A mixed source (tracks and jingles) could no longer replace a jingle, even with one of its jingles: hours outside the window 36 → 62.
- The note "alternance de la séquence gardée" was also written when the offset had another cause.

**Decisions.**
- **Short imaging** (`LogGenerator.IsImagingItem`): jingle, top (`Id`) or sweeper, of at most **60 s** (`ImagingMaxMs`). A voice, a
  news item, a stream, a bed or an item over one minute is not: it does not serve as a transition between two tracks, and keeping it moves
  the end of the block by several minutes. One minute covers long promos and sweepers without taking talk segments. An imaging turn is the
  turn of a source of which **all** the airable items are short imaging; a mixed or long source keeps the previous behaviour.
- **Filter on the item, not on the source** (`StandInFilter`, `PickRequest.Accept`): at an imaging turn, another source of the block can
  still replace it, but only with its short imaging. A mixed source therefore still provides a jingle.
- **A track is only refused if keeping the imaging leaves a possible ending** (`KeepPossible`): an item of the turn's imaging finishes
  the block alone, or, after it, a non-imaging item of the block ends within the window (durations only, track cap
  included). Otherwise, **behaviour of `bf9a2fe`**: the track from another source finishes the block, even if it follows a track. When a track is
  refused, the imaging chosen is the one whose duration leaves that ending, **rotation rules respected** (`Keep`). If there is none (a
  separation prevents it), the draw **resumes exactly as before** (`AllowTitles`): the refused attempts drew nothing, the rest is
  that of `bf9a2fe`. Alternation is never paid for with relaxed rules (the 72 hours × 4 clocks test with no relaxed rule keeps it).
- **What is written, and only where it is the cause.** An item that takes the place of the turn's imaging (previous behaviour, for lack of
  imaging that lets the block finish) carries the note "à la place de l'habillage de la séquence : aucun ne laissait finir le bloc dans sa
  fenêtre". The first fix's last resort (imaging kept, next track as close as possible, note "alternance de la séquence gardée"
  and information conflict) is removed: it kept the imaging at the price of an overrun, and the note was also written for offsets that
  had another cause. No sentence claims any more that the filler covers a gap: that is only true before a fixed time, and if it is
  configured.

**Measurements** (the review's probes, 10 seeds × 24 hours; `bf9a2fe` → `d2a3ba5` → this fix):

| Sequence, clock | hours outside window | blocks outside window | track-track pairs |
|---|---|---|---|
| pop / jingle / rock / jingle / electro / jingle, ad breaks | 0 → 0 → 0 | 0 → 0 → 0 | 720 → 0 → 0 |
| same, soft markers | 0 → 0 → 0 | 166 → 78 → 95 | 891 → 331 → 318 |
| pop / jingle, ad breaks | 0 → 0 → 0 | 0 → 0 → 0 | 719 → 0 → 0 |
| pop / jingle / rock / promo, ad breaks | 0 → 0 → 0 | 0 → 0 → 0 | 128 → 0 → 0 |
| pop / jingle / top / rock / jingle, ad breaks | 0 → 0 → 0 | 0 → 0 → 0 | 715 → 0 → 0 |
| mixed / jingle / rock / jingle, ad breaks | 36 → 62 → **36** | 51 → 104 → **51** | 0 → 0 → 0 |
| mixed / jingle / rock / jingle, soft markers | 25 → 52 → 22 | 91 → 200 → 87 | 82 → 110 → 81 |
| pop / rock / talk segment, ad breaks | 0 → 4 → **0** | 11 → 44 → **11** | unchanged |
| pop / rock / talk segment, soft markers | 22 → 44 → **22** | 238 → 271 → **238** | unchanged |

The mixed / jingle (ad breaks) and talk-segment sequences have a LOG **identical** to `bf9a2fe` (equal fingerprints). Strict identity of the sequences
with no imaging: 1018 fingerprints from the review (6 sequences × 3 clocks × 8 seeds, resumptions included), all equal. Engine replay of the
probes (4 cases × 4 hours): no track-track pair, no missed marker (offset ≤ 20 ms), two gaps of 4.6 s and 1.8 s before a fixed-time ad break (within the −5 s window, like `d2a3ba5`).

**What is not this defect: the joins between blocks on soft markers.** On the clock with soft markers, the track-track pairs that
remain (318 for the alternating sequence) are at the boundary of two fillings: one block ends on a track (last turn of the cycle or
stop within the window), the next restarts at the beginning of its sequence, on a track. The generator does not link the end of a block to the start of the
next; that was already the case before, to be handled separately if a station asks for it. The blocks outside the window of this clock (−95 s at worst,
before as after) are gaps before a soft marker that the next block absorbs.

**Known remainder.** The 11 blocks outside the window of the talk-segment sequence (up to +2:26 on a fixed-time ad break) already existed in `bf9a2fe`
and have not changed: after a long talk segment, no track fits in the remainder. It is not an effect of the alternation.

**Tests.** `FillSequenceAlternationTests`: imaging kept only if a track can still finish the block (with a 3:07 track:
alternation held; without it: previous behaviour, within the window, and the note on the track that takes the jingle's place); talk-segment and mixed sequences identical to `bf9a2fe`
(fingerprints, 3 seeds × 24 hours); engine replay of a talk-segment sequence (seed 4, two hours) with no track cut by more than the end
window. These tests fail on `d2a3ba5`; the alternation tests still fail on `bf9a2fe`.

## Addendum 2026-11-18 (review, pass 2): scope of the identity, runs of jingles

**Mixed source: no general identity.** At the **turn of a mixed source**, nothing changes (it is never an imaging turn). But at the **turn
of a jingle**, a mixed source of the block can now provide one of its jingles where `bf9a2fe` would have taken one of its tracks: the LOG differs
then. The equal fingerprints cited above (mixed / jingle sequence on the ad-break clock, 10 seeds of the review, 3 seeds of the test)
hold for those seeds, not in general: on the soft-marker clock, 3 seeds out of 10 differ (for one, 19 hours outside the window
against 21 before). The sentences "a mixed or long source keeps the previous behaviour" and "mixed sequences identical" above should therefore be read
"at the turn of the mixed source", and "for the measured seeds".

**Runs of jingles from step 3 (earlier, to be handled separately).** When the smallest track of the turn would overrun by a lot, step 3 of
`PickToFit` slips in a shorter item from another source (a jingle) and counts on the next turn to finish. If the remainder still cannot be finished,
this repeats: up to 86 jingles in a row on a category with almost equal durations (sweep of 901 targets, see above),
and runs of 5 jingles or more on the soft-marker clocks of the probes (about 150 out of 240 hours, before as after). This
behaviour existed in `bf9a2fe` and is not changed by this fix (the alternation filter only removes tracks from it); it remains to be
handled separately.

## Addendum 2026-11-17: editable LOG on a loaded hour and "Recharger l'heure" (contract 1.35)

**Finding.** An hour loaded into the air playlist had a read-only LOG: to fix a track of the current hour, the playlist had to be
retouched line by line, and the LOG kept a version that was no longer the air's.

**Decision.** The LOG of a loaded hour of the main list is edited like that of a planned hour, **through the LOG routes only**
(replace, remove, move, insert); the air playlist **does not change** until the operator asks for "Recharger l'heure".
Nothing moves on the air without their gesture.
- Still refused: import, deletion in the library, voices (placing a voice, a voice track line or one carrying a voice),
  removal of an ad break, lines of an integrated ad break, a free hour, a line already past or on the air (state read in the
  server's playlist), a skipped line. Condition on the hour: `State == 0`, or `State == 1` and main list and call of the LOG routes
  (`LoadedHourEdit`) and hour not free.
- Tracking: `LogHourRow.LoadedVersion` (and `LogHourDto.LoadedVersion`) is the version that the playlist plays (set at load time, at "Régénérer
  la suite" when the playlist already followed the LOG, and at reload; reset to null when the hour is given back). `Version > LoadedVersion`:
  the hour is "LOG modifié"; each edit writes an information note (`LoadedHourReload.EditedWhileLoaded`). An hour loaded before this
  tracking takes its version at its first edit. `LogHourRow.DroppedEntryIds` keeps the playlist lines whose LOG line was removed
  or replaced: they will leave at reload.

**"Recharger l'heure"** (`POST S/log/hours/{hour}/reload`, permission `antenne.heures`, audit `log.reload`): a **reconciliation**, not a
replacement (`LoadedHourReconciliation`, pure, sibling of `LoadedHourTail`):
- the **anchor** is the last untouchable line up to the last line of the hour: what is playing, what is past, a preloaded line, a
  start in under 20 s, a fixed time in under 45 s, mounted hooks and their tracks, a whole integrated ad break of which one line is
  untouchable. Before it and including it, nothing moves;
- after the anchor, the LOG order: a playlist line linked to its LOG line is **reused** (same identifier, same retouches, same ad-break
  billing link, preloading undisturbed); a line added to the LOG enters; a removed or replaced line leaves; a line added
  to the LOG before what no longer moves does not play (state 3, note "non diffusé : ajouté au LOG après son passage");
- the lines added by hand stay, anchored after the line that preceded them (Q1, `keepManual`); a line removed by hand never comes back
  (Q2); a line of the hour that the LOG does not know stays;
- imposed times: those of the LOG, but never a time that the hour's playlist no longer carries (removed at load: aligned hour, loaded
  in full, after a free hour), nor a time within 45 s; a line whose time is already the LOG's does not change. A time
  therefore never comes back by itself;
- the preview warns: voice set on a neighbour that changes, silence in front of a soft marker reached earlier, fixed time that will cut more.

Atomicity, like "Régénérer la suite": all under the loader's lock (no draw, hence no generation lock); preview with a token
that summarises the decision (LOG version, lines that enter, leave, move, change time, too late, adopted); refusal if a studio
holds the air (read again before the reconciliation), if the token no longer matches, if the air moved between the read and the reconciliation (line
started, preloaded, retouched, slipped in front); hour past, not loaded, free, that follows a free hour still on the air, or that plays
before its time. The playlist first, in one go; the LOG afterwards, by `UPDATE … WHERE Version = @read`: if the LOG changed in the meantime, or if
the database goes down, the playlist stays reconciled and the next reload **adopts** the hour's lines that came from the LOG without a LOG line (same
item, same file): never a duplicate. Two reloads in a row: the second answers "rien à recharger".

What follows with no extra work: fallback (it reads the playlist), as-run (keyed by playlist line), resume after restart (the playlist is
persisted), multiple studio apps (token, synchronisation of the `log` domain).

**Tests.** `ReloadLoadedHourTests` (edit, refusals, reconciliation, too late, manual additions and removals, stale preview, studio, free hour,
cut, tracking of old hours), `ReloadLoadedHourAirTests` on the real engine in simulated time with the as-run: playing hour (12 and 33 min),
integrated ad break at 15:00 at a fixed time, just before the next hour's fixed top, after a free hour, database cut during the
reload, two reloads in a row; no silence, nothing removed plays, the next top starts on time.

## Addendum 2026-11-17 (review): "Recharger l'heure", frozen lines, modified LOG and missing items

- **Frozen line read-only in the LOG (review blocker).** Replacing, removing or moving in the LOG a line that the playlist will no longer
  move (preloaded, on the air, start in under 20 s, fixed time in under 45 s, mounted hooks, ad break started) is refused: "Cette
  ligne est déjà préparée à l'antenne […] modifiez-la dans la playlist d'antenne". Same rule as the reload's anchor
  (`LoadedHourReconciliation.Anchor`, shared). Before, the frozen line passed and its replacement entered too: two tracks. Defence: a frozen line
  removed from the LOG anyway (race, old studio app) passes, the preview says so, and the line added in front of the rest's lines arrives too late (state 3).
- **"Régénérer la suite" refused as long as the LOG is modified** (`Version > LoadedVersion`): it brought the operator's addition back to the head and kept
  the removed line. Reload first, or cancel the retouches.
- **Line of the hour unknown to the LOG** (came from the LOG, with no LOG line, not adopted): it **leaves** at reload if it is not frozen; before,
  it stayed (a line removed during a cut still passed).
- **LOG read again just before the playlist**, under the loader's lock: an edit that arrived since the read stops the reload. The transactional
  hour-taking will close the rest of the window.
- **Missing item** (deleted, missing file, out of air): the line added to the LOG does not enter (state 3, "non diffusé : élément absent de la
  médiathèque"), the preview says so. Deletion in the library also handles the lines added to the LOG of a loaded hour (state 0), never
  those that the playlist already plays.
- **Hour that follows a free hour still on the air**: its LOG is not edited (the realignment guard reads the planned hours of that LOG, which an
  edit recomputes).
- `DroppedEntryIds` unbounded (long text): no line removed from the LOG is forgotten.

Tests: `ReloadLoadedHourReviewTests` (replay on the real engine with the 1st and 2nd line preloaded: refusal, then forced replacement in the database, only
the old track plays; regeneration refused and played version kept; unknown line removed; edit during the reload; missing item;
deletion in the library; anchor at 20 s and whole ad break; unbounded list).

## Addendum 2026-11-17 (second review): a line unknown to the LOG stays, except by fingerprint

- **Blocker B2**: making every line of the hour unknown to the LOG leave at reload emptied the rest written by "Régénérer la suite" when the
  LOG could not be written (17 lines, air mute until the top, mute preview). Same path for any playlist written before the LOG (restart before
  the deferred write, rollback of a free-hour realignment). Now such a line **stays** ("inconnu du LOG de
  l'heure"), unless its identifier is in `DroppedEntryIds`, or the LOG retained the **fingerprint** (item) of a non-loaded line (state 0)
  removed while the hour is loaded (`m<item>` in the same column): only the orphan line with the same item leaves, one per fingerprint.
- **Defence**: a reload that would remove a line that is neither in `DroppedEntryIds`, nor recognised by a fingerprint, nor requested (manual additions without
  "keep") is refused, saying so. Never an end of hour emptied silently.
- **Removals kept until the playlist is written**: `DroppedEntryIds` is only emptied (and the played version only advances) once the playlist is
  written to the database (`PlaylistStore.FlushAsync`, 5 s at most); otherwise the hour stays "LOG modifié" and the message says so.
- **C6**: the preview also announces a gap before a fixed time (silence if the filler finds nothing) and an end of hour that falls before the top when
  nothing is planned after.
- Studio app: only the lines that the LOG surely says are untouchable are greyed out (skipped, voices); "on the air" or "prepared" is judged on the server's
  playlist, which refuses and says so (the LOG's planned hour is wrong when the air is late).

Tests: `ReloadLoadedHourReviewTests` (on the real engine: rest regenerated without its LOG then reloaded, no drawn line leaves, no silence,
top on time; cut then removal of the line from the LOG, it never plays; unknown line kept then removed by fingerprint; gap before
the fixed time; end of hour before the top).

## Addendum 2026-11-17 (third review): pending link rather than item fingerprint

- **C8**: the per-item fingerprint could make another legitimate occurrence leave (track already drawn by a regeneration without a LOG, added then
  removed from the LOG). Replaced by a **pending link**: before touching the playlist, the reload writes on each line that enters (state 0)
  the identifier of its playlist line (`NewId`). After a cut, the orphan is adopted by that identifier, and by it alone; removing that
  line from the LOG puts that identifier in `DroppedEntryIds`. Nothing ever leaves by its item alone. Database unreachable for this link: nothing is reloaded.
- **Writing the playlist to the database**: `DurableWriter.FlushWrittenAsync` only answers true if the queue emptied with no write discarded by the
  database. As long as that is not the case, the lines that entered keep their pending link (state 0), the played version and `DroppedEntryIds` do not move:
  after a restart that would read the previous playlist, the next reload makes them enter again; without a restart, it adopts them.
- **Regeneration whose LOG could not be written**: a "programmation" incident says so (lines unknown to the LOG, kept at reload).

Tests: `ReloadLoadedHourReviewTests` (drawn track added then removed from the LOG: it stays; incident; playlist not yet written: hour still
"LOG modifié", removals kept, pending link, no double entry).

Fourth review (same day): a pending link only adopts a line of the same hour, that came from the LOG and has the same item; otherwise it is ignored and
the line enters again (a pre-assigned identifier never written could be handed out again after a restart and point to another hour). At
startup, `PlaylistStore` also restarts `NewId` above the LOG's pending links.

## Addenda: the studio app

### Free hour (2026-11-11, contract 1.29)

**Studio app (same day).** Contract 1.29. `ILogStore.SupportsFreeHours`, `SetHourFreeAsync`, `RemoveScreenFromHourAsync`
(`ApiLogStore`: never the route of a server older than 1.29; a 404 with no error body reads as "serveur trop ancien"; `DemoLogStore`: same
refusals and same effect as the server). Programmation › LOG:
- **Heure libre** / **Rendre ordinaire** button in the header of the chosen hour, hidden facing an older server, greyed out with the reason on a
  loaded, past or non-generated hour; marking asks for a confirmation ("Passer l'heure 20:00 en heure libre ?", red when internal fixed times
  are removed), unmarking does not;
- "HEURE LIBRE" state in the hour's summary and on a chip in its header; its overrun is no longer written in amber;
- free-hour **banner** (`FreeHourRules.Banner`), computed with the loader's rule (`FreeHourRules.ExpiredCount`) on the plan of the hour and
  of the next one (the first hour of the next day is read when the last hour of the day is free): "Heure libre : elle dure 63:20 et passera en
  entier. L'heure de 21 h reprendra à 21:03:20 sur « Titre » ; 2 lignes de 21 h ne passeront pas (« Top », « Jingle »). ";
- **Retirer de l'heure…** on the header of an integrated ad break, and "…" › **Retirer cet écran de l'heure…** when an ad break's list is displayed,
  with a red confirmation that names the ad break and its lines; `SelectedScreenHint` reminds of it on an ad-break line.
Headless `FreeHourTests` (gestures depending on the server's version, confirmation, banner, state, loaded hour, removal of an ad break, API store
in front of a fake 1.29 server, 1.28 and 1.29 without the route). Documentation: [Free hour](../guide/programmation/heure-libre.md).

### Free hour, review (2026-11-11)

**Studio app (review, same day).** Contract copied (`FreeHourRules.ResumeIndex`, `OverrunAdvice`). The banner applies `ResumeIndex` (never in the middle
of an ad break). The marking confirmation says exactly what is guaranteed (real end, even if it changes; only a fixed-time event still
cuts). "Régénérer l'heure" on a free hour says that the mark disappears. Ad break's list displayed: "Retirer cet écran de l'heure…" is
greyed out when the main hour is loaded (the day's main hours are read with the list). Demonstration: same refusals as the server
(next hour already loaded, ad-break removal sentence). `FreeHourTests` independent of the real time (tomorrow 10:00), plus the confirmation of
"Régénérer l'heure" and the greyed-out gesture in an ad break's list.

### Free hour on an already loaded hour (2026-11-17, contract 1.31)

**Studio app.** Contract 1.31 (`FreeHourOnAirRules`: `FirstContractMinor`, `ImminentGuard`, `BeforeItsStart`, `TooOld`; `FreeHourRules.OverrunAdvice`
no longer says that an event cuts). `ILogStore.SupportsLoadedFreeHours` (server 1.31 or newer). On a loaded hour, the "Heure libre" /
"Rendre ordinaire" button is active as long as its top is more than 20 s away; otherwise greyed out with its reason ("L'heure a commencé à l'antenne…"); facing a
1.29 to 1.30 server, greyed out with the reason "contrat 1.31 requis"; never a call of the route for a loaded hour to a server that does not know it. The server
judges on the playlist and may refuse: its sentence is displayed as is. The confirmation says that the hour is already in the air playlist and that the
rule applies right away; facing a 1.31 server, it no longer says that a fixed-time event cuts (facing an older one, it does). Demonstration:
a 1.31 server (`LoadedFreeHours`), same refusals judged on the clock. `FreeHourTests`: loaded hour marked after confirmation, started hour
greyed out, older server greyed out with its reason, API store (same route, server refusal returned as is).

### Editable LOG on a loaded hour and "Recharger l'heure" (2026-11-17, contract 1.35)

Rules and server: addendum of the same day in ADR-0011. On the studio app side:
- **Programmation › LOG**: facing a 1.35 server (`ILogStore.EditsLoadedHours`), the lines of a loaded hour of the main list, neither free nor
  past, can be replaced, removed, moved and inserted (`LogHourViewModel.IsLogEditable`); voices, import and ad-break lines remain
  under the old rule. New help sentence under the bar. The hour whose LOG has changed since its load carries the **LOG MODIFIÉ** chip and the
  **Recharger l'heure** button (preview, confirmation that takes up the server's sentences, red when a spot leaves, token sent back).
- **Air**: the header of an hour whose LOG has changed carries the chip and **RECHARGER…** (also in the line's right-click and the HEURES menu);
  the state is read again at every change of the `log` synchronisation domain and when an hour arrives in the playlist; one alert, once per
  hour and played version. Nothing reloads without the operator's gesture.
- **Cut**: a confirmation with no response says "peut-être" (`GenerationOutcome.ReloadUnknown`) and reads again, never "refusé".
- **Fallback**: server older than 1.35, or route absent (404 with no body): the LOG of a loaded hour read-only, no chip or button, the route is
  never called (`LoadedHourReload.TooOld`).
- The demonstration behaves like a 1.35 server (`DemoLogStore.EditsLoaded`).

Tests: `ReloadLoadedHourTests` (headless studio app: editable LOG, chip, confirmed reload, fallback; Air: chip, red confirmation, "peut-être";
API store in front of a fake server: route, old server, absent route, timeout).

Review (same day): on the studio app side, a line of a loaded hour that can no longer be modified is greyed out with its reason under the gesture bar
(`LogEditorViewModel.LoadedLineBlock`: skipped or too late, voice, already past, on the air or one of the next two, planned according to the LOG; the
server judges on its playlist and also refuses); "Régénérer la suite" is greyed out as long as the LOG is modified, with the server's reason
(`LoadedHourReload.RegenerateAfterEdit`); the reads of the Air's modified hours that cross keep only the most recent.

Second review (same day): the studio app no longer greys out according to the LOG's planned hour (wrong when the air is late or early); only
skipped or too-late lines and voices are greyed out, the rest is judged by the server on its playlist, which refuses and says why.

### 2026-11-11 (second review): the guard respects the playlist, AUTO only

Server side (detail in the server's ADR-0011, same addendum): the guard starts from the lines of the next hour present in the playlist, in
their order; a line removed by the operator never comes back, a line added or moved by hand keeps its place; only the lines that the
guard or the load skipped (state 3, note "non diffusé : heure libre…") can come back. The LOG is written before the playlist (failure: playlist
unchanged, retry 30 s later). With no free hour, neither lock nor query; the loader's lock is never waited for from the station's
loop. The guard only acts **in AUTO**: nothing in ASSIST, in LIVE, on pause, when a local studio holds the air, nor on the fallback stream.

Edge cases, stated as is in the documentation: PLAY NEXT during the show makes the resume line planned at the announced end start, then the lines planned
from the stop come back right after it; an end brought forward to less than 20 s from now follows the same path.

**Studio app.** The marking confirmation says that realignment only happens in AUTO (in ASSIST, in LIVE, on pause or with a local studio, the next
hour keeps its last alignment). `FreeHourTests` checks the sentence. Contract unchanged (1.29).

### 2026-11-17: several chosen lines and bulk removal in the LOG

**Finding.** In Programmation › LOG only one line can be removed at a time: emptying the end of an hour or making room for a show
takes as many gestures as lines.

**Decision (studio app).**
- **Selection**: the chosen line remains the current line; the selection is a set of lines designated by their number (the lines are
  rebuilt after each operation). Ctrl+click (Cmd+click on macOS) adds or removes a line, Shift+click and Shift+↑ / ↓ extend from
  the anchor (lines of the expanded hours, from one hour to another), Ctrl+A takes the whole chosen hour, Esc or a simple click go back to
  one line. A re-read (synchronisation, operation) keeps the selection as long as the current line stays the same. The chosen lines carry a
  background **and** a written check mark; the action bar says "5 lignes choisies · 14:00 et 15:00" and the button "Retirer 5 lignes".
  Remplacer, Monter and Descendre only apply to one line: greyed out when several are chosen.
- **Bulk removal**: Del or "Retirer N lignes". The confirmation is written with the shared rule `LogBulkRemoval` (server's ADR-0011,
  same date): how many lines go, which ones hour by hour, and those that will not be removed, grouped by reason (loaded
  hour, ad break, already past, recorded voice). Only the lines announced as removed are sent, in **one** request
  (`POST S/log/entries/remove`). If the server keeps one more (its time, its state), the studio app says so line by line, in the status bar
  and in full in an information message. The code is isolated in `LogEditorViewModel.Selection.cs`, `LogPageViewModel.Selection.cs`,
  `LogPage.Selection.cs` and `DemoLogStore.BulkRemoval.cs`; the existing files only receive one-line hooks.
- **No response** (timeout, cut, proxy, internal error): `LogRemovalUnknownException`, never a refusal. The studio app reads the LOG again and says
  what it finds there ("le log relu le confirme : les 3 lignes sont retirées", "toujours dans le log relu : recommencez si elles doivent
  partir", or "peut-être retirées" when the re-read fails too). It never asks again by itself.
- **Server older than 1.32**: the removal of **several** lines is greyed out, with its reason in a tooltip ("Ce serveur est trop ancien
  pour retirer plusieurs lignes d'un coup… : retirez-les une à une"), and the route is never called; a 404 with no body also reads as
  "trop ancien", nothing was sent. The removal of a single line remains the gesture from before. Rejected: removing line by line through the old
  route. That would be N writes and N versions of the hour, without the "past" and "recorded voice" protections (the old route does not
  know them), and a cut in the middle would leave a half-done removal that the studio app could not describe. The server is deployed
  first: the limit only lasts for the time of the update.

**Moving several lines**: not done, see the server's ADR-0011 (fixed times, non-contiguous selection or over two hours, ad breaks,
drag and drop of a single line). With several lines chosen, Monter and Descendre are greyed out rather than moving only one of them.

**Tests.** `BulkRemovalTests` (headless studio app, demonstration): Ctrl+A then Del, confirmation and a single request; Shift+↓ / ↑, Ctrl+click and
Shift+click with the mouse over two hours, Esc; old server greyed out with its reason and removal of one line unchanged; response lost after or
before the removal (re-read, never "refusé"); lines kept by the server named with its reason; API store in front of a fake
server (route and body, 1.30 server never called, 404 with no body, cut, 502 and 500 = "peut-être", written 400 = refusal).
`LogBulkRemovalTests` (rule and sentences, copied from the server).

### 2026-11-17 (review): selection kept on re-read, simple click, ad break's list

- **Re-read** (F5, synchronisation, load): the selection is kept by line number. The chosen line goes empty for a moment while
  the day is rebuilt (`IsBusy`) then comes back; the marked lines that no longer exist leave by themselves. If the current line has
  disappeared, we go back to the line that the re-read chooses.
- **Simple click on the current line** while several lines are chosen: the list does not change its selection, so the studio app goes back
  to that single line itself. As long as several lines are chosen, none can be dragged alone (`CanDragEntry` false).
- **Ad break's list** (LISTE selector): the confirmation names the spots that leave the ad break and their campaign ("PUB · nom" written
  by the generation), and reminds that the campaigns keep their reservations (the royalty report will count one fewer airing).
- **Partial server response** (failure on an hour, see the server's ADR-0011): the lines kept "erreur du serveur… (réessayez)"
  are named like the others; a written hour that the server could not read again makes the day be read again.
- **Confirmation**: "une écriture par heure" instead of "en une seule fois", and "les lignes qui suivent partent plus tôt, jusqu'à la
  prochaine heure fixe".
- **Demonstration**: bulk removal also searches the ad-break lists, and the main hour's copies follow.

Tests added: `BulkRemovalTests` (re-read that keeps the selection, simple click and drag, ad break's list); the first two fail
without the fix.

### 2026-11-17 (second review): the re-read no longer touches the selection

During a re-read (`IsBusy`), the chosen line goes empty then onto the first line of the hour (display fallback) before coming back:
this fallback emptied the selection when the current line was not the first one. Now no change of the chosen line during a re-read
touches the selection; once the re-read is finished, `ReconcileAfterReread` forgets the lines that have disappeared and brings the current line back in line (itself if
it is marked, otherwise the first marked line that remains, otherwise the single chosen line). Test: Shift+↓ ×2 from the second line, then F5.
