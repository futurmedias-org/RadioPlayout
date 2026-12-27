# The weekly grid

**English** · [Français](grille.fr.md)

The weekly grid assigns a clock and a music sequence to each of the 168 hours of the week (7 days × 24 hours, station local time), with week
rotations and dated exceptions. It is the equivalent of mAirList's day × hour assignment.

## Reading the grid

- The whole week on the left: 7 days × 24 hours, **all 24 hours visible without scrolling from 1280 × 720**.
- Each cell writes the **code of its clock** on its colour (like the mAirList planning). The sequence is written, small, only if it differs
  from the one the clock usually gets ("sans séq." when it is missing). Name, sequence and summary of the clock in the tooltip
  ("12 créneaux · ≈ 59:30 planifié · à l'heure").
- A cell inherited from "toutes les semaines" at 50 %; a modified cell with an amber frame; the current cell with a dotted edge.

## Assigning

The tools are on the right, in the order of the gesture:

1. **Affichage** ("Display"): the list (main or ad break, if there are several), the week layer, "168 cases sur 168 affectées".
2. **Horloge à poser** ("Clock to place"): the palette of clocks of the displayed list; click = brush.
3. **Séquence**.
4. **Affecter** ("Assign", Enter) on the selected cells · **Pinceau** ("Brush", Ctrl+B: click or drag assigns directly, amber banner
   "PINCEAU : STD + JOURNEE") · **Effacer** ("Clear", Del).
5. **Copier une journée** ("Copy a day"; Monday onto Tuesday, all rotations).
6. **Exceptions de date**.
7. Footer: status, selection, modified cells, Annuler (Undo), **Enregistrer la grille** ("Save the grid"; the only green one). Only the
   modified cells are written.

Selection: click = one cell, drag = a rectangle, Ctrl+click = add, Shift+click = extend; click on a day = the column, on an hour = the row;
arrows and Shift+arrows on the keyboard. Right click on a cell: sequence only, copy / paste the day, select all, "Modifier l'horloge STD…".
Esc stops the brush first, then deselects.

## Rotations

A cell is identified by (list, day, hour, rotation). Each rotation is a **layer** of the grid; on a rotation layer, cells with no value show
the default value as a watermark.

| Rotation | Key | Meaning |
|---|---|---|
| Toutes les semaines | `default` | the default value |
| Semaine k sur n | `w1of2` … `w4of4` | a cycle of 2 to 4 weeks, counted from Monday 1 January 2024 (no break at the change of year) |
| 1er du mois | `month-first` | the first day of that name in the month |
| Dernier du mois | `month-last` | the last day of that name in the month |

The most specific wins: monthly, then week cycle, then default.

## Date exceptions

An exception replaces the clock (and the sequence) for **a whole day** or **a precise hour** of a date: "ven. 25/12 · toute la journée". It
takes priority over all rotations. An exception without a sequence means "no sequence".

## Clock changes

Hours are walked in UTC: the day of the switch to summer time has 23 hours, the day of the switch to winter time has 25, with no special
case.

## On the command line

```bash
radio-server program grid RADIO all 6-19 STD --sequence JOURNEE
radio-server program grid RADIO ven 6-9 STD --rotation w2of2
radio-server program grid RADIO all all <ad-break-clock> --list PUB15
radio-server program exception RADIO 2026-12-25 day NOEL --sequence WEEKEND
radio-server program clocks RADIO          # clocks, grid, exceptions, rules
```

Decisions: [ADR-0020](../../adr/0020-grille-rotations-listes.md), [ADR-0025](../../adr/0025-sequences-musicales.md),
[ADR-0033](../../adr/0033-editeur-horloges-grille-ergonomie.md).
