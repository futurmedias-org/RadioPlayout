# Ad campaigns

**English** · [Français](campagnes.fr.md)

A campaign books airings of a spot over a period, by day × hour × ad break. When an ad break is generated, the "Spots (bloc pub)" slot places
the booked spots by priority. The airing history gives the proof of airing.

## A campaign

| Field | Meaning |
|---|---|
| Name, advertiser, notes | |
| Spot | an item of Ad nature in the library |
| From / to | local dates, inclusive |
| Priority | higher = placed first |
| Active | an inactive campaign places nothing |
| Bookings | the day × hour × ad break grid, with a number of airings per ad break |

An ad break is a separate list (PUB15, PUB45). A campaign can book several ad breaks.

## Filling the ad breaks

- The **Spots (bloc pub)** slot of the ad break clock places the spots booked for that ad break, that day and that hour, **by descending
  priority, then by name**, each one as many times as booked.
- The cap ("Au plus", "At most", of the slot) limits the ad break: the surplus is written in the report ("Écran plein", "Ad break full"),
  never lost silently.
- No booking: information, empty ad break. Spot not found or file missing: named error.
- The **target length** of the ad break is carried by the list (`--target`): filling with fillers and length conflicts are computed against
  it. An ad break that is too short is a warning.

## The CAMPAGNES tab

- The list of current campaigns (finished ones on request), the item details on two lines.
- A day × hour grid with **one column per ad break**: click = book / release, Shift+click = one more airing, right click = menu. Each cell
  writes "+n" when other active campaigns occupy the ad break, and gets an amber outline when the filling exceeds the target length
  ("3 spots · 0:55 sur 0:45").
- "n passages/semaine · m sur la période" (n airings/week, m over the period), Nouvelle (New), Dupliquer (Duplicate), Supprimer (Delete),
  **Rapport de diffusion** (airing report) in place.

## Proof of airing

The report counts the **booked** airings over the period (grid × days of the campaign) and the **actual** airings of the spot according to
the airing history, timestamped. A spot that also airs outside an ad break (cart, manual insertion) is counted.

## On the command line

```bash
radio-server program campaigns RADIO [--all]
radio-server program campaign add RADIO "Garage Martin" --media 512 --from 2026-10-05 --to 2026-10-18 --priority 3
radio-server program campaign book RADIO "Garage Martin" lun 7-9 --list PUB15 --count 2
radio-server program campaign unbook RADIO "Garage Martin" lun 7 --list PUB15
radio-server program campaign report RADIO "Garage Martin" --from 2026-10-05 --to 2026-10-18
radio-server program campaign import RADIO campagnes.csv   # Nom;Annonceur;spot;début;fin;priorité;liste;jours;heures[;count]
```

Decision: [ADR-0026](../../adr/0026-campagnes-publicitaires.md).
