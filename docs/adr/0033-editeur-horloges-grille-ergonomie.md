# ADR-0033 — Clock editor in the client and mAirList-style grid ergonomics

**English** · [Français](0033-editeur-horloges-grille-ergonomie.fr.md)

> [!NOTE]
> Decision written for the first studio app, since replaced by the Avalonia client (`src/Client/Radio.Client.Desktop`). The ergonomic choices still hold;
> the files, controls and classes cited here may have been renamed or removed.

**Date**: 2026-09-22 · **Status**: Accepted · **Origin**: operator feedback on the UX of the scheduling screens ("inert Close buttons,
UX of the grid and clocks to be reviewed"), practices of mAirList's hour template editor and scheduler assignment

## Context
Clocks (structure of an hour: `Pick`, `Item`, `Template`, `Marker`, `Fill`, `AdBreak`, `AutoHook` slots) could only be edited through
the CLI (`program …`) and the mAirList migration; the client could only assign them in the grid. The grid itself required one click per
cell then an AFFECTER button, with no keyboard, no drag, no context menu, and no indication of what a clock contained. Finally, the
"Fermer" buttons of the secondary windows carried `IsCancel="True"`: this mechanism only closes windows opened with `ShowDialog()`, whereas these
windows are opened with `Show()` — the button did nothing.

## Decision
- **HORLOGES tab** in the Programmation window (`ClockEditorPanel`, `ClockEditorViewModel`), after RÈGLES so as not to shift the tab
  indexes used at launch (`--grid`, `--sequences`…); the grid opens a clock ("Modifier l'horloge…", context menu) and
  the editor refers back to the grid; saving a clock refreshes the grid (names, colours, legend, tooltips).
- **Everything is edited inline**, without a dialog: kind, category / sequence / block, fixed item (library search expanded under the
  row: Enter takes the first result), label, timing (chained / H / S), offset, "until" bound, cap; code, name, colour
  (field + palette), list and notes of the clock at the top. Keyboard: Ins inserts a drawn track after the selection (same category), Ctrl+D
  duplicates, Delete removes (without confirmation: Undo restores everything as long as nothing is saved), Alt+↑/↓ moves, Ctrl+S saves, F2
  renames; drag and drop by the ⋮⋮ handle. Removing or moving a slot asks nothing; deleting a clock does.
- **Time counter** (`ClockPlanner`, pure, tested): each slot receives a planned duration — fixed item: actual air duration
  (cue-out − cue-in, read from the library), draw: **air average of the category** (first 200 items, computed on demand),
  otherwise 3:30; sequence block: number of categories in the block × 3:30; fill: up to its bound, otherwise the next marker or fixed /
  soft time slot (same rule as the generator), otherwise the end of the hour; break: 30 s per spot; hooks: 8 s per track. Markers
  and fixed times move the cursor: **gap** (amber) or **overrun** (red) written out; a late soft time waits without cutting.
  Total compared to the target: 60:00 for the main list, the list's `TargetMs` for a break (no target = total alone), tolerance 30 s
  like the generator: badge À L'HEURE / MANQUE / DÉBORDE ("ON TIME" / "SHORT" / "OVER") always labelled.
- **Hour view** (`ClockTimelineControl`, direct drawing): segments proportional to the planned duration in the category's colour
  (draw, fill) or the kind's, label and duration written (≈ = estimated), markers as amber lines, gaps / overruns hatched,
  target dotted, planned end in green, final shortfall or excess written; click = slot selection; tooltip per segment. Legend
  of the kinds with an explanation in French (also in the tooltip of the drop-down lists and the "+" buttons).
- **Grid**: click = one cell, drag = rectangle, Ctrl+click = add, Shift+click = extend from the anchor, arrows / Shift+arrows move
  or extend a **current cell** (dotted rule), Enter = AFFECTER, Delete = clear, Esc = deselect, Ctrl+A = all, Ctrl+S
  = save; **BRUSH mode** (PINCEAU, Ctrl+B, amber banner): click or drag directly assigns the chosen clock + sequence, without going through
  the selection; **right click** = menu (Affecter, Séquence seule, Effacer, Copier la journée, Coller la journée, Modifier l'horloge) on
  the clicked cell; **day clipboard** (Ctrl+C / Ctrl+V, all rotations) in addition to copy by lists; **clock
  legend** (colour, code, name, number of cells on the displayed layer, summary): click = brush; **cell tooltip** = day, hour,
  clock, sequence, then "n créneaux · ≈ mm:ss planifié · à l'heure / manque / déborde". Rotations and exceptions unchanged.
- **Closing**: the Close button of the Programmation window calls `Close()`; closing (button, cross, Alt+F4) asks for confirmation
  when the grid, a clock, a sequence or a campaign is not saved (`LogEditorViewModel.ConfirmClose`). The log's gestures without a
  modifier ("R" = new draw, Delete = remove) are set on the LOG list and not on the window: set on the window,
  they fired while typing in the fields of the other tabs (a `TextBox` does not mark a letter as handled).
- **Clock shortcuts**: Alt+↑/↓ and Ins are handled in the panel's `PreviewKeyDown`, otherwise a focused `ComboBox` opened its list
  on Alt+↓ and a `TextBox` switched to overtype on Ins; the open drop-down list keeps its arrows. The grid's shortcuts
  (Delete, Esc, Ctrl+A / C / V) are at panel level, the cell area takes focus when the tab opens, and the clock legend
  is sorted by code (sorting by number of cells made entries jump under the mouse while painting).
- **Client API**: `ILogStore.SaveClockAsync` / `DeleteClockAsync` (default members, implemented by the existing REST API `PUT/DELETE
  …/clocks` and by the demo stub, whose clocks now have realistic slots).

## Rejected
- A modal dialog per slot (like the mAirList form): breaks the editing rhythm; everything fits on one row, the library
  search expands in place.
- An average category duration on the server side: it would require a contract and an aggregation; the average over 200 items is enough for a
  time counter and stays marked "≈".
- Placing HORLOGES before GRILLE: `App.xaml.cs` and the tests index the tabs by position; the round trip through buttons compensates.
- Painting on a simple click without a mode: an unlucky click would reassign a cell; BRUSH mode is explicit, written in amber, and Ctrl+B
  toggles it.

## Known limits
- The durations of fixed items and the category averages come from the client's library (`IMediaStore`): without it (client without
  rights, stub), the default estimates apply and are marked "≈".
- A sequence block whose sequence comes from the grid (not imposed) is estimated at 3 tracks: the editor does not know which sequence
  the hour will receive.
- Esc does not close the Programmation window (its Close button is no longer `IsCancel`: it calls `Close()` and goes through the confirmation),
  whereas the other secondary windows close with Esc thanks to the class handler in `App.xaml.cs`. Accepted: the editor carries
  unsaved state and Esc is already used there (deselection in the grid, collapsing the item search).
- In the GRILLE tab, Enter and the arrows only act when the cell area has focus (taken when the tab opens and on click);
  Delete, Esc, Ctrl+A / C / V act from anywhere in the tab area except in a text field, which consumes them.

## Addendum of 2026-09-24 — responsive scheduling windows

**Origin**: operator feedback ("big rework on the fact that every window must be responsive"): the Programmation window and the Generate
dialog were designed for 1920 × 1080 (columns of 308 / 339 px, action bars of 1,600 px, slot row of at least 1,230 px);
on a 1366 × 768 laptop or a screen at 125–150% the columns overlapped, the action bar was cut off and the grid did not stretch.

### Decision
- **Common contract for the three groups**: declared MinWidth / MinHeight (Programmation 1024 × 640, Generate 800 × 520), `ResizeMode=CanResize`,
  remembered position kept but **brought back into the work area** at opening (`ResponsiveProg.FitToWorkArea`: never larger than
  `SystemParameters.WorkArea`, a remembered position entirely on a larger second screen is kept); no more fixed width for a
  content region (star Grid + Min / Max, DockPanel, WrapPanel), fixed pixels reserved for icons, chips, pills and the hour rail;
  any long text truncates (`CharacterEllipsis`) or wraps; lists scroll vertically; **no horizontal scrolling** (the LOG columns
  share the width: `ResponsiveProg.FitColumns` / `StarWidth` on the `GridViewColumn`s, which have no star width).
- **Size class**: `ResponsiveProg.SizeClass` (inherited attached property, local copy of the group in `Services/ResponsiveProgLocal.cs`;
  the lead replaces it with the shared `Responsive.SizeClass` after the merge) — **Compact** < 1280 px of window, **Regular** 1280–1799, **Wide**
  ≥ 1800. The window keeps it up to date (`ResponsiveProg.Track="True"`), the views read it through `DataTrigger`s on
  `(local:ResponsiveProg.SizeClass)` bound to the window (RelativeSource AncestorType=Window), including on `ColumnDefinition` /
  `RowDefinition` (star, 0 or fixed widths depending on the class) and on `Grid.Row` / `Grid.Column` (the same panel changes place).
  The common styles (`Prog.Responsive.Hint` hidden in Compact, `Hint.Wide` written only in Wide, `Button.WideOnly` / `NotCompact` /
  `NotWide`, `ToggleButton.CompactOnly` / `NotWide`, `Panel.CompactOnly` / `NotCompact`, `Element.*`, `TabHeader`) live in
  `Themes/ProgResponsive.xaml`, merged by each view of the group; the tokens in `Tokens.xaml` (`Prog.Responsive.*`).
- **Programmation window**: header in a WrapPanel (two rows when needed), shortcut hints of the navigation buttons written in
  Wide only, "Actualiser" as an icon + tooltip below Wide; three-zone action bar (air buttons, truncated status, actions) —
  Importer / Exporter written in Wide, otherwise in the **"⋯"** menu (Regénérer l'heure goes in too in Compact); the sub-labels of the air
  buttons ("R · nouveau tirage") disappear in Compact; the collapsed library shares the height with the tabs (star row, at least 180 px)
  instead of a fixed height of 380 px.
- **LOG**: three proportional columns (hours 1.3* from 240 to 340 px, lines 3*, conflicts 1.2* from 260 to 460 px, 1.5* up to 600 px in Wide).
  In Compact the hours become a 116 px **rail** (time, state, badge; clock, counter and offset in a tooltip) and the conflicts move
  **under the lines as a collapsible banner** (header with the counter "n à corriger · n à vérifier", ▸ / ▾, 0.7* of the height once expanded).
- **GRILLE**: the 168 cells **stretch** with the window (UniformGrid of 24 rows, height at least that of the view, scrolling below
  22 px per cell); legend / day copy / exceptions in a right column (0.42* from 300 to 440 px; two legend columns in Wide), the
  exception add form behind "Ajouter ▸" below Wide; in Compact the legend becomes a **band of chips** under the cells (click =
  brush) and copy / exceptions a **pane** over the grid opened by "Exceptions…"; hints and gesture reminder hidden.
- **HORLOGES**: **Wide = three columns** (clocks | clock | vertical hour view + legend); **Regular and Compact = two columns**, the
  hour view becomes a collapsible **horizontal band** under the slots (`ClockTimelineControl.Horizontal`, open in Regular, collapsed in
  Compact, legend of the kinds as chips in its header); the clock's fields (code, name, colour, list, notes) collapse behind
  "Champs ▸" below Wide (the title already carries code and name); "+" buttons with the short code (TITRE, FIXE, SÉQ…) below Wide; slot row on
  **one line** (tight fixed columns + star source, row ▲ ▼ written in Wide only) and on **two lines** in Compact
  (kind · source · label / timing · À · jusqu'à · max · duration · from → to); the item search, source and button templates are
  shared between the two layouts.
- **SÉQUENCES / CAMPAGNES / RÈGLES**: proportional list columns (narrower in Compact), footers in a WrapPanel with truncated status,
  sequence blocks on two columns in Wide, campaign reservations stretched like the grid, per-category overrides in star
  columns (category ≤ 420 px), separations and penalties side by side in Wide.
- **Generate**: preview and report in proportional columns (report 1.4* in Compact, 2* in Regular, 2.4* in Wide), preview rows in
  star columns with the exception note written in Wide (tooltip elsewhere), hints hidden in Compact.
- **Tests** (`tests/Radio.Client.Tests/Responsive/`): `ResponsiveAssertProg` lays out a never-shown window at 1024 × 640, 1280 × 720,
  1366 × 768, 1920 × 1080 and 2560 × 1440 (client size = window minus the frame), sets the size class, then walks the visual tree:
  no visible element leaves the client area or its parent by more than one pixel (4 px of play for the thin rules), except in the direction in which an
  area scrolls; no `ScrollViewer` with horizontal scrolling disabled has content wider than its view; the named controls are visible at
  1280 × 720; Compact / Regular / Wide do change the layout (rail, conflict band, "⋯", clock columns). Six tabs × five
  sizes × three skins, plus the Generate dialog.

### Rejected
- Measuring the window itself off screen: `Window.MeasureOverride` assumes an HWND; the content is measured by the template's `ContentPresenter`,
  which keeps the visual link window → content that the `DataTrigger`s need.
- An `Auto` column for the hour rail: an Auto column measures its lists at infinite width and their lines overflow; the rail is fixed.
- Hiding LOG columns in Compact: everything stays, in proportion, with truncation; the title keeps the biggest share (3*).
- A real `Expander` for the bands: no style in the design system; a `ToggleButton` + visibility by trigger is enough.

### Known limits
- The hour view band and the clock's fields expanded at the same time at 1280 × 720 leave about 100 px for the slots: this is the
  useful minimum, the window stays free of overlap.
- The size class depends only on the window width (contract): a wide and short window keeps its columns and scrolls.
- The Médiathèque panel hosted under the log belongs to group C: the host is responsive, its content is not checked here.

## Addendum of 2026-10-01 — 2026-10 redesign, batch C: clocks "read before editing", 24-hour grid

**Origin**: UX audit of client 0.2.12 (HORLOGES ranked 2nd and GRILLE 3rd of the pages "really
too weird"). HORLOGES: each slot was a permanent form of 6 to 8 controls (6 slots out of 10 visible at 1600 × 900, one and
a half at 1280 × 720, "Top hor", "Éléme…", 56 px time fields that displayed "1" for 15:00), "+ PUB" and "+ ÉCRAN" of the same
colour, "+ HOOKS" in English and of the fill's tint, Alt+↑/↓ contradicting H−1 / H+1 of the LOG. GRILLE: 8 hours out of 24 at
1280 × 720, cells "Nuit (gold, sans j… NUIT" mixing truncated clock name and sequence code, eleven commands in the bar, three greens.
Rules applied: T1, T2, T3, T5, T7, T8, T9, T10, T11, T12 (`docs/ux/PRINCIPES.md`).

### Decision — HORLOGES
- **Three columns in all size classes**: clocks | clock slots **in read mode**, hour view as a band below |
  **edit pane** for the chosen slot. The columns tighten (clocks 150 to 300 px, pane 252 to 400 px); no more two-line
  layout in Compact or vertical hour view in Wide: a single layout to learn.
- **A 28 px row per slot, whole text**: ⋮⋮ handle · 3 px rule (category colour, otherwise the kind's: that of the hour view
  segment) · number · **start** "15:00" · **kind chip** (`ClockKindChip`) · whole **label** (the typed label,
  otherwise what the slot does: "Remplissage jusqu'à 15:00", "Écran pub H15", "Bloc 2", the drawn category, the fixed item)
  followed by its **source** in secondary ("HIT · Succès", "séquence de l'heure · bloc 1", "PUB15 · cible 1:35", "3 titres au plus") ·
  **stated time written** "fixe 15:00" / "souple 30:00" (empty = chained) · duration "≈ 3:10" · end. The offset takes space only if it
  exists: chip "trou 0:45" / "retard 0:20" (amber) or "déborde 0:20" (red: the fixed time cuts what precedes) at the end of the
  label. At least 8 slots visible at 1280 × 720 (T9), the whole demo STD clock (11 rows) at 1600 × 900.
- **Edit pane** (T8): "Créneau 3 sur 11" + chip, explanation of the kind, then fields at the width of their content:
  Nature, Catégorie, Séquence + Bloc (3 characters), Élément (library search in the pane, Enter = first result), Écran,
  Libellé, **Start as three toggles** Enchaîné · Fixe · Souple (no "Enchaîné" for a marker), Heure ("15:00", mono field of at least
  76 px that widens with its text), Jusqu'à, Au plus (+ unit titres / spots), Prévu (start → end, duration, offset). Each edit
  recounts the hour immediately; the whole clock is saved.
- **Kinds**: names and abbreviations from the glossary (`Wording.SlotKindName` / `SlotKindShort`: Titre tiré, Élément fixe, Bloc de séquence, Repère
  horaire, Remplissage, Spots (bloc pub), Extraits à venir, Écran (liste séparée)) and **one colour per kind, no duplicates** (tested):
  title blue (`Type.Music`), fixed gold (`Type.Jingle`), sequence purple (`Mode.Assist`), marker amber (`Alert`, like its lines on the hour
  view), fill turquoise (`Mode.Live`), spots light blue (`Info`), hooks grey (`Type.Bed`), break pink (`Type.Ad`, like the
  "ÉCRAN PUB H15" band of the LOG). Neither green (primary action) nor red (air); no theme key added.
- **Adding** through "Ajouter un créneau ▾" (menu of the eight kinds: chip + name, explanation in a tooltip, "Inser" written on "Titre
  tiré") and through "Ajouter après ▸" in a row's right-click menu. List bar (T5): Ajouter · Dupliquer (Ctrl+D) · Retirer (Delete) ·
  ↑ · ↓ (Ctrl+↑ / Ctrl+↓) · "Vue de l'heure ▾" on the right; a row's right-click menu repeats these actions and "Modifier le créneau" (Enter).
- **Clock header** (`WindowHeader`): "Horloge STD · Standard musique + habillage", context "Liste principale · 10 créneaux ·
  1 repère · 1:00:00 planifié (écart +0:00) · cible 1:00:00"; state badge always written: "À L'HEURE" (neutral, green is reserved for the
  primary action), "MANQUE 1:30" (amber), "DÉBORDE 1:40" (red); "Propriétés ▸" expands code, name, colour, list, notes (open
  by default for a new clock, by F2 and by a save refused for lack of code or name); "⋯": Dupliquer l'horloge,
  Renommer, Voir dans la grille, Supprimer l'horloge… (no more permanent red button). Left column: "Horloges" + "Nouvelle", then
  the list (colour rule, code, break chip if any, name, "10 créneaux · à l'heure", planned total in a tooltip).
- **Footer** (`WindowFooter`): status (amber badge on error) · "non enregistrée" (amber, only if there are changes) · Annuler ·
  **"Enregistrer l'horloge"**, the only green, neutral as long as nothing has changed. No more "5 horloges, 6 catégories" in the footer.
- **Hour view**: 56 px band (84 in Wide), collapsed by default in Compact; each segment carries its slot's number and
  label ("3 · Ouverture"), light or dark text by contrast; the ruler labels give way to the marker flags
  ("H 0:00") and the target; planned end as a solid line (no longer green), target dotted.
- **Time** (T2): everything goes through `TimeText` (`ClockPlanner.Time` = `TimeText.Duration`): start "0:00", "15:00", duration "3:10", offset
  "+0:12" / "−40:00", end of hour "1:00:00". `ClockPlanner.Clock` / `Signed` ("mm:ss") remain for the LOG and the `MsToClock`
  converter, which their batches migrate.
- **Keys**: **Ctrl+↑ / Ctrl+↓** move the slot (the meaning of Ctrl+↑/↓ across the whole client; Alt+↑/↓ remains "previous / next
  hour" of the LOG); Enter in the list gives focus to the pane, Esc in the pane returns to the row; Insert, Ctrl+D, Delete, Ctrl+S,
  F2 unchanged. Ctrl+↑/↓ and Insert remain taken in `PreviewKeyDown` (the list, a field or the host window, which gives Ctrl+↑/↓ to the
  LOG lines, would take them otherwise). `ShortcutCatalog.Uses` updated: contradiction lifted.
- **Confirmations** (T7): changing clock with modifications → "Abandonner les modifications de l'horloge STD ?" (Abandonner les
  modifications, red / Continuer l'édition); deleting → "Supprimer l'horloge STD ?" (destructive; the grid cells will have to be
  reassigned); saving an empty clock → "Enregistrer une horloge sans créneau ?" (Enregistrer quand même, green).

### Decision — GRILLE
- **The week on the left, whole**: 7 days ("Lundi" … "Dimanche", click = the column) × 24 hours ("08:00", click = the row), rows
  of a common whole height (the view divided by 24, 17 px at least) that grows with the window: **the 24 hours without scrolling at
  1280 × 720** (T9); a 1 px separator is drawn in each cell (fractional rows of a `UniformGrid`, each rounded on its own
  side, overlapped by one pixel and hid it). Each cell writes the **code** of its
  clock on its colour (like the mAirList schedule), light or dark text by contrast; the sequence is written, small, only in the
  cells where it **differs from the one the clock usually receives** on the displayed layer ("sans séq." when missing); name, sequence
  and summary of the clock in a tooltip. Cell inherited from "all weeks" at 50%, selection = focus frame, modified cell = amber
  frame, current cell = dotted rule.
- **All tools grouped on the right** (column of 270 to 460 px, which scrolls if the window is short), in the order of the gesture:
  **Affichage** (Liste — only if there are several lists —, Semaines, "168 cases sur 168 affectées · 0 avec séquence") ·
  **Horloge à poser**: palette of the clocks **of the displayed list** (the PUB15 break clock no longer appears on the main list),
  code chip + colour, name, number of cells, the brush framed; click = brush (and assignment of the selected cells); then Séquence,
  **Affecter** (Enter) · **Pinceau** (Ctrl+B; amber banner "PINCEAU : STD + JOURNEE · …") · **Effacer** (Delete) · **Copier une
  journée** (Lundi sur Mardi, all rotations) · **Exceptions de date (n)** ("ven. 25/12 · toute la journée" or "09:00", what plays in
  its place, note; "Ajouter ▸" expands the form; "Supprimer…" confirms) · **footer**: status, selection, modified cells, Annuler,
  **"Enregistrer la grille"**, the only green. The rest is in a cell's right-click menu: sequence alone, copy / paste the day, select
  all, deselect, "Modifier l'horloge STD…".
- **Empty states** (T10): grid with no assigned cell on the layer → "Aucune heure n'a d'horloge pour ces semaines" + the gesture; list with no
  clock → "Aucune horloge pour cette liste" + "Ouvrir l'onglet Horloges"; no exception → a sentence saying what an exception is.
- **Esc** first stops the brush, then deselects. Named confirmations: "Abandonner les cases modifiées ?" (list change),
  "Supprimer l'exception du ven. 25/12 (toute la journée) ?".

### Rejected
- A slot row expanded in place rather than a pane: it pushes the following rows down and hides the reading of the hour during
  editing; the pane keeps the 8 slots and the hour view on screen.
- Keeping a "+" button per kind: eight coloured buttons (two rows at 1280 px) for a rare gesture; the menu writes the full name.
- A vertical hour view as a third column (Wide): the column goes back to the edit pane; the horizontal band is the same
  in all classes.
- Adding kind colours to the themes: the three themes have enough distinct hues, and adding them would have touched shared
  files.
- A toolbar above the grid: it cost the height that the 24 hours were missing; the right column already existed.

### Known limits
- `WindowHeader` / `WindowFooter` are `UserControl`s with their own name scope: their content cannot carry `x:Name` (error MC3093).
  The clock's actions and badge are therefore placed beside the `WindowHeader`, and the "Enregistrer" buttons are named `SaveButton`
  by the code-behind.
- The clock and slot lists no longer use a virtualised panel: the `VirtualizingStackPanel` keeps the width of the widest
  row already seen, and after the window shrank the rows overflowed the list; these lists are short.
- At 1280 × 720, as long as the Programmation window keeps the LOG header and bar on all tabs (batch B frame), eight and a half
  slots remain visible and the grid's tool column scrolls below "Effacer"; the lighter frame gives this height back.
- A position within the hour is written as a duration (`TimeText.Duration`): the end of the hour is written "1:00:00", not "60:00" as in
  mAirList; a "minute of the hour" format belongs to the foundation.

## Addendum of 2026-10-01 — 2026-10 redesign, batch B: the Programmation window becomes a frame (LOG, Regenerate, SÉQUENCES, RÈGLES, CAMPAGNES)

**Origin**: operator feedback ("some pages are really too weird, they must be adapted to the logic of the thing") and UX audit
of the client, rank 1: the common frame. The window was the LOG with five editors slipped underneath: the LOG's header
and bottom bar stayed on the five other tabs, where they acted on an invisible hour; each tab stacked its
"Annuler / ENREGISTRER …" bar above; three greens (GÉNÉRER LA JOURNÉE, AFFECTER, ENREGISTRER); the LOG's keys Ctrl+T, Ctrl+G, Ctrl+E, R
contradicted their meaning on the air window. This addendum covers batch B's files; GRILLE and HORLOGES (batch C) are hosted as is.

### Decision
- **One frame, six tabs in trade order**: LOG · GRILLE · HORLOGES · SÉQUENCES · RÈGLES · CAMPAGNES (`ProgrammingTab`,
  `ProgrammingTabs.Name` / `FromArguments`). Tabs are designated by their name; the hard-coded index that relegated HORLOGES to last
  (original decision of this ADR) disappears. Launch arguments: `--log-editor`, `--grid`, `--clocks` (new), `--sequences`, `--rules`,
  `--campaigns`. The tab bar is at the top with the station name on the right; **each tab carries its header (`WindowHeader`), its
  body and its footer (`WindowFooter`)**: no more common bar, never two stacked bars, never two "Enregistrer", at most one green
  (checked by `Each_tab_carries_only_its_own_actions_and_at_most_one_green`).
- **Closing**: no more Close button; the cross and **Esc** close (the "Esc does not close" limit above is lifted) with a
  confirmation that names what would be lost ("Fermer la programmation sans enregistrer ? — Non enregistré : la grille, les règles.",
  verb "Fermer sans enregistrer", safe choice "Continuer l'édition"); unsaved rules now count. Esc in the
  hosted library clears the search then collapses the pane, never the window.
- **LOG**: header = the day (title), its summary (context), navigation (◀ Aujourd'hui ▶, Actualiser) and **Régénérer…**; body = hour
  rail | **day grouped by hour** | conflicts; footer = status + Médiathèque. All the LOG's keys live in the LOG tab
  (focus enters it when the tab opens): a key never does anything on an invisible tab.
  - *Rail*: hour, offset, state written in the feminine (NON GÉNÉRÉE, PLANIFIÉE, CHARGÉE, INTÉGRÉE — it is the hour), conflict chip; clock
    name only when it changes; offset in amber outside the **−5 s / +10 s** tolerance (`LogHourViewModel.ShortToleranceMs` /
    `LongToleranceMs`), bold when time is missing; ▲ ▼ and "Maintenant" at the head of the rail; right click = hour actions.
  - *Day*: `DayEntries` (all lines, same instances as `Entries`) grouped by hour in a `ListCollectionView`
    (`LogEditorWindow.DayView`, groups sorted by hour so that an empty hour receiving its first lines stays in place); **one hour
    = one collapsible block** like mAirList's hourly blocks, the chosen hour expanded; a click on a header expands and chooses the hour, a
    line of another block chooses its hour; an operation replaces the hour's lines in place (the new ones come in before the old ones
    leave: the block keeps its place and the scroll position). Playlist columns: Time · Type (`TypeChip` chip) · Title ·
    Artist · Duration · **End** · Category; the Note column (empty nine times out of ten) becomes "assoupli" ("relaxed") on the title, detail in a tooltip;
    past lines greyed out.
  - *Line actions* in the list bar (Remplacer R, Retirer… Delete, ▲ ▼, "⋯") and in the right-click menu; Importer / Exporter /
    Régénérer l'heure in "⋯" and in the rail's right-click menu (T5).
  - *Conflicts*: one row per conflict (severity, label, #position), the detail (sentence, advice) of the chosen conflict below; "?" opens
    the help **on the kind of the displayed conflict** (`ConflictHelpWindow(kind, severity)`, entry framed and brought into view).
  - *No more green "GÉNÉRER LA JOURNÉE"*: the server's automatic generation prepares the coming days; an empty day shows an
    `EmptyState` ("Aucune heure générée pour ce jour…") with "Générer la journée"; regenerating scheduled hours asks for a
    confirmation that counts and names ("Régénérer les heures planifiées du lundi 21 septembre 2026 ?", verb "Régénérer 12 heures").
- **Severities never red** (rule T3): to fix = solid amber, to check = amber outline, info = neutral, everywhere (rail, block headers,
  conflicts, report, help) via `Prog.Conflict.Pill` / `Prog.Hour.Badge` (`Themes/ProgResponsive.xaml`). A conflict's tooltip no longer shows
  "Nature : MarkerGap · gravité : Error": the technical detail alone (T1).
- **Keys put back in order** (T6, `ShortcutCatalog.Uses`): Today Ctrl+T → **Alt+Home**; Export XML Ctrl+E → **Ctrl+Shift+E**;
  Regenerate the hour Ctrl+G → removed ("⋯" menu and right click); Ctrl+Shift+G (generate the day without preview) → **Régénérer…** (dialog with
  mandatory preview); Ctrl+Alt+G removed (duplicate); R kept but only in the line list and written on the Remplacer button;
  Ctrl+↑ / ↓ and Delete set on the list (the list consumed Ctrl+↑ / ↓ before they reached the window); Esc closes the window.
  New scopes SÉQUENCES / RÈGLES / CAMPAGNES (Ctrl+S, Ctrl+↑ / ↓, Delete).
- **Regenerate** (formerly "Générer…", § 10): period + hour range as hour lists ("06:00", no more bare "0" / "23"),
  "Écraser les heures planifiées" **unchecked by default**, draw number under "Avancé"; preview computed at opening and **grouped by
  effect** (`PreviewGroups`: to generate, to regenerate, kept, already in the playlist: untouchable — grey, collapsed; no more red "VERROUILLÉE");
  hour alone for a one-day period; the only green states its effect (`RunText`: "Régénérer 13 heures", neutral "Rien à générer");
  report on the right only after writing.
- **SÉQUENCES** (§ 6): a narrow column per block, stacked categories (code never stuck to the name), drag and drop within a block or to another
  (`MoveSlotTo`), Ctrl+↑ / ↓, Delete and right click; context "Utilisée par STD (blocs 1 et 2) · 112 cases de la grille" (clocks of the
  cells and exceptions that assign it, blocks that these clocks play: "Bloc de séquence" slots and fills without their own source);
  "aucune horloge ne joue ce bloc" in amber under an orphan block; "3 séquences · 6 catégories" instead of "3 séquence(s)".
- **RÈGLES** (§ 8): "Séparations" (same artist, same title, same file — formerly "piste" —, same album, "min" written beside), "Tirage"
  (%, s, "sur 10"), "Assouplissement" with the presets **Strict (offset accepted 0) · Équilibré (40) · Souple (100)** that restore the default
  costs without touching the separations (`RulesPreset`, "Réglage actuel : personnalisé" otherwise), detailed values collapsed; no more
  "valeurs de la station pilote", "ADR-0027" or "comme mAirList sur la station pilote"; per-category overrides with **the station's value in grey in
  each empty field** (T10); in Wide, the overrides to the right of the station settings.
- **CAMPAGNES** (§ 7): form on two fixed rows; day × hour grid with **one column per break** (the separate lists, plus any
  list where the campaign reserves, plus the current break); each cell writes "+n" when other active campaigns of the same period
  occupy the break and takes an amber outline when the filling exceeds the break's target duration (tooltip "3 spots · 0:55 sur 0:45");
  opening on the first reservation (`FirstBookedHour`); click = reserve / release, Shift+click = one more airing, right click = menu;
  "Libérer cet écran" becomes "Effacer ses passages" (reversible by Annuler as long as nothing is saved); "as-run" → "historique
  de diffusion".
- **Confirmations** (T7): all calls from these ViewModels go through `Confirm(question, detail, verb, severity, safe choice)`; an item
  is named by `TimeText.ItemQuoted` ("Retirer « Jingle » de l'heure 10:00 ?", never "« – Jingle »"). **Times** (T2): `TimeText` everywhere
  ("3:14", "+1:20", "13:21:00", "lun. 21/09 04:00"), no more `ClockPlanner.Clock` or `ToString("HH:mm")` in these files.
- **Names in headers and footers**: an `x:Name` is refused by the compiler in the content of a `WindowHeader`, `WindowFooter` or
  `EmptyState` (MC3093: these UserControls have their own name scope, contrary to what their documentation says);
  `Controls/ProgName` (`c:ProgName.As="SaveButton"`) sets the name at run time and `ProgName.Register` registers it in the window's scope
  for `FindName`.

### Rejected
- **Keeping a common "Fermer" bar** under the tabs: it stacked with each tab's footer (T4); the cross and Esc are enough.
- **Removing the hour rail** in favour of the blocks alone: the rail gives the 24 hours at a glance ("à corriger", offset) when the
  blocks show only a handful; the two answer each other (the chosen hour is highlighted on both sides).
- **Library as a side pane** (audit § 4): `MediaBrowserPanel` (batch D) draws itself according to the *window's* size class, not according to
  its own width; in a 560 px pane it would overflow. It stays under the day, above the footer (which no longer ends up in the
  middle); request made to batch D.
- **Estimated duration per sequence block** (audit § 6): a category carries no average duration on the client side, and the duration of a block depends
  on the clock that plays it (fill up to a marker); displaying "≈ 14 min" would be invented. Replaced by "joué par STD".
- **A multi-choice dialog for "Régénérer la journée"**: the verb confirmation counts the hours, the "Régénérer…" dialog
  is used for choosing.

### Known limits
- The client knows neither the time nor the horizon of automatic generation (server settings, no API): the LOG writes "la génération
  automatique du serveur prépare chaque nuit les jours à venir", not "généré jusqu'au 15/10 · prochaine passe à 03:30".
- A conflict's severity comes from the server: a "Heure trop longue" sent as INFO stays neutral even if its sentence announces a cut.
- The category of a LOG line is the server's source label ("PUB · Garage du centre", "DECRO…"): truncated with a tooltip.
- Drag and drop of categories is done with the mouse; with the keyboard, Ctrl+↑ / ↓ only move within the block (to go from one block to another:
  remove then add).

## Addendum of 2026-11-12 — "Condition" slot in the clock editor (contract 1.30)

Context: a slot whose content depends on the day and the hour, to the minute ("if it is from such an hour to such an hour I do this, otherwise
such an hour I do that, otherwise nothing"). The model, the judging rule and the generation are on the server side (ADR-0011 addendum of
2026-11-11 on the server side); the rule's code is in the contract (`ClockConditions`), copied as is here.

### Decision
- **A single rule, the contract's.** `ClockPlanner.Judge` calls `ClockConditions.JudgedOffsetsMs` then `Match`; `Compute` replaces
  each Condition with `ClockConditions.Effective` before counting. The time counter and the preview therefore retain the same case as the
  generator (proven on the vectors of `LogGeneratorConditionTests` and on the 168 hours against `ClockConditions.Resolve`). The judging
  is done **at the slot's planned position** (fixed or soft time, otherwise marker or stated time before it, otherwise end of the previous
  fill, otherwise the top), never at the estimated start: the draw never changes the case. To judge a slot at its own minute, it is
  given a soft time (rule validated by the operator).
- **Interface**: the "Condition" kind (tint `Brush.Mode.Auto`, the only one free among the kinds; no theme key added) does not enter
  `ClockPlanner.Kinds` (the old client binds and pins the nine kinds); it goes through `ClockSlotChoices.Kinds` (`KindsFor`), which
  the pane's list and the "Ajouter un créneau" menu read (rebuilt at each opening, Condition last after a line). The pane
  shows one card per case: seven day toggles (Monday first), "de [06:30] à [09:15]" in `TextBox.mono` ("6:30", "06h30",
  "0630"; entry applied on leaving the field or on Enter, see below), "Toute la journée", "jusqu'au lendemain", content as segments
  Élément fixe · Titre tiré · Rien, inline item search (`MediaItemPicker`), move up / down / duplicate / remove, "Ajouter un
  cas"; "Sinon" is always the last card. Under each case, `ClockConditions.Hits`: "s'applique à n heures sur 168", or the
  amber chip "jamais atteint à +30:00". List row: `ClockConditions.Describe` per case (two at most, then "+ n autres"),
  "sinon : …", chip "jugé à +30:00" (amber if a case is never reached or if the estimated start would change case). Under the dial,
  "Aperçu pour [jour] à [heure]" (now by default) drives the dial and the planned duration, and the chosen case's card carries "APERÇU".
- **Offset warning**: if the estimated start of a chained slot changes case for at least one of the 168 hours
  (`ClockPlanner.CaseShifts`), the pane writes "prévu vers 3:30, jugé à 0:00 : donnez-lui une heure souple".
- **Compatibility**: `ILogStore.SupportsConditionSlots` (API: contract ≥ 30; demo: true). Facing an older server,
  the entry is greyed out with `ClockConditions.TooOldServer` (tooltip visible even when greyed) and neither the editor nor `ApiLogStore.SaveClockAsync`
  sends a clock that contains a Condition (this server would lose the cases without saying so). **Reread after writing**: if the clock
  returned by the PUT no longer has the cases (a server that announces 1.30 without the code, like this repository's server copy), the client says so,
  keeps the clock "unsaved" as made and takes up the returned identifier (the next gesture does not create a duplicate). An unknown
  kind (≥ 10) is displayed "Créneau d'un type plus récent", read-only, and blocks saving.
- **Break clock**: a Condition can only be placed in the main list's clock (a break plays at its insertion minute, the
  condition would be judged there at the start of the hour); in a break's clock the entry is greyed out with `ClockConditions.MainListOnly` and
  saving is refused with the same sentence as the server.
- **List row**: the label and the detail are in a `DockPanel` (no longer a horizontal `StackPanel`); a long detail
  is abbreviated with "…" instead of widening the row beyond the list (the planned duration was cut off).

### Rejected
- Putting the Condition in `ClockPlanner.Kinds`: breaks the pin and the list of the old client, which must no longer evolve.
- Judging at the counter's estimated start: the case would depend on estimated durations and would no longer be the generator's.
- A label per case in the pane: the contract carries it (`ClockSlotBranchDto.Label`) and the client sends it back as is, without offering it for
  entry to keep the card compact.

### Known limits
- The preview judges a reference week without a clock change; the summer / winter changeover nights are judged by the server at the real
  instant (`ClockConditions.LocalAt`).
- The clock list counts each Condition with the case retained at the preview's time (recomputed when the preview changes); the grid,
  without a preview, counts it with its "Sinon" case.

### Addition of the same day — conflicts of integrated breaks (server review)
The server writes the conflict of a Condition placed in a break's clock (`ClockConditions.MainListOnly`) in the break's hour, not
in the main hour that integrates this break: the main list's LOG called this hour "nothing to fix". Now, with the main
list displayed, the client reads the hours of the breaks present in the day (one read per break, all at the same time) and each main hour counts,
in addition to its own, the to-fix and to-check conflicts of the breaks whose copies it carries (rail, day summary, conflict
pane, sentence prefixed "Écran « nom » : ", without position). With no response for a break, or if the returned hours are not those of its list, each hour that integrates it carries
a "Écran non lu" ("Break not read") conflict (to check) instead of calling itself clean; an
operation on the hour keeps those of the break as long as it is there.

### Addition of the same day — second review of the client
- **Times typed on the keyboard**: the "de" / "à" fields of a case, the stated time and the "jusqu'à" bound of a slot apply on
  leaving the field or on Enter (`Explicit` binding, `ClocksPage.Commit`), never at each keystroke: "25:00" typed letter by letter left
  02:00, "18 h 30" left 18:00, "7:3" left 07:00, without saying anything. An unreadable, empty or out-of-bounds entry leaves the previous
  value, the field takes it back (the binding does not republish an unchanged value: `Commit` rereads the property) and a sentence under the case or
  the slot says why; spaces are allowed ("18 h 30"). The stated time is no longer silently brought back to 24:00:00.
- "Cochez au moins un jour" and "La fin doit différer du début" are displayed under the case during entry; the cases' buttons and fields
  carry a name read by the screen reader ("Monter le cas 2", "Début du cas 2"); Esc closes a case's item search.
- The reread after writing compares the content of the cases (days, range, kind, item, source, label), not only their number.
- **Entry in progress** (third pass): as long as an applied-on-exit field contains text different from the model, the editor knows it
  (`HasPendingInput`, set by the view at each keystroke). Saving (Ctrl+S, button) first applies the entry (`PendingInputCommitter`);
  if refused, nothing is saved and the reason is stated. Changing slot (even by code or the dial), clock, creating or duplicating
  applies it first too, to the slot it targeted. The tab counts as modified: a reread coming from synchronisation waits for
  saving or abandoning instead of erasing the entry. Annuler abandons the entry with the rest. "Au plus", "bloc" and the duration
  of a voice track follow the same rule (out-of-bounds duration: brought back and stated); the entry messages clear when you leave the slot
  or cancel; a stated time beyond the target says so as soon as the field is left (saving always refuses it).
- **Fourth pass**: a pending entry also counts for closing the client (`HasUnsavedChanges`, clock name in the
  confirmation) and for the tab's dot; on closing, it is applied first (refused: the client stays open on Programmation
  and says why). **Esc** in a field that contains an entry abandons it (the field takes the previous value back, the clock does not change);
  a second Esc returns to the list. A refusal also goes into the status line, which a deferred reread no longer silences. An entry that
  restates the same value ("7:00" for 07:00) is not pending: the interpreted value is compared, not the text.

### Addendum of 2026-11-14 — choosing an item in a Condition case
- **Defect**: in the item search of an "Élément fixe" case, clicking a result took nothing. Each row's button
  looked for its command on the list's context reading it as a `MediaItemPicker`, whereas this context is the case
  (`ClockBranchViewModel`): the compiled binding fell back to its default value (no command), the click only selected the
  row (barely lighter background, lost when returning to the page) and saving asked for the item again. The deferred entry of times
  (`HasPendingInput`) had nothing to do with it. The command is now read through `((ClockBranchViewModel)DataContext).Picker.PickCommand`.
- **Keyboard**, for the fixed slot as for a case (the status line promised "Entrée ou clic = prendre" without anything doing it):
  ↓ in the field goes down to the first result, the arrows then browse the list, **Enter** takes the active result (otherwise the
  first); a typed search that has not come back yet takes nothing. With the search closed, focus returns to the "Choisir…" button. The
  shell leaves Enter to a list of class `keepsenter` (otherwise Enter on a result row gave focus to the pane).
- **Active result visible**: the active row carries a 3 px rule on the left in `Brush.Cue` (at least 3:1 on the list background, WCAG
  1.4.11); the selection background alone gave 1.2:1.

## Addendum of 2026-11-17 — Composing an hour from the library in the LOG

**Finding**: in Programmation › LOG, adding a track went through the Médiathèque pane (choose, then "Après la ligne") or through the Médiathèque
screen. For composing an hour, this was slow: one round trip per track, no dragging to a precise place.

**Decision, client side only (the contract does not change: we reuse `InsertEntryAsync` and the library search)**:

- **"Ajouter des éléments" window** (Insert, "Ajouter…" button of the line bar): modelled on "Ajouter un élément…" of the
  Antenne window. Search, kind chips, and the **tree of categories arranged by folder** (merged
  during this work: the same picker as in SÉQUENCES and HORLOGES, under a "Toute la médiathèque" ▾ button, "×" to go back to everything). It is placed **in
  place of the right pane, without a veil** (column widened to 420 px, 340 px at 1280): the day's list stays usable, you can click
  another line in it while the window is open. It **stays open** after an insertion: the inserted line becomes the chosen line,
  the next insertion goes after it, the hour is composed in order. Under the title, "Heure 19:00 · après « Artiste — Titre »" follows the
  chosen line, or says why nothing can go in.
- **Full keyboard**: typing stays in the field, ↑ ↓ change the active result, Enter inserts it after the chosen
  line, Shift+Enter at the end of the hour, Esc closes and gives the keyboard back to the day's list. Keyboard in the day's list, its keys
  (R, Delete, Ctrl+↑ ↓, Alt+↑ ↓) remain its own: the window is not modal. A chip's command is read from the window's
  context; the active result carries the 3 px `Brush.Cue` rule.
- **Drag and drop**: from the window (Ctrl or Shift + click to choose several) or from the Médiathèque pane, switched to multiple
  selection. A real drag and drop in the library rows' format (`MediaRowsFormat`, `MediaRowsDragSource`); grabbing a row
  of a multiple selection keeps the selection. The day's list is the target: top half of a row = before, bottom half = after; break
  header = before the break; header of an expanded hour = at the start of the hour, collapsed = at the end. Several tracks **keep their order**, each
  right after the previous one. A `Brush.Cue` line shows the place.
- **Never in the middle of an ad break** (`LogEditorViewModel.PlaceIn`): a track dropped between two lines of a break goes to the nearest edge
  (before the break on a tie), and the status sentence says so ("placé avant l'écran « Écran pub H15 », pour ne pas le couper"); "after the
  line" of a chosen break line goes after the whole break. The break rule itself remains the server's:
  the client only avoids cutting a break with its own insertions.
- **Stated refusals** (`MediaInsertRefusal`): hour not generated, **past hour**, hour **loaded** in the playlist (it is edited on the
  air window), **another hour** than the chosen hour ("cliquez d'abord dans l'heure 20:00": a drop only goes into the hour being
  worked on, so as not to put a track in a neighbouring block expanded by mistake), edit in progress. During hover, the reason
  is written on the targeted line ("Dépôt refusé : … ", never a colour alone); on release, in the LOG's status line. A server refusal
  in the middle of a batch keeps what went in and says how many.

**Rejected**: a modal window over the LOG (as on the air window) — you could not drag to the day's list; a window that
closes after each insertion — composing an hour takes several tracks; accepting a drop in any expanded hour —
a neighbouring hour opened by mistake would receive the track; cutting a break then letting the server glue it back.

**Code**: new files `LogEditorViewModel.MediaInsert.cs`, `LogPageViewModel.AddMedia.cs`, `LogAddPickerViewModel.cs`,
`ProgrammingScreenViewModel.LogAdd.cs`, `LogAddPickerView`, `MediaRowsDragSource`, `LogPage.AddMedia.cs`; the shared files (LOG, pane)
only receive the hooks. Tests: `LogAddMediaTests` (real headless gestures: Insert, ↓ then Enter, Shift+Enter, Esc, click
on a chip, category tree (↓ then Enter), Ctrl+click then drag from the window, drag from the pane, drop in order, at a break's edge,
refusal other hour / past / loaded; 1280 × 720 and 1600 × 900 screenshots).
