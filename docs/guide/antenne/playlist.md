# The playlist

**English** · [Français](playlist.fr.md)

The air playlist only shows the current hour: what has gone (greyed out), the row on air, then what follows. The next hour arrives around H:45; the played rows of the previous hour disappear by
themselves when the hour changes.

## The header

- **Playlist** + the summary of the hour: "18 à venir · fin 18:39:02" ("18 to come · ends 18:39:02"), the **HEURE FIXE** badge (next fixed point) and the **ÉCART** badge (gap or overrun
  projected before that point).
- **Toute la playlist ▾** ("Whole playlist ▾"): the actions on the entire list:
  - **Charger l'heure suivante** ("Load the next hour"): without waiting for H:45 (never further than the next two hours; otherwise "aucune heure planifiée dans les deux prochaines heures",
    i.e. "no hour scheduled in the next two hours");
  - **Retirer les joués** ("Remove played rows"): without confirmation, the airing history keeps everything;
  - **Vider la playlist…** ("Empty the playlist…"): with a confirmation that reminds you that in AUTO the fallback will take over and that in ASSIST / LIVE nothing restarts.

## The columns

| Column | Content |
|---|---|
| Heure (Time) | Projected start time; **H** = fixed time, **S** = soft time. |
| Type | Kind chip (MUS, JIN, PUB, INFO, VT, TAPIS, EXTR, FLUX, CMD). |
| Titre · artiste (Title · artist) | Computed on the remaining space, never any horizontal scrolling. |
| État (State) | ON AIR, "INTRO 0:07" (the same countdown as the deck), MANQUANT. |
| Durée, Fin (Duration, End) | Duration of the row and **end time** (start + airtime, up to the segue). |
| Intro, Catégorie (Category) | Only if the title keeps enough room; the artist has its own column beyond 560 px of list. |

Neutral rows with a 3 px line in the colour of the kind; the row on air tinted red; selection in solid background; past rows greyed out.

## Markers in the list

- **LOG MODIFIÉ** (server 1.35): amber chip in the header of an hour whose LOG was modified since it was loaded (in Programmation, or by another studio app). The playlist runs as it was loaded:
  **nothing changes on the air without your action**. The **RECHARGER…** ("Reload…") button in the header (also in the row's right-click menu and the HEURES menu) shows what comes in, goes
  out, changes place or will not play, then applies the LOG: what is playing, what is preloaded and what starts within 20 seconds do not move, your manual additions stay after their row, and a row
  removed by hand does not come back. Red confirmation when a spot goes out. With no answer from the server, the studio app says "peut-être" ("maybe") and rereads the hour. See
  [Scheduling overview](../programmation/vue-ensemble.md).
- **Screen band**: the rows of an ad break are grouped under "ÉCRAN PUB H15 · 1:35", as soon as the hour is loaded. See [Ad breaks in the hour](../programmation/ecrans-pub.md).
- **End of the hour**: under the last row of each hour, "Fin de l'heure 01:59:54 · top 02:00:00" ("End of the hour 01:59:54 · top 02:00:00"), followed by "trou de 0:45 comblé par le bouche-trou"
  ("0:45 gap filled by the filler") or "déborde de 0:12, coupé en fondu" ("overruns by 0:12, cut with a fade"); in amber outside the top-of-hour window (more than 5 s of gap, more than 10 s of
  overrun).
- **Voice-over**: under a row, the badge "🎙 voix 0:12 à 1:30 · −12 dB" ("voice 0:12 to 1:30 · −12 dB"); a VT row with ducking carries the chip "dessous −12 dB" ("under −12 dB").
- **Notes**: "sauté : heure fixe 21:00" ("skipped: fixed time 21:00") on a row skipped at the top of the hour, "bouche-trou avant l'heure fixe 19:00" ("filler before fixed time 19:00"),
  "secours : …" ("fallback: …").
- **Back-timing alerts**: ""Titre" ne démarrera pas avant l'heure fixe 21:00:00 : il sera sauté à l'heure" ("will not start before the fixed time 21:00:00: it will be skipped at the hour"), or
  "… : inséré à la main, il passera juste après" ("… : inserted by hand, it will play just after").

## Actions on a row

A single row above the list, and the same ones on right-click:

| Action | Key | Effect |
|---|---|---|
| **ON** | Ctrl+Enter | The row starts right away (the current track fades out). Locked in AUTO. |
| **PFL** | Ctrl+P | Headphone preview. |
| **Jouer ensuite** (Play next) | Ctrl+N | The row moves up to play next. |
| **Retirer** (Remove) | Del | Named confirmation: "Retirer « Stromae — Alors on danse » de la playlist ?" ("Remove "Stromae — Alors on danse" from the playlist?"). |
| **Ajouter** (Add; the "+" of the bar) | Ins | Search for an item in the library and insert it just after the chosen row (at the end if no row is chosen). |
| **Repères de cette ligne** (Markers of this row) | Ctrl+E | [Cue editor](editeur-cue.md) on the row's markers; the library only if "Enregistrer aussi dans la médiathèque" is checked. |
| **Voice track** | Ctrl+T | [Voice track](voice-tracking.md) between this row and the next; right-click: before, after, during ([free voice track](voice-track-libre.md)). |
| **Enchaînement avec la suivante** (Segue with the next) | Ctrl+Shift+X | [Mix editor](editeur-mix.md): the transition with the next row, two waveforms. |
| **Recycler** (Recycle) | Ctrl+R | A row that has already played comes back as next. |
| **Monter / descendre** (Move up / down) | Ctrl+↑ / Ctrl+↓, right-click | Live move of a pending row. With the mouse: drag the row (no more ↑ ↓ buttons in the bar since 07/11/2026). |

What does not fit in the row goes into "⋯" with its shortcut.

## Moving and inserting

- **Drag and drop** a pending row: grab it anywhere (except on a button), a line shows where it will land (upper half of a row: above, lower half: below), automatic scrolling near the edges,
  Esc cancels, drop refused above the row on air. A click without moving stays a click. Linked to the server, this is the `Move` command, limited to the pending zone.
- **Ajouter un élément…** ("Add an item…", Ins, right-click, or the discreet "+" in the bar): a search opens over the air screen, typing goes to the field, ↑ ↓ choose, **Enter** or a click
  inserts just after the chosen row (at the end of the playlist if no row is chosen), **Esc** closes. Under the search, Space and Del do not act on the playlist; FADE, STOP and the carts remain.
- **From the library**: drag an item to the chosen position, or Enter (next) / Shift+Enter (at the end). Several items dragged together keep their order: each one lands just after the previous
  one, even when the first is shifted.
- These insertions are marked **à la main** ("by hand"): when a fixed time comes up, they are not skipped like the leftovers of the previous hour, they play just after the top.

## Protected actions

There is no edit mode: you rework the playlist while on air, with the same actions, and anything that would be dangerous is refused **with its reason**, never silently.

- **A row about to start** (already committed to the air, or due to start in under 20 seconds) can no longer be removed or moved, and nothing goes in front of it. It carries the **PART**
  ("leaving") chip. A row loaded on a deck carries **PRÊT**: it can still be removed or moved (shown only when the studio app knows its decks: local studio or demo); **SUIVANT** marks the next
  one.
- **A fixed-time row** cannot be moved, and "Jouer ensuite" refuses it, when the automation draws the fixed times (AUTO, or ASSIST if the station wants it): its time decides its place. A
  **soft time**, only in AUTO. In LIVE, they can be moved. They can always be removed (unless they are about to start).
- **Nothing slips in just in front of a fixed time** that starts in under 45 seconds. A fixed time only protects if the automation will draw it (AUTO, once the air is started): in LIVE, or
  once it has passed, it blocks nothing.
- **A move in the middle of an ad break** is brought back to the edge of the break (before it when moving up, after it when moving down); if it falls back into place, the banner says so
  ("reste à sa place : l'écran « … » ne se coupe pas", i.e. "stays in place: the break "…" is not split").
- **An insertion is never refused**, it is shifted: just after the row about to start, after the ad break instead of splitting it, after a fixed time that starts in under 45 seconds. The banner
  says where the item went ("ajouté, placé après l'écran « … » : un écran ne se coupe pas", i.e. "added, placed after the break "…": a break is not split"). After a row that has already played,
  "Ajouter un élément…" inserts as next. **Recycler** follows the same rule: the copy comes back as next, but never in front of the row about to start nor in the middle of a break already
  started.
- The greyed-out action says why: tooltip on the button and on the row menu; the key (Del, Ctrl+N, Ctrl+↑ ↓) writes the reason in the banner. During a drag, the targeted row shows
  "Dépôt refusé : …" ("Drop refused: …"), and the reason comes back in the banner when you release.
- Linked to the server, the server decides (same rule); in local studio mode, the studio app's engine applies the same rule. In demo mode too: insertion, recycling, "Jouer ensuite", move and
  removal are judged at the moment of the action (a removal is judged again after the confirmation).
- **A voice track** placed between two rows is not shifted (it announces its neighbour): where an insertion would be shifted, it is refused with its reason and the voice track window stays open.
  Linked to the server, the refused voice is not placed in the playlist.

## Retention

- The playlist keeps the current local hour: its past rows (40 at most), then what follows. The purge runs every minute, on the server as in local studio mode. Never the row on air nor an
  upcoming row.
- Purged rows also leave the database; the airing history remains the memory of what has played.

## Empty playlist

An empty playlist shows what is missing and three actions: **Charger l'heure suivante** · **Médiathèque** · **Programmation**. In AUTO on the server, an empty playlist triggers the fallback
takeover after the silence delay.

Decisions: [ADR-0008](../../adr/0008-automation-partagee-et-verrou-antenne.md) (retention, cleanup),
[ADR-0011](../../adr/0011-programmation-musicale.md) (fixed times, hour insertion), [ADR-0022](../../adr/0022-refonte-ui.md) (batch A redesign).
