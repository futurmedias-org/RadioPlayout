# ADR-0020 — Editable day × hour grid, rotations, separate lists, Generate dialog

**English** · [Français](0020-grille-rotations-listes.fr.md)

**Date**: 2026-09-21 · **Status**: Accepted

## Decision
- **Rotations**: a grid cell is identified by (list, day, hour, rotation). The rotation is a text key (`default`, `w1of2`… `w4of4`, `month-first`, `month-last`) resolved by `GridRotation`: the most specific one wins (monthly > week cycle > default), and date exceptions still take priority. The week cycle is counted from Monday 1 January 2024: **no break at the year change**. `month-first` / `month-last` = the first / last day of that name in the month.
- **Separate lists** (`LogList`): the main list has identifier 0 and is not stored; the others (ad breaks H15, H45…) are rows. Clocks, grid cells, exceptions and log hours carry `LogListId` (0 = main): nothing to migrate for existing data, unique indexes extended. Each list is generated independently.
- **On air**, a separate list is inserted by the **`InsertList list=PUB15 timing=Hard offset=900`** action of an hourly event: the scheduled lines of the nominal hour move to the playlist (note = list code), the hour switches to the loaded state and keeps the playlist identifiers (ad reporting by the original list). The automatic loader only loads the main list.
- **Generate**: `PreviewAsync` describes each hour (exists, state, hand-edited, the clock the grid would give, exception); the client sorts (generate / overwrite / keep / locked) according to the options before writing. **KeepManual** option: an hour marked `IsManuallyEdited` (any edit marks it) is not overwritten; an explicit regeneration clears the mark.
- **Import / export** of an hour: Radio XML version 1 (re-importable, fixed times relative to the start of the hour) and extended M3U (`#EXT-X-RADIO-TIMING`). On import, items are resolved by identifier, then by path; an unknown path becomes a flagged "Other" item.
- Client: **GRILLE** ("Grid") tab in the Programmation ("Scheduling") window (168 cells, column / row / all selection, assignment, one layer per rotation with the default value shown as a watermark, day copy, exceptions), **GÉNÉRER…** ("Generate…") dialog (period, hour range per day, list, options, preview, report), list selector, hour navigation, "n items · total" counter, import / export.

## Rejected
- A mandatory `LogList` table with the main list as a row: it would have required a data migration and an identifier to resolve everywhere.
- Generating the ad breaks in the main log: they have their own editing and reporting cycle, and mAirList also keeps them separate.
- ISO weeks for rotations: week 53 breaks the alternation at the year change.

## Addendum of 2026-09-22 (pilot station)
- **The automatic loader was not loading only the main list**: the hours of the breaks (`LogListId ≠ 0`) entered the playlist in bulk
  and switched to the loaded state, so the `InsertList` event found nothing left to do ("already inserted"). Fixed: `LogListId == 0` filter, test.
- **Loading horizon**: the next hour appears in the playlist only **5 minutes before it starts** (`run --horizon 5`, around H:55) instead
  of 2 h — operator request: "I don't want all the hours displayed at once". The air loses nothing: generation itself is still
  planned per day. *Raised to 15 min on 2026-09-27 (around H:45, `--horizon 15`) so that the top of the hour is preloaded in time:
  see the ADR-0011 addendum of 2026-09-27.*
- **Load the next hour on demand** (2026-09-24): button in the playlist header and in the right-click menu; the server loads the
  next scheduled hour (and whatever was due before it) without waiting for H:55, answering "heure 15:00 chargée (41 éléments)" or
  "aucune heure planifiée à charger : générez d'abord la programmation". `LoadNextHour` command, audited, allowed when a studio holds the air.
- **Cold start in the middle of an hour** (empty playlist, hour already under way: first launch, emptied database): the lines whose next one
  should already have started are **skipped** (state 3 on the log line, not loaded) and the air resumes on the current line, instead of replaying
  the hour from its start and shifting the whole day. A warm resume (playlist already filled) skips nothing.
- **mAirList breaks**: the converted `InsertList` event uses `timing=Normal` (the break starts at the end of the current track, like the mAirList
  container after the music block) and the converted clock no longer places a soft marker after the break: a marker would make the air wait in silence
  when the music block ends early (ADR-0032).

## Addendum of 2026-09-30 — complete hour, breaks included; generation of all lists, automatic every night

- **Finding** (test server): "each list is generated independently" left the `PUB15` / `PUB45` breaks without hours after 23/09 (the
  Programmation window and `program generate` only generated the main list), and the main list full at 60:00 with no room for them. Details and
  measurements in the ADR-0011 addendum of the same day.
- **Generate = all lists, breaks first.** "GÉNÉRER LA JOURNÉE" ("Generate the day", main list displayed), "Toutes les listes (écrans puis
  principale)" ("All lists (breaks then main)") in the Generate dialog (default choice from the main list), `program generate` without `--list`, and the API when an older
  client asks for the main list: each separate list in list order, then the main one. A named list (`--list PUB15`,
  break displayed) is generated alone, and the duration of the period's main hours is recalculated with it; `--list MAIN` = the main list
  alone. The report details each list.
- **The main hour reserves its breaks**: those that their `InsertList` events will insert into the hour (the event is authoritative; planned
  duration of the break's hour, otherwise its `TargetMs` target), placed as the action places them (Next position: after the line following
  the one playing at the trigger). The main hour is ≈ 57:05 with two breaks of 95 and 80 s, the hour totalling 60:00. A scheduled list
  that no event inserts is flagged in the main list ("Écran non inséré", "Break not inserted") and is not reserved. `InsertOffsetMin` remains
  informational.
- **Automatic generation every night** (03:30, D+1 to D+14, without touching existing hours, catch-up at startup, incident if
  the horizon drops below 7 days or if a generation fails) and **generation lock** (only one at a time per station, manual or
  automatic): see ADR-0011, decisions F and G of the 2026-09-30 addendum.
- **Rejected**: keeping per-list generations and "remember to generate the breaks" (this is what broke the test server); deducing the breaks
  from the grid alone (a list without an event never goes on air).

## Addendum of 2026-09-30 (continued) — breaks inside the hour: "Écran (liste séparée)" slot

- **Finding**: "when I generate a day, I don't get the H15 and H45 ad breaks". Inserted by their event at the moment they play,
  the breaks stayed invisible in the generated hour and in the on-air playlist, whereas mAirList shows them in advance (`AllFromSubPlaylist`
  container in the hour template).
- **Decision**: a clock slot **"Écran (liste séparée)"** ("Break (separate list)", `ListInsert`, list chosen) copies the lines of the break's hour into
  its place in the main hour; the lists stay separate (clocks, grid, campaigns, generation, editing and reporting unchanged:
  the copy follows its break and is not edited in the main hour). The break's hour switches to the **integrated** state (2), then loaded
  (1) along with the main hour; the `InsertList` action **does not insert an integrated break** (it counts its lines already in the main hour and
  returns that number, without error). **Lists with no Écran slot in the clock go through their event as before** (reserving
  their place, insertion at :15 / :45); so does a break not generated at the time of the main list. Details, hour timing and tests: "breaks
  inside the hour" addendum of ADR-0011 of the same day.
- **Break events**: kept by default (they never double up); to be turned off only when all the main clocks of the grid
  have their Écran slots (`docs/guide/administration/mise-en-antenne.md`, "Heures complètes et écrans dans l'heure").
- **Rejected**: merging the breaks into the main list (we would lose their own cycle and campaign filling); a new
  "load the break in advance" event (two mechanisms for the same line; the copy by the clock also says where the break plays).
