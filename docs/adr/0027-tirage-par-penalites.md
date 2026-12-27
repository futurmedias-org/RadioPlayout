# ADR-0027 — Draw by graduated penalties and "track" separation

**English** · [Français](0027-tirage-par-penalites.fr.md)

**Date**: 2026-09-22 · **Status**: Accepted · **Origin**: analysis of a production mAirList database

## Context
The rotation selector (ADR-0011) applied hard rules (title / artist / album separations, energy flow, per-category
cap) and, when no candidate was left, relaxed them in fixed steps written in the report. mAirList reasons differently: each rule
broken costs a **penalty**, a candidate is acceptable if the total fits within `MaxPenalty` (0 in the pilot station's database, hence hard rules), and the
settings are overridden per folder (New releases: artist 4 h, track 4 h; archives: track 5 h; jingles: everything at 0). mAirList also distinguishes
**track** separation (same file) from **title** separation (same artist + title, covers included); on our side the "item" key
followed the title window.

## Decision
- **Graduated penalty per rule.** For each separation (track, title, artist, album) with window W and penalty P: an airing at
distance d < W costs `P × (W − d) / W` (full if back to back, zero at the limit); "two slow ones in a row" costs `EnergyPenalty`. The total
penalty sorts the candidates (least penalised first, then least recently aired) and the random draw window applies to the
head of that list. The per-hour cap remains a separate filter, ignored only at the last step.
- **`MaxPenalty` budget** (station, overridable per category): a candidate is eligible if its residual penalty fits within the budget.
  0 = hard rules (default value, like the pilot station). A track drawn with a penalty > 0 within the budget is **always written** in the report
  (information) and in the line's note: nothing is hidden.
- **The relaxation steps become per-rule tolerances**, same thresholds as the historical scale: 1 energy, 2 album,
  3 artist tolerated from half the window, 4 artist at a quarter and title at half, 5 everything (the track is never tolerated
  before the last step; never the same item twice in a row, whatever the step). What exceeds each rule's tolerance
  must fit within the budget: at budget 0, the behaviour is exactly the one from before.
- **Distinct track separation**: `TrackSeparationMin` (station, 180 min by default) and per-category override; the "item" key
  no longer borrows the title window. A cover (same title, other file) falls under title alone.
- **Complete per-category overrides**: title, artist, track, album, per-hour cap, budget; an override with no value at all is
  removed. Editor in Programmation (RÈGLES, "Rules", tab): station + penalties + category table, button for the pilot station's values
  (artist 2 h, title 3 h, track 3 h, hard rules). CLI `program rules … --track --max-penalty --p-*`, `program category-rule <station>
  <CODE> --title|--artist|--track|--album|--max-per-hour|--max-penalty N|none`, `program category-rules`.
- **Default penalties**: track 100, title 80, artist 50, album 20, energy 10 — an order of severity, not a science; they only matter
  with a budget > 0 or to separate candidates that are all outside the rules.

## Rejected
- **Flat penalties** (mAirList): at budget > 0 they do not distinguish an artist played 5 min ago from one played 55 min ago; the
  gradation gives this information for free and makes the candidate sorting relevant.
- **A single total budget for the steps** (cumulative energy + album + … budget): tried, it lets through an artist that is too close as soon as
  the energy and album penalties, not incurred, inflate the budget. Per-rule tolerances avoid this mix.
- **Removing the steps in favour of the budget alone**: with a budget of 0 the generator would leave gaps; the steps remain the safety
  net, and they are written.

## Consequences
- EF migration `RotationPenalties` (columns on `RotationRules` and `CategoryRules`); compatible contract (optional fields with default values).
- `RotationSelector` rewritten around `Score` / `Residual` / `Explain`; `PickOutcome.Penalty` and `Violations`; `LogGenerator` writes
  the accepted penalties as information.
- `GET/PUT /rules/categories` API; client `ILogStore` rules, `RulesEditorViewModel` + `RulesEditorPanel`, `--rules` launch.
- Pilot station migration (milestone 13): `program rules RADIO --artist 120 --title 180 --track 180`, `program category-rule RADIO NEW --artist 240 --track 240`,
  `program category-rule RADIO ARCHIVES --track 300`, `program category-rule RADIO JINGLE --title 0 --artist 0 --track 0 --album 0`.

## Addendum of 2026-11-17 — tracks in several categories

A track can belong to secondary categories (see the addendum of the same day to ADR-0006). For the draw by penalties: a category source
also draws the tracks that have it as secondary; a track remains **a single candidate**, its separations (track, title, artist, album)
are computed on it whichever category draws it, and its category overrides (windows, budget, per-hour cap) are those
of its primary category. Without a secondary category, the draw is identical, seed for seed (log fingerprint pinned by a test).
