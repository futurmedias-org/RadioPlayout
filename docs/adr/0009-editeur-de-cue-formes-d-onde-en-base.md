# ADR-0009 — Cue editor: compact waveforms in the database, markers validated on the server, PFL headphone preview

**English** · [Français](0009-editeur-de-cue-formes-d-onde-en-base.fr.md)

**Status**: accepted (2026-09-21)

**Decisions**:
- The waveform is computed **at scan time**, in the same pass as the loudness (`WaveformBuilder`): one peak per 20 ms, encoded on one byte in a
  square-root scale (soft passages stay visible). 15 KB for 5 minutes, stored in `MediaItems.WaveformPeaks`. No studio app needs the file to
  display the waveform; the rendering reduces on the fly (max per pixel) whatever the zoom.
- Manual markers are sent to the server as they are (`ManualCuesDto`, null = back to automatic) and validated by `CueRules` (order cue-in ≤ intro ≤
  segue ≤ cue-out, fade and gain bounds) **before** writing; the editor applies the same rules locally to warn rather than refuse. The same effective
  values (`EffectiveCues`) feed the automation: what you hear in the editor is what will air.
- The preview goes through a dedicated player on a separate **PFL bus** (`CueAuditioner`): nothing that is auditioned can reach the ON AIR bus. Three
  targeted previews: intro (cue-in → end of intro), segue (5 s before the segue → cue-out), end (last 5 seconds).
- The editor (`CueEditorViewModel`) only knows `ICueStore` and `ICueAudition`: testable without UI or audio, wired to the API at milestone 11 with no
  change. The window can be detached, its position is remembered per screen (`WindowPlacement`), and everything can be driven from the keyboard
  (digits = marker, arrows = fine adjustment, Enter = set at the playback point, Backspace = back to automatic).

**Alternatives rejected**: a waveform computed on opening (needs the file on the studio app and several seconds of decoding at every edit); peaks stored
in a `.peaks` file next to the audio (writing on the share, inconsistent in multi-station); previewing on an attenuated ON AIR bus (forbidden: a wrong
gesture goes on the air).

## Addendum of 2026-09-22 (pilot station)
- **Waveform on demand**: after the mAirList import (ADR-0032), 8,800 items were waiting for the scan (several hours) and the cue editor displayed
  "forme d'onde non disponible" ("waveform not available"). `MediaCueService` receives the audio analyser: an item with no waveform whose file is
  present is analysed on first opening (loudness, automatic markers, waveform, through `MediaScanner.ApplyAnalysis`), the result is kept in the
  database, at most two analyses run at once, and a failure is logged and left to the scan. The imported manual markers stay prioritised (effectiveness
  rule unchanged).

## Addendum of 2026-12-01: deleting a marker, the "none" value (contract 1.37)

**Finding.** The effectiveness rule merges `manual ?? automatic`: an empty manual value means "automatic". In the editor, Del therefore puts the outro,
the intro and the segue back on the analysis value and only really clears them if the analysis found none. There was no way to say "this track has no
outro".

**Decision.**
- **Which markers.** End of intro, start of outro and segue can be "none". Never the cue-in nor the cue-out (a track always has a start and an end);
  the extended markers (intro 2/3, hook, loop, anchor) have no automatic value apart from the detected hook and stay out of scope.
- **Encoding: three separate flags, no sentinel value.** `ManualCuesDto.NoIntro`, `NoOutro`, `NoSegue` (optional booleans) and, in the database,
  three non-null columns `MediaItems.NoIntro / NoOutro / NoSegue`, default 0 (migration `MediaItemNoMarkers`, SQLite counterpart through
  `AddSqliteColumnIfMissingAsync`). A sentinel (`-1` in `OutroStartMs`) would have been shorter, but an older studio app would have read it as is (a
  marker at −1, the editor in error) and, after a server rollback, so would the old engine: segue brought back to the cue-in, track cut dead. With
  separate flags, no existing field carries an invented value.
- **Effectiveness rule** (`CueRules.Effective`, `MediaItem.EffectiveCues`, generator catalogue, through `CueNoneRules.Resolve`): manual value,
  otherwise nothing if "none", otherwise automatic. A manual value wins: setting the marker clears "none".
- **Writing** (`PUT /api/media/{id}/cues`, `CueNoneRules.Merge`): `true` = none, `false` = automatic again, `null` (absent) = unchanged. A studio app
  older than 1.37 never sends the flags: when saving another marker, it does not undo a "none" that it cannot see. On read, a 1.37 server always
  returns `true` or `false`.
- **Shared engine, voice, analysis: no code change.** "None" translates into an effective marker `null`, that is the state already known for a track
  where the analysis found nothing: with no segue, `AirTime` makes the line last until the cue-out, the engine starts the next one at the end with no
  fade-out (`SegueMs is null ? 0 : FadeOutMs`), `MixTransition` starts from the cue-out; with no outro or intro, there is no talk countdown or intro
  for placing a voice (`VoiceTrackPlanner`). The analysis keeps computing and recording its values (`Auto*`): "Revenir à l'automatique" ("Back to
  automatic") finds them again, and a new analysis does not undo the operator's choice.
- **What is already generated** keeps its markers, as for any marker change: the log and playlist lines are copies made at generation; the rule
  applies to the hours generated afterwards (and to a line touched up in the editor opened from the Antenne screen).
- **Studio app** (studio app ADR, same number): two distinct gestures, "Revenir à l'automatique" and "Supprimer" ("Delete"); against a server older
  than 1.37 (`CueNoneRules.FirstContractMinor`), "Supprimer" is not offered and the studio app says why.

**Compatibility.** An older studio app facing a 1.37 server: it ignores the flags, reads the absent marker in the effective values ("not set"), can
set one by hand (which wins) but cannot go back to automatic; its lines touched up from the Antenne screen recompute the automatic value locally
(known limit, single line). An older server facing a 1.37 studio app: the studio app does not send "none". Server rollback after the migration: the
columns are ignored, the tracks concerned go back to automatic.
