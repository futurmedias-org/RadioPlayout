# Fixed times and the top at 00:00

**English** · [Français](heures-fixes.fr.md)

A top of the hour starts at the exact time: it is preloaded 30 s before, starts at 00:00 (±20 ms measured) while fading the current track, and
nothing from the next hour airs before it. These rules are in the shared automation: the server and the local studio apply them the same way.

## Fixed time, soft time

| | Fixed time (H) | Soft time (S) |
|---|---|---|
| Start | at its exact time, what is playing fades out | at the end of what is playing, **never before** its time |
| Use | top of the hour, ad break at exactly 15:00, news flash at a set time | mid-hour marker that can slip |
| In the playlist | "18:10:00 **H**" | "18:11:23 **S**" |

## Top rules

1. **Preloaded 30 s before** in a player. With no free player, the preloaded player whose item airs latest is freed for it (its item goes
   back to "waiting", nothing is lost) — never a player that holds a fixed time, nor a player armed within 300 ms of its segue.
2. **Starts at the exact time**, what is playing fading out. The engine loop wakes at the right instant; measured at ±20 ms of HH:00:00.
3. **Nothing that follows starts before it** in AUTO: no segue, no restart after a gap, no fallback restart, no PLAY NEXT. A PLAY NEXT in AUTO
   in front of a top that is not yet due cuts the current item and lets the filler fill. In ASSIST and LIVE, PLAY NEXT stays free and takes
   precedence.
4. **Gap before the top** (at least 3 s): filled by a **filler** inserted just before the top, cut with a fade on time. See
   [Filler and fallback](bouche-trou-secours.md). A gap of under 3 s remains a short silence. In local studio mode, there is no filler
   source: the gap stays a silence, but the top never starts early.
5. **On time, what is still waiting in front of the top is skipped**, with the note "sauté : heure fixe 21:00" (visible in the playlist) and a
   summary incident. Exceptions, which air right after the top: **manual insertions** (insertion, drag and drop, voice track, recycling) and
   lines with a later imposed time.

An item's **anchor** (set in the cue editor) makes it start early so that the anchor falls exactly on the time.

## The hour loaded in its place

- The next hour is loaded **15 minutes before its start** (around H:45), well before the top is preloaded.
- It is inserted **in its place**: after the previous hour, before what is planned later; never in front of what is playing; never twice (one
  loading at a time, button and periodic loading included).
- **Charger l'heure suivante** ("Load the next hour"; playlist header) loads only the next hour or the one after: never a distant hour (on
  26/09, during a scheduling gap, it had loaded the 01/10 00:00 hour, hence a silence at midnight that day).

## Always a top at 00:00

- A **soft marker at the start of the hour** (hours imported from mAirList have `StartOfHour Timing="Soft"`) is played as a fixed time when
  loaded: the top starts at 00:00.
- The **first line of an hour of the main list starts at 00:00 as a fixed time** even if the clock gives it no marker (on 30/09, a marker
  removed from a clock had let a top start at 16:57 after a restart). Intended consequence: an item that overruns into the next hour (a DJ mix
  of exactly one hour) is cut with a fade by the top. For a show that must air in full, mark its hour as a **[free hour](heure-libre.md)**:
  the next hour then resumes at its end, aligned to the clock, without its top.
- The clocks and the LOG in the database do not change: the conversion happens when loading into the playlist.

## Resuming at the current time

After a restart, a fallback restart or the loss of a studio, the engine resumes at the current time: a fixed time that is already due
prevails; a fixed or soft time still to come is **never** started early (preloading, filler, start at the exact time).

## What no longer exists: auto float

Backtiming no longer moves anything around a fixed time: the playlist order prevails. It announces what will not start before the top ("it
will be skipped on time" or "inserted by hand, it will air right after") and the cut of the last item.

Decisions: [ADR-0011](../../adr/0011-programmation-musicale.md) (addendum of 2026-09-27), [ADR-0008](../../adr/0008-automation-partagee-et-verrou-antenne.md),
[ADR-0019](../../adr/0019-marqueurs-etendus.md) (anchor).
