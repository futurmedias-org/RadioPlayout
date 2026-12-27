# Understanding conflicts

**English** · [Français](conflits.fr.md)

Wherever a scheduling conflict is shown (LOG tab, Régénérer report, command line), it says three things: a label that names the problem, a
sentence in studio time, and a piece of advice. The technical figures stay in the tooltip.

> [!NOTE]
> Origin: feedback from the program director, "in scheduling, being able to understand the errors / alerts, because we understand nothing". A
> conflict used to say "RuleRelaxed #29 … piste à 60 min (fenêtre 180 min, pénalité 20)" or "Trou de 2:07 avant l'heure souple 21:46:40 UTC".

## The three parts

1. A short **label**, with its severity: **À CORRIGER** ("to fix": the air will have a problem), **À VÉRIFIER** ("to check": it will air, but
   not as well as requested), **INFO** (for the record). Never red: to fix in solid amber, to check in amber outline, info in neutral.
2. A **sentence** written by the server: what happened, in the **station's local time** (never UTC), durations in m:ss, titles and sources
   named ("la catégorie GOLD").
3. A **piece of advice** ("→ …"): what to do and in which tab.

The **technical detail** (windows, penalties, steps, offsets, tolerance, raw nature) is in the tooltip, for support.

## The catalogue

| Label | What it means | What to do |
|---|---|---|
| Aucune horloge | The weekly grid has no clock for this hour: nothing can be scheduled. | Assign a clock to this cell (GRILLE) or set a date exception. |
| Aucune séquence musicale | The slot plays a sequence block but the hour has no sequence. | Assign a sequence to the cell (GRILLE). |
| Catégorie vide | The slot draws from a category or folder with no active track. | Add tracks, or change the slot's source (HORLOGES). |
| Aucun titre possible | All the tracks of the source are excluded at this hour (mask, dates, length, missing file). | Widen the mask or the dates, or add tracks. |
| Rotation assouplie (À VÉRIFIER) | A separation was reduced to find a track: "same artist 34 min ago (minimum 1 h)". | Add tracks or reduce the separations (RÈGLES); otherwise acceptable. |
| Règles ignorées (À CORRIGER) | No track respected the rules: the chosen track comes back too soon. | The category is too small for this rotation: add tracks or relax the rules. |
| Écart accepté (INFO) | Rule slightly broken, within the penalty budget. | Nothing to do. |
| Heure trop longue | The hour goes over 60:00 by m:ss: the last track will be cut or will push back the next hour. | Remove a track or shorten a fill. |
| Heure trop courte / Écran incomplet | m:ss is missing to reach 60:00 (or the ad break's target length). | Add a track or a fill at the end of the clock (ad break: book more spots). |
| Débordement sur un repère | The track before the marker at HH:mm:ss overruns by m:ss: cut with a fade (soft: marker moved). | Reduce the fill before this marker, or move the marker. |
| Trou avant un repère | Nothing is planned for m:ss before the marker at HH:mm:ss. | Add a track or a fill before the marker, or remove its time. |
| Fichier manquant | The item is scheduled but its file cannot be found: the air will skip it. | Rescan the library or replace the item. |
| Élément indisponible / Hors masque | The fixed item is disabled, out of dates, out of mask or deleted; if added by hand: it will air anyway. | Choose another item, or enable it again. |
| Heure déjà à l'antenne / Heure conservée | Loaded into the playlist (not regenerated) / edited by hand and kept. | Edit it in the playlist / nothing to do. |
| Modifiée à la main (INFO) | Audit note: line replaced, added, moved, voice track. | Nothing to do. |
| Écran plein | The ad break's spot cap is reached: some bookings were not placed. | Raise the cap (HORLOGES) or move the booking (CAMPAGNES). |
| Écran non inséré (À VÉRIFIER) | An ad break list is scheduled but no event or slot inserts it into the hour. | Add an "Écran (liste séparée)" slot to the clock, or the ad break's event. |
| Écran non généré / Écran vide | The ad break copied by the clock has no generated hour, or it is empty. | Generate all the lists (Régénérer…). |

## The summaries

- Generation report: "24 heures générées, 933 éléments · 2 problèmes à corriger · 5 points à vérifier · 1,2 s" (24 hours generated, 933 items,
  2 problems to fix, 5 points to check), grouped by label ("Rotation assouplie ×14") with the to-fix ones first.
- Hour rail: "1 à corriger", "2 à vérifier", nothing when the hour is clean.
- An hour of the main list that **includes an ad break** (its lines under "Écran pub H15") also counts the to-fix and to-check conflicts of that
  ad break's hour, written "Écran « Écran pub H15 » : …" (a condition set in an ad break's clock, for example).
- One-line note: "séparation artiste réduite de moitié : même artiste il y a 34 min (minimum 1 h)" (artist separation halved); in the LOG, the
  column becomes "assoupli" ("relaxed") on the track, detail in the tooltip.
- The **?** button opens the conflict help for the nature shown.

Decision: [ADR-0011](../../adr/0011-programmation-musicale.md), addendum "readable conflicts".
