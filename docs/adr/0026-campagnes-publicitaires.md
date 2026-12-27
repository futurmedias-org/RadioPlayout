# ADR-0026 — Ad campaigns: day × hour × break reservations, break filling, proof of airing

**English** · [Français](0026-campagnes-publicitaires.fr.md)

**Date**: 2026-09-22 · **Status**: Accepted · **Origin**: analysis of a production mAirList database

## Context
In mAirList, an ad break (`AdContainer` at H+15 and H+45) is filled from campaigns: `item_campaigns` gives the spot, the period and
the priority; `item_campaign_entries` gives the grid of reserved airings (day × hour × break). Breaks are opened and closed by fixed
jingles and completed by "fillers" (short segues) up to a target duration (80 s in the pilot station's database). On our side, breaks were separate
lists (`LogList` PUB15 / PUB45, ADR-0020) filled by hand or by an ordinary clock: no notion of reservation, no
proof of airing per advertiser.

## Decision
- **A campaign = a spot + a period + a priority + a grid of airings.** `AdCampaign` (station, name, advertiser, `MediaItemId`
  of the spot, inclusive local dates, priority, active, notes) and `AdCampaignSlot` (day of week, local hour, break = `LogListId`,
  number of airings in the break). A campaign can reserve several breaks; a break can be the main list (0).
- **The `AdBreak` clock slot is the only entry point for reservations.** When a list is generated, this slot places the spots
  reserved for that break, that day and that hour (period respected), **by decreasing priority then name**, each as many times as
  reserved. `MaxItems` caps the break: the surplus is written in the report ("écran plein : non placés …", "break full: not placed …"), never silently lost.
  No reservation → information written, empty break; spot not found or file missing → named error.
- **The target duration of a break is carried by the list** (`LogList.TargetMs`, `program list add … --target 80`): filling (`Fill`)
  and duration conflicts are computed on this target instead of the hour; a break shorter than its target is a **warning**
  (not an error: nothing goes silent on air, the break is inserted by the `InsertList` event), a longer break is still flagged.
  The typical break clock: opening jingle → `AdBreak` → `Fill` filler up to the target → closing jingle.
- **Proof of airing from the as-run log**: `CampaignReportAsync` counts the reservations of the period (grid × campaign days,
  station local time) and the actual airings of the spot (`AsRun`, same `MediaItemId`), timestamped list included. The report does not
  match reservation and airing line by line: the spot can also play outside a break (cart, manual insertion) and that counts.
- **Editor in Programmation** (CAMPAGNES tab): list of current campaigns (finished ones on request), details, spot chosen among the
  Ad-type items of the library, clickable 7 × 24 grid per break (click = reserve / release, right click = one more airing,
  headers = whole column or row), "n passages/semaine · m sur la période" counter, airing report in place.
- **mAirList import**: `program campaign import <station> <file.csv>` (`Name;Advertiser;spot;start;end;priority;list;days;hours[;count]`),
  produced from `item_campaigns` / `item_campaign_entries` with the migration tool (milestone 13), after converting the spots.

## Rejected
- **Filling breaks without an `AdBreak` slot** (implicit as soon as a list has reservations): contrary to the "no implicit
  source" rule; the clock says where the spots go, and a list can mix reservations and fixed imaging.
- **An optimisation engine** (automatic spreading of a contract's airings over the period, balancing advertisers): mAirList
  does not do it either; the explicit grid is what traffic sells. To be revisited with a real commercial specification.
- **Reserving a spot per hour without a break** (main list): technically possible (break = 0), but the `AdBreak` slot must exist
  in the main clock; documented, not promoted.
- **Matching reservation ↔ airing line by line**: would require the campaign identifier on each log and as-run line;
  the `PUB · <campaign>` label on generated lines is enough for reading, the count per spot is enough for billing.

## Consequences
- EF migration `AdCampaigns` (tables `AdCampaigns`, `AdCampaignSlots`, column `LogLists.TargetMs`); compatible contract (`ClockSlotKind.AdBreak = 5`,
  `LogListDto.TargetMs` optional, DTOs `AdCampaignDto` / `AdCampaignReportDto`).
- `LogGenerator.GenerateHour(hour, clock, gridTemplate, logListId, targetMs)`; `GenerationContext.Campaigns`; `HourTiming.Apply(…, targetMs)`.
- API `GET/PUT /campaigns`, `DELETE /campaigns/{id}`, `GET /campaigns/{id}/report?from&to`. CLI `program campaigns`, `campaign add|book|unbook|remove|report|import`.
- Client: `ILogStore` campaigns, `CampaignEditorViewModel` + `CampaignEditorPanel`, `--campaigns` launch.

## Addendum 2026-11-11: removing a break from an hour

"Retirer l'écran de cette heure" ("Remove the break from this hour", contract 1.29, `DELETE S/log/hours/{hour}/screens/{listId}`, permission `programmation.log`, audit
`log.screen.remove` naming the removed spots), for any scheduled hour, free or not (the need comes from the free hour, ADR-0011 of the same
day: a long show that must not be cut by the :15 break).
- **What happens**: the break's hour is emptied in its list ("hand-edited" edit); its copies leave the main hour,
  its hour is no longer integrated, its `InsertList` event no longer inserts anything (hour without lines) and the time reserved for it in the main
  hour is given back. The other hours of the break do not move.
- **Campaigns**: nothing changes in the campaign. The reservation stays (the statement counts "reserved" from `AdCampaignSlots`); the removed spot
  does not play, so the statement counts one airing fewer ("aired" from the as-run log). No automatic carry-over to another hour.
- **Refusals** (409): main hour loaded in the on-air playlist (the lines are then removed in the playlist) or past, break already inserted
  by its event.
- **Limit**: a generation that overwrites the break's list without "keep hand-edited hours" brings the break back (slice 2).

## Addendum 2026-11-17: breaks are edited from the hour (contract 1.34)

The operator works in the main hour of the LOG; the integrated ad breaks are blocks there (consecutive lines of the same break, opening
and closing imaging included, `ScreenBlocks` in the contract, shared with the client). Three gestures are added, all with permission
`programmation.log`, the break's list always being authoritative.
- **Remove a spot from the break** (`DELETE S/log/hours/{hour}/screens/{listId}/entries/{entryId}`, audit `log.screen.line.remove`): the line removed
  in the break's hour is the one of the **same rank** as the designated copy, never a search by item (a spot can appear twice), and
  only if the copies are up to date (`ScreenIntegration.SameContent`, otherwise 409 "the break has changed"). The order of the break hour and of the copies
  stays the same: the loader always links copy k to line k (`MarkScreensLoadedAsync`), billing stays right. Campaign: the
  reservation stays, the statement counts one airing fewer (Q3: no "removed by hand" mention in the statement); the audit names the spot and the
  campaign (label `PUB · <campaign>`), and an information note is placed in the break's hour, kept through the following edits.
- **Remove the break from this hour**: unchanged (addendum of 2026-11-11), but in one go (see below). After this deliberate removal (empty
  break hour, hand-edited), the `ScreenMissing` conflict of the main hour is information (Q6), no longer a warning.
- **Move the whole break** (`POST S/log/hours/{hour}/screens/{listId}/move`, audit `log.screen.move`): the break's hour does not change. Its
  fixed or soft time stays **at the same instant** (Q1): the ordinary line that takes its place inherits it, as for a moved line; without it,
  the break loses it (never a marker in the wrong place). Never in the middle of another break. A later edit of the break keeps its new
  place (`ScreenIntegration.Refresh` reinserts at the index of the first copy). No reordering of spots from the hour (Q4), no
  move to another hour (Q5: "Retirer" then "Insérer").

**Writing against the loader.** Until now, an edit read the hour's state in one context, then wrote; removing a break wrote
the break, then the main hour, in two commits. The loader could load the hour between the two: stale copies on air and wrong
matching. Now every hour edit (`EditAsync`) is done in **one transaction** that starts by claiming the hour:
`UPDATE LogHours SET Version = Version + 1 WHERE Id = @id AND State IN (0, 2) [AND Version = @expected]` (`ClaimHourAsync`). Zero rows:
409 ("has just been loaded", or "modified in the meantime"), nothing is written. An integrated break hour (state 2), or a gesture from the hour,
first claims the main hour (same condition; fixed order main then break, that of the loader), and the copies follow in the same commit.
The loader, which writes the same row to mark it loaded, waits for the end of the transaction (SQLite: `BEGIN IMMEDIATE`; MariaDB: row
lock). If the loader read the hour **before** the transaction and writes after: the copies of an edited break are recreated, its write on a
vanished row fails (EF concurrency exception), the hour is not loaded and will be on the next turn; only a pure move (lines
kept) would go through in the old order, with no effect on matching. The loader itself is not modified.

**"Move up" the line that follows a break**: `MoveEntryAsync` brought any position that fell in the middle of a break back after it, so the line stayed
in place. A line moving up now goes before the break; a line moving down and an insertion go after (unchanged).

### Review of 2026-11-17

- **A moved-up break no longer cuts silently.** Its fixed time stays at the same instant on the line that takes its place; if this marker would cut the
  previous line (seen on the engine: a track cut at 2:16 instead of 3:45), the server computes it before acting (`PlanScreenMove`, dry run
  on a copy of the lines): without a choice (`ScreenMoveTiming.Ask`), 409 `screen_move_cut`, nothing is written; `KeepFixed` keeps the cut,
  `MakeSoft` makes the time soft. The `…/move/preview` preview states the cut; the client offers both, soft time by default. Limit: the
  computation does not count the breaks inserted by their event.
- **The loader is conditional too.** It moves an hour to state 1 with `UPDATE LogHours SET State = 1 WHERE Id = @id AND State = @read AND
  Version = @read` (`LogLoader.TakeHourAsync`), in the three paths (automatic loading, hour following a free hour, "Charger une
  heure", "Load an hour"). An edit that slipped in between its read and its write raised the version: the hour is not loaded, nothing enters the playlist,
  it is reread on the next turn; "Charger une heure" claims the hour before removing anything from the playlist. The previous paragraph
  ("the loader itself is not modified") no longer holds.
- **Information reserved for removal gestures.** "Retirer l'écran de cette heure" and the removal of the last spot place a dedicated note in
  the break's hour; only an empty break carrying this note becomes information in the main hour. Emptied otherwise (lines removed in
  the break's list, media deletion), the warning remains. The note disappears as soon as the break has lines again.
- **Hand-edited main hour**: editing an integrated break also marks the main hour (author, workstation, date), as the plan
  provided; a generation that keeps hand-edited hours therefore keeps it too.
- **Configurable claim** (`HourClaim`): `Planned` = `State IN (0, 2)`; `Loaded` (hook, not used here) =
  `State = 1 AND LogListId = 0 AND NOT IsFree AND Version = @read`, version mandatory. `EditAsync` reads the version before the claim in the
  transaction and requires it in the claim (`versionBeforeClaim`), so that a future change can set `LoadedVersion ??= versionBeforeClaim`.
- **Voices do not go through this claim**: recording, placing or clearing a voice (`VoiceTrackService`) writes the hour through its own path.
  It raises the version (the loader sees it), but is not refused by a conditional update.
- A retry of the transaction (MariaDB) replays the mutation: the counters of `ReplaceDeletedItemsAsync` start from zero again within the mutation.

### Second review pass of 2026-11-17

- **Claim and lines in one go**: `LogLoader.SaveTakenHourAsync` does the conditional update of the hour and the write of its lines
  in a single transaction (under the retry strategy). If writing the lines fails, nothing is written: the hour stays in its previous state
  and loads on the next turn (never "loaded" with nothing in the playlist). "Charger une heure" removes nothing from the playlist before this
  commit: on failure, the playlist stays as it was.
- **The main hour is marked "hand-edited" only by gestures made from the hour** (removing a spot, removing the break; the
  move edits the main hour itself). An edit in the break's list (traffic, media deletion) updates the copy
  without freezing the main hour: it stays regenerable and reloadable.

## Addendum 2026-11-17: breaks are edited from the LOG hour (contract 1.34) — client side

Client side (the server is described in the addendum of the same day). An integrated break is a block of the main hour
(`ScreenBlocks`, shared with the server), chosen by its header or by one of its lines; the code lives in `LogEditorViewModel.Screens.cs`
to stay clear of the editor's other work.
- **The break header is a selection in its own right** (`LogEditorViewModel.SelectedScreen`, row kept by `LogPageViewModel`):
  Delete removes the break from the hour (gesture of 1.29), Ctrl+↑ / ↓ moves it. On a break line: Delete removes it from the break for this
  hour, Ctrl+↑ / ↓ moves the whole break; "Remplacer" stays in the break's list. The same commands (Delete, Move up, Move down)
  apply to the selection: labels and tooltips of the menu and the bar follow ("Monter l'écran", reason for the grey).
- **Last spot (Q2)**: two confirmations, the whole break first (default choice), then "Retirer le spot seul".
- **Fixed time (Q1)**: the status says where it goes ("reste au même instant : elle passe à …") or that it is removed, read from the response.
- **An ordinary line jumps a whole break**: the position sent is already at the edge of the break (`ScreenBlocks.Snap`), which also fixes
  "Move up" of the line that follows a break against a 1.30 server; the status says the actual position read in the response.
- **Drag and drop**: a targeted break counts as a block (top half, header included = before it; bottom half = after) and the line is
  placed at its edge (`ListRowDrag` receives where to place the line); a break header or line carries the whole break. A refused drop says so on
  the targeted line then in the status (other hour: "Retirer" then "Insérer" from the Médiathèque; loaded hour; past hour;
  server too old).
- **Compatibility**: `ILogStore.SupportsScreenEditsInHour` (contract ≥ 1.34); below that, gestures greyed out with `ScreenInHourRules.TooOld`, a
  404 without a body reads as "server too old". With no response (cut, 502/503/504), `LogEditOutcomeUnknownException`: the client says
  "peut-être" ("maybe") and rereads the hour, whole break removal included.

### Review of 2026-11-17

- **Fixed-time break moved**: before sending, the client asks for the preview (`ILogStore.PreviewScreenMoveAsync`); if the inherited fixed time
  would cut the previous track, it asks "Garder l'heure fixe 13:45 (coupe « X » de 1:29)" or "Rendre l'heure souple (pas de coupure)",
  the latter by default (safe choice, Esc), then sends `ScreenMoveTiming`. Without a cut, nothing is asked. The status says where the time went.
- **Last spot (Q2)**: counts the last line that is not imaging (jingle, ID, sweeper, bed, command), whatever its kind.
