# ADR-0028 — Weekly 168-hour airing mask per item

**English** · [Français](0028-masque-diffusion-168h.fr.md)

**Date**: 2026-09-22 · **Status**: Accepted · **Origin**: analysis of a production mAirList database

## Context
mAirList restricts an item through `item_restrictions.hours`, a mask of **168 cells** (7 days × 24 hours), plus a validity period.
On our side, dayparting was the **product** of two masks, hours (24 bits) × days (7 bits): it was impossible to express "Saturday
morning and Sunday evening", or to migrate the pilot station's restrictions directly.

## Decision
- **A 168-character mask of `'0'`/`'1'`** per item (`MediaItem.WeekMask`, index `day × 24 + hour`, day = `System.DayOfWeek`,
  0 = Sunday, station local time). Null = no restriction. All `'1'` is normalised to null. Shared helpers in
  `WeekMasks` (contract): `IsAllowed`, `Set`, `FromLegacy`, `Normalize`, `Count`.
- **The 168 h mask takes priority** over the old hours × days masks when it exists; the old fields are still read (existing data,
  earlier clients) and are **derived** on save from the item details (hours and days where at least one cell is
  open) to stay consistent when read. No data migration: an item without a 168 h mask keeps its behaviour.
- **Respected by the generator** (`Candidate.IsAvailableAt`, hard filter never relaxed) and **flagged on manual insertion**: in
  the log editor, any line outside the mask or the period is an `ItemUnavailable` warning recomputed at each edit (never
  accumulated); in the library, inserting into the playlist writes "ATTENTION : hors masque de diffusion (mar 09h, n/168 heures autorisées)"
  after the confirmation. Never refused: the operator decides, the trace remains.
- **Item details**: clickable 7 × 24 grid (Monday first, click = cell, headers = whole column or row, TOUT AUTORISER ("Allow all"),
  INVERSER ("Invert")), "n/168 heures diffusables" counter, read-only without the Programmer role.
- **CLI**: `mask <station> <id> --allow "lun,mar 6-9" --deny "all 0-5" | --set <168 × 0/1> | --clear` (displays the grid), and
  `mask import <station> <file>` (lines `id;mask168`) for the pilot station's `item_restrictions` at milestone 13.

## Rejected
- **Three 64-bit integers**: compact but unreadable in the database and in exports; 168 characters can be read, diffed and
  imported from a `SELECT`.
- **Replacing the old masks with a data migration**: pointless (the 168 h mask takes priority) and risky on a production database;
  they will disappear when no reader asks for them any more.
- **Refusing manual insertion outside the mask**: the live operator always has a reason; the written warning is enough and the as-run log
  keeps the trace.

## Consequences
- EF migration `WeekMask` (column `MediaItems.WeekMask`, 168 characters); compatible contract (`MediaDetailDto.WeekMask`,
  `MediaUpdateRequest.WeekMask` optional).
- `IMediaInsertTarget.LastWarning` (default null); `PlaylistInsertTarget` checks period and mask at the moment of insertion.
- Client: `WeekCellViewModel` / `WeekRowViewModel` in the item details (replace the 24 + 7 buttons), commands `ToggleWeekCell`,
  `ToggleWeekDay`, `ToggleWeekHour`, `AllWeek`, `InvertWeek`.

## Addendum of 2026-12-01 — toggle a whole day from its header — client side

Field feedback: "click on a row or a column to turn it all grey or green". The decision above provided for clickable column
headers, and the `ToggleWeekDay` command existed in the item details, but the Avalonia client displayed the day names as
plain text: only the hours (rows) toggled.

- The "Lun" … "Dim" headers are **buttons** wired to `ToggleWeekDay`: column fully open → closed; otherwise → fully
  open (same rule as the hour button). The change is saved with the item details, like a click on a cell (Enregistrer, Ctrl+S).
- **A label, not colour alone**: each header (`WeekDayHeaderViewModel`) carries an accessible name and a tooltip that state the day
  and the effect of the next click ("Mercredi : fermer les 24 heures" / "… ouvrir …"); without the right to edit, the header
  goes back to a plain label (no button, no Tab, no hover) whose tooltip says "Lundi : lecture seule, votre compte ne peut pas
  modifier le masque de diffusion".
- **Keyboard**: the header is reached with Tab and toggles with Space or Enter. Text colour: `Brush.Text.Muted`, that of the captions
  (contrast already checked).
- Rejected: a drag to paint a range of cells (outside the request; the click per day and per hour covers the feedback).

Headless tests `SheetWeekDayHeaderTests` (click, keyboard, read-only: no button, click has no effect).
