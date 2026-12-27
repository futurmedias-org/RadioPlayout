# The cue editor

**English** · [Français](editeur-cue.fr.md)

The cue editor sets the markers of a track as in mAirList: you listen (Space), place the cursor, press the marker's letter. What you hear in the editor is exactly what the air will play. It
opens with Ctrl+E (playlist, library, item details).

## From the Antenne screen: the row's markers

Opened from the playlist (Ctrl+E, or right-click › **Repères de cette ligne (éditeur de cue)…** — "Markers of this row (cue editor)…"), the editor shows the markers **of that playlist
row**: what the air will play for that particular slot. A banner reminds you: "Repères de la ligne de 14:32 dans la playlist : enregistrer change ce que l'antenne jouera pour cette
ligne." ("Markers of the 14:32 row in the playlist: saving changes what the air will play for this row.")

- **Enregistrer** ("Save") changes that row only; the item details in the library do not change.
- **Enregistrer aussi dans la médiathèque** ("Also save in the library", checkbox in the banner, unchecked at every opening): when checked, the item details change too, and with them all
  the future airings of the item. The checkbox only exists for a row that comes from the library.
- If the air refuses (row already gone, missing permission), the reason is written in the editor, nothing is written to the library and the modified markers stay on screen.
- Opened from the library or from the item details, the editor always edits the item's details, as before.

To set the segue between two rows while seeing both waveforms, prefer the [mix editor](editeur-mix.md) (Ctrl+Shift+X).

## The window, from top to bottom

1. **Title** "Artist — Title", effective duration, "● non enregistré" ("not saved") if there are changes.
2. **Waveform** at full width (at least 45% of the height): 2 px playhead with a time bubble, marker flags, tinted intro / outro / hook / loop zones, greyed-out before the start and after
   the end. Click = position the playhead (during playback, the headphone preview jumps there); drag a flag = move the marker (it can be grabbed within 12 px on either side of its line:
   the band that lights up on hover shows the grip; between two close flags, the nearest one is taken); wheel = scroll; Ctrl+wheel = zoom.
3. **Transport**, centred: ⏹ **Retour** ("Back", to where the last playback started) · ▶/⏸ with the position "0:12.30" and the time remaining "−2:41" (Space) · ▶ **Intro** (Shift+N) ·
   ▶ **Enchaînement** ("Segue", Shift+S: from 3 s before to the end, as on the air) · ▶ *chosen marker* (P: a few seconds before) · ▶ **Depuis le marqueur** ("From the marker", Shift+P:
   exactly from the chosen marker, with no lead-in). On the right, the **headphone preview VU meter**.
4. **Five buttons**: **Début · Intro · Outro · Enchaînement · Fin** ("Start · Intro · Outro · Segue · End"). Click = place at the cursor; right-click = Poser ("Set") / Aller ("Go to") /
   Écouter ("Listen") / Automatique ("Automatic") or Effacer ("Clear"). "manuel" when the value is overridden, ⚠ with the message if it is inconsistent. Intro, Outro and Enchaînement
   also have a trash can, **Supprimer** ("Delete"): the marker disappears for this track ("supprimé"), even when the analysis found one; **Auto** brings it back. With no segue, the track
   runs to its end and the next one starts afterwards, with no fade-out; with no outro or intro, there is no speech countdown. From the library, the item details change: this applies to
   the next generations, and hours already scheduled do not change. From the Antenne screen (Ctrl+E on a row), the row changes, immediately; a row that lacks a marker shows "non posé"
   ("not set", rather than "supprimé") and keeps it as long as you do not touch it. This needs an up-to-date server (contract 1.37): with an older server, the trash can is greyed out and
   its tooltip says why, and Del goes back to automatic and says so.
5. **Options**: fade-out (Aucun · 1 · 2 · 3 · 5 s, i.e. None · 1 · 2 · 3 · 5 s), gain (−1 · −0.1 · value · +0.1 · +1 · Auto), zoom (− + Ajuster, i.e. Fit), ↶ Annuler (Undo), **Avancé ▸**
   ("Advanced ▸").
6. **Avancé** (collapsed, remembered per studio app): the table of the twelve markers with an editable `m:ss.cc` field (thousandths accepted; empty = back to automatic), hook and loop
   with listening, loudness, ReplayGain, durations, "Vue normalisée" ("Normalised view").
7. **Footer**: status or error · Fermer ("Close") · **Enregistrer et fermer** ("Save and close", Enter, the only green one).

**Space = play / pause whatever the focus.** Pause leaves the cursor in place. While the file is downloading, the transport is greyed out and says so ("Téléchargement du fichier…");
with no file or no headphone preview output: "Pré-écoute indisponible : reason" ("Headphone preview unavailable: reason"). Closing the window always cuts the sound.

## The "cursor then key" keys

| Key | Effect |
|---|---|
| ← / → | Cursor ±100 ms (Shift: ±1 s; Ctrl: ±10 ms) |
| Home / End | Cursor to the start / the end (Ctrl: start / end of the file) |
| ↑ / ↓, 1 to 5 | Choose the marker (1 Start, 2 Intro, 3 Outro, 4 Segue, 5 End) |
| **I** · **N** · **R** · **S** · **O** | Set at the cursor: start · end of intro (then intro 2, intro 3) · outro · segue · end |
| **H** · **J** | Set the start / the end of the hook |
| **L** · **A** · **F** | Set the loop (start then end) · the anchor · the end of the fade-out |
| Del, Backspace | **Delete** the chosen marker: end of intro, outro or segue disappear even if the analysis proposes one ("supprimé"); the other markers go back to automatic (or are cleared) |
| Shift+Del, Shift+Backspace | **Go back to automatic**: the chosen marker takes the analysis value again (or is cleared if there is none), even if it had been deleted |
| P | Listen around the chosen marker (3 s before; 5 s before for the end) |
| Shift+P | Listen exactly from the chosen marker, with no lead-in |
| Shift+N · Shift+S · Shift+O | Listen to the intro · the segue · the end (last 5 seconds) |
| + / − / 0 / Z | Zoom in · out · whole file · on the chosen marker (20 s) |
| Ctrl+Z | Undo (200 levels, one drag = one step) |
| Ctrl+S · **Enter** | Save · save and close |
| Esc | Close (confirmation if markers are not saved) |
| F1 | Help |

## Rules

- **Consistency**: start ≤ end of intro ≤ segue ≤ end; hook and loop in pairs between start and end; anchor within the item. The error is written as a sentence ("La fin doit être après le
  début." — "The end must be after the start.") and blocks saving. The server rechecks the same rules.
- **Automatic and manual**: the server's analysis proposes start, end, segue, outro and hook; a value set by hand takes precedence. Intro 2 / 3, loop and anchor are always set by hand.
- **Waveform on demand**: an item that was never analysed (mAirList import before the scan) is analysed by the server on first opening, in a few seconds, and the result is kept in the
  database.
- **Headphone preview** on the PFL bus only: nothing you listen to can go out on the air.

## The advanced markers

| Marker | Role on the air |
|---|---|
| Intro 2, Intro 3 | The deck's INTRO countdown aims at the next intro point and goes out after the last one. |
| Extrait (Hook) | Used by the [upcoming hooks](../programmation/evenements-actions.md); detected at scan time (the 10 most energetic seconds outside intro and outro). |
| Boucle (Loop) | For a bed: the decoder returns to the loop start on reaching its end; the item no longer ends on its own. |
| Ancre (Anchor) | For a fixed time: the item starts early so that the anchor lands exactly on the time. |

Decisions: [ADR-0009](../../adr/0009-editeur-de-cue-formes-d-onde-en-base.md), [ADR-0019](../../adr/0019-marqueurs-etendus.md),
[ADR-0034](../../adr/0034-passe-ux-cue-mediatheque.md), [ADR-0036](../../adr/0036-editeur-de-cue-operateur-d-abord.md).
