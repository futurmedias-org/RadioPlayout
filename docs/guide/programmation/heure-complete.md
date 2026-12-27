# Air time and the full hour

**English** · [Français](heure-complete.fr.md)

An hour of air is **60:00, ad breaks included**, at −5 s / +10 s. To get there, the generator, backtiming, the studio app and the engine count
time the same way: the **effective air time** (`AirTime`) of each line.

## Effective air time

A line lasts **from its start to the start of the next one**:

- the start of the next one is the line's **segue**, otherwise its end, otherwise the end of the file; never a "default mix point 3 s before the
  end";
- a next line with a fixed time starts at its time (anchor included); a next line with a soft time never before its own;
- a "Commande" line counts 0; a voice-over "during" an item adds nothing.

So a track that segues 12 s before its end counts 12 s less; a track with no segue counts to the end. It is the same measure in the mix editor,
the HORLOGES tab, the Fin (end) column of the playlist and the engine.

## The target: 60:00 at −5 s / +10 s

- The generator aims **for slightly long**: a slight overrun is cut with a fade by the top of the hour; a gap calls for a filler.
- Far from the end, normal draw; near the end, each track is chosen to finish in the window, **rotation rules respected first**: an item that
  finishes 0 to 10 s after the target, otherwise just before; then a track that leaves a finishable remainder; then a shorter item from another
  source; as a last resort, by relaxing (always written).
- The same measure applies to all targets: "until", next marker, end of the hour, reserving the place of the fixed slots that follow.
- Measured over 4 clocks × 3 draws × 96 hours: **all hours in the window** (average +4 s), no rule relaxed.

## Ad breaks included

- A main hour with two ad breaks of 1:35 and 1:20 is **≈ 57:05 of main + 2:55 of ad breaks = 60:00**.
- Ad breaks included by an "Écran (liste séparée)" slot: their lines are lines of the hour.
- Ad breaks inserted by their event: the main list **reserves their place** (the ad break's scheduled length, otherwise its target), where the
  action will put them. A list that no event inserts is not reserved ("Écran non inséré").
- An ad break that is empty or absent at insertion leaves a gap, filled by the filler and written in the studio app.

## What the studio app shows

- **Fin** column on each line (start + air time). A track that starts at 01:52 and lasts 7:54 shows "fin 01:59:54": the hour does not stop at
  52.
- **Fin de l'heure** line under the last line: "Fin de l'heure 01:59:54 · top 02:00:00", then "trou de 0:45 comblé par le bouche-trou" or
  "déborde de 0:12, coupé en fondu"; in amber outside the window.
- Summary of the hour in the LOG: "n éléments · total 57:05 · écrans réservés 2:55 · heure 60:00".
- `program log RADIO <date> <hour>` writes "… | +0:04 (ecrans compris : 02:55 reserves) | planifiee".

## Hours already generated

Hours in the database **do not change by themselves** (never a schedule changed behind the operator's back): to benefit, regenerate the future
hours that are not loaded with `--keep-manual`. See [Generating and regenerating](generation.md).

## Verified by an air replay

`AirTimeSimulationTests` replays generated hours with the real engine, the real players and the real bus, on a manual clock and with no sound
card (an hour in about a second): real end = plan within 1 s, each line within 1 s of its time, and over **six hours in a row** no gap of more
than 10 s before a top of the hour and no late top (+20 ms, one step).

Decisions: [ADR-0011](../../adr/0011-programmation-musicale.md) (addenda of 29 and 30 September), [ADR-0021](../../adr/0021-editeur-de-mix.md).
