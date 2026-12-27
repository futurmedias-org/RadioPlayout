# ADR-0021 — Mix editor: the transition is adjusted on the line, live if needed

**English** · [Français](0021-editeur-de-mix.fr.md)

**Date**: 2026-09-21 · **Status**: Accepted

## Decision
- The transition between two consecutive lines is a separate object (`MixTransition`, immutable, in Radio.Automation): segue, cue-out and fade-out of the previous one, cue-in and fade-in of the next one. It is computed from the markers of the two lines and reapplied to them (`ApplyToPrevious` / `ApplyToNext`) without touching the other markers; intro and outro are brought back within bounds.
- **Settings go on the playlist line, not on the track** (`PlaylistEntry.Cues` becomes editable, `Playlist.UpdateCues`). "Appliquer aux titres" ("Apply to tracks") additionally writes the manual markers of the two media. Same model as voice tracking.
- **Live**: `AutomationEngine.UpdateCues` reloads the player of a preloaded line that has not started; for the line on air, only the segue and the fade-out move, by atomic write into the player (`Player.SetSegue`, `SetFadeOut`, read by the audio thread at every block). No cut, no reload during playback.
- `SetCues` air command (allowed in remote control mode even when a studio holds the air, like the other playlist edits); `IAirController.SetCuesAsync` on the client side, local engine in the studio.
- **Listening**: `MixAuditioner` loads the two files on two players of the PFL bus, the next one armed on the segue of the previous one (`ArmNext`) with its fade-in pre-set (`Player.SetStartFadeIn`): the start is sample-accurate, exactly the automation path, with no timer and no drift.
- Client: `MixEditorViewModel` (no interface) and `MixEditorControl` (two waveforms aligned on the start of the next one, draggable handles, ruler in seconds around the start, playheads). Opened with MIX / Ctrl+X on a waiting line or the one on air.

## Rejected
- Adjusting the transition in the cue editor (track by track): you neither hear nor see the real segue, and a track setting applies to all airings.
- Reusing the mix editor in the voice tracking window: the VT is a three-track transition already planned by `VoiceTrackPlanner` with its own timeline; merging the two would have weighed down both windows for little gain.
- Starting the next track by timer in the headphone preview: jitter of several ms, not true to the air.

## Addendum of 2026-09-29 — the start of the next one is the common measure (ADR-0011 addendum of the same day)
- The "start of the next one" that the mix editor shows and adjusts is `AirTime.NextStartMs` (segue, otherwise cue-out, bounded to the cue-in and to the
  cue-out): the point that the engine sets in the player, that the generator counts in the hour and that the client projects. Moving the
  segue in the editor therefore immediately changes the on-air time of the line in the playlist (projected hours, offset to the fixed
  point, filler); the log in the database is not modified ("Appliquer aux titres" applies to the hours generated afterwards).
- If the next one is not ready at the segue (players busy), it starts as soon as it is, without waiting for the end of the previous one; the transition
  heard then starts a little later than set, never earlier.

## Addendum of 2026-10-01 — 2026-10 redesign, batch D (details in ADR-0022, batch D addendum)
- Handles and texts in the glossary ("1 · Enchaînement", "2 · Fin du précédent", "3 · Fondu de sortie", "4 · Début du suivant",
  "5 · Fondu d'entrée"; "Chevauchement 2,8 s" / "Enchaînement sec"); values in `TimeText.Precise` like the cue.
- **A single green**: "Appliquer à cette transition" ("Apply to this transition", Ctrl+S); **Enter applies and closes**; "Écouter la transition" ("Listen to the transition") becomes neutral;
  "Enregistrer dans les deux titres…" ("Save in both tracks…") confirmed (non-destructive); closing without applying is confirmed (destructive, "Continuer l'édition", "Continue editing").
- Keys: arrows ← 100 ms, Shift 1 s, **Ctrl 10 ms** (like the cue and the voice track), **S** sets the segue at the playhead, F1.
- The next track is drawn in neutral (`Brush.Text.Secondary`, `Brush.Border.Strong`): green keeps a single meaning in the window.

## Addendum of 2026-12-01 — listen from the mix point — client side

- "Écouter la transition" (Space, P) starts 10 s before the segue, which remains the default listening. **Shift+P** and the
  **▶ Depuis l'enchaînement** ("From the segue") button start from the mix point itself: the previous one resumes at the segue with its fade-out, the next one
  (armed on that point) starts immediately with its fade-in; automatic stop 15 s after its start, like the other listening. A listening
  in progress restarts from that point. Nothing changes in the auditioner or in the engine (`MixTransition.PreviewStartMs(0)`). Tests:
  `ListenFromPointTests`.
