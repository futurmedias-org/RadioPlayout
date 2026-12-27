# ADR-0010 — Cart wall: one preloaded player per slot, layout versioned per station

**English** · [Français](0010-cartwall-players-precharges.fr.md)

**Status**: accepted (2026-09-21)

**Decisions**:
- **One dedicated player per slot of the active page**, loaded as soon as it is displayed (`Ready` state): triggering opens no file, it sends a
  command to the audio thread and the sound comes out at the next block. Measured: 24 preloaded slots, 300 triggers, 9.75 ms at p99 between the
  command and the first rendered frame, an estimated 19.8 ms to the DAC with a 10 ms buffer (target < 50 ms). Cost: 6 s of ring per slot (≈ 2.3 MB),
  negligible; the cart wall bus is created with `MaxPlayersPerBus` ≥ the page capacity.
- After playing (natural end, stop or fade), the slot is **reloaded automatically**: the next press is as immediate as the first. Changing tabs
  reloads the free slots but never stops a jingle in progress.
- **Solo**: starting a slot fades the others (each slot has its own fade, 500 ms by default, 0 = hard cut). **Mix**: overlap. Pressing a slot that is
  playing stops it with its fade.
- The cart wall has **its own bus** (configurable output: ON AIR, or an output dedicated to the console), separate from the automation bus and the
  PFL bus.
- The layout (`CartwallLayout`: pages, grid up to 12×12, slots with label, colour, file, cues, fade, loop) is a versioned JSON document, **stored per
  station in the database** (`CartwallLayouts`) and cached locally as JSON (`JsonFileCartwallStore`) to work offline. Standard shortcuts: F1–F12 then
  Shift+F1–F12 for the first 24 slots of the active page.
- Editing (label, colour, file, fade, loop, grid, pages) is done in an explicit **ÉDITER** ("Edit") mode: outside this mode, a press plays and never
  does anything else. No context menu, no double-click.

**Alternatives rejected**: a pool of a few shared players loaded on press (50 to 200 ms of FFmpeg opening per press, unacceptable for a jingle); a
layout in a local file only (the studios of the same station must see the same cart wall); slots played on the automation bus (a jingle started during
a segue would be faded with the track by the automation).
