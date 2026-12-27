# The cart wall

**English** · [Français](cartwall.fr.md)

The cart wall fires jingles and effects in under 20 ms: each cart slot of the displayed page has its own player, already loaded. The layout is stored per station on the server; all the
studios of an air see the same cart wall.

## Playing

- **One press plays, a second press stops** (with the slot's fade).
- **Two panes**, one page each: F1 to F9 and F11 for the slots of the left pane (F10 and F12 stay FADE and STOP of the air); Shift+F1 to Shift+F12 for those of the right pane. A station
  with a single page finds its slots 13 to 24 there.
- **SOLO | MIX**: in solo, starting a slot fades the others; in mix, they play on top of each other.
- **STOP CARTS** (red): stops the whole cart wall.
- The cart wall has **its own bus**: a jingle fired during a segue is never faded with the track by the automation. It stays active in AUTO.

## Reading a slot

Shortcut at the top left, state at the top right, label in the centre, duration or time remaining at the bottom right, slot colour on the bottom border.

| State | Look |
|---|---|
| Ready | thin border |
| ON AIR | solid red background, light text, "ON AIR" |
| Missing file | muted amber background, "MANQUANT" |
| Empty | slot at 40% opacity |

The latency of the last trigger is in the tooltip of the "Cartwall" heading. It is only written on screen (in amber) beyond 40 ms, a sign of a machine in difficulty.

## Filling a slot

- **Click an empty slot**, or right-click a slot: a picker opens, with a search in the library; ↑ ↓ then Enter puts the sound on the slot.
- **Drag** an item from the Médiathèque ("Library"): hover over Cartoucheur ("Cart wall") in the rail, then drop it on the slot.
- **Right-click › Retirer le son…** ("Remove the sound…") empties the slot.

Each change is saved on the server and applies to all the studio apps of the station. It requires the permission `cartwall.modifier`.

## Figures

Measured with 24 preloaded slots and 300 triggers: **9.75 ms at p99** between the key press and the first rendered sample, or **19.8 ms** to the converter with a 10 ms buffer (target:
under 50 ms).

Decision: [ADR-0010](../../adr/0010-cartwall-players-precharges.md).
