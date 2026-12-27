# ADR-0006 — Library schema: per station, markers in the database, hashed paths

**English** · [Français](0006-schema-mediatheque-multi-stations.fr.md)

**Status**: accepted (2026-09-20)

**Decisions**:
- A `MediaItem` belongs to **one station**. The same file used by two stations gives two items (independent cues, categories, history and counters).
  De-duplication by content fingerprint (size + first 256 KB + last 256 KB, SHA-256) therefore happens **within** a station.
- Markers are stored in two sets: `Auto*` (analysis) and manual (which take priority). The effective one is computed by `EffectiveCues()`; the file
  tags never carry a marker.
- The file path (up to 1024 characters) cannot be indexed in utf8mb4 on MariaDB: uniqueness rests on `FilePathHash` (SHA-256 of the normalised path,
  case-insensitive on Windows).
- Search: a normalised `SearchText` column (lower case, no accents) with a MariaDB **FULLTEXT** index in boolean mode (prefixes); `LIKE` fallback on
  SQLite. Indexed filters: (station, kind, category), artist, title, last airing, date added, missing/active.
- Virtual folders as a materialised-path tree (`/Musique/Années 80`), many-to-many link with the items.

**Alternatives rejected**: a global item shared between stations (rotation histories get mixed), markers in the tags (files rewritten on a share,
incompatible with several stations), a JSON column for the cues (not filterable, opaque migrations).

## Addendum of 2026-11-17 — one track in several categories (contract 1.33)

**Finding.** An item belongs to a single category (`MediaItems.CategoryId`). A track that must rotate in two colours (for example "Courant"
("Current") and "Danse" ("Dance")) forces the file to be duplicated: two item details, two histories, two "track" separation keys. The same song can
then air twice within three hours, once per item, and the statistics are split between the two.

**Decision: one primary category and secondary categories.** The design was written before the code; the points left open are settled on the more
cautious side and flagged as such.

### Model, migration, contract
- `MediaItems.CategoryId` changes neither meaning nor place: it is the **primary category**. It files the track in the library, gives the "Déplacer"
  ("Move") gesture its nature, supplies its **category rules** (separation windows, penalty budget, per-hour cap) and the count for the caps.
- New membership table `MediaItemCategories (MediaItemId, CategoryId, AddedAt)`, with key (item, category), an index on the category, and cascading
  foreign keys to `MediaItems` and `Categories` (the cascade is only for deleting a whole station: see below). A row is never the item's primary
  category: any gesture that makes a secondary category the primary one removes the row.
- EF migration `MediaItemCategories` (creates the table only, no data touched: with no rows, everything behaves as before) and SQLite supplement
  `SqliteCreateMediaItemCategories` (an existing SQLite database gets the table at startup; same text as `EnsureCreated`, checked by a test).
  **Deployment with migration.**
- Contract **1.33** (provisional number, renumbered at merge; single threshold `MediaCategoryRules.FirstContractMinor`): `MediaItemDto` and
  `MediaDetailDto.SecondaryCategoryIds`; `MediaQueryDto.IncludeSecondary` (parameter `secondary=true` of `GET S/media/page`);
  `MediaTreeNodeDto.SecondaryCount`; `POST S/media/categories` (`MediaCategoryMembershipRequest`: also add, or remove, without moving; permission
  `mediatheque.classer`, like filing; audit `media.categories`); `MediaMoveUndoDto.SecondaryCategoryId` / `WasSecondary`.
- **Nature**: an item enters a secondary category only if a move to it would not change its nature, among comparable natures
  (`MediaCategoryRules.CanAlsoBelong`): a music track does not enter jingles; a stream, a command, a voice track or a hooks montage enter no secondary
  category. An item with no primary category gets none ("rangez-le d'abord", i.e. file it first). Refusals are named, item by item; nothing is
  written for them.

### Generator
- **Sources**: `MediaCatalog.Matches` keeps a track if its primary category **or** one of its secondary categories is in the source, subcategories
  included (a "Classiques" source draws a secondary track of "Classiques 80"). The source's other filters (years, energy, genre, mood, folder) apply
  as before. A track with no secondary category goes through the single test it had before.
- **Rotation and separations**: a track stays **a single candidate** (`Candidate`), with a single last reference (`LastRef`) and its track, title,
  artist and album keys. Separations are computed on the track, never per category: a pass drawn by "Courant" keeps the same track out of "Danse" for the
  duration of the window. The "least recently aired first" order is shared by both categories.
- **Category rules** (windows, budget, per-hour cap): those of the **primary category**, wherever the track is drawn. The per-hour cap counts tracks by
  primary category (`PlannedEntry.CategoryId` unchanged). *Open question, cautious answer*: a track filed in "Courant" and drawn by "Danse" does not
  count towards the cap of "Danse" and does not take its windows. This is the only reading where a track's rules do not depend on the source that drew
  it, so no draw brings it back earlier; if operations want the opposite, it will need an explicit rule and its tests, not a side effect.
- **`NoCandidate`, empty source**: `PoolSize` and the messages count the secondary tracks; a category that holds only secondary tracks is not "empty".
  Nothing else changes in the conflicts.
- **`PickSource`** and the log lines do not change; the line keeps the track's primary category, and `SourceLabel` still says the slot.
- **Strict identity**: with no `MediaItemCategories` row, the catalogue, the candidate order, the draws and the log are the same as before. Checked by a
  SHA-256 fingerprint of a 24-hour log (a clock that draws in every category and one subcategory, category rules, caps, soft time, seed 5) computed on
  `main` (1b7e135) **before** the feature and pinned in `MultiCategoryGenerationTests`; same fingerprint when tracks receive a secondary category that
  no source draws. Performance: one more query when loading the context (the station's `MediaItemCategories`), one empty-array test per candidate; the
  20,000-track test stays under its limit.
- A six-hour replay on the real engine in simulated time (`AirSimulation`) where tracks have secondary categories: no silence, tops on the hour, no
  track replayed before its separation unless its line says so.

### Outside generation
- **"Régénérer la suite"** ("Regenerate the rest") and **replacing a line of a deleted item**: when the original slot is lost, the fallback source
  stays the primary category of the old line (earlier behaviour). The draw goes through the catalogue: it also sees the secondary tracks of that
  category.
- **Filler and fallback** (`AirFillService`): a categories source also keeps the secondary tracks, **unless their primary category is off the air**
  ("> ", "Z_") and is not chosen explicitly: a track filed aside does not come out because it was added elsewhere (cautious answer). "Toute la
  musique" ("All the music") and the "musique de l'heure" ("music of the hour") stay computed on the primary category.
- **"Insérer depuis une source" action** ("Insert from a source"): the category also draws its secondary tracks (same order, least recently aired
  first).

### Reference checks
- **Deleting a category**: refused as long as it carries tracks as a secondary category ("La catégorie X porte encore N élément(s) en catégorie
  secondaire : retirez-les d'abord de cette catégorie."), as for its filed tracks. Cautious answer: silently removing tracks from a rotation is not an
  acceptable side effect.
- **Deleting an item**: its rows leave with it (`MediaDeletionService`, explicitly, like its folders), and when a station is deleted
  (`StationAdminService`).
- **Deleting a virtual folder**: unrelated, nothing changes.
- **Changing a category's nature** (administration): the memberships already set remain; the draw does not look at the nature.

### Move, import, CLI, exports
- **Move** (`POST S/media/move`) to a secondary category makes it the primary one and removes the row; undo gives it back (`WasSecondary`). An undo
  sent back by an older studio app (without these fields) restores the primary categories only. The "would have nothing left to draw" question counts
  the secondary tracks. Same rule (the row leaves) for the item details (`PUT`), adding a file linked to an existing item, and batch filing.
- **mAirList import**: unchanged. An item in several folders still gets a single category (the first rotation folder) and a warning. *Cautious
  answer*: creating secondary categories automatically would change what each category of an already imported station draws at re-import time; the
  operator adds them from the studio app (the warning says so). A re-import keeps the secondary categories set from the studio app and only removes
  the one that becomes the primary.
- **Web administration** (it shows and changes the primary category), **CLI**, **exports**, **statistics and reports** (as-run, royalties, hours
  audit): they read the primary category, as before; the airing reports carry no category. A track drawn through its secondary category airing is one
  airing of the track, counted once.

### Older studio apps
- A 1.30 studio app does not ask for `secondary=true`: its category pages, counters and item details show only the primary category.
- Its `PUT S/media/{id}` carries no secondary categories and **never touches them** (the route does not read them); only the one that becomes primary
  disappears.
- A 1.33 studio app facing an older server offers none of the gestures (contract below `FirstContractMinor`) and the item details list only the
  primary category.

### Addendum of 2026-11-17 (independent review): nature, undo, simultaneous add, rollback
- **Nature changed**: when a gesture changes a track's nature (a move to a category of another nature, item details, batch filing with alignment,
  adding a file linked to an existing item), its secondary categories that the new nature no longer admits (`MediaCategoryRules.CanAlsoBelong`) are
  removed in the same operation: a track that became a jingle does not stay in "Danse", which a music slot would draw. The result says so
  (`MediaMoveResultDto.SecondaryRemoved`, third number of `AssignCategoryAsync`, item details returned without them); undoing a move does not give
  them back.
- **Undoing a move**: the primary category put back is removed from the track's secondary categories (another studio app may have added it there in
  the meantime): never the same category as both primary and secondary.
- **Simultaneous add of the same pair** by two studio apps: the key violation is expected and absorbed (retry row by row, without the rows already
  there); the gesture stays idempotent, never a 500 error. `MediaCategoryMembershipResultDto.ChangedIds` names the items that entered (or left) through
  the request: the studio app only undoes those.
- **Tree counters**: grouped in the database by pair (secondary category, primary category); only the tracks that have several secondary categories
  are read row by row, so as to count once a track present in two subcategories of the same family.
- **1.30 studio app undoing a move to a secondary category**: it sends the undo without `WasSecondary`; the track gets its primary category back, but
  the secondary category that became primary through the move is lost, without a warning (a 1.33 studio app gives it back). Written in the operations
  documentation (GitBook, library).
- **Rollback to a server without the feature** (1b7e135 or older, same database): the migration is not undone, the `MediaItemCategories` table stays
  but is no longer read. Tracks are only drawn through their primary category; a category that drew only secondary tracks becomes empty for the
  generator ("empty source" conflicts at the next generations, filler and fallback moving on to the next source). Rolling forward again finds the
  memberships as they were. Before a rollback, check the clocks that draw in such categories (the "+ n" counter of the tree with no filed track).

### Addendum of 2026-11-17 (second review): undo, re-import, simultaneous add
- **Undoing a move** applies the same nature rule: a track that is music again leaves the jingles category that another studio app had given it in the
  meantime (`MediaMoveResultDto.SecondaryRemoved` of the undo).
- A **mAirList re-import** that changes an item's nature removes its secondary categories of another nature (counter "categories secondaires retirees
  (nature)" and a warning in the report).
- **Simultaneous add**: the batch restarts from a savepoint; a row found already there (written by the other studio app) is counted neither in
  `changed` nor in `changedIds` (it counts in `unchanged`), and an undo does not remove it.
