# The 168-hour airing mask

**English** · [Français](masque-168h.fr.md)

Each item can carry a mask of 168 cells (7 days × 24 hours, station local time) that says when it may air. The generator always respects it; a
manual insertion outside the mask is flagged, never refused.

## What the mask allows

Expressing any combination: "Saturday morning and Sunday evening", "never at night except at the weekend". The old dayparting (a product of
hours × days) could not. The mask directly takes over mAirList's restrictions (`item_restrictions`), plus a **validity period** (start and end
dates).

## Where it applies

| Where | Behaviour |
|---|---|
| Generator | **Hard filter**, never relaxed: a track outside the mask is not drawn. |
| Filler and fallback | Also respect the mask: they draw with the same selector as the generator. |
| Insertion from the library | Goes through, then "ATTENTION : hors masque de diffusion (mar 09h, n/168 heures autorisées)". |
| LOG editing | Warning "Élément indisponible / Hors masque" on the line, recomputed at each edit. |

The live operator always has a reason: the warning is enough and the history keeps the trace.

## Editing it

In the [item details](../antenne/fiche-element.md), Diffusion section: a clickable 7 × 24 grid (Monday first), click = one cell, headers = a
whole column (day) or row (hour), by click or keyboard, **Tout ouvrir** ("Open all"), **Inverser** ("Invert"), counter "n/168 heures diffusables". Read-only without the
`mediatheque.modifier` permission.

## On the command line

```bash
radio-server mask RADIO 512 --deny "all 0-5" --allow "sam,dim 22-23"   # shows the grid
radio-server mask RADIO 512 --clear
radio-server mask RADIO 512 --set <168 characters 0/1>
radio-server mask import RADIO restrictions.csv                        # lines "id;masque168"
```

Format: 168 characters `0` / `1`, index `day × 24 + hour`, day 0 = Sunday. A mask of all 1s means "no restriction". mAirList counts the week
from Monday: the migration converts.

Decision: [ADR-0028](../../adr/0028-masque-diffusion-168h.md).
