# ADR-0019 — Extended markers: intro 2/3, hook, loop, anchor (contract 1.1)

**English** · [Français](0019-marqueurs-etendus.fr.md)

**Date**: 2026-09-21 · **Status**: accepted

## Decision
- The eight new markers (`Intro2Ms`, `Intro3Ms`, `HookInMs`, `HookFadeMs`, `HookOutMs`, `LoopInMs`, `LoopOutMs`, `AnchorMs`) are added as **optional trailing parameters** of `CuePointsDto` and `ManualCuesDto`. The contract moves to **1.1** (minor): a 1.0 client keeps working, it simply ignores the fields.
- Same model as the existing markers: a nullable manual column per marker (null = automatic); the analysis only proposes the **hook** (`AutoHookInMs/AutoHookOutMs`: the most energetic 10 s window outside the intro and outro, aligned on the second). Intro 2/3, loop and anchor are always entered by hand. Migration `CuesExtended`.
- **Loop**: effective only for items of the *Bed* type; the decoder goes back to `LoopIn` on reaching `LoopOut` (decoding thread, zero allocation on the audio thread); the item has no end or automatic segue any more, it is the operator or a fixed time that segues.
- **Anchor**: for a fixed time, the item starts at `FixedTimeUtc − (Anchor − CueIn)` so that the anchor falls exactly on the time (`PlaylistEntry.HardStartUtc`). Backtiming, auto-float and triggering all use this instant.
- **Deck**: the intro countdown aims at the next point (INTRO 1, 2, 3) and switches off after the last one.
- Editor: a **line-by-line list** of all the markers (value, origin, ◀ ▶ ±100 ms, POSER ("Set"), AUTO/EFFACER ("Auto/Clear"), TEST) to the right of the waveform, in addition to the five historical buttons. Hook and loop go in pairs (setting one creates the other, clearing one clears both).

## Rejected
- A table of free markers (name + position): more flexible, but the automation, backtiming and the deck need fixed semantics. The eight markers cover the mAirList use.
- Loop rendered on the audio thread side (rewound ring): more complex for the same result; the decoder already has `Seek`.
