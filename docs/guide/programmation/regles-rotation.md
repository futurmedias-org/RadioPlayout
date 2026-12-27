# Rules and penalty-based draw

**English** · [Français](regles-rotation.fr.md)

Rotation rules say how far apart the same artist, the same track or the same file may come back. The generator draws among the least
recently aired tracks that respect these rules. If it finds none, it relaxes them and **always writes it** in the report.

## The rules

| Rule | Station default | Example |
|---|---|---|
| **Same artist** separation | 60 min | 2 h |
| **Same track** separation (same artist + title, covers included) | 180 min | 3 h |
| **Same file** separation (the audio track) | 180 min | 3 h |
| **Same album** separation | 30 min | — |
| Energy flow | never two slow tracks in a row (imaging in between does not count) | |
| Draw window | 15%: random draw among the 15% least recently aired | |
| Tolerance | 30 s | |
| Cap per hour | per category | |

Each rule can be **overridden per category**: title, artist, file, album, cap per hour, budget. For example: New releases artist 4 h and file
4 h, Gold file 5 h, jingles all at 0.

A track filed in several categories (contract 1.33) keeps the overrides of its **main category**, wherever it is drawn: it does not count
towards the per-hour cap of a category where it is only secondary (see [the library](../antenne/mediatheque.md#a-track-in-several-categories)).

Hard filters are **never** relaxed: airing mask, validity period, maximum length, missing file, item off air.

## The penalty-based draw

Each separation broken costs a **graded** penalty: full if the airings are back to back, zero at the edge of the window
(`P × (window − distance) / window`). "Two slow ones in a row" costs its own penalty. Candidates are sorted from least to most penalised,
then from least recently aired, and the random draw is made on the start of this list.

| Default penalty | Value |
|---|---|
| Same file | 100 |
| Same track | 80 |
| Same artist | 50 |
| Same album | 20 |
| Energy | 10 |

The **budget** (`MaxPenalty`, per station and per category) sets what is acceptable:

- **0 = hard rules** (the default);
- above that, a track whose penalty fits within the budget is drawn without relaxing, and the offset is written as information
  ("Écart accepté").

## Relaxing

If no candidate passes, the rules are tolerated in steps, each one **written** on the line and in the report:

1. energy;
2. album;
3. artist tolerated from half the window;
4. artist at a quarter and track at half;
5. everything (the file is never tolerated before this last step; never the same item twice in a row).

The report says it in words: "séparation artiste réduite de moitié : même artiste il y a 22 min (minimum 1 h)". See
[Understanding conflicts](conflits.md).

## The RÈGLES tab

- **Separations** in minutes (same artist, same track, same file, same album).
- **Draw**: window in %, tolerance in s, energy flow.
- **Relaxing**: presets **Strict** (accepted offset 0) · **Équilibré** ("Balanced", 40) · **Souple** ("Loose", 100), which restore the default costs
  without touching the separations; detailed values folded away.
- **Overrides per category**: the station's value shows in grey in each empty field; clearing a line removes the override.

## On the command line

```bash
radio-server program rules RADIO --artist 120 --title 180 --track 180 --max-penalty 0
radio-server program rules RADIO --p-artist 50 --p-title 80 --p-track 100 --window 15 --tolerance 30 --slow on
radio-server program category-rules RADIO
radio-server program category-rule RADIO NOUVEAUTE --artist 240 --track 240
radio-server program category-rule RADIO JINGLE --title 0 --artist 0 --track 0 --album 0
radio-server program category-rule RADIO GOLD --clear
```

The history taken into account includes the airing history, the already scheduled log (before **and** after the generated hour) and the
waiting playlist. The mAirList migration brings over 1.3 million lines of history: the separation memory exists from day one.

Decisions: [ADR-0011](../../adr/0011-programmation-musicale.md), [ADR-0027](../../adr/0027-tirage-par-penalites.md).
