# Filler and fallback

**English** · [Français](bouche-trou-secours.fr.md)

When time is missing before a fixed time, the automation adds a **filler**. When the air goes quiet in AUTO, the server starts a
**fallback restart**. In both cases it is music drawn with the station's rotation, as close to the gap as possible: never a bed
alone, never an hour-long show.

## The sources, adjustable live per station

| Source | Setting | Default | Example |
|---|---|---|---|
| **Short fillers** (gap or remainder under 60 s) | `--filler-short` | none | `MEDLEYS_COMBLAGES` |
| **Long music** | `--filler-long` | the **music of the hour** | default |
| **Fallback category** | `--emergency-category` | the long ones, then all music | `GOLD` |

```bash
radio-server station set RADIO --filler-short MEDLEYS_COMBLAGES --filler-long default --emergency-category GOLD
radio-server station show RADIO
```

`station show` prints "courts (trou < 60 s) : MEDLEYS_COMBLAGES « MEDLEYS COMBLAGES »" (short ones), "longs : musique de l'heure (defaut)" (long
ones: music of the hour) and "secours : GOLD « 5 Gold »" (fallback). The same summary is written when the server starts. No restart is needed:
the settings are read again on every request. `default` (or `-`) restores the default value; an unknown code is refused. The
`run --emergency-category` option takes precedence for one launch.

The **music of the hour** is the music categories of the LOG lines for the hour of the gap (failing that, those of the slots of its clock).

## Selection rules

- **Music only** (Music nature), except in a configured short-filler category, where any playable item is accepted.
- **7 minutes at most**: never a show.
- Never a bed, a jingle, an ID, a voice track, an ad, a stream or a command (except a configured filler).
- Never an item that is off air, a missing file, or a line already waiting in the playlist.
- Never a category whose name or code starts with ">" or with "Z_" / "Z" followed by a separator ("Z_HORS_DIFFUSION_COMBLAGE", "Z ARCHIVES";
  "Zouk" stays airable), **unless it is configured explicitly**.
- **Station rotation**: the separations and penalties of generation, the airing history, the scheduled LOG and the playlist all count; each
  track chosen enters the history for the next one.

## As close as possible, several tracks

At each step, in the order of the sources (short for a remainder under 60 s, then long, fallback, all music), the generator takes the
**shortest track that covers the rest** of the gap. Failing that, it takes a track from the source, and it starts again until the top of the
hour. **Only the last one is cut with a fade** by the fixed time. If what follows is not enough (source exhausted), the engine asks again when
the remainder is near (eight requests at most per fixed time).

## The fallback restart

The silence detector measures the output outside the audio thread: **10 s below −50 dBFS** (adjustable with `--silence-dbfs` and
`--silence-seconds`). When the server holds the air in AUTO:

1. the **Silence** trigger of the action engine (the operator decides first);
2. after a 5 s grace period: next item, or restart if nothing is playing;
3. empty playlist: **fallback fill** (same rules as the filler);
4. a new step every 15 s as long as the silence lasts.

Each step is an incident; when the sound returns, the length of the gap is logged. **In ASSIST, in LIVE, or when a studio holds the air:
incident only**, never an action.

## Checking

```bash
docker compose logs radio-server | grep -E "Bouche-trou|Secours"
```

Examples: "Bouche-trou (catégorie MEDLEYS COMBLAGES, 1 titre) avant l'heure fixe 19:00 : trou de 0:42 (« … »)", "Bouche-trou
(musique de l'heure : 2 Superhit / 3 Hit, 12 titres) …", "Secours : 5 titre(s) de catégorie de secours 5 Gold (…)". Never "Bed - …"
or a show. In the playlist, the lines carry the note "bouche-trou avant l'heure fixe 19:00" or "secours : …".

Decisions: [ADR-0011](../../adr/0011-programmation-musicale.md) (addendum "filler source"),
[ADR-0015](../../adr/0015-securite-antenne-logger-reporting.md).
