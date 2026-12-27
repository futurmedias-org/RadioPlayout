# ADR-0025 — Music sequences separate from clocks

**English** · [Français](0025-sequences-musicales.fr.md)

**Date**: 2026-09-22 · **Status**: Accepted · **Origin**: analysis of a production mAirList database

## Context
In mAirList, an hour is the product of two objects: the **hour template** (`templates`) gives the structure — top of the hour, music
blocks with duration, ad breaks, filling — and the **music template** (`musictemplates`) gives the colour — for each block, the ordered
sequence of folders to draw from in a loop. The day × hour grid assigns the two independently: 4 structures are enough for the whole
week of the pilot station, and 19 colours (daytime, night, weekend electro…) change the music without touching the structure.
On our side, until now, the clock carried both (`Pick` slots with a source, `Template` slots referencing their own sequence):
changing the colour of a time band forced a duplication of the clock.

## Decision
- **The block is the link between the clock and the sequence.** A `Template` or `Fill` clock slot carries a **block** number
  (`ClockSlot.Block`, 1 by default); a sequence slot carries its own (`MusicTemplateSlot.Block`). At generation, a `Template`
  slot without its own sequence — and any `Fill` slot without a source — loops over **the slots of that block in the sequence assigned
  to the hour**. If the sequence does not have that block, all its slots are used (explicit fallback, no empty hour). With no sequence at all, the
  generation writes a "Aucune séquence musicale" ("No music sequence") conflict and leaves the slot empty: no implicit source.
- **The grid assigns both**: `GridAssignment.MusicTemplateId` and `GridException.MusicTemplateId` (nullable), resolved by
  `GridResolver.ResolveBoth` with **the same precedence** as the clock (hour exception > day exception > most
  specific rotation > default). An exception without a sequence means "none": the exception and the grid cell it
  replaces are not mixed. The generated hour remembers the sequence used (`LogHour.MusicTemplateId`), visible in the GÉNÉRER preview and the log.
- **A sequence specific to the slot wins** over the grid's (`Template` with `MusicTemplateId`): special clocks
  (themed show) remain possible without going through the grid.
- **Editor in Programmation** (SÉQUENCES tab): list of sequences, numbered blocks, series of categories per block (add,
  order, remove), creation, duplication, saving; the GRILLE tab assigns clock + sequence (AFFECTER, "Assign") or the sequence alone,
  and writes it in the cell (sequence code to the right of the clock name). No UI in the ViewModels: everything is tested.
- **mAirList import**: `program sequence import <station> <file.csv>` (lines `CODE;Name;block;CAT1,CAT2,…`), after converting the
  folders to categories; the pilot station's templates go through this file at milestone 13 (the generator of the file from `musictemplates`
  lives with the migration tool, not in the server).

## Rejected
- **Merging sequence and clock** (previous state): each colour variant duplicated the structure; 4 × 19 clocks in the pilot station's database.
- **One sequence per clock** (single reference): does not cover "same structure, different colour depending on the hour", which is
  exactly the use case.
- **An implicit block by position** (1st music slot = block 1…): fragile as soon as a jingle is inserted; the explicit number
  can be read in the editor and in the CLI.
- **Deleting a sequence from the client**: no route as long as the grid can reference it; you rename or replace.
  To be added with a reference check when the need appears.

## Consequences
- EF migration `MusicSequences` (columns `Block`, `MusicTemplateId` on grid, exceptions, log hours); compatible 1.x contract
  (optional fields with default values).
- `LogGenerator.GenerateHour(hour, clock, gridTemplate)`; `HourPlan.MusicTemplate`; `SchedulingService` validates the existence of the
  sequence when the grid is written.
- CLI: `program sequences`, `program sequence set <station> <code> --b1 … --b2 …`, `program grid … --sequence CODE|none`,
  `program exception … --sequence CODE`, `program sequence import`.
- Client: `ILogStore.GetTemplatesAsync / SaveTemplateAsync / GetCategoriesAsync`, `GridEditorViewModel` (cell value = clock +
  sequence), `SequenceEditorViewModel`, `SequenceEditorPanel`, `--sequences` launch.

## Addendum of 2026-11-11 — deleting a sequence from the client ("Add the ability to delete a sequence if no block uses it")

The original decision rejected deletion from the client "as long as the grid can reference it", to be added "with a reference check when the need
appears". This check has existed since the ADR-0047 addendum of 2026-11-01
(`SchedulingService.DeleteTemplateAsync`). The need is here: the client had no way to remove a
sequence created by mistake or no longer useful.

- **Route**: `DELETE S/templates/{id}` (contract 1.28), permission `programmation.horloges`, that of `PUT S/templates`: whoever writes a sequence
  can delete it. 200 with the deleted sequence, 409 with the reason, 404 "séquence inconnue" ("unknown sequence"), audit `sequence.delete` (refusals included).
- **Unchanged rule, in a single place.** A sequence goes only when nothing cites it any more: no clock slot (sequence specific to the
  slot), no grid cell, no date exception, all lists and all rotations combined, past dates included. No database
  enforces this rule (no foreign key): it lives in `SchedulingService.TemplateDeleteBlockersAsync`, which the deletion calls
  before writing. The refusal is the first reason in that list: the deletion and the displayed reasons cannot diverge. The
  sentences themselves are in the contract (`SequenceDeletion.Blockers`): the client demo answers with the same words.
- **The client knows before asking.** `MusicTemplateDto.DeleteBlockers`, filled by `GET S/templates` and by the response of
  `PUT S/templates`: the reasons in operator's words (clock codes, number of cells, number of exceptions); empty: it can go;
  null: older server. They are computed for all the station's sequences in three grouped queries, not one per sequence.
  The client greys out its button with these sentences; the server always rechecks (another client may have set the sequence in the meantime).
- **Hours already generated do not change.** A log hour is a frozen copy: its lines remain, `LogHour.MusicTemplateName` keeps
  the sequence name, `LogHour.MusicTemplateId` keeps its old identifier (a mere trace, never read again for drawing). Regenerating an hour
  follows the grid of the moment.

### Rejected
- **Detaching automatically** (emptying the cells and slots that cite the sequence): a deletion that silently rewrites the grid leaves
  hours without colour at the next generation ("Aucune séquence musicale"). The operator reassigns first, seeing what they change.
- **Ignoring past exceptions**: a past date exception no longer serves generation, but the rule stays the same everywhere,
  the API and the client; the operator deletes it in the GRILLE tab. To be revisited if the case is a nuisance in operation.
- **A second computation path for display** (counting on the client from the grid it has read): the client only reads the grid of the
  displayed list; its counts would diverge from the server's rule.

### Consequences
- Contract 1.28, compatible additions: a 1.27 client ignores `deleteBlockers` and does not call the route; a 1.28 client facing an older
  server (`deleteBlockers` absent) does not offer deletion. No database migration.
- Tests: `SequenceDeletionTests` (reasons, grouped queries, generated hours intact), `SequenceDeleteApiTests` (200, 409 by kind
  of use, 404, permissions, 1.27 client).

### Review of 2026-11-11 — dangling references and simultaneous requests
The first version left three paths to a deleted sequence that was still cited, or to an internal error:
- **Clock saved after the deletion** (a client that kept the modified clock on screen): `SaveClockAsync` did not check that the
  sequence of a slot exists, and the generated hour came out empty. A slot that cites a sequence unknown to the station is now
  refused (400, `SchedulingService.UnknownSequenceInSlot`: "Créneau n : la séquence musicale n° x n'existe pas (ou plus)…").
- **Check then delete without a lock**: a grid cell, an exception or a clock written between the two cited a sequence that
  had disappeared. The deletion and any write that cites a sequence (grid, exception, clock) go through a **lock on the sequence's
  row**, taken first in a transaction (`LockTemplatesAsync`: on MariaDB `SELECT … FOR UPDATE`, exclusive lock on the
  row; on SQLite a write on the row, which takes the database's write lock): one waits for the other, and the second sees what the first wrote (refusal of
  the deletion, or refusal of the write). Inside the caller's transaction when it has one.
  **No foreign key**: a database that already contained a dangling reference would make the migration fail.
- **Two simultaneous deletions**: the second received a 500 (`DbUpdateConcurrencyException`). It now waits for the first and returns 404
  "La séquence X a déjà été supprimée.".
- Along the way, `PUT S/templates` with the number of a deleted sequence recreated it under another number: refused (409, "… n'existe plus
  dans cette station : elle a été supprimée. Pour la garder, enregistrez-la comme une nouvelle séquence (Dupliquer).").

Tests: `SequenceDeletionTests` (slot citing a deleted sequence or one from another station; interleaving forced both ways for
the grid, exceptions and clocks; writes and deletions in free concurrency with no dangling reference; two simultaneous
deletions; saving a deleted sequence), `SequenceDeleteApiTests` (400, 409, 200 + 404). MariaDB tests: see the second review.

### Second review of 2026-11-11 — MariaDB, shared transaction
On MariaDB (REPEATABLE READ), a **transaction shared** by several writes often reads before calling the service:
its snapshot is then taken **before** the lock, and a check by ordinary read did not see what a client had committed
in the meantime (the deletion could miss a cell that was set, a cell could cite a deleted sequence). The reads that decide are now made
in the most recent committed state: the existence of sequences by the locking read that takes the lock
(`SELECT … FOR UPDATE`), and what cites the sequence to delete by locking reads (`LOCK IN SHARE MODE`, `CurrentUsesAsync`).
SQLite is not concerned (the transaction holds the write lock, its reads are up to date). The sentences remain those of
`SequenceDeletion.Blockers`, for the list as for the refusal.

The audit of the loser of a double click is no longer a failure: "… par l'API : déjà supprimée par une autre demande".

Tests on MariaDB 10.11 (`SequenceDeletionMariaDbTests`, 14, ephemeral portable instance started by `MariaDbFixture`: `RADIO_MARIADB_PORTABLE`
variable when it is not in a parent folder of the tests; skipped without MariaDB): write during deletion and
deletion during write that really wait for the row lock (grid, exception, clock); deletion in a shared transaction that sees
a use committed by a client after its first read; write that cannot cite a sequence deleted in the meantime; 25 free races with no dangling reference or internal error. They fail without
the lock (`FOR UPDATE` removed) and without the locking reads.

## Addendum of 2026-11-11 — deleting a sequence: the client

The original decision rejected deletion from the client, "to be added with a reference check when the need appears".
The server has carried this check since 2026-11-01 and has exposed it since contract 1.28: route
`DELETE S/templates/{id}` and `MusicTemplateDto.DeleteBlockers` (the rule, its sentences and the server-side decision are in ADR-0025, addendum of the same day).

- **A "Supprimer…" ("Delete…") button in the SÉQUENCES header**, on the displayed sequence, next to Dupliquer. It is **greyed out as long as the
  server gives a reason** (`DeleteBlockers`: clocks that cite it, number of grid cells, number of date exceptions). The reason
  is in a tooltip (design system rule: disabled = muted, reason in a tooltip) **and written under the title** ("Ne peut pas être
  supprimée. …"): a tooltip on a greyed-out button is hard to discover. The client recounts nothing itself: it only reads the grid of the
  displayed list, its counts would diverge from the server's rule.
- **Destructive confirmation** ("Supprimer la séquence X ?", safe choice "Garder la séquence") which says that **hours already generated do not
  change**. After the deletion, the list is reread and the sequence that takes its place is displayed (the previous one if it was the
  last; a new sequence if the list is empty). The grid and the clocks immediately reread their choice lists.
- **Like a clock** for edge cases: a sequence never saved has nothing to delete (button greyed out, "Annuler" abandons the
  input); a modified, unsaved sequence can be deleted, the confirmation says that its changes go with it.
- **The server remains the judge.** A 409 that arrives between the read and the action is written with the server's sentence ("Séquence X non supprimée : … ",
  status bar and message), never an invented "refused"; the reread list greys out the button with that reason, and the changes in progress
  stay on screen. A 404 written by the server: it has already been deleted elsewhere, the reread list shows it.
- **No response is not a refusal** (timeout, cut, proxy, internal error after the write): `SequenceDeleteUnknownException`,
  the client rereads the list before concluding — "supprimée" ("deleted") if it is no longer there, "toujours dans la liste relue" ("still in the reread list") otherwise, "peut-être
  supprimée" ("possibly deleted") if the list itself cannot be reread. It never requests the deletion again by itself.
- **Compatibility.** Server older than 1.28 (`ApiLogStore.DeletesTemplates` false): button greyed out, "Ce serveur est trop ancien… ", the
  route is never called. A server that announces 1.28 without giving the reasons, or without the route (this repository's server copy: routing 404,
  no body): greyed out, or "Ce serveur ne sait pas supprimer une séquence", never a refusal or an assumed deletion.
- **The button follows this client.** A grid, an exception or a clock saved here immediately rereads what holds each sequence
  (`GridEditorViewModel.Written`, `ClockEditorViewModel.Saved` / `Deleted` → `SequenceEditorViewModel.RefreshUsageAsync`), without touching
  the edit in progress; what changes elsewhere arrives through synchronisation (ADR-0048).
- **Demo**: `DemoLogStore` answers like a 1.28 server, with the contract's rule and sentences (`SequenceDeletion.Blockers`).

### Rejected
- **"Supprimer" in a "…" menu** as in HORLOGES: the tab has no other secondary action to put there, and the request is to
  make deletion possible, therefore visible.
- **Always-active button that explains on click**: contrary to the "disabled = muted" rule and to the deletion of a category.
- **Automatically removing the sequence from the cells that cite it**: a deletion that rewrites the grid would leave hours without colour.

Tests: `SequenceDeleteTests` (headless: greyed out with the reason, layout at 1280 px, confirmed deletion and neighbour displayed, never
saved / modified, refusal arrived in the meantime, this client's grid, old server; API store in front of a fake server: 200, 409,
404, no response, 1.27 server, route absent; demo: the server's rule).

### Review of 2026-11-11 — what this client has not saved yet, and the deletion in flight
- **This client's unsaved work counts.** A clock modified in HORLOGES or cells modified in GRILLE that cite the
  sequence grey out "Supprimer…" with their reason ("L'horloge STD, non enregistrée, la cite : … ", "La grille, non enregistrée, la pose
  sur 2 case(s) : … "); the server does not know yet, the client does (`SequenceEditorViewModel.UnsavedUses`, set by
  `LogEditorViewModel`; reread when these tabs change state and when returning to SÉQUENCES). The confirmation no longer says "nothing
  uses it any more" but "no saved clock, grid cell or date exception".
- **After a deletion**, the grid and the clocks reread their choice lists; a modified clock keeps its changes
  (`ClockEditorViewModel.RefreshSequencesAsync`). A sequence deleted elsewhere but still cited by what is on screen is called
  "séquence supprimée" (slot, cell, exception), never "#4"; saving it is refused by the server with its sentence.
- **During the deletion**, until the response (or its timeout), the tab stays busy (counter: a reread that finishes no longer frees it)
  and its input is inactive; a reread coming from synchronisation waits for the end. At the end, the neighbour replaces only the deleted
  sequence: another sequence opened in the meantime stays, with its changes. More generally, a reread that finishes after the
  operator has started an edit does not reload it; of two simultaneous rereads, the most recent wins (no more doubled
  list). "Recharger" in the "modified elsewhere" banner explicitly abandons the changes before rereading.
- "INUTILISÉE" ("Unused") is no longer displayed when the server says the sequence is used somewhere other than the grid of the main list (breaks).

Tests (`SequenceDeleteTests`, 12 more): unsaved clock and grid, choice lists reread after deletion (clean and modified clock), sequence deleted
elsewhere named as such, deletion in flight with synchronisation reread (response received or lost), sequence
opened and modified during the flight, slow reread during an input, two simultaneous rereads, deletion whose list cannot be
reread. Each was verified by putting the corresponding defect back into the code (mutations): it fails.

### Second review of 2026-11-11 — sequence deleted elsewhere while being modified
If another client deletes the sequence this client is modifying, the reread list no longer contains it: the form stayed, and "Enregistrer"
sent number 0, which **recreated** it under a new number while announcing "enregistrée". The client now keeps the number of the
edited sequence (the server answers 409 "n'existe plus… Dupliquer", displayed as is) and says so as soon as it rereads: "La séquence X vient
d'être supprimée par un autre poste : « Dupliquer » la garde comme nouvelle séquence avec vos modifications, « Annuler » les abandonne."
"Dupliquer" makes it a new sequence, code and changes kept; never a silent recreation. The demo likewise refuses
the number of a deleted sequence. "INUTILISÉE" is no longer displayed when an unsaved clock or grid of this client cites it.
Tests: `SequenceDeleteTests` (reread by synchronisation or by a grid saved here, Enregistrer refused then Dupliquer, Annuler).

## Addendum of 2026-11-17 — categories arranged by folder in the editor — client side

**Finding** (screenshot of the SÉQUENCES tab): adding a category to a block went through a drop-down list that listed all the
categories flat. On a station imported from mAirList (more than a hundred categories, sound effects, jingles, ads and trash included), it
was unreadable. The clock editor had the same list for the source of a "drawn track" and for the cases of a Condition slot.

**Decision**, client side only (the contract does not change: categories and their `ParentId` are already read by the library):

- **A shared tree picker** (`CategoryTreePickerViewModel`, view `CategoryTreePicker`): each category under its parent, in
  the library's order (`CategoryOrder.PreOrder`: the station's numbers, then names, with a sign setting it last), folders
  collapsed, kind badge (MUS, JIN, PUB… shown with "Toutes" or on what is not music). **Musique** by default,
  **Toutes** on request; a search that finds nothing in music says how many it finds elsewhere. The search covers the path and the
  code, expands the folders that contain a result and keeps the parents, muted, for context. The active row, the one Enter takes,
  carries a 3 px bar (like the search results, ≥ 3:1).
- **SÉQUENCES**: a **CATÉGORIES** pane to the right of the blocks. You drag a category into a block: a line shows the exact position
  (top half of a cell = before it), the target block is underlined; on "Ajouter un bloc", one more block starts with it. The cells
  of a block can also be dragged by their handle, within the block or to another (the gesture the Avalonia client did not have yet).
  "Ajouter une catégorie…" replaces the block's drop-down list and opens the **add window** (same tree, search), which says where the
  category will go. `SequenceEditorViewModel.InsertCategory`, `AddBlockWith`, `OpenAddAt`; saving does not change (positions
  renumbered block by block).
- **Full keyboard**: Insert opens the window to place the category after the chosen one; ↓ in the search goes down to the active
  result, ↑ ↓ browse, → ← expand and collapse, Enter or double-click takes, Esc clears the search then closes; the added category
  receives the keyboard (Ctrl+↑/↓, Delete). Lesson: the row commands are read from the picker's context
  (`$parent[CategoryTreePicker]`), not from that of a list; ↓ then Enter takes the active row. A container with the `keepskeys` class
  keeps its navigation keys without modifier (`KeyRouter`): Delete or Enter in the tree do not target the screen's list behind it;
  function keys (FADE, STOP) always pass through. In SÉQUENCES, `ProgrammingScreenViewModel.SequencePickerHasFocus` also keeps
  Ctrl+↑/↓ out of the way while the keyboard is in the pane.
- **HORLOGES**: the same picker chooses the category of a drawn track, a fill and a "Titre tiré" case ("CODE · path" button,
  tree expanded below, current category marked ACTUELLE). It is shared cleanly: the picker rereads `Choices.Categories` at each
  opening and never returns "none" (`ForChoice`), which keeps the lesson without a drop-down list bound to the view.
- **Demo**: fourteen more categories, nested (Décennies › Années 80…, Genres › Électro › Club…, Bruitages › Ambiances,
  Pubs, a trash set apart), to show the tree.

**Rejected**: an Avalonia `TreeView` (its keyboard and selection do not follow "↓ then Enter" or the active row bar, and it
would have needed a second model for the search); a filtered drop-down list (unreadable beyond a few dozen entries, and it is
what lost the category); an order specific to the editor (the operator finds the folders of their library).

Tests (`SequenceCategoryTreeTests`, headless, 12): tree and filter of the pane; add window (search that expands, Enter, ↓ ↓ Enter,
"Toutes", button, Esc); double-click and → ←; drag from the pane to the line's position, to the end of another block, onto "Ajouter un bloc",
drop outside the blocks; drag a cell by its handle to another block; full keyboard then saving reread (same blocks, same
categories, positions renumbered); new sequence built by dragging and saved; source of a drawn track in HORLOGES;
active row bar and AA contrast of the texts; 1280 × 720 and 1600 × 900 screenshots. The tests that read the
drop-down list now read the choice button.
