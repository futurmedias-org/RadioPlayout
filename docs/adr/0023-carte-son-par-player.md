# ADR-0023 — Two exclusive players, one sound card per player, navigation bar

**English** · [Français](0023-carte-son-par-player.fr.md)

**Date**: 2026-09-22 · **Status**: Accepted · **Request**: the operator, looking at the software connected to the test server

## Decision
- **Two players, A and B**, like a two-channel studio: deck C disappears. A client in local studio mode creates exactly two slots
  in the `AutomationEngine` when a sound card is dedicated to player B (otherwise three, historical behaviour), and **slot i is
  player i**: `AutomationSnapshot.SlotEntries` gives the line held by each slot, `LiveStationBinder` places the decks from this
  array (fallback by current / next role in remote control mode).
- **One sound card per player**: `ClientConfig.AirB` (nullable); null = player B outputs on the air bus like player A. When
  it is set, `App` opens an "AIR B" bus on that device and passes `PlayerBuses = [AIR, AIR B]` to the local engine via
  `ClientSession`. The change takes effect at the next launch (the number of slots is fixed when the engine starts); Paramètres ("Settings") says so.
  "PLAYER B" row in Paramètres › Audio with the "Comme le player A" ("Same as player A") option.
- **Manual A/B exclusivity**: PLAY on a deck is refused (button inactive, text "Attend la fin du deck A" ("Waiting for deck A to end") in amber, message in
  the air bar) as long as the other deck holds the air. Automation (PLAY NEXT, segue at the mix point, fixed times) is
  not affected: it always chains from one player to the other.
- **Navigation bar at the top**: Programmation, Médiathèque, Cue, Voice track, Mix on the left; Paramètres, theme, help on the right.
  The bottom bar keeps only the air (PLAY NEXT / FADE / STOP), the latest information and the modes; the playlist bar
  keeps only the actions on the line (ON, PFL, play next, recycle, remove).

## Rejected
- Per-player routing on the server side: the server has only one output (encoders, logger); a card per player only makes sense in the studio.
- Also forbidding the automatic segue: that would break the segue; the request concerns manual launching.
- Live switching of player B's bus: it would require recreating the engine's players during the air; refused, explicit restart.
