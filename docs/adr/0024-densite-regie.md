# ADR-0024 — Studio density: one hour of playlist on screen

**English** · [Français](0024-densite-regie.fr.md)

> [!NOTE]
> Decision written for the first studio app, since replaced by the Avalonia client (`src/Client/Radio.Client.Desktop`). The ergonomic choices still hold;
> the files, controls and classes cited here may have been renamed or removed.

**Date**: 2026-09-22 · **Status**: Accepted · **Request**: the operator ("everything is too big, it must be like mAirList")

## Decision
- The "readable standing at 2 m" scale (body 22 px, buttons 48 px) is abandoned for a **studio density** close to mAirList,
  one notch above to stay comfortable: body **15 px**, secondary **12 px**, titles 20 / 26 px, 72 px display for the time
  remaining on air; playlist lines **28 px**, buttons **32 px**, air buttons 48 px, icons 16 px, margins and
  paddings at 65% of the previous scale. A first try at 13 px / 22 px lines was judged too small.
- Sizing rule that sets the scale: **a full hour of playlist fits from top to bottom without scrolling** on the studio screen
  (1440 px high), with a slight overflow tolerated. Any change of sizes is checked against this criterion with the demo.
- Tokens remain the only source (`Tokens.xaml`, `Typography.xaml`, `Icons.xaml`); the `DesignSystemTests` test bounds the sizes
  (body 14-16 px, secondary 11-13 px, display ≥ 56 px).

## Rejected
- Copying mAirList exactly (9 pt, 20 px lines): unreadable for the operator on their screen; the chosen scale is the middle ground.
- A user preference "font size": a single tested scale is better than three badly tuned ones; to be revisited if a client requires it.
