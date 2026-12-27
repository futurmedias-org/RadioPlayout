# Clocks

**English** · [Français](horloges.fr.md)

A clock is the template of an hour: a series of slots (top of the hour, music blocks, ad breaks, filling). It gives the structure; the music
sequence gives the colour. Clocks are edited in the HORLOGES tab, with a time counter that says whether the hour comes out right.

## Slot natures

| Nature | Chip | What it does |
|---|---|---|
| **Titre tiré** ("Drawn track") | blue | An item drawn from a category (or a folder), following the rotation rules. |
| **Élément fixe** ("Fixed item") | gold | A specific library item (top-of-the-hour jingle, stream, command…). |
| **Bloc de séquence** ("Sequence block") | purple | The categories of block n of the sequence, drawn in a loop. |
| **Repère horaire** ("Time marker") | amber | A fixed or soft time at a position in the hour ("30:00"). |
| **Remplissage** ("Filling") | turquoise | Tracks up to the next marker, up to an "until" limit, or to the end of the hour. |
| **Spots (bloc pub)** | light blue | The spots booked by the [campaigns](campagnes.md) for this ad break, this day, this hour. |
| **Extraits à venir** ("Upcoming hooks") | grey | The hooks of the next N tracks, mixed on the fly. |
| **Écran (liste séparée)** ("Ad break (separate list)") | pink | Copies the lines of an ad break list (PUB15, PUB45) at this place. See [Ad breaks](ecrans-pub.md). |
| **Condition** | cyan (like AUTO) | Depending on the day and the time, to the minute: a fixed item, a drawn track or nothing. See [The Condition slot](#the-condition-slot). |

Each slot has a **start**: **chained** (after the previous one), **fixed** (starts at its time and cuts what is playing) or **soft** (waits for
the end of what is playing, never before its time). A fixed-time slot that produces several items gives its time **to the first one only**; an
empty slot sets no time.

## The Condition slot

A **Condition** slot changes its content depending on the day and the time, to the minute: "if it is between this time and that time, I do
this; otherwise, between this and that time, I do this; otherwise nothing". It carries a list of **cases**, read in order: **the first one
that matches wins**. The last case, **Sinon** ("Otherwise"), is always there: it applies when no case above matches.

Each case has:

- ticked **days** (Mon … Sun);
- a range **from [06:30] to [09:15]**: start included, end excluded. Times are typed "6:30", "06h30", "18 h 30" or "0630", and count when you
  leave the field (Tab, click elsewhere) or on Enter; **Esc** abandons what was just typed (the field goes back to the previous time, the clock
  does not change). An unreadable time is refused, the field goes back to the previous time and a sentence under the case (and the status line)
  says why. Saving (Ctrl+S) or closing the studio app while typing applies it first. An end at "00:00" means midnight at the end of the day.
  **Toute la journée** ("All day") ticks 00:00 to midnight. An end before the start **crosses midnight** ("until the next day"): the range
  belongs to the day on which it starts (Friday 23:00 to 02:00 means Friday evening and the night from Friday to Saturday, never the night
  from Thursday to Friday);
- a **content**: **Élément fixe** (a specific library item), **Titre tiré** (in a category, following the rotation rules) or **Rien** ("Nothing").

Example, right after the top-of-the-hour jingle:

| Case | Days | Range | Content |
|---|---|---|---|
| 1 | Mon–Fri | 06:30 to 09:15 | Fixed item "Jingle matin" |
| 2 | Sat, Sun | 07:00 to 12:00 | Drawn track in JINGLE |
| Sinon | | | Nothing |

The list line says it in one sentence: "lun–ven 06:30–09:15 : Jingle matin · sam, dim 07:00–12:00 : un titre de JINGLE · sinon :
rien", followed by the chip **jugé à +00:00** ("judged at +00:00").

### When the slot is judged

The case is chosen **at the slot's planned position in the clock**, without counting the length of the tracks (so the draw never changes the
case, and the hour keeps its length):

1. the slot has a **fixed or soft time**: at that time;
2. otherwise, the time of the **marker** (or timed slot) that precedes it;
3. otherwise, the end of the **filling** that precedes it: its "until" limit, or the last millisecond before the next marker (or the end of
   the hour) — the slot still belongs to what ends there;
4. otherwise, the **top** of the hour.

A slot chained behind several tracks is therefore judged at the time that opens its block, even if it starts a few minutes later.
**For it to be judged at its own minute, give it a soft time**: it is judged at that time, and starts at the end of the current track. The pane
warns when the estimated start would change the case in at least one hour of the week: "prévu vers 40:30, jugé à 30:00 : donnez-lui une heure
souple" (planned around 40:30, judged at 30:00: give it a soft time).

### In the pane

- one card per case: day toggles, "from … to …", **Toute la journée**, content (for a fixed item: **Choisir…** ("Choose…"), type a few letters,
  then click the result, or ↓ and Enter; Enter alone takes the first one); move up, move down, **duplicate** (a second range for the same
  content), remove; **Ajouter un cas** ("Add a case"; 12 at most, "Sinon" included);
- under each case, "s'applique à 15 heures sur 168" (applies to 15 hours out of 168; the hours of the week where it wins, at the judged
  position); a case that the cases above already cover carries the amber chip **jamais atteint à +00:00** ("never reached at +00:00"); "Sinon" says the rest;
- under the dial, **Aperçu pour [samedi] à [08:00]** ("Preview for [Saturday] at [08:00]"; now by default): the case chosen by each Condition slot,
  with the chip **APERÇU** on its card; the dial and the planned length count what that hour would play.

Saving refuses an incomplete case, naming it: "Créneau 3 (condition), cas 1 : choisissez un élément", "… : cochez au moins un jour", "… : la
fin doit différer du début". A Condition can only be placed in a clock of the **main list** (an ad break starts at its insertion minute, the
condition would be judged there at the start of the hour): in an ad break's clock, the entry is greyed.

A server that is too old (before contract 1.30) does not know this slot: the "Condition" entry is greyed with the reason, and the studio app
never sends a clock that contains one. A slot from a version newer than the studio app shows "Créneau d'un type plus récent", read-only, and
the clock cannot be saved from this studio app.

## An example: a daytime hour

A clock with a top, three music blocks and two ad breaks:

| # | Slot | Start |
|---|---|---|
| 1 | Fixed item drawn from "TOP HORAIRE AUTO" | fixed 0:00 |
| 2 | Filling, block 1 of the sequence, until 14:30 | chained |
| 3 | Ad break H15 (list PUB15) | fixed 15:00 or chained |
| 4 | Short jingle | chained |
| 5 | Filling, block 2 | chained |
| 6 | Ad break H45 (list PUB45) | chained |
| 7 | Short jingle | chained |
| 8 | Filling, block 3, until the end of the hour | chained |

## The HORLOGES tab

Three columns at all sizes:

1. **The clocks**: "Nouvelle" ("New"), then the list (colour bar, code, name, "10 créneaux · à l'heure").
2. **The slots, read-only**: one 28 px line per slot, full text — ⋮⋮ handle · number · start "15:00" · nature chip · label and source
   ("HIT · Succès", "séquence de l'heure · bloc 1", "PUB15 · cible 1:35") · set time ("fixe 15:00", "souple 30:00") · length "≈ 3:10" · end. A
   chip "trou 0:45" / "retard 0:20" (amber) or "déborde 0:20" (red) when there is an offset. Below, the **view of the hour**: a band of
   proportional, numbered segments, markers as amber lines, gaps hatched, target dotted.
3. **The edit pane** of the chosen slot: Nature, Catégorie, Séquence + Bloc, Élément (library search, Enter = first result), Écran, Libellé,
   Départ (Enchaîné · Fixe · Souple), Heure, Jusqu'à, Au plus (tracks or spots), Prévu (start → end, length, offset). Each change recounts the
   hour straight away.

   **The category** of a drawn track, a filling or a "Titre tiré" case is chosen in the **category tree**, the same as in the
   [SÉQUENCES](sequences.md) tab: the button gives the category and its path ("CLUB · Genres › Électro › Club"); it unfolds the tree, with the
   current category marked **ACTUELLE** and its folders unfolded. Search, **Musique / Toutes** ("Music / All"), ↓ then Enter or double-click to choose, Esc to
   close without changing anything.

Header: "Horloge STD · Standard musique + habillage", context "Liste principale · 10 créneaux · 1 repère · 1:00:00 planifié (écart
+0:00) · cible 1:00:00", badge **À L'HEURE** ("on time"), **MANQUE 1:30** ("short by", amber) or **DÉBORDE 1:40** ("overrun", red). "Propriétés ▸": code, name,
colour, list, notes. "⋯": Dupliquer, Renommer (F2), Voir dans la grille, Supprimer l'horloge… Footer: **Enregistrer l'horloge** ("Save the clock";
the only green one, neutral as long as nothing has changed).

Adding: **Ajouter un créneau ▾** ("Add a slot"; menu of natures, "Condition" last, after a line) or "Ajouter après ▸" on right click; Insert adds a drawn track after the
chosen slot; Ctrl+D duplicates; Del removes; Ctrl+↑ / Ctrl+↓ move.

## The time counter

Each slot receives a planned length:

| Slot | Estimated length |
|---|---|
| Élément fixe | its real air time (from start to segue) |
| Titre tiré | the category's average air time (≈), otherwise 3:30 |
| Bloc de séquence | number of categories in the block × 3:30 |
| Remplissage | up to its limit, the next marker, or the end of the hour |
| Spots | 30 s per spot |
| Extraits à venir | 8 s per track |
| Écran (liste séparée) | the ad break's target length |
| Condition | what the chosen case plays for the preview hour ("Rien": 0) |

Markers and fixed times move the cursor: a **gap** or an **overrun** is written. The total is compared with 60:00 (or with the target length of
an ad break for an ad break clock).

## On the command line

```bash
radio-server program clocks RADIO                 # clocks, grid, exceptions, rules
radio-server program demo RADIO                   # standard clock STD + full grid, to get started
radio-server clock screens RADIO --dry-run        # converts main-list spots into Ad break slots
```

Decisions: [ADR-0011](../../adr/0011-programmation-musicale.md), [ADR-0033](../../adr/0033-editeur-horloges-grille-ergonomie.md).
