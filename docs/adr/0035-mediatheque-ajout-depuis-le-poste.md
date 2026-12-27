# ADR-0035 — A "real database" library: adding files from the studio app, and the trash

**English** · [Français](0035-mediatheque-ajout-depuis-le-poste.fr.md)

**Date**: 2026-09-23 · **Status**: Accepted · **Origin**: the operator, in remote control mode on the test server: "the library must become a real
database like mAirList, I need to be able to add things from the client to the server".

## Context
Until now the library was only filled on the server side (scan of the roots, mAirList migration, command line). In mAirList, the database is fed
from the workstation: you drag files into the browser, they are copied into the storage and the item appears with its markers; you throw things
into a trash without losing the history. The server alone holds the files (ADR-0002) and the air: the studio app cannot write into the storage, it
has to go through the API.

## Decision
- **Contract** (`Radio.Contracts`, frozen before the implementation so that server and client could be worked on in parallel):
  `MediaUploadRequest(CategoryId, FileName, Length, KeepFileTags, Title, Artist)`, `MediaUploadResultDto(Item, Created, StoredPath, Warning)`;
  `IMediaStore` gains `CanUpload`, `UploadAsync(local path, request, progress)`, `TrashAsync`, `RestoreAsync` with default implementations (demo
  stores and test doubles unchanged). HTTP: `POST /media/upload?…` with **the raw file as the body** (`application/octet-stream`, no multipart
  form: easy to stream on both sides, exact progress, nothing held in memory), `DELETE /media/{id}` = trash, `POST /media/{id}/restore`;
  **Programmer** role; `trash` filter of the media page.
- **Server** (`MediaUploadService`): the file is streamed into `<root>/.upload-<guid>.part` then renamed; the root is **that of the category** (default
  category of the root), otherwise a root of the same family, otherwise the first active root — one flat storage per family like the mAirList
  "storages", the category remaining a database notion and not a folder. Sanitised name, collisions suffixed, extensions limited to those of the scan,
  4 GiB limit, announced size checked, nothing stays on disk on failure. The item goes through the scanner's "single file" path (tags, fingerprint,
  loudness, automatic markers, waveform): **complete right away**, without waiting for a scan. `KeepFileTags=false` applies the title and artist
  entered; the comment records "Added from the studio app by *account* on *date*". **Content duplicate** (same fingerprint): the copy is deleted and
  the existing item comes back (`Created=false`, warning); content whose item was "missing file" is **relinked** to that item (history, plays and
  manual markers kept). Audit `media.upload`, `media.trash`, `media.restore`; CLI `media trash|restore`.
- **Trash** = `IsEnabled=false`, file kept: out of the pages, the tree and the default search, **never drawn** by the generator nor by
  `InsertFromSource` / the fallback filling (verified, test), visible only under the `trash` filter ("Corbeille" node). No physical deletion from the
  studio app: it stays a server administration operation.
- **Client** (`MediaBrowserViewModel`, IMPORTS strip): AJOUTER DES FICHIERS… (Ctrl+Shift+A), AJOUTER UN DOSSIER… (recursive, audio extensions),
  drag and drop from the Explorer onto the list (selected category) or onto a category of the tree; upload queue in the view-model, **two transfers at
  a time** in order of arrival, state written per row (EN ATTENTE / ENVOI n % / ANALYSE / AJOUTÉ / DOUBLON / ANNULÉ / ERREUR + server message), Cancel
  per row, Cancel all, Clear finished, "Garder les tags du fichier"; the added row enters the list at its sort position, becomes current and is
  brought into view, the tree counters follow. Trash by right-click or Del (confirmation), **Ctrl+Z restores** the last item trashed, Corbeille
  filter with greyed rows and Restaurer, button in the item details. Everything is greyed out with the reason in a tooltip when the store does not
  accept files (insufficient role, demo). Upload on a second `HttpClient` without a global timeout (an on-air WAV exceeds the 15 s of ordinary calls).
- **Watching**: `ScanFileAsync` no longer rereads a known, unchanged and analysed file: `scan --watch` on the same root does not overwrite the title,
  artist and comment set from the studio app.
- **Installation**: the `radio` service must write to the roots (`chown -R radio:radio /srv/audio`, folders in setgid 2775; done on the test server
  on 2026-09-22); with Docker Compose, mount the library writable for the stations that receive files.

## Rejected
- **Multipart / form**: buffering in memory or on an intermediate disk, antiforgery to disable, approximate progress; the raw body is enough and stays
  readable with `curl`.
- **One folder per category on disk**: the category changes without moving the file (like mAirList); the storage stays flat per family.
- **Physical deletion from the studio app**: irreversible and worthless for the air; the trash keeps history and plays.
- **Network share written directly by the studio app**: bypasses the API, the analysis and the audit; the studio app does not see the server's storage.

## Consequences
- `MediaUploadService`, `ApiClient.PostStreamAsync`, `ApiMediaStore` (progress, `CanUpload` = role ≥ Programmer), "Corbeille" node of the tree,
  `MediaImportTests` (client, 17 cases), `MediaUploadTests` + end-to-end API (server, 11 cases, 403 for a presenter).
- Residual race, documented: a `scan --watch` in another process rereading the file while the upload is being analysed (last write wins); `run` does
  not start any watching, so no effect on the test server.
- Client tests 245 → 262; server 119 → 130.

## Addendum of 2026-11-05 — filing without moving files, sorting folders (operator's request: "sort the folders in the library better and also be able to move items between folders")

**Sorting** (on the studio app, `CategoryOrder`; reasons in the studio app's addendum of the same date). At each level of the tree: numbered names by value, then names in alphabetical order (case and accents ignored), finally what a leading sign sets apart (`_`, `>`). The server changes nothing about what it returns: `SortOrder` remains the order of its lists.

**Moving** (contract 1.19). Nothing existed to do it in bulk: `PUT /api/media/{id}` is one item at a time, `AssignCategoryAsync` saves in batches without a transaction and undoes nothing. Hence `POST S/media/move` and `POST S/media/move/undo`.
- **A category is unique**: moving = changing `MediaItems.CategoryId`. **A virtual folder is a membership**: moving from one folder to another = leaving the origin and entering the target; from a category = entering only. The category and the folders change independently (dropping on a category from a folder leaves the item in the folder).
- **The file never moves**: it is filing. The scan sets the category and the kind of a new item only (`MediaScanner`, verified by test: unchanged scan, modified file, watching).
- **Rotation**: the rows of a generated hour carry their item; nothing rereads them from the category. Only the next generation draws differently; the rows already in the playlist stay (verified by test). The studio app says so at the time of the gesture, in one sentence.
- **Confirmation only when justified**. Changing a track's category is a music scheduler's everyday gesture, and almost all music categories serve a clock: asking every time would make the gesture painful for nothing. So the server asks in only two cases: 50 items or more when the rotation is affected, or a clock or sequence source that would have nothing left to draw (subcategories counted, like the draw). The rule lives on the server: first response `applied: false` with the question, nothing written; an everyday gesture stays a single call.
- **Kind**: it follows the category between comparable kinds, as when a file is added (`MediaMoveRules.KindAfterMove`). Never for a voice track, a stream, a command or a hook montage: a music file dropped by mistake into a commands category must not become an action list. A category of kind "other" changes nothing; in imaging, jingle, identifier and sweeper remain what they are.
- **One call, one transaction, one version**: `ExecuteUpdate` in batches of 1,000 ids in a transaction under MariaDB's retry strategy, `SyncBatch` around it, audit in one line (`media.move`).
- **Undo**: the server returns `undo`, the exact state from before (category and kind item by item, those actually entered into and removed from folders); the studio app sends it back as is. An item already in the target folder does not leave it on undo.
- **Creating and deleting a folder** (`POST` and `DELETE S/media/folders`). Nothing allowed creating one (no API, no command line, no administration, no migration): dropping onto a folder would have been pointless. No renaming for now.

**Rejected**: one call per item (500 versions, 500 audit lines, half done in case of failure); moving the file on disk (the category is a database notion, see above); a confirmation decided by the studio app (it does not see the clocks).

## Addendum of 2026-11-07 — no more trash: deleting means deleting (operator's request: "Remove the trash principle, when we delete, it deletes in one shot")

**Context.** The trash was only a disabled item (`IsEnabled = false`, file kept). It is also the "off the air" state set by the mAirList migration (commands and streams that cannot be converted): in the database, nothing tells a thrown-away item from one deliberately set aside.

**One gesture, the item and the file** (contract 1.24, `POST S/media/delete`, `MediaDeletionService` shared by the API and the command line).
- **Preview, then confirmation.** Without `confirmed`, the server writes nothing and returns what will happen: the question ("Delete "Artist — Title"?", "Delete these 12 items?"), the detail (permanent, history kept, rows of upcoming hours, files kept, refusals), and the refusals item by item. The studio app asks this question in red ("Supprimer définitivement" / "Annuler", focus on "Annuler"), then sends the same request confirmed, without the refused items. A single call for N items (10,000 at most), one transaction, one `media` version.
- **The file leaves with the item**: otherwise the next scan would recreate it. Exceptions, item deleted and file kept, stated in the response and the audit: an item of another station reads the same file (same `FilePathHash`); the file is outside the scan roots and the voice tracks folder (the server never deletes elsewhere, and no scan would pick it up); the file is already absent (a deletion also cleans up "missing files"); a stream, a command or upcoming hooks have no file.
- **File that cannot be deleted (permissions, read-only volume, open file): refusal, nothing is deleted**, the reason is given. An item without its file would be recreated at the next scan; a half-deleted item would be worse than none. Order: the file is first renamed aside in its folder (`.<name>.<guid>.suppression`, an extension the scan ignores) — this is the permissions test; then the database, in one transaction; if it fails, the file goes back to its place; it is deleted only after the commit. If it then resists (rare case), the item is deleted and the file stays aside, reported (`SetAside`): to be deleted by hand.
- **Named refusals, the item stays intact**: on the air, loaded in a deck, upcoming in the on-air playlist, voice-over included (playlist in the memory of this process, and rows in the database for an air held elsewhere); fixed item of a clock (`ClockSlots.MediaItemId`): emptying the slot would silently change every generated hour, so change the clock first; **spot of a campaign**: refusal, even for a finished campaign — the foreign key would cascade-delete the campaign, its reservations and its proof of airing; deleting the campaign first is an explicit gesture, in its editor; on the station's cart wall (page and key named); inserted by an event, a trigger or an action list (`mediaItemId` attribute). The transaction rechecks the campaigns: never a silent cascade, even if a campaign appears between the preview and the confirmation.
- **Upcoming scheduled hours** (`SchedulingService.ReplaceDeletedItemsAsync`, called after the deletion: the catalogue no longer knows the item, no draw can pick it again): from the current hour onward, never an hour loaded in the playlist nor a past hour. A row of a clock slot is **replaced by a new draw** (source of the title or filling slot, otherwise the category of the deleted item, rotation rules respected, like "Remplacer"); a row with no possible draw (added by hand, imported, free voice, no replacement) is **removed**, its fixed time passes to the next one, like "Retirer"; a filled voice track slot becomes "to record" again; a voice-over is removed from its row. The rows of an embedded screen follow their screen. Each hour touched becomes "modified by hand" (version, author, studio app: ADR-0031). An hour that could not be taken over is named in the response, to be regenerated.
- **Around the item**: a copy of the same recording (content duplicate, other file) becomes the original, as after a new scan, and the response says so; folder memberships are deleted with the item.
- **History**: the as-run is never deleted; title and artist were already copied into it. The SACEM, SABAM, SUISA reports read the author, composer, publisher, label, ISRC and duration on the item: they are now copied onto the as-run rows of the item at deletion time (optional columns, migration `AsRunRightsSnapshot`), and the reports read the item, otherwise this copy. The History tab of an item disappears with it; the playlist and the hours already past keep their frozen rows.
- **Audit**: one `media.delete` line per deleted item (number, artist, title, path, fate of the file) and per refusal, written in the same transaction as the deletion, whatever the path (studio app, command line); the preview writes nothing.

**Older studio apps, and older servers.** `DELETE S/media/{id}` and `POST …/restore` do not change: a studio app older than 1.24 keeps its reversible trash, never a deletion it has not confirmed as permanent. A new route rather than the `X-Radio-Contract` header: a client announcing 1.24 without knowing the gesture (script, badly built studio app) would delete for good. A 1.24 studio app facing a 1.23 server never calls the route: "Supprimer…" becomes "Mettre hors diffusion…", a normal question that says the file is kept and that the server needs updating.

**What becomes of the existing trash.** No migration deletes anything: a deletion is always confirmed by a human, and the database does not tell a thrown-away item from one deliberately taken off the air. These items are **off the air** (never drawn nor broadcast, as before):
- on the studio app, the quick filter "Hors diffusion (N)", in place of "Corbeille", **shows only if some remain** (or while it is chosen); greyed rows, HORS DIFFUSION badge, "Remettre en diffusion" and "Supprimer…" (same preview, same question); the "Hors diffusion" node of the states leaves the tree, the filter replaces it;
- on the command line, `media restore` and `media delete`;
- studio apps not yet updated keep putting items there: they appear under the same filter.

**Studio app.** Del, right-click and the "Supprimer…" button of the right column (or "Mettre hors diffusion…" facing an old server), in all views; the item details carry "Supprimer…" (red button) and, if the item is off the air, "Remettre en diffusion"; deleted from the item details, the details close and the row leaves the list. Nothing else is undone: Ctrl+Z only undoes the last move. A refusal from the server is written in the status bar, without a question ("\"Artist — Title\" is on the air: wait for the end of its broadcast"). Permission `mediatheque.supprimer`, renamed "Supprimer des sons".

**Command line**: `media delete <station> <id>… [--confirm]` (without `--confirm`, the preview only), `media restore <station> <id>`; `media trash` says it no longer exists. **Web administration**: it has no list of items, nothing is added to it; its messages say "delete them" instead of "put them in the trash".

**Rejected.**
- Keeping a trash under another name, or a deferred deletion (purge after N days): the request is a single, permanent gesture.
- Deleting the item and keeping the file: the next scan would recreate it.
- Deleting the items of the old trash by a migration: they cannot be told apart from deliberately off-air items, and nothing is deleted without confirmation.
- A confirmation that lists the campaigns and then deletes them: a campaign is a commercial commitment with its proof of airing, and its deletion has its own editor.
- Emptying the clock slots or carts that cite the item: each generated hour, or the studio, would change without anyone having seen it.
- Removing all the rows of upcoming hours instead of drawing again: the hour would stay short, in conflict, until regenerated.
- An index on `AsRun.MediaItemId`: creating it on a table of several million rows would exceed the 60 s timeout of the startup migration; the rows of an item are read in batches of 1,000 items.

**Consequences.** Contract 1.24 on the server and studio app side. `MediaDeletionTests` (server: preview without writing, item and file deleted with the audit, shared file, absent, outside the library or without a file, duplicate copy promoted, refusals for air / deck / playlist / voice-over, clock, campaign, cart, event, locked file, upcoming hours replaced or removed, loaded hour intact, as-run and reports kept), end-to-end API (permission, preview, 404 after deletion, 1.23 studio app that only sets off the air). Studio app: `LibraryDeleteTests` (headless, red question with the server's words, row deleted, Ctrl+Z without effect, refusal without a question, no more "Corbeille" filter, "Hors diffusion" filter while any remain, item details that delete and close; screenshots `mediatheque-supprimer-1600x900` and `mediatheque-hors-diffusion-1600x900`), `MediaImportTests`. Deploying the server applies the `AsRunRightsSnapshot` migration (six optional columns) and brings in the 1.24 studio app (ADR-0055).

## Addendum of 2026-11-17 — also add to a category (contract 1.33)

Filing no longer only moves: "Ajouter aussi à…" puts a track in a secondary category without touching its main category or its file, "Retirer de
cette catégorie" takes it out (`POST S/media/categories`, permission `mediatheque.classer`). Moving a track to one of its secondary categories makes
it the main one; undo gives it back. Model, generator and compatibility: addendum of the same day of ADR-0006.

## Addendum of 2026-12-01 — moving a virtual folder (contract 1.36)

You could create and delete a folder, but not move it. `POST S/media/folders/{id}/move` (`VirtualFolderMoveRequest`: `ParentId`,
`null` = root; permission `mediatheque.classer`; audit `folder.move` with the old path, the destination and the new path) changes the parent
of a folder in `MediaAdminService.MoveFolderAsync`. The folder takes its subfolders and its items with it (the memberships do not move);
the materialised paths of the whole subtree are rewritten in the same save, and the `media` sync version follows (the other
studio apps reread the tree). Clocks and sequences designate a folder by its id: they draw in the same folder, subtree included, after the move.

Refusals: a folder goes neither into itself nor into one of its subfolders (409, `VirtualFolderMoveRules.IsInsideItself`, a rule shared with the
studio app, which greys out the destination); name already taken in the destination folder, case ignored as at creation (409); unknown parent or
parent of another station (400); unknown folder (404 **with a body**, to be told apart from the body-less 404 of an absent route). Already in that
place: returned as is. Compatibility: an older studio app does not call the route; a 1.36 studio app facing an older server does not offer the
gesture (`VirtualFolderMoveRules.FirstContractMinor`). Tests: `MediaMoveTests` (service), `MediaMoveApiTests` (Kestrel, permissions, audit).

**Fix of the same day (independent review).**
- *Concurrency*: reading, checks and writing take place in a transaction that first takes the lock on the station's folders (a no-op `UPDATE` of its
  folders: row lock under MariaDB; under SQLite, the immediate transaction already takes the write lock). Two crossed moves A→B and B→A read at
  the same time made a parent loop (A and B disappeared from the tree); the second now rereads after the first and gets 409. Creation takes the
  same lock.
- *Subtree*: it is followed by `ParentId`, no longer by path prefix, and the paths of the whole subtree are recomputed from the moved folder (a
  stale path is repaired). This matters for the air: the generator's catalogue and the actions take the subtree of a folder by path prefix.
- *What clocks and sequences draw*: the sentence "they draw in the same folder" above only held for the sources that designate the moved folder or
  one of its subfolders. A source that designates an **old or new ancestor folder** takes its subtree, so it loses or gains the items of the moved
  folder. The move then asks a question before writing (`VirtualFolderMoveRequest.Confirmed`, `VirtualFolderMoveResultDto.ConfirmQuestion` /
  `ConfirmDetail`, like the filing of items): only if the folder contains broadcastable items and a clock (Condition slots included) or a sequence
  draws in one of these ancestors.
- *Write refused by the database* (unique index `(StationId, Path)` according to MariaDB's collation, which confuses "Ete" and "Été"; parent deleted
  in the meantime): 409 with a sentence (`MediaAdminService.FolderWriteRefused`) and the failure audit, instead of a body-less 500. Same for creation.
- *Second review*: an ancestor common to the old and the new place (move between two siblings) keeps its whole subtree: it no longer counts for the
  question. The lock is protected by a MariaDB test (`FolderMoveMariaDbTests`, ignored without MariaDB), because under SQLite the immediate
  transaction is enough to serialise everything and no SQLite test would see its removal.

## Addendum of 2026-11-07 — AJOUTS strip: the progress bar no longer strikes through the size and the state (defect seen on a studio app)

On a screenshot from the operator, a blue line struck through "5,9 Mo" and the "AJOUTÉ" badge of each row. Cause: the theme gives a horizontal progress bar a minimum width of 200 px; in its 110 px column, it overflowed by 45 px on each side, over the size and the state, at 1280 as at 1600 px.
- **The bar gets its place and nothing but it**: minimum width reset to zero, it fits in its column. It shows only **during upload and analysis**: while waiting, the "EN ATTENTE" badge is enough; a finished row (added, duplicate, cancelled, error) has no progress to show. The column keeps its width, empty or not.
- **Rows stay aligned**: the cancel button's column has a fixed width; it used to collapse on a finished row, whose size and state then slid 28 px to the right.
- **The name is abbreviated before the size**: name and category form a single line of text, abbreviated ("…") instead of going under the size; the full name is in the tooltip. Likewise, the header summary ("2 en cours · 1 en attente · …") is abbreviated before the buttons, which it used to go under at 1280 px when all states sit side by side.
- **Verified**: `ImportsBandLayoutTests` (headless, 1280 × 720 and 1600 × 900, the seven states, a short name and an oversized name) compares the rectangles of the bar, the size, the state and the name in each row, the alignment from one row to the next and the header; screenshots `mediatheque-ajouts-etats-*`. Before the fix, the bar measured 200 px and overlapped the size.

## Addendum of 2026-11-08 — creating and deleting a category from the studio app ("Allow category management in the software: creation / deletion")

**Context.** A category could only be created through web administration or the command line; none could be deleted through the API. Yet a station starting out on the studio app files as it goes: it needs one more category, or to tidy up a category left empty.

**Decision** (contract 1.25).
- **Create**: `POST S/categories` (contract 1.14, unchanged). The studio app opens "Nouvelle catégorie": code, name (the code if empty), kind (that of the category chosen in the tree, otherwise music), optional colour (neutral palette in one click, or `#RRGGBB`). Always **at the root**: `CategoryCreateRequest` has no parent, and the tree is sorted by name (addendum of 2026-11-05). The studio app revalidates nothing: a refusal from the server (code already taken, badly written colour) is written **as the server writes it** in the window, which stays open. Once created, the category is reread everywhere (tree, AJOUTS strip, "Déplacer vers…") and becomes the current node, empty, ready to receive files.
- **Delete**: `DELETE S/categories/{id}` (contract 1.25), only a category that is **empty and unused**. The server says for each category what prevents it from leaving (`CategoryDto.DeleteBlockers`, same sentences as web administration: items filed in it, missing files and off-air items included, subcategories, clock or sequence slot, default category of a scan root). "Supprimer la catégorie "X"…" (right-click on the tree, "Plus d'actions") is **greyed out as long as the list is not empty**, and the reason is written below it in the menu, in addition to the tooltip: a greyed-out item is rarely hovered. The rule stays with the server, the only one to see the clocks and the roots; the studio app adds only a safeguard: if the tree, reread after a gesture from this studio app, shows items or subcategories that the list did not yet say, the gesture is greyed out with the same sentence.
- **Confirmation in red** ("Supprimer la catégorie" / "Garder la catégorie", focus on the second), like any permanent deletion: the rotation settings specific to the category leave with it. The server rechecks at the time of the gesture: a **409** arriving in the meantime (other studio app, administration) is displayed with its `detail` word for word, in a message that answers the confirmation and in the status bar, and the reread list greys out the gesture.
- **Server older than 1.25** (`DeleteBlockers` absent): the gesture stays visible, greyed out, with "Ce serveur est trop ancien pour supprimer une catégorie (contrat 1.25 requis) : mettez-le à jour." ("This server is too old to delete a category (contract 1.25 required): update it."); the studio app never calls the route (a body-less 404 would not say why). Creation stays offered (contract 1.14).
- **Permission** `mediatheque.classer` on the station, like filing: without it, neither "Nouvelle catégorie…" nor "Supprimer la catégorie…" shows (menus, palette).
- **Refresh**: after each gesture, the studio app rereads categories, tree and results without losing what was chosen (`ReloadSilentlyAsync`, which now returns the reread in progress instead of returning immediately: the gesture sees its own result). Version sync (contract 1.14) warns the other studio apps and screens. After a move or upload from this studio app, the category list is reread with the tree: an emptied category becomes deletable again without waiting.
- **Demo**: `DemoMediaStore` creates and deletes like a 1.25 server (same rules, same sentences), without clocks, sequences or scan roots of its own; the tests add refusals to it and play an old server on it.

**In passing.** The list said "La médiathèque ne répond pas" (with "Réessayer") after **any** refusal of a gesture (deletion, move, insertion…), for lack of distinguishing a read failure from a refusal. It now says it only after a failed read (`LoadFailed`); a refusal is written in the status bar (in full in the tooltip). The scheduling editors reread the categories without `DeleteBlockers`: a reread category stays equal to itself, the choice in a drop-down list holds.

**Rejected.**
- Offering deletion everywhere and letting the server refuse: we would learn afterwards what we can know beforehand.
- Recomputing the reasons on the studio app: it sees neither the clocks, nor the sequences, nor the scan roots.
- Moving the items automatically, or cascade-deleting the subcategories: emptying a category is a separate filing gesture, which is visible and can be undone ("Déplacer vers…", Ctrl+Z).
- Creating a subcategory: no parent in the contract; to be planned with renaming and moving a category.

**Consequences.** Contract 1.25 on the server and studio app side. Studio app: `LibraryCategoryTests` (headless: creation, refusals written as is, category chosen everywhere, gesture greyed out with the reason written, confirmation in red, gesture that follows a move and its undo, 409 arriving in the meantime, 1.24 server, account without the permission; API store in front of a fake server: 409 with its `detail`, 200 with the category, 1.24 server never called, creation posted and refusal, 1.13 server), `MediaBrowserTests` (read failure and refusal told apart). Screenshots `nouvelle-categorie-1600x900`, `categorie-creee-1600x900`, `supprimer-categorie-1600x900`, `supprimer-categorie-refus-*-1280x720` (folder `RADIO_SHOTS_DIR_CATEGORIES`).

## Addendum of 2026-11-17 — a track in several categories, studio app side (contract 1.33)

**Request.** A track that has to rotate in two colours forced the file to be duplicated. The server now keeps a **main category**
and **secondary categories** (model, generator, compatibility: addendum of the same day of ADR-0006).

**Decision, on the studio app.**
- **List**: a category page also asks for the tracks that are there as secondary (`MediaQueryDto.IncludeSecondary`, only facing a
  1.33 server). The Catégorie column always writes the main category; a row present through a secondary category carries the mark
  **AUSSI ICI** (a labelled badge, never a colour alone), elsewhere "+1" follows the name, and the tooltip lists the other categories. The tree
  writes "15 + 1" (filed + also there).
- **Gestures**: right-click "**Ajouter aussi à…**" (the "Déplacer vers…" window, categories only, category already held shown with no drop
  possible); dragging onto a category **with Ctrl** (Option on Mac): same gesture, the drag sentence says so; right-click
  "**Retirer de "…"**" in a category, active on the AUSSI ICI rows only (a row filed here is moved, not removed; the
  report says so); **Ctrl+Z** undoes the last addition or removal like a move (a single gesture to undo: the last one).
- **Item details**: "Aussi dans : …" under the category, and the header "Gold (+ Nouveautés)". Saving the item details sends no secondary category:
  the server does not touch them (`PUT S/media/{id}`), whatever the studio app.
- **Older server** (`MediaCategoryRules.FirstContractMinor`): none of the gestures is shown, the list does not ask for secondaries, and a
  drag with Ctrl **does not move instead**: it is refused with the reason written. `ApiMediaStore` never calls the route facing it.
- **Demo**: `DemoMediaStore` plays a 1.33 server (same rules and sentences: `MediaCategoryRules`, `CategoryRules.HasSecondaryItems`), or
  an older server (`KnowsSecondaryCategories = false`, tests).

**Rejected.** Editing the secondary categories in the item details (checkboxes): the filing gesture happens where you see the categories
(list and tree), and an item saved by an older studio app could not have lost them anyway. An "Ajouter aussi à" submenu of
a hundred rows: unreadable, the filterable window already exists.

**Consequences.** Contract 1.33 (shared). Headless tests `LibrarySecondaryCategoryTests` (addition through the window and through Ctrl-drag,
mark, removal, undo, item details, old server, URL and body sent by `ApiMediaStore`).

**Review (2026-11-17).** A move that changes the kind says how many secondary categories left (`SecondaryRemoved`); the item details
say "Plus dans : …" when saving removes some. Ctrl+Z of an addition only removes the items the server says it added
(`ChangedIds`), not those another studio app had already put there. GitBook: cap per hour (that of the main category), loss of a
secondary category when an older studio app undoes a move.

## Addendum of 2026-11-18 — secondary categories as tags in the item details — studio app side

**Finding.** "Aussi dans : …" as text could not be read at a glance, and nothing could be removed from the item details: you had to go back to the
list, open the right category and use the right-click.

**Decision.** The item details show, under the **main category** (label "Catégorie principale", always apart: it is changed by moving the
track), one **tag** per secondary category, with its **✕** to remove it, then a field **"+ Ajouter une catégorie"**:

- the suggestions open on focus and filter as you type (words in the path, case- and accent-insensitive; names that start with the
  typing first); each one writes its name and its parent's path ("Club · dans Gold") to tell two namesakes apart;
- not offered: the main category, the tags already set, and the categories that the **saved** kind of the track does not admit
  (`MediaCategoryRules.CanAlsoBelong`, the server's rule);
- Enter adds the chosen suggestion (the first as soon as you type; ↑ ↓ change it), a click too; Esc clears the typing, then closes the
  item details;
- each gesture is **one call** to `POST S/media/categories` (`MediaCategoryMembershipRequest`), right away, without Enregistrer; the item details'
  status bar says the result (`MediaCategoryRules.Summary`, server refusal included), then the list and the tree are reread (AUSSI ICI
  mark, "+1", counters) keeping the chosen row;
- with no response (timeout, outage, proxy), the item details reread the track and say "peut-être" ("maybe") or what the reread shows, never "impossible";
- **read-only, with the reason written**: server older than 1.33, account without the permission to file, off-air item, track without a
  main category, kind that fits no other category.

Multiple selection keeps "**Ajouter aussi à…**" and "**Retirer de "…"**" in the list: the item details open on one track only, and
the screen has no selection details. Ctrl+Z does not undo a gesture made in the item details (the tag is put back or removed with one gesture).

This replaces the alternative rejected above ("editing the secondary categories in the item details"): these are tags with an immediate gesture,
not checkboxes saved with the item details, and saving the item details still sends no secondary category. No change to the
contract or the server. Headless tests `SheetSecondaryTagsTests`.

## Addendum of 2026-12-01 — creating a subfolder in the selected folder — studio app side

- **Finding**: the server has accepted a parent since contract 1.19 (`VirtualFolderCreateRequest.ParentId`, name unique per path), but the
  studio app always created at the root of the folders.
- **Decision**: "Nouveau dossier…" creates in the **folder selected in the tree at the moment the window opens** (`MediaLibraryScreenViewModel.FolderParent`),
  at the root if the chosen node is not a folder (category, type, state). The window title says so ("Nouveau dossier dans "X""); changing the
  selection while typing does not move the creation. Same rule from the "Déplacer vers…" window.
- `IMediaStore.CreateFolderAsync(name, parentId)`; `ApiMediaStore` sends `parentId` (`null` at the root). No new version guard: the parent is
  part of contract 1.19, like the route; an older server answers a body-less 404 and the studio app writes that it is too old.
- **Demo** (`DemoMediaStore`) aligned with the server: known parent, materialised path, name unique in its parent, `fol:<parent>` node in the tree,
  refusal to delete a folder that has subfolders.
- Tests: `SubfolderTests` (Radio.Client.Desktop.Tests).
- **No response** (independent review): a timeout or an outage during creation is no longer announced as "Dossier non créé". The studio app rereads
  the tree and says what happened: created (the folder is in the reread tree, it becomes the target), "n'apparaît pas encore" (absent from the
  reread tree: the request may still be waiting at the server and succeed after the reread, so the studio app does not claim a failure), or
  maybe created (tree impossible to reread). `RefreshTreeAsync` now returns true or false depending on whether the tree was reread.
- Expanding the parent is not necessary: virtual folders do not collapse, a subfolder is always seen under its parent.

## Addendum of 2026-12-01 — moving a virtual folder from the studio app (contract 1.36)

- **Server**: `POST S/media/folders/{id}/move` (`VirtualFolderMoveRequest`), the folder takes its subfolders
  and its items with it, subtree paths rewritten; refusals: into itself or a subfolder (409), name taken in the destination folder (409),
  unknown parent (400), unknown folder (404 with a body). Contract copied as is (`Media.cs`).
- **Studio app**: drag a folder of the tree onto another folder, or onto the "Dossiers" group for the root; or right-click "Déplacer le dossier vers…", the
  "Déplacer vers…" window in folder mode (`MoveTargetPickerViewModel.Folder`): root and folders, except itself and its subfolders, its current
  folder marked ICI. The server's refusals are stated before the gesture (`MediaBrowserViewModel.FolderMoveRefusal`, shared rule
  `VirtualFolderMoveRules.IsInsideItself`); a refusal from the server is written as is; with no response (timeout, outage), the studio app writes that the
  folder is **maybe** moved and rereads the tree.
- **Compatibility**: `IMediaStore.CanMoveFolders` = permission to file **and** `ServerContractMinor >= VirtualFolderMoveRules.FirstContractMinor`
  (36). Facing an older server, the menu stays visible but greyed out, the reason written below; nothing is sent. A body-less 404 (route
  absent despite the announced version) becomes the same message.
- **Tree**: `RefreshTreeAsync` used to rebuild the tree only if nodes appeared or disappeared; a node that changes parent or
  name now rebuilds it too (otherwise the moved folder stayed displayed at its old place).
- **Demo**: `DemoMediaStore.MoveFolderAsync`, same rules and sentences as the server; `KnowsFolderMove = false` plays an old server.
- Tests: `FolderMoveTests` (Radio.Client.Desktop.Tests).
- **Independent review (studio app)**: the server asks a question when the move changes what a clock or a sequence draws from an ancestor
  folder (`VirtualFolderMoveResultDto.Applied` false): the studio app asks it ("Déplacer le dossier" / "Annuler") and sends the request
  confirmed only on yes; on no, "laissé à sa place", with no error. With no response, the studio app rereads the tree and says "déplacé" or
  "n'apparaît pas encore" (the request may wait at the server and succeed after the reread: no failure claimed) according to it ("peut-être" only if the tree cannot be reread), never as an error. The demo follows the subtree by
  `ParentId` and answers an unknown folder like the server's 404 with a body; it has no clock that draws in a folder, so never a question.

## Addendum of 2026-12-01 — a category choice is no longer cancelled silently ("sometimes it cancels the change") — studio app side

Two windows let the item details believe they were saved while the server did not have the operator's choice; the next reread
(sync echo, often that of our own save) then put back the server's category, with no banner:

- **silent reread**: the item details wrote their fields, then waited for the history before saving their signature. A category
  chosen during this wait entered the "saved" signature;
- **saving**: the signature was taken *after* the server's response. A field changed during saving counted as
  saved.

Now `MediaDetailViewModel.LoadAsync` first reads everything (item, categories, history), then writes the fields and the signature in a single
go, with no wait between the two. A silent reread (`OnExternalChangeAsync`) that finds the item modified during its read
overwrites nothing and shows the banner "Modifié ailleurs · Recharger". Saving keeps the signature of **what was sent** to the
server: a field changed during the upload stays to be saved. "Recharger", asked by the operator, always replaces the fields. No
change to the contract or the server. Tests `SheetCategoryRevertTests`.

## Addendum of 2026-12-01 — category checkboxes in the item details ("categorise a file directly in its details, with checkboxes as in mAirList, more readable") — studio app side

**Decision.** Under the tags, the item details show a **tree of categories with checkboxes** (`SecondaryCategoryCheck`, built with
`CategoryTreePickerViewModel`: order, parents and paths of the library):

- it only lists the categories that the **saved** kind of the track admits (`MediaCategoryRules.CanAlsoBelong`), those where it already is
  secondary (so it can be removed from them), the main category, and the parents of all that as context (greyed text, no checkbox);
- the **main category** stays designated apart: marked PRINCIPALE, **without a checkbox**, it is still changed in the "Catégorie principale"
  list;
- **each checkbox is an immediate gesture**, exactly that of the tags (`ChangeSecondaryAsync`): one `POST S/media/categories` call,
  without Enregistrer, same report, same written refusal (the checkbox goes back to the server's state), same "peut-être" when the response
  is lost (the checkbox shows what the reread found), same guard against a concurrent reread (`_secondaryVersion`).
  The checkbox is bound both ways; the item details then put it back to the state they know. The command is never disabled (a disabled
  checkbox would lose keyboard focus);
- **read-only** (server older than 1.33, without the permission to file, off-air item, without a main category, kind with no other
  category): the tree is not shown, the reason is written as for the tags;
- **the tags stay** above the checkboxes, with the "+ Ajouter une catégorie" field. The tags are the summary readable at a
  glance (the tree can scroll, a checked box can be out of view), the only read-only view, and the ✕ removes without looking for the
  checkbox; the field remains the shortest path on the keyboard when you know the name. The three act on the same state and show it
  immediately: checking makes the tag appear, ✕ unchecks the checkbox.

This does not go back on the alternative rejected on 2026-11-17 ("checkboxes saved with the item details"): these are not fields of the item details,
saving still sends no secondary category (`IsDirty` does not depend on it). No change to the contract or the server.

**Rejected.** Replacing the tags by the checkboxes (loss of the summary and of the readable read-only view); showing all categories with
disabled checkboxes for the excluded kinds (noise, and contrast of disabled checkboxes); designating the main category in the tree (the
request keeps it apart; see the open question below).

**Open question.** In mAirList, all the categories of an item are equivalent. If "as in mAirList" also meant
"choose the main category in the same tree", that is a product decision (changing the main one goes through the
list today, with its kind rules): not settled here.

**Consequences.** Headless tests `SheetCategoryChecksTests` (check and uncheck by click and Space, focus kept, main one without a checkbox,
kind, refusal, lost response, read-only, old server, saving without a secondary category) and two more cases in
`SheetCategoryRevertTests` (box checked during a silent reread, second box during a gesture in progress). Screenshot
`fiche-cases-1600x900`. No collapsing or search in the tree: it scrolls beyond 220 px (to be revisited if a station has hundreds of admitted
categories).

**Review (2026-12-01).**
- **Box checked during a reread, a save or another gesture**: it is no longer put back silently. The wanted state is noted per
  category, the box shows it, the status bar says it ("Club" checked: the addition is sent as soon as the item details have finished rereading or
  saving") and the gesture is sent as soon as the item details are free, one call at a time. This is frequent: each successful gesture causes a
  sync echo that rereads the item details. The last click wins: a double click on the same box during the addition ends unchecked (the addition
  done, the removal follows). If the item details no longer allow the gesture in the meantime (permission, off-air, pending main category or kind), nothing is
  sent and it is written. The `_secondaryVersion` guard protects the result as for a direct gesture.
- **Main category or kind chosen without being saved**: the tree follows the saved state, so it hides and the item details write "Enregistrez
  d'abord la nouvelle catégorie principale : les cases suivent la catégorie enregistrée." (or "… la nouvelle nature …"). Without this,
  checking the future main one would have sent it as secondary. The "+ Ajouter une catégorie" field keeps its previous behaviour.
- **Keyboard focus**: the boxes update in place as long as the tree keeps its shape; when it is rebuilt (category created or
  renamed elsewhere, category kept only because it was secondary and has just been unchecked), the view puts the focus back on the
  box of the same category, otherwise on the box nearest to the old place.
- **Lost response and reread impossible**: the box takes the state from before the gesture, which the item details still know, and the status bar says
  "peut-être … rechargez-la avant de recommencer". No three-state box: the unknown state is written, and "Recharger" lifts it.
- Context parents in `Brush.Text.Secondary` (the grey of the captions stayed too pale for a category name); a single tooltip per
  row.

**Second review (2026-12-01).**
- **Cumulative report**: when the queue goes out in several gestures, the status bar writes them all, refusals and "peut-être" first ("… n'est
  pas de la même nature que cette catégorie. "Titre" ajouté aussi à "C". … "); a success no longer erases a refusal or a doubt written just
  before, and the sentence stays an error. Only one drain at a time, even when the end of a gesture restarts the queue while it is running.
- **Click order**: the queue is a list; a new click on a box already noted puts it back at the end of the queue with its latest state.
- **Closing the item details with boxes pending**: closing asks ("Des cases attendent encore d'être envoyées ("Club") : elles
  ne le seront pas." · Fermer sans les envoyer / Continuer l'édition). Once confirmed, the queue is emptied: nothing is sent after closing, where
  a refusal would be seen by nobody. Pending boxes do not make the item details "modified": they are not fields.
- **"Recharger" requested by the operator** (footer of the item details or "Modifié ailleurs" banner): the queue is emptied before the reread, and the
  item details write "Fiche rechargée. Cases non envoyées : …". Reloading means "show me the server": a gesture that would go out just
  afterwards would contradict what the operator has just asked to see. Silent rereads (sync echoes) keep the queue.

More tests: `SheetCategoryRevertTests` (box checked during a reread, unchecked during a save, second box during a
gesture, double click on the same box, two boxes pending with one refused), `SheetCategoryChecksTests` (main category or kind pending, focus restored after rebuild).
