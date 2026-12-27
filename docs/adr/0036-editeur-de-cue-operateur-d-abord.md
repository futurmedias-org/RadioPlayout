# ADR-0036 — "Operator first" cue editor: one column, one transport, five buttons, the rest under "Avancé"

**English** · [Français](0036-editeur-de-cue-operateur-d-abord.fr.md)

> [!NOTE]
> Decision written for the first studio app, since replaced by the Avalonia client (`src/Client/Radio.Client.Desktop`). The ergonomic choices still hold;
> the files, controls and classes named here may have been renamed or removed.

**Date**: 2026-09-23 · **Status**: Accepted · **Origin**: feedback from the operator, in remote control mode on the test server ("Space = play/pause; I can't
see the bar moving to know where we are; the cue needs a big UX rework because it's very badly laid out and has too much
information"). Complements ADR-0034 (nothing of which is removed: everything is rearranged).

## Context
The ADR-0034 pass added the mAirList gestures (cursor then key, editable times, undo, listening per marker) but the window stacked everything
at the same level: a header with five badges (LUFS, ReplayGain, durations), a 700 px right pane with twelve rows of six buttons, a RACCOURCIS
panel, a zone legend, two transport rows, a long status line. The playhead (1.5 px, time in the ruler) got lost among the labels. An operator
coming from mAirList looks for three things: hear, see where they are, set.

## Decision
- **One column, seven bands**: title ("Artist — Title", effective duration, ● if unsaved) · full-width waveform taking all the height (≥ 45% of the
  window, verified by the smoke test) · centred transport · five marker buttons · one options row · "Avancé" folded · footer. No side pane, no
  legend (a tooltip on the waveform is enough).
- **Playhead**: 2 px line in `Brush.Text.Primary` (≥ 7:1 on the surfaces in each skin), triangle, time bubble under the triangle; it follows
  `ICueStore.PositionMs` at each tick and the waveform scrolls at 90% (unchanged). Marker flags at 1 px at rest, zone tints and grid softened so
  that the playhead and the waveform take precedence.
- **Transport**: ⏹ DÉPART (stop, back to where the last playback started) · ▶/⏸ with the position in large mono "00:12.3" and the remainder
  "−02:41" up to the cue-out (Space) · ▶ INTRO (Ctrl+I) · ▶ FIN (Ctrl+O: 3 s before the segue up to the cue-out, like the changeover on the
  air; Ctrl+E keeps the last 5 seconds). Zoom − / + / Ajuster on the right of the same row.
- **Space = play / pause whatever the focus**: the window decides in `PreviewKeyDown` (pure rule `CueKeyRouting`, tested without a UI); a focused
  button never swallows it, only the time fields of the Avancé pane keep their keys while typing. Pause leaves the cursor in place, Space
  resumes there; a click on the waveform during playback makes the headphone preview jump there.
- **Written transport state** (`CueTransportState`: Downloading / Ready / Playing / Unavailable): while `LocalizingCueStore` brings back a
  FLAC, the transport is greyed out and says "Téléchargement du fichier…"; file absent or no PFL bus: "Pré-écoute indisponible :
  reason". Nothing is written when all is well.
- **Five buttons IN · INTRO · OUTRO · SEGUE · OUT** (72 px, colour badge + label + letter, time in mono, "manuel" if overridden,
  frame when selected, ⚠ with the message in a tooltip if inconsistent): click = set at cursor, right-click = Poser au curseur / Aller au
  marqueur / Écouter / Automatique or Effacer, ◀ ▶ ±100 ms appear on hover. The letters I O R S N… and 1–5 remain.
- **One options row**: FONDU DE SORTIE in segments 0 · 1 · 2 · 3 · 5 s (value written beside it, useful after F), GAIN −1 · −0.1 · value ·
  +0.1 · +1 · AUTO, "Avancé ▸", "?" (shortcuts bubble, Esc closes it).
- **"Avancé"** (folded by default, remembered per studio app in `%LocalAppData%\RadioPlayout\cue-editor.json`): the complete table of the twelve
  markers with mm:ss.mmm fields, origin, ◉ → ◀ ▶ listen AUTO / EFFACER and inline error; hook (listening, fade), loop, FICHIER /
  ANTENNE / SONIE / ReplayGain, Zoom on marker, Tout annuler.
- **Footer**: Annuler (Ctrl+Z, active only if there is something to undo), Fermer (Esc), Enregistrer (Ctrl+S), Enregistrer et fermer
  (Enter, primary). Status and errors only when there is something to say.

## Rejected
- Automatic return to the start at the end of a hook (mAirList): the head stays where listening stopped, ⏹ goes back to the start; consistent with
  pause and without surprise when a marker is set right after listening.
- Hiding the HOOK / BOUCLE / ANCRE flags outside "Avancé": they are drawn only if they exist, and a hook that has been set must stay visible.
- A common `WindowHeader`: the title row of this editor has no actions or subtitle; a `TextBlock` is enough.

## Consequences
- `CueEditorViewModel`: `TransportState`, `IsTransportEnabled`, `TransportText`, `UnavailableReason`, `HeaderText`, `TransportPositionText`,
  `RemainingText`, `FadeOutShortText`, `MainMarkers`, `ShowAdvanced`, `ReturnToStartCommand`; `MarkerRowViewModel.ShortLabel` / `ResetMenuLabel`.
  `CueEditorSettings` (studio app), `Converters/CueConverters.cs` (`IntEqualsConverter`, `BoolToHiddenConverter`), `CueKeyRouting` / `CueKeyRoute`.
- Change of meaning: Ctrl+O listens 3 s before the segue (5 s before). Client tests: 245 → 283; the whole window is rendered off-screen
  in each skin of the catalogue (discovered on disk), Avancé pane folded and unfolded.

## Addendum of 2026-09-23 — waveform rendering (feedback: "the waveform needs polishing in general")
- **A single engine** for the cue editor, the decks and the mix editor: `WaveformSampler` (pure mathematics, tested without a UI) and
  `WaveformGeometry` (figures). The database does not change: one peak per 20 ms column, one byte, no RMS (ADR-0009).
- **Sampling per physical pixel** (DPI taken into account): zoomed out, each pixel takes the **max** of the columns it covers (no peak
  lost); zoomed in beyond the resolution of the data, a **Catmull-Rom curve** passes through the column centres, evaluated per pixel
  and bounded to [0, 1] — never steps. The envelope is **a closed symmetric figure** (top then bottom), frozen, anti-aliased.
- **Two drawing layers**: a light peak envelope (`Brush.Wave.Envelope`, translucent) and a dense **body** (`Brush.Wave.Body`) =
  sliding average of the envelope over 5 columns at 0.65, never above the envelope: it suggests the RMS weight of the signal without storing it.
  Discreet vertical gradient on the body (same colour, alpha 0.8 → 1 → 0.8: reading of the signal, not decoration; the only exception to the
  ban on gradients). 1 px axis (`Brush.Wave.Center`), grid, ruler and flags pixel-aligned by `GuidelineSet`
  (`UseLayoutRounding`, `SnapsToDevicePixels`); the waveform itself stays anti-aliased.
- **Normalised view** by default: the file's peak takes the whole height (a soft track stays readable), computed over the whole file
  so identical at all zooms; "Vue normalisée" is unchecked in "Avancé" (1:1 scale), remembered per studio app
  (`CueEditorSettings.WaveNormalized`); the waveform tooltip says the scale in force.
- **Zones**: outside cue-in / cue-out clearly dimmed (`Brush.Wave.Dim`, light veil in the light Desktop skin), intro / outro / hook / loop /
  segue in tints more discreet than before. **Decks**: the played part is redrawn in a dimmed tint (`Brush.Wave.Played`, ≥ 3:1 on
  the background) and the remaining part stays vivid — progress within the waveform like the mAirList players; segue and end at 2 px; no ruler.
- **Adaptive ruler**: step chosen among 0.1 s · 0.5 s · 1 s · 5 s · 10 s · 30 s · 1 min · 2 min · 5 min · 10 min · 30 min · 1 h, the finest
  that leaves the width of a label + 18 px between two labels (never any overlap, tested for 300 → 3,840 px and 1 s → 1 h);
  `mm:ss` labels, tenths when the step is < 1 s. Flags and labels keep their two rows, above the waveform; the playhead
  always on top.
- **Performance**: two child `DrawingVisual`s. The static layer (grid, waveform, zones, ramp, ruler, overview) is rendered only on
  change of data, window, size, marker, normalisation or skin (`SetResourceReference` probe on `Brush.Wave.Body`); the dynamic layer
  (played part, flags, playhead, hover, focus) is the only one touched by a 25 Hz tick. Geometry cache by (peaks, window,
  pixels, height, normalisation, DPI), cached formatted texts. Tested: 25 ticks = 0 static renders.
- **Mix editor**: same figures on the two lanes (previous `Brush.Wave.Body`, next `Brush.Wave.Body.Next`), and in the overlap zone the other
  track appears in transparency on each lane; hard-coded white of the ramps replaced by the skin's primary text.
- **Skin**: seven additive keys in `Colors.xaml` and each skin (`Brush.Wave.Body`, `.Envelope`, `.Body.Next`, `.Envelope.Next`, `.Played`,
  `.Center`, `.Dim`), no existing key modified; body and played contrast ≥ 3:1 on `Surface.1`, playhead ≥ 7:1, verified by
  `DesignSystemTests` in the three skins.
- Tests: `WaveformSamplerTests` (max, smooth curve, body, normalisation, ruler step, played / remaining), `WaveformRenderingSmokeTests`
  (cue editor at 3 sizes × 4 zooms, compact deck, mix editor, in each skin found on disk, non-empty geometry, static layer
  intact on tick, redrawn on skin change).

## Addendum of 2026-10-01 — 2026-10 rework, batch D (audit § 13; details in ADR-0022, batch D addendum)
- **One format**: `CueTime.Format` delegates to `TimeText.Precise(ms, 2)` ("2:35.12" instead of "02:35.120"); typing keeps the
  milliseconds; the rest follows the deck ("−2:22"); the waveform ruler switches to `m:ss`. The hundredth is enough for the ear, the millisecond stays in
  the database: a field rewritten to the hundredth does not move the marker.
- **The glossary on screen**: Début, Intro, Outro, Enchaînement, Fin, Extrait, Boucle, Ancre (buttons, "Avancé" rows, flags); the
  `CueRules` messages are translated at display time (`CueEditorViewModel.Say`), the core shared with the server is not touched.
- **Common-sense keys**: arrows 100 ms / Shift 1 s / Ctrl 10 ms (the mix steps), listening Shift+N / Shift+S / Shift+O,
  F1 opens help (the "?" bubble disappears); Ctrl+I, Ctrl+O, Ctrl+E are no longer taken.
- **Common footer**: status or amber error · Fermer · "Enregistrer et fermer" (Enter), the only green one; "↶ Annuler" joins the options row;
  fade-out "Aucun" instead of "0" + "coupe".

## Addendum of 2026-12-01 — deleting a marker (contract 1.37)

**User feedback**: "be able to delete a point like the outro". Until now Del gave the intro end, the outro and the
segue back their automatic value, and cleared them only if the analysis had found none: an analysed track could not be
"without an outro".

**Decision** (contract and effectiveness rule: ADR-0009 addendum of 2026-12-01):
- **Two separate gestures** for the intro end, the outro and the segue: **"Revenir à l'automatique"** ("Auto" button, Shift+Del or
  Shift+Backspace: the analysis value, or nothing) and **"Supprimer"** (trash can on the three main buttons and in the "Avancé" table,
  Del or Backspace: the marker is absent, even if the analysis proposes one; origin "supprimé"). The start and the end
  never have "Supprimer"; for them and for the extended markers, Del keeps its previous effect (return to automatic or clearing).
  Setting the marker (key, drag, typing) cancels the deletion; so does Ctrl+Z.
- **Del becomes "Supprimer"**: it is the gesture the operator was trying. Returning to automatic moves to Shift+Del (and stays on the
  "Auto" button). The change is visible ("supprimé", marker absent from the waveform) and is written only on save.
- **Server too old** (`ServerContractMinor` < `CueNoneRules.FirstContractMinor`, 37): it would ignore the flag and put the
  automatic value back. The trash can is greyed out, its tooltip says why (`CueNoneRules.TooOld`); Del does the old return to automatic
  and the status says so. The studio app then does not send the flags (`null`). Store: `ICueStore.NoneUnavailableReason`.
- **Editor opened from the Antenne screen** (cue points of a row, `PlaylistLineCueStore`): the row receives the effective values (absent
  segue included); "Supprimer" follows the library for a row that comes from it, so as never to write into the item details a "none" that an old
  server would ignore.

### Addendum of 2026-12-01 (independent review)

- **"None" is sent only if the operator asked for it.** For the intro end, the outro and the segue, the studio app sends: true for a deleted marker,
  false for a marker returned to automatic during the session, **null for an untouched marker** (unchanged, on the server side as on the row
  side). Before the fix, a row generated before the analysis (with no outro or segue) was shown as "supprimé" and, with "Enregistrer aussi dans la
  médiathèque" checked, wrote "none" into the item details: all following hours played the track with no crossfade.
- **Playlist row** (`PlaylistLineCueStore`): "none" comes only from the item details. A row missing a marker is shown "non posé"
  ("Auto" puts it back); an untouched marker keeps the row's value on save, instead of receiving that of the analysis (including facing
  a server older than 1.37, where the screen never promises "supprimé").
- **Nothing to delete**: Del on an absent marker modifies nothing and says so.
- **Scope written honestly**: from the library, the item details apply to the next generations, the hours already scheduled keep their
  cue points; from the Antenne screen, the row changes immediately. Without a segue, the fade-out does not play, and the editor says so.
- **On-air deck**: it displays the cue points the row plays (`PlaylistItemViewModel.Cues`, those of the engine) instead of those of the item details, and
  rereads them when its cue points change: touch-up from the editor, other studio app, voice-over (`LiveStationBinder` → `MainViewModel.OnLineCuesChanged`).
  The server's rows do not carry the extended markers: intro 2 and 3 (if the row has an intro end), hook, loop and anchor come
  from the item details (`MainViewModel.DeckCues`), so that the "INTRO 2 / INTRO 3" countdown stays. Without row cue points (demo), those of the item details.
- Accessibility: each trash can carries its name ("Supprimer l'enchaînement"…).

## Addendum of 2026-12-01 — entering a marker with the mouse
- Operating feedback: adjusting the mix point with the mouse required aiming at the line to within 8 px. The **grab** area of a flag (cue
  editor, `WaveformEditor`) and of a handle (mix editor, `MixTimeline`, 10 px until now) goes to **12 px on each side**, a 24 px target,
  the minimum of WCAG 2.5.8 (`WaveRender.GrabHalfWidth`, a single value for both editors).
- **The grab is visible**: on hover and during the drag, a 24 px band in the marker's colour shows where it is grabbed (the cursor
  becomes ↔, as before); the tab at the foot of the flag widens (14 × 16 px) and carries two grip ridges.
- **Neighbouring markers**: the one nearest to the pointer is taken; on a tie (merged markers, pointer halfway), the marker already
  chosen stays under the hand instead of the last drawn. Trade-off: a click within 12 px of a flag chooses it instead of moving
  the cursor (click a little further away, or arrows). Tests: `MarkerGrabTests` (headless).

## Addendum of 2026-12-01 — listening exactly from the point
- Operating feedback: listening to a marker always starts a little before (P: 3 s before, 5 s before the end; Shift+S: 3 s before
  the segue), so you do not hear the point itself. **Shift+P** and the **▶ Depuis le marqueur** button listen exactly from the chosen
  marker (`PlayFromSelected`, which existed without a button or key); playback continues as from the cursor, Space stops it.
  P keeps the on-air hook with its lead. An unset marker says so ("Marqueur non posé") instead of starting from the beginning.
- Shift+P follows the rule "Shift + the letter listens"; it is added to the inventory (`ShortcutCatalog.Uses`), without contradicting the table
  of meanings (P or Shift+P are fixed nowhere else in the editor). Tests: `ListenFromPointTests`.
