# ADR-0034 — UX pass: cue editor and library, mAirList style

**English** · [Français](0034-passe-ux-cue-mediatheque.fr.md)

> [!NOTE]
> Decision written for the first studio app, since replaced by the Avalonia client (`src/Client/Radio.Client.Desktop`). The ergonomic choices still hold;
> the files, controls and classes named here may have been renamed or removed.

**Date**: 2026-09-22 · **Status**: Accepted · **Origin**: feedback from the operator, in remote control mode on the test server ("the Close buttons don't
work, the UX of cue, library and clocks needs a big improvement"; "on the cue, I need to see where playback is"). Clock / weekly grid part: ADR-0033.

## Context
After the mAirList migration (ADR-0032), the client was used for the first time on a real library (8,800 items) and with real markers.
The screens had been built to prove the engine, not for a studio: inert "Close" buttons (`IsCancel` only closes modal windows, and these are opened
with `Show()`), a cue editor that worked with the mouse only and had no visible playhead, a paginated library with no sorting or filters, and one action
per click. The operator comes from mAirList: they expect a dense, keyboard-driven studio app with no dialogs.

## Decision
- **Closing**: a class handler in `App` (any `IsCancel` button closes its window after the normal processing) and, in each reworked window, an explicit
  close command (stops the headphone preview, asks for confirmation if unsaved). Esc closes the stateless secondary windows; the Programmation
  ("Scheduling") window keeps Esc for deselecting (ADR-0033).
- **Cue editor** (`CueEditorViewModel` without an interface, `WaveformEditor`): a "cursor, then key" model. The cursor is placed with a click, the
  wheel or the arrow keys (±10 ms, Shift ±100 ms, Ctrl 1 s), then a letter sets the marker (I O S N R H J L A F), Del hands it back to automatic,
  Ctrl+Z undoes step by step (200 levels, one drag = one step), Ctrl+S saves, **Enter saves and closes**. The gesture table is unique (`BuildKeyMap`)
  and generates the RACCOURCIS ("Shortcuts") panel. Each row has an editable `mm:ss.mmm` field (`CueTime`), ◉ "set at cursor", → cursor, "listen"
  as on the air (3 s before a segue / outro up to the cue-out), AUTO / EFFACER ("Clear") and its consistency error (`CueRules` unchanged).
  **Playhead**: line, triangle and time in the ruler, followed at each UI clock tick from the headphone preview position (`ICueStore.PositionMs`),
  with automatic scrolling at 90% of the window. Waveform: mirrored peak envelope kept in cache, draggable overview, intro / hook / loop / outro /
  segue zones, fade ramp, 5 s / 1 s grid, labels on two rows. Header: LUFS, ReplayGain, file duration, effective duration, fade-out, hook fade, gain.
- **Library** (`MediaBrowserViewModel`): instant search (200 ms, Ctrl+F, ↓ / Enter to the results), **full loading** (first page, then pages of 1,000
  up to 10,000 rows) to sort and count locally. Sorting by header and the quick filters (Nouveautés, Récemment ajoutés, Fichier manquant, Non analysé,
  Jamais diffusé) are instant. Multiple selection (Enter = next, Ctrl+Enter = at the end, missing files skipped and counted), double-click =
  headphone preview with a PFL badge on the row, context menu (insert, preview, cue editor, details, copy the path), colour bands by category and by
  type like the playlist, written states MANQUANT / SANS ANALYSE. Studio app preferences (sort, columns, panes) in
  `%LocalAppData%\RadioPlayout\media-browser.json`.
- **Method**: three batches implemented in parallel in isolated working copies (cue, library, scheduling), each reviewed by a second reviewer
  (compilation with 0 warnings, tests, real wiring of each promise, skin resources) and fixed before merging; merged without conflicts apart from the
  README. The shared files (`App`, `MainWindow`, common converters, skins, contracts, server) were not touched by the batches: converters specific to a
  screen live in a file named after it.

## Rejected
- **Drag and drop from the library to the playlist**: the playlist has no drop target today; Enter / Ctrl+Enter and the context menu cover the use.
  To do when the playlist becomes a drop target (reordering included).
- **Server-side pagination for sorting**: 10,000 rows fit in memory on the studio app and local sorting answers without a round trip; beyond that,
  "Charger la suite" ("Load more") stays explicit.
- **Esc to close the Programmation window**: it carries unsaved state and Esc is already used there (ADR-0033).

## Consequences
- `CueTime`, `CueKeyGestures` / `BuildKeyMap`, `WaveformEditor` (API kept for the compact mode of the decks + `FadeOutMs`, `ScrubCommand`,
  `DragEndedCommand`, `CenterViewCommand`), `MediaBrowserSettings`, `MediaBrowserConverters`, `ProgrammingConverters`, `ClockEditorPanel`,
  `ClockTimelineControl`, `ClockPlanner` (ADR-0033).
- Client tests: 162 → 245 (cue keyboard, smoke test of the window rendered off-screen, rewritten library, clock editor).
- Changes of meaning to be aware of: in the cue, Enter saves and closes (it no longer sets a marker), listening to intro / segue / end moves to
  Ctrl+I / Ctrl+O / Ctrl+E, and zoom on marker to Z.

## Addendum of 2026-09-24 — responsive tool windows (library, item details, cue editor, mix editor, voice track, air-check recordings)

**Origin**: the operator, "big rework: every window must be responsive". The windows were drawn for a 1920 × 1080 screen (fixed widths in pixels,
horizontal `StackPanel`s that overflow, no breakpoints): on a 1366 × 768 laptop or a screen at 125–150%, buttons were cut off, columns disappeared with
no scrolling, and panels overlapped. This addendum covers the six tool windows (group C); the air screen, connection, settings and help (group A) and
scheduling (group B) follow the same contract.

**Common contract**
- Three size classes on the window width: **Compact** (< 1,280 px), **Regular** (1,280–1,799), **Wide** (≥ 1,800). They are carried by an inherited
  attached property set on the window and recomputed at each size change; the views only use `DataTrigger`s on it. Until group A's shared property
  `Responsive.SizeClass` exists, group C uses its local copy `Services/ResponsiveToolsLocal.cs` (`ResponsiveTools.SizeClass`,
  `ResponsiveTools.Track="True"` on the window, enum `ToolsSizeClass`): the binding is written out in full in each trigger
  (`{Binding Path=(svc:ResponsiveTools.SizeClass), RelativeSource={RelativeSource AncestorType=Window}}`), and a text replacement will be enough
  after the merge. The framework refuses a `Binding` as a shared resource: this is why the binding is repeated rather than factored out.
- Each window: `MinWidth` 800, `MinHeight` 520, `ResizeMode="CanResize"`, position and size remembered (`WindowPlacement`) then **brought back into the
  work area of the screen** (`ResponsiveTools.FitToWorkArea`, called right after `WindowPlacement.Restore`: a window remembered on a 27-inch screen
  does not open larger than a laptop, and the minimums themselves are capped by the screen).
- Layout with starred `Grid` and `DockPanel` only; no more fixed width for a content area (fixed pixels remain for icons, badges, chips, meters and
  short fields); toolbars wrap (`WrapPanel`) or fold behind "⋯"; any long text is truncated (`CharacterEllipsis`) or wrapped; lists scroll
  vertically, never horizontally.
- **Compact** hides the shortcut reminders written on the buttons (the keys and tooltips stay), the header subtitles and the captions; side panes
  stack or become drawers; labels get shorter. **Regular** = the previous layout, tightened. **Wide** adds rows or columns, never empty space.
- Tests: `tests/Radio.Client.Tests/Responsive/` — `ResponsiveAssertTools` (off-screen rendering at a given size; no visible element goes beyond the
  client area by more than 1 px, and under a `ScrollViewer` without horizontal scrolling no element goes beyond the scroll viewport in width; key
  controls visible) and `ResponsiveToolsSmokeTests` (each window at 800 × 520, 1024 × 640, 1280 × 720, 1366 × 768, 1920 × 1080 and 2560 × 1440 in
  each skin of the catalogue, with the checks specific to each class; the safeguard is itself tested on layouts that overflow).

**Per window**
- **Library** (`MediaBrowserPanel`, also under the LOG editor): below 1,100 px wide, the FILTRES RAPIDES / CATÉGORIES pane becomes a **drawer** above the
  list ("Filtres" button in the search row; a click in the tree, on a filter, Enter / → or Esc closes it; the arrows navigate in it without closing
  it); the pane width is still remembered. The **artist, title, album, category columns share the remaining width** in proportion to their current
  widths, never below their minimum (a column dragged by hand keeps its share); in Compact the **album, year and added columns are removed** (they come
  back to their place, the remembered layout keeps them). Search row: counter and sort next to the field, type badges on a second row in Compact,
  "Détails" / "Charger la suite" / "Actualiser" on the right. Details pane in "label: value" pairs that rearrange according to the width, **to the
  right of the list in Wide** (more visible rows), below otherwise, file path hidden in Compact (at 800 × 520 with the pane and the IMPORTS strip
  open, the list gives way: it is the pane that folds with one click, not the strip). IMPORTS strip: header and input row in a `WrapPanel`, category
  column removed and shorter bar in Compact, list capped (60 px in Compact). Action bar: EN SUIVANT · EN FIN · PFL · Cue · Fiche in a `WrapPanel`;
  AJOUTER DES FICHIERS…, AJOUTER UN DOSSIER…, Corbeille / Restaurer **inline only in Wide**, otherwise behind "⋯" (Ctrl+Shift+A and Del stay); the
  status is truncated in the middle, the selection stays on the right.
- **Item details** (`MediaDetailWindow`): sections in a column on the left (Regular, Wide) or in a **strip above** (Compact); forms in "label above
  the field" blocks laid out in a uniform grid of 2 columns (Regular), 1 (Compact) or 3 (Wide); history with a wider NOTE column; footer in a
  `WrapPanel`.
- **Cue editor**: the transport state ("Téléchargement…", "Pré-écoute indisponible : …") is written **in the title row**; zoom is part of the **options
  row** with fade and gain (the three groups wrap when the width runs short); in Compact the transport and marker buttons are lower (56 px) and the
  segments narrower; the "Avancé" pane is a **capped starred row** (300 px, 220 in Compact: 3 shares for the waveform, 2 for the pane) in which
  everything under the header scrolls, hook and loop included. The waveform keeps ≥ 45% of the height from 1024 × 640 (ADR-0036), ≥ 40% at the
  absolute minimum 800 × 520.
- **Mix editor**: the five handles share the width (uniform grid) with short labels in Compact ("1 · DÉPART", "3 · FONDU S.", full name in the
  tooltip); transport and fine adjustment in a `WrapPanel`; the gesture sentence and the written shortcuts disappear in Compact; titles are truncated.
- **Voice track**: a single grid; in Regular and Wide the big counter (72 px) is to the right of the steps strip and the microphone to the right of
  the timeline; in **Compact the strip takes the full width (it wraps), the timeline too, and the counter (38 px, on one line: label, value, second
  value) and the microphone (64 px bar, GATE / COMP chips beside it) are docked below in a band**. The A / B titles are truncated, the placement note
  disappears in Compact. The timeline keeps ≥ 45% of the height during the take at any size, and from 640 px high once the take is finished (the
  alignment takes a band).
- **Air-check recordings**: in Compact the days column folds and the **day is chosen from a drop-down list** above the grid; the hour cells are
  lower (size and state on one line when the cell is wide) and the grid **scrolls** if the height runs short (it grows otherwise); the RÉTENTION /
  QUALITÉ box folds behind "Rétention et qualité ▸"; short labels ("LA JOURNÉE", "DOSSIER"); wider days column and taller downloads strip in Wide.

**Rejected**
- Horizontal scrolling: never (columns removed or shared, `WrapPanel`, truncation).
- `SizeToContent` outside modal dialogs; `Viewbox` on text (unreadable, against the typographic scale).
- Duplicating elements per size class: a single counter, a single microphone, a single details pane, moved by triggers on `Grid.Row` /
  `Grid.Column` / `Grid.ColumnSpan` (the names stay unique for tests and automation; beware, a `Grid.Column` set as an attribute would override
  the trigger: the base value is in the style); the library drawer is the only case driven from code-behind (grid columns and splitter).
- The cue transport state badge under the transport in Compact (one more row): it is in the title row at every size.

**Consequences**
- `Services/ResponsiveToolsLocal.cs` (to be replaced by the shared property after the merge); `MediaBrowserPanel` (drawer, removed columns,
  `FitColumns`, "⋯" menu); XAML of the six windows; `Responsive/ResponsiveAssertTools.cs` and `Responsive/ResponsiveToolsSmokeTests.cs`.
- Known limits: hosted under the LOG editor, the library follows the class of the host window (the panel turns tracking on at load); the class is
  computed on the outer width of the window (client + borders), and on the content width when off-screen; the work area of secondary screens is not
  known before display (a window remembered outside the main screen is capped to the virtual screen).

## Addendum of 2026-10-01 — 2026-10 rework, batch D (audit §§ 11 and 12; details in ADR-0022, batch D addendum)
- **Library**: badges and tree in French, no duplicates (`VisibleNodes`); neutral rows + `TypeChip`; target written in the header; secondary columns
  removed according to the real width (`DropOrder`, `ColumnsToDrop`) and no longer according to the size class; bottom bar in the order of the
  common footer, "⋯" at every size. Keys: Space no longer does anything, headphone preview Ctrl+P, "at the end" Shift+Enter (Ctrl+Enter dropped), F1.
- **Item details**: sections Identité · Antenne · Diffusion · Fichier · Historique; fields as wide as their content (`WrapPanel`); markers read-only,
  with the cue editor to change them; dates in calendar form; "Mettre à la corbeille…" in sentence case in "⋯"; confirmation on close only if a
  change would be lost.

## Addendum of 2026-11-17 — double-click opens the item details
- **Avalonia studio app, Médiathèque** (search results, items of a category): double-click = item details of the double-clicked row
  (`MediaBrowserViewModel.OpenRowDetailCommand`, like F2), and no longer headphone preview. Nothing is inserted; the second press of a double-click
  (`ClickCount > 1`) does not arm the drag, even if the mouse moves before release.
- **Médiathèque pane of the LOG**: double-click or F2 → `ProgrammingScreenViewModel.OpenMediaSheet` (set by the shell): the Médiathèque screen opens
  on the item details; nothing is inserted in the hour.
- **Unchanged**: Enter / Shift+Enter insert, Ctrl+P and the PFL button preview, dragging inserts or files. The choice lists (sound of a slot,
  "Ajouter" of the playlist, "Déplacer vers…") keep the double-click that confirms. The old studio app is not modified (`PflRowCommand` stays for it).
- Tests: `DoubleClickSheetTests` (Radio.Client.Desktop.Tests).

## Addendum of 2026-12-01 — the "Ajouté" column visible by default
- **Finding**: "Ajouté" opened `DropOrder`; it was removed as soon as the grid ran short of width, at 1,600 as at 1,920 px, and sorting by date added
  (click on the header) could not be found.
- **Decision**: `DropOrder` = album, plays, year, last play, **added**, category, intro, and "Ajouté" goes from 104 to 92 px (the whole date fits).
  The category stays after "Ajouté": it carries the mark AUSSI ICI. Measured without display: "Ajouté" and category visible from 1,600 px of window;
  at 1,536 px the category alone; at 1,366 px and below neither.
- **Layouts already saved**: `media-browser.json` keeps the order and widths, not the visibility, which is recomputed. A studio app that has already
  arranged its columns therefore keeps its order and widths, and sees "Ajouté" when there is room; its file is not rewritten. The only exception: a
  remembered width of 104 px for "Ajouté" is the old default width, saved while the column was removed from the start, so never chosen
  (`LegacyAddedWidth`); it gives way to 92 px. Any other width set by hand is kept. The old studio app, which reads the same file, is not modified.
- **Squashed column, window round trip**: the grid does not distribute the room between the starred columns (artist, title) by itself when columns
  leave or come back, and does not bring them back to their minimum: it squashed the last fixed column (intro at 20 px at 1,280 px, already on
  main), and a 1,920 → 1,280 → 1,920 round trip did not bring back the same columns. Now, at each adjustment, the starred shares start again from
  their reference shares (those of the view, or of the remembered layout) and are converted into widths that respect the minimums (`StarTargets`: a
  column that would fall below its minimum is fixed there, the others share the rest). Safety net: after layout, a fixed column rendered too
  narrow makes the next secondary column be removed (`DropSqueezed`), **never the intro**.
- **Hand adjustment** (second review): an artist or title widened with the header handle becomes the new reference (on release over the header, if
  a starred width moved), and its width counts to decide what fits: when the window changes width, secondary columns leave rather than shrink the
  adjusted title. The adjustment lasts the whole session, as before, and the rendered width is remembered on close.
- Tests: `AddedColumnTests` (Radio.Client.Desktop.Tests).
