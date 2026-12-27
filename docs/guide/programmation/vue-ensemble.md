# The Programmation window and the LOG

**English** · [Français](vue-ensemble.fr.md)

Scheduling builds the LOG of each day in advance, hour by hour. The server then loads each hour into the on-air playlist around H:45. The
Programmation window (Ctrl+L) groups the six scheduling jobs in tabs.

## From template to air

```mermaid
flowchart LR
    H[Clocks<br/>structure of the hour] --> G
    S[Sequences<br/>musical colour] --> G
    G[7 × 24 grid<br/>rotations, exceptions] --> GEN[Generation<br/>rotation rules]
    R[Rules] --> GEN
    C[Campaigns] --> GEN
    GEN --> LOG[LOG<br/>scheduled hours]
    LOG -->|loading around H:45| PL[On-air playlist]
    PL --> AR[Airing history]
```

1. A **clock** gives the structure of an hour (top, music blocks, ad breaks, filling).
2. A **music sequence** gives, per block, the order of the categories to draw.
3. The **weekly grid** assigns a clock and a sequence to each hour of the week.
4. **Generation** draws the tracks while respecting the rotation rules, and places the spots booked by the campaigns. The server generates by
   itself every night up to D+14.
5. The **LOG** keeps the scheduled hours, editable by hand.
6. The server **loads** the next hour into the playlist around H:45. A loaded hour can only be changed in the playlist.

## The seven tabs

| Tab | Role | Page |
|---|---|---|
| **LOG** | Read and correct the day hour by hour | this page |
| **GRILLE** | Assign clock + sequence to the 168 hours | [The weekly grid](grille.md) |
| **HORLOGES** | Edit the structure of the hours | [Clocks](horloges.md) |
| **SÉQUENCES** | Edit the chains of categories | [Music sequences](sequences.md) |
| **RÈGLES** | Separations and relaxing of the draw | [Rules and penalty-based draw](regles-rotation.md) |
| **CAMPAGNES** | Bookings of advertising spots | [Campaigns](campagnes.md) |
| **VOICE TRACK** | Voice to record in upcoming hours | [Voice tracking](../antenne/voice-tracking.md) |

Each tab has its header, its body and its footer; at most one green button; never two "Enregistrer". **Esc** leaves the screen, with a
confirmation that names what would be lost ("Non enregistré : la grille, les règles").

## The LOG tab

- **Header**: the day, its summary, navigation (◀ Aujourd'hui ▶, Actualiser) and **Régénérer…**.
- **Hour rail** (on the left): the hour, its offset (amber outside −5 s / +10 s), its written state — **NON GÉNÉRÉE** ("not generated"),
  **PLANIFIÉE** ("scheduled"), **CHARGÉE** ("loaded"), **INTÉGRÉE** ("included": the hour of an ad break copied into the main hour) — and a conflict chip ("1 à corriger · 2 à
  vérifier"). The clock name only appears when it changes.
- **The day** grouped by hour, each hour a collapsible block like mAirList's hour blocks. Columns: Heure · Type · Titre · Artiste · Durée ·
  Fin · Catégorie; past lines greyed; ad breaks grouped under "ÉCRAN PUB H15 · 1:35". Under the hour's lines:
  "n éléments · total 57:05 · 2 écrans intégrés 02:55 · heure 60:00".
- **The conflicts** (on the right): one line per conflict, the detail (sentence and advice) of the chosen conflict below, "?" for the help on
  the nature shown. See [Understanding conflicts](conflits.md).
- **Hour audit**: "modifiée par julie (studio-1) le 22/09 à 14:05".

## Correcting an hour

| Action | Gesture | Note |
|---|---|---|
| **Remplacer** ("Replace") | R (in the list) | New draw in the slot's source, rules checked against the rest of the log. |
| **Retirer** ("Remove") | Del | Named confirmation. A single line leaves as before. |
| **Choose several lines** | Ctrl+click (Cmd+click on Mac) adds or removes a line; Shift+click or Shift+↑ / Shift+↓ extends from the last chosen line; Ctrl+A takes the whole hour; Esc goes back to a single line | Chosen lines carry a tick and a background; the bar says "5 lignes choisies · 14:00 et 15:00". Replace, Move up and Move down only apply to one line: they are greyed. |
| **Remove several lines** | Del, or **Retirer 5 lignes** | A single confirmation says how many lines leave, which ones and in which hours, and those that **will not be removed** with their reason: hour already loaded, ad break line (it is removed with the ad break or in its list), line already past or started, recorded voice (voice track, filled slot, voice-over; it is removed on its own). A slot that is still empty leaves with the others. The server removes everything in one request (one write per hour, one audit line) and says whether it kept one more line, and why. With no answer from the server, the studio app reloads the log and says what it finds ("peut-être retirées", "maybe removed"). Server too old (before contract 1.32): greyed with its reason, lines are removed one by one. Moving several lines at once does not exist (yet). |
| **Move up / down** | Ctrl+↑ / Ctrl+↓, or drag the line with the mouse | Within its hour only, scheduled hour (not yet loaded), outside an ad break; a line shows where it will land. The fixed time stays attached to the position, not to the moved item. |
| **Insert** | **Insert** or **Ajouter…** ("Add…"; "Ajouter des éléments" window), drag tracks into the hour, or the Médiathèque pane (Ctrl+M) | After the chosen line, at the end of the hour, or where you drop. See [Composing an hour from the library](#composing-an-hour-from-the-library). |
| **Voice track** | Right click › before / after / during | See [Free voice track](../antenne/voice-track-libre.md). |
| **Régénérer l'heure** ("Regenerate the hour") | "⋯" or right click on the rail | On a loaded hour that has not finished yet, the button becomes **Régénérer la suite** (see below). |
| **Export / import** | Ctrl+Shift+E / Ctrl+I | Radio XML (re-importable) or extended M3U. |

Every edit marks the hour as **edited by hand**: a regeneration with "keep edited hours" keeps it. An ad break line cannot be edited in the main
hour ("modifiez-la dans la liste de l'écran"): choose the ad break's list.

## Composing an hour from the library

**Insert** (or the **Ajouter…** button under the day) opens the **Ajouter des éléments** window to the right of the LOG. It does not hide the
day: you can click another line while it is open.

- **Search**: type a title or an artist; the chips (Tout, Musique, Jingles…) filter by nature, the **Toute la médiathèque** button opens the
  category tree (the same as in the sequences and the clocks: search, ↓ then Enter) to search in just one; "×" goes back to the whole library.
- **From the keyboard**: typing stays in the field, **↑ ↓** choose the result (it carries a blue line on the left), **Enter** inserts it
  after the chosen line, **Shift+Enter** at the end of the hour, **Esc** closes. Under the title, the window says where the next track will go
  ("Heure 19:00 · après « Artiste — Titre »").
- **The window stays open**: the inserted track becomes the chosen line, the next one goes after it. You compose the hour in order, track
  after track.
- **Drag**: grab a result and drop it into the day. A line shows the place: upper half of a line = before it, lower half = after it. **Ctrl**
  or **Shift** + click choose several: they go together and keep their order. The Médiathèque pane (Ctrl+M) is dragged the same way.
- **Ad breaks**: a track is never placed in the middle of an ad break. Dropped between two spots, it goes to the nearest edge of the ad break,
  and the status line says so ("placé avant l'écran « Écran pub H15 », pour ne pas le couper"). With an ad break line chosen, the track goes
  after the whole ad break.
- **When nothing fits**, the reason is written on the targeted line during the drag, then in the status line: **past hour**, hour **loaded**
  in the playlist (it is edited on the air), hour not generated, or **another hour** than the one you are working on (click in that hour
  first).

## When the hour reaches the air

- The server loads the next hour **15 minutes before its start** (around H:45); "Charger l'heure suivante" does it at once.
- The hour is inserted **in its place** (after the previous hour, before what is planned later), never twice.
- On a cold start in the middle of an hour, lines already past are skipped to resume on schedule.
- The first line of an hour of the main list starts **at 00:00 as a fixed time**, even if the clock sets no marker.
- A **CHARGÉE** hour is touched up in the LOG like a scheduled hour (server 1.35; before that, read-only): replace, remove, move, insert.
  **The on-air playlist does not change**: the hour carries the **LOG MODIFIÉ** chip and **Recharger l'heure** (the hour's button here, or
  "RECHARGER…" in the hour header of the Antenne, permission "Charger ou retirer une heure") applies the LOG to it after a preview: what is
  playing, what has passed, been preloaded or starts within 20 seconds does not move; unchanged lines stay as they are (edits included); added
  lines enter in their place, removed ones leave; a line added to the LOG before what has already left does not air (the LOG notes it); your
  manual additions in the playlist stay, a line removed by hand does not come back; no fixed time comes back by itself. The preview warns of
  a silence in front of a soft marker or of a voice whose neighbour changes; the confirmation is red when a spot leaves. Cannot be edited in the
  LOG of a loaded hour (the server refuses, saying why; voices and skipped lines greyed): lines already past, the one on the air and those
  already prepared (preloaded), voices, the lines of an ad break, a free hour, the hour after a free hour that is still on the air. A line
  added whose item has left the library does not enter. As long as the LOG is modified, "Régénérer la suite" waits for the reload.
- On a loaded hour, **Régénérer la suite**
  (the hour's button, server 1.26, permissions "Générer" and "Charger ou retirer une heure") draws **what is still to come** again with the
  current grid, clocks and rules, aligned to the clock's markers. The rest starts at the end of what is playing and of what the automation has
  already preloaded (often the next two tracks, a few minutes), and stops at the **first kept line** (or at anything that is not part of the
  hour slipped into the middle): that line and everything after it in the hour keep their place and time. A preview says from when and to
  where, how many items and what stays in place; the confirmation is red, and refused if the playlist or the clock changed in the meantime
  (read the preview again). Never moved: what is playing, what has passed, what is preloaded or starts within 20 seconds, upcoming hooks
  already mixed and the tracks they announce, manual additions, moves and edits, voices and their neighbours, an ad break that has started
  or was inserted by its event, the other hours; a spot already aired never comes back. **The air comes first**: nothing is replaced, with a
  message that says what to do, if the new rest does not land right before the kept line (remove or move that line, or regenerate once it has
  passed), if a spot or an ad break does not find its place again, if the hour plays before its time (loaded "next"), or as long as a local
  studio holds the air (its playlist is on its workstation: hand the air back to the server first).

See [Fixed times and the top at 00:00](heures-fixes.md). Decisions: [ADR-0011](../../adr/0011-programmation-musicale.md),
[ADR-0020](../../adr/0020-grille-rotations-listes.md), [ADR-0033](../../adr/0033-editeur-horloges-grille-ergonomie.md) (frame, batch B).
