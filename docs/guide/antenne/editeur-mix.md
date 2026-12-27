# The mix editor

**English** · [Français](editeur-mix.fr.md)

The mix editor sets the transition between two consecutive playlist rows, showing both waveforms and playing the segue exactly as the air will play it. The setting applies to this
airing; it even applies live to the row that is on air. It opens with **Mix** (action row, right-click) or **Ctrl+Shift+X**.

## The window

- **Two waveforms** aligned on the start of the next track: the previous one at the top, the next one at the bottom, a ruler in seconds around the start, the overlap zone tinted, the fade
  ramps drawn.
- **Five handles**, draggable (12 px grip on either side of the line, lit on hover) or by keyboard: **1 · Enchaînement** ("Segue"), **2 · Fin du précédent** ("End of previous"),
  **3 · Fondu de sortie** ("Fade-out"), **4 · Début du suivant** ("Start of next"), **5 · Fondu d'entrée** ("Fade-in"). Summary: "Chevauchement 2,8 s" ("Overlap 2.8 s") or
  "Enchaînement sec" ("Hard segue"). Values to the hundredth ("3:02.00").
- **Headphone preview VU meter** to the left of the handles: the two tracks added together, which shows clipping during the overlap.

## Listening and applying

| Action | Key | Effect |
|---|---|---|
| **Écouter la transition** ("Listen to the transition") | Space, P | 10 s before the start of the next track, the two files played in sequence in the headphones, the next one armed on the segue to the sample. The preview stops by itself 15 s after the next track starts. |
| **▶ Depuis l'enchaînement** ("From the segue") | Shift+P | Starts from the mix point itself: the previous track resumes at the segue with its fade-out, the next one starts at once. Same automatic stop. |
| **Enchaînement ici** ("Segue here") | S | Sets the segue at the playhead: the next track starts there. |
| Choose a handle | 1 to 5 | |
| Nudge the handle | ← / → | ±100 ms (Shift: ±1 s; Ctrl: ±10 ms) |
| **Appliquer à cette transition** ("Apply to this transition") | Ctrl+S | The only green one. Markers of both rows updated. |
| Apply and close | Enter | |
| Revert to the original | Ctrl+Z | The row's values before editing. |
| Zoom | + / − / 0 | 0 reframes on the transition (30 s on each side). |
| Close | Esc | Confirmation if the transition is not applied; the sound always stops. |

- **Preloaded row**: reloaded with the new markers. **Row on air**: segue and fade-out moved **live** in the player, with no cut.
- **Enregistrer dans les deux titres…** ("Save in both tracks…", confirmed) also writes the manual markers of the two media items: they will apply to the hours generated afterwards.
  "Valeurs des titres" ("Track values") reloads the values of the media items.
- The "start of the next track" set here is the common measure of the generator, the back-timing and the engine: moving the segue immediately changes the airtime of the row in the
  playlist (projected hours, offset from the fixed point).

Decision: [ADR-0021](../../adr/0021-editeur-de-mix.md).
