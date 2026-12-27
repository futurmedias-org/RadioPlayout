# ADR-0032 — Migrating the mAirList database to the Radio schema

**English** · [Français](0032-migration-mairlist.fr.md)

**Date**: 2026-09-22 · **Status**: Accepted (extended on 2026-09-30 and 2026-10-30) · **Request**: taking over a station run under mAirList

## Context
A mAirList database (schema v24) holds all the knowledge of the air: thousands of items with their markers and attributes,
the folder classification, the rotation settings, the music templates and hour templates, the grid, the ad breaks and their
campaigns, the airing restrictions and often more than a million as-run lines. mAirList's mechanisms and their
counterpart on our side are described in `docs/migration-mairlist.md`. It must be taken over without unexplained
loss and it must be possible to start again.

## Decision
- **An importer in the server** (`Radio.Server.Core.Migration`, command `radio-server migrate-mairlist <station> --source … --root …`) that reads the
  mAirList database through a separate MySQL connection (never writing to the source) and writes through the existing services (`SchedulingService`,
  `EventService`) to benefit from their validations. **Idempotent**: running it again updates (items by path fingerprint, categories,
  clocks, sequences, lists, campaigns by code or name); the as-run log is imported only once. **Everything that does not translate is written
  in the report** (counters + warnings in a file), never lost silently. `--dry-run` counts without writing.
- **One folder = one category**, tree kept, family (item type) given by the root folder (MUSIQUE, HABILLAGE, PUB, VOICE
  TRACK, FLUX, SCRIPT, otherwise other) and refined by the name (SWEEPERS → sweeper, TOP HORAIRE → station ID). Readable codes without accents or
  numeric prefix ("1 Nouveauté" → `NOUVEAUTE`), de-duplicated by suffix. An item in several folders takes the highest-priority
  rotation folder, then the first one outside the trash; the other memberships are flagged, not modelled: categories
  are enough for the generator. (Families and rotation folders first came from folder identifiers of the first database taken over:
  see the addendum of 2026-10-30.)
- **Paths**: `storages.defaultLocation` (`D:\mairlist\<Storage>`) is re-based on `--root` (`/srv/audio/<Storage>`), the relative
  file name follows; one scan root per storage. File presence is checked at import (`IsMissing`), except with
  `--no-check-files`; the `--keep-metadata` scan then completes format, analysis and waveform **without overwriting the curated titles, artists,
  albums and years** (new scanner option, ADR-0002 unchanged for new files).
- **Items**: `totalduration` → duration; markers in seconds → ms (CueIn/Out, StartNext → segue, Ramp1-3 → intro 1-3, HookIn/Fade/Out,
  Outro, FadeOut → fade duration from the end, FadeIn → duration from the cue-in, Loop) with **inconsistent pairs dropped** rather than
  corrected; `amplification` → forced gain; attributes → fields (Year, Genre, BPM, Mood, Language, ISRC, Album, Album Artist,
  Publisher, Copyright/Label, Composer, Lyricist), the rest in the comment. 168 h restrictions: **mAirList counts from Monday 0:00,
  we from Sunday** (`System.DayOfWeek`); conversion checked on weekend assignments. Commands (`.mls` scripts)
  and streams (URL missing from the database) are imported **disabled** with the reason in the comment.
- **Settings**: separations in hours → minutes, mAirList penalties × 10 (scale of ADR-0027), `MaxPenalty` likewise; a folder's
  `SchedulerSettingsOverride=on` overrides apply to its category **and to its descendants** with no override of their own.
- **Scheduling**: `musictemplates` → sequences (blocks → categories; a fixed item in a sequence is flagged); `templates` →
  clocks through a time counter that follows the structure: StartOfHour → soft marker 0, Random → draw in the category,
  MusicBlock → fill up to the cumulative time (block n), sub-playlist → reservation of the break's time at its projected hour
  (H+15, H+45) **with no marker after it** (a soft marker would make the air wait in silence when the block ends early; the cosmetic FixTime of the breaks is not carried over), Advertising → `AdBreak`, AutoHookContainer → `AutoHook`,
  MusicFill → end-of-hour fill, EndOfHour → soft marker 60:00, Specific → fixed item (fixed time = soft marker).
  `subplaylists` → break lists named after their minute (target duration; codes `ECRAN15`, `ECRAN45` since the addendum of 2026-10-30) **and an hourly event `InsertList … timing=Normal`** at the break's minute (chained: the break starts at the end of the current track, like the mAirList container after the music block),
  as ADR-0020 provides. `Default` assignments → grid (mAirList day % 7), sequence of the same cell; `Special` flagged
  (a recurring rule does not turn into a dated exception by itself).
- **Campaigns**: one `item_campaigns` row = one campaign (name = spot title · start date if no description), break by
  block number → list, priority and activation carried over.
- **As-run**: `playlistlog` streamed, station local time → UTC, source `mairlist`, key `ml:<uniqueid>`, listeners 0 = unknown;
  `PlayCount` / `LastPlayedAt` counters recomputed: the separation memory exists from day one.

## Rejected
- **Replaying the mAirList scripts** or guessing stream URLs: outside the database; they are disabled and listed, to be recreated as actions.
- **Virtual folders for secondary memberships**: few cases, and the draw is done per category; to be revisited if a use
  (mix, themed playlist) requires it.
- **Taking over `playlist` (2 M lines)**: these are hours already played or scheduled by mAirList; the as-run log is enough for history and
  generation is replayed on our side. An hour-by-hour comparison remains possible from the source database for verification.
- **Importing accounts** (two superadmins): the server's accounts already exist with their roles.

## Consequences
- `MairListSource` (MySqlConnector, read-only), `MairListSnapshot`, `MairListImporter`, `MairListImportReport`; `ScanOptions.KeepMetadata`
  and `scan --keep-metadata`; CLI option `--source/--root/--prefix/--dry-run/--no-asrun/--asrun-from/--no-check-files`.
- Procedure in `docs/migration-mairlist.md` (export of the useful tables, `mairlist_src` database, mapping, simulation, import, scan, verification).
- Tests: in-memory snapshot (SQLite) covering each family, rerun without duplicates, simulation, codes.

## Addendum of 2026-09-30 — `AllFromSubPlaylist` becomes a break slot

- **Finding**: the break imported as a simple time reservation (`InsertList` event at :15 / :45) was visible neither in the generated hour
  nor in the advance playlist, unlike mAirList (field feedback: "I don't get the H15 and H45 ad breaks").
- **Decision**: `AllFromSubPlaylist` (and `SubPlaylistContainer`) of a main-list hour template becomes a
  **"Écran (liste séparée)"** slot (`ListInsert`) pointing to the sub-playlist's imported list, **chained** (no fixed time, no marker: the break follows
  the music block, like the mAirList container), label = sub-playlist name. The import's time counter keeps the projection of
  the break at its minute for the bounds of the following blocks ("Bloc 2 jusqu'à 44:20" unchanged). The "Écran <code>" events are still
  created: they do not insert an integrated break (ADR-0011 addendum of 2026-09-30, "breaks inside the hour"). An `AllFromSubPlaylist` in a
  break clock, or pointing to a sub-playlist that was not imported, keeps the old behaviour (reserved time) and is flagged.
- **Clocks already imported**: `radio-server clock screens <station> --from-mairlist --source "…Database=mairlist_src…"` rereads the
  hour templates of the original database and adds the Écran slots at the positions of the `AllFromSubPlaylist` (right after the slot coming from
  the item that preceded it, found by kind and label, otherwise right before the one that followed it), without touching the other slots or the
  clocks that already have an Écran slot; it also converts a main-list AdBreak slot with no campaign into an Écran slot to the
  list inserted at the same minute, keeping its time and timing. `--dry-run` to read the report without writing.

## Addendum of 2026-10-30 — configurable mapping, rules by name by default

- **Finding**: the importer carried the conventions of the first database taken over: root folder identifiers → families
  (`RootKinds`), identifiers of the "hot" rotation folders (`HotMusicFolders`), storage prefix (`Z:\data_mairlist`),
  `PUB15` / `PUB45` codes of the break lists. The software is a product for many stations: another database would have been badly
  classified without anything flagging it.
- **Decision**: a **mapping** (`MairListMapping`) replaces these constants. By default, everything is **deduced from names**:
  rules on the root folder names (Musique / Music → music, Habillage / Jingle → imaging, Pub / Advertising → ads, Voice →
  voice track, Info / News → news, Tapis / Bed → bed, Flux / Stream → stream, Script / Commande → command, otherwise other, flagged) and
  on subfolders (Sweeper → sweeper, Top horaire / Station ID → station ID); rotation folders = those drawn by the music
  templates then the hour templates, in their order; storage prefix = folder common to all storages; break list =
  prefix `ECRAN` + minute read in the sub-playlist name ("H15", "14h30", ":45").
- A **JSON file** (`--mapping`, comments allowed, unknown properties rejected) imposes what must be imposed: families by
  identifier or by folder name (`folders`) and storage (`storages`), additional rules (`rootRules`, `subfolderRules`),
  disabling of built-in rules (`builtInRules`), rotation folders (`rotationFolders`), prefix and imposed break lists
  (`screenCodePrefix`, `screens`). An imposed folder applies to its subfolders; decision order: the imposed folder, the
  subfolder rule, the nearest parent, the root rule.
- `--print-mapping` writes the mapping deduced from a database (roots and subfolders that change family, storages, rotation,
  breaks), commented, re-readable as is; the simulation displays the applied mapping and writes it in the report; a root
  folder with no recognised family is a warning. `--prefix` becomes optional; `--screen-prefix` sets the break prefix.
  `clock screens` uses the same mapping and also finds a break by the insertion minute of its list.
- **Consequence for a database already imported** with the old codes: rerun with `--screen-prefix PUB` (or a mapping file that fixes it, with the folders and rotation of that database) to update the same lists instead of creating
  others.
- Tests: default rules on a database with English names, mapping file (identifiers, names, rules, rotation, breaks),
  readable errors, re-reading of `--print-mapping`, full import; test data without any real station name.
