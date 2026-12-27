# ADR-0014 — Voice tracking: an ordinary item, a session on the studio side, a service on the server side

**English** · [Français](0014-voice-tracking.fr.md)

**Status**: accepted (2026-09-21)

**Decisions**:
- **A voice track is an ordinary playlist item** (`Kind = Voicetrack`, WAV file, markers set): cue-in / cue-out = trimming of the silences (margins
  150 / 250 ms), **segue = the instant the next one starts** (talk-over on the intro), and the previous item's markers are revised (segue moved
  forward to the instant the voice begins, 2 s fade if it cuts the end, intro brought back if the voice begins during the intro). The automation
  thus replays exactly what the presenter heard, with no special code in the engine. `VoiceTrackPlanner` is pure and tested on the edge cases (no
  prior listening, next not started, silences, titles with emoji).
- **The session runs on the studio side** (`VoiceTrackSession`, state machine Idle → Previewing → Recording → RecordingWithNext → Done) behind
  `IVoiceTrackAudio` (end of the previous and start of the next played on the monitoring bus, never the air) and `IVoiceRecorder` (microphone → 80 Hz
  low cut → gate → light 3:1 compressor → limiter → 24-bit WAV, allocation-free RT chain, disk writes on a dedicated thread through an SPSC ring).
  The Linux server has no microphone: it only receives.
- **Insertion into the in-memory playlist**: the previous item is only replaced by its copy with revised markers if it is still `Queued`; if it is
  already preloaded in a player (`Loaded`), its instance and markers are kept (the slot holds the reference) and the VT is inserted after its
  original segue, with a note. Defect found and fixed by the adversarial review.
- **Server side** (`VoiceTrackService`): the WAV becomes a `MediaItem` of the station (folder `voicetracks/<code>/<aaaa>/<mm>/`, name reserved
  atomically, author in `Comment`, no migration); insertion into a scheduled log hour with recomputation of the time (loaded hour refused); the
  previous track in the library is **not** modified by default (the VT modifies the instance in the log, not the track); purge of old, unreferenced
  VTs, limited to the VT folder (a folder scanned as `Voicetrack` is never purged). The client → server transport (multipart upload) arrives with the
  milestone 11 API; meanwhile, `LocalVoiceTrackStore` keeps the take locally and `vt register` registers it by hand.
- **Window**: one big counter (time left before the previous item's segue, then the take duration), buttons ≥ 72 px with a shortcut (P preview, R
  record, Space next, S stop, Ctrl+R retake, Ctrl+S validate, Esc cancel), VU meter doubled with dBFS text, gate and compression spelled out, a
  three-track timeline, plan warnings in amber. Opened with Ctrl+T from the playlist on the selected item and its pending next one.

**Alternatives rejected**: a special "VT object" in the automation (double mix logic); processing the voice in post-production (the presenter must
hear the rendering at the time of the take); writing the microphone directly from the capture callback (I/O on the audio thread); recording the VT
into the previous track in the library (a VT belongs to one airing).

**Carried out as a multi-agent orchestration**: four parallel workstreams on disjoint files from a common contract written first
(`VoiceTrackContracts.cs`), then one adversarial reviewer per workstream; the reviews fixed twelve defects (device leaks, reentrancy when closing a
window, too broad a purge, a race on file reservation, etc.) and added the matching tests.

## Addendum of 2026-09-23 — window redone ("nobody understands anything"), voice on one or two items, live waveform, listen back

**Origin**: feedback from the operator on the test server: "The UI/UX of the voice track page has to be completely redone, nobody understands anything",
then "all we need is a live waveform and being able to fit it between two items, or even one item". The September window lined up two blocks of
figures, seven buttons, a counter whose meaning changed and three abstract rectangles: nothing said what to press or what the numbers meant.

**Decisions**:
- **A guided flow on the space bar** (`VoiceTrackFlow`, pure rules): banner "1 DÉPART · 2 PARLER · 3 LANCER · 4 STOP · ÉCOUTER · VALIDER" ("1 START ·
  2 SPEAK · 3 START NEXT · 4 STOP · LISTEN · VALIDATE") (current step filled, completed ones ticked), a sentence saying what the next key will do, a
  single main button that changes with the step, then four result buttons (RÉÉCOUTER · REFAIRE · VALIDER · ANNULER, i.e. "Listen again · Redo ·
  Validate · Cancel"). Space = `Advance` (Idle → StartPreview → StartRecording → StartNext → Stop → listen back); the direct shortcuts remain. A
  single counter whose label says what it counts ("fin de A dans", "voix", "intro restante", "prise"), amber under 3 s, red with "vous parlez sur le
  chant" ("you are speaking over the singing").
- **Three-track timeline on a common axis** (`VoiceTrackTimelineControl` + `VoiceTrackTimelineModel`, tested without an interface): the end of A
  (common waveform engine, "segue" / "end" markers, drawn lower and dimmed where it ducks under the voice), the voice, the start of B (end of intro
  marked, ghost until it is started), a single playhead. After STOP the same picture is the result: the voice (relative to A) and the start of B
  (inside the voice) are dragged with the mouse or by ±0.1 s; `VoiceTrackPlanner.Revise` readjusts the plan without redoing the trimming,
  `NextStartRange` / `PreviousPositionRange` bound it, a refusal is explained in one sentence.
- **Real waveform of the voice, live**: `VoiceRecorder.TakePeak()` provides the real peak of the processed signal since the last tick (lock-free merge
  on the capture thread); `VoiceLevelHistory` stores it in 20 ms columns in the database format (byte, square-root scale), gate noted per column; the
  common waveform engine draws it like an analysed file. After STOP, `WavPeakReader` recomputes clean peaks from the WAV when it is readable and
  matches the take (the demo session keeps the live waveform).
- **One or two items**: `IVoiceTrackSession.Previous` / `Next` nullable, `VoiceTrackPlanner.Build(previous?, next?)` (title "VT : après A" / "VT :
  avant B", `PreviousCues` null with no previous: nothing is touched at insertion), `VoiceTrackSession` ignores StartPreview with no previous and
  StartNext with no next, `Playlist.InsertVoiceTrack` does not touch the anchor without PreviousCues, `InsertVoiceTrackBefore` to insert before B in
  memory. Client side: Ctrl+T opens "between A and B" or "after A" with no pending next; the playlist's context menu offers all three; "before B" is
  anchored on the line that precedes B (the server receives `PlaylistEntryIdBefore` = that line and `PreviousCues` null, which it already handles);
  with no anchor (B at the top) the local insertion is made before B, in remote control the VT is only recorded in the library (known limit, server
  API unchanged).
- **Listening back to the result** (`IVoiceTrackReplay`, `VoiceTrackAudio`): three players on the PFL bus chained by the segue like the automation (A
  from 3 s before its revised segue with its fade, the voice armed on this segue, B armed on the voice's segue); `VoiceTrackSession.Audio` exposes the
  bus so that the ViewModel finds these capabilities; the demo session simulates them.
- **Latent defect fixed**: at the segue, the `Player` starts the next one **and** begins the current item's fade over `FadeOutDuration`. The VT
  carried a 300 ms fade: on the air the voice would have been cut 300 ms after B started. `VoiceTrackFadeOutMs` is now 0 (the voice continues to its
  cue-out; the trimming keeps 250 ms of silence at the tail, no click); the planner and insertion tests pin it.
- **Microphone**: a mono `VoiceMeterControl` with three written zones (too low · good · too loud) rather than the decks' stereo VU meter (two bars,
  numbered scale); GATE and COMP chips (the latter only when it acts); no more dBFS in the view.
- **Vocabulary**: segue, start, end of intro, take; the planner's warnings rewritten as sentences saying what to do.

**Rejected**: automatic stop of the take at the end of A in the "after A" case (would cut the presenter in the middle of a sentence: the take stops at
STOP, the VT segues at its end); normalising the voice waveform to the take's peak (it would rescale live and lie about the level: 1:1 scale, the
VU meter confirms); reusing `WaveformEditor` in three copies (one axis, one playhead, the ducking and the handles require a dedicated control on the
same `WaveformSampler` / `WaveformGeometry` engine, like the mix editor).

**Consequences**: `VoiceTrackViewModel` rewritten (same commands, plus `Advance`, `ReplayResult`, `NudgeVoice`, `NudgeNext`, `MoveHandle`,
`SelectHandle`; `AnchorEntryId` / `NextEntryId` replace `PreviousEntryId`), `MainViewModel.OpenVoiceTrack{,Between,Before,After}`,
`VoiceTrackAnchorId`, `InsertVoiceTrack(anchor, next, plan)`; `App.VoiceTrackFactory` and `MainWindow.OpenVoiceTrack` nullable; three additive skin
keys (`Brush.VT.Voice`, `.Voice.Envelope`, `.Ducked`). Tests: Radio.Tests VoiceTracking 54 (+9), Radio.Client.Tests VT 30 (including the off-screen
rendering of the window in the five states × each skin × the three placements), contrasts of the new keys.

## Addendum of 2026-10-01 — 2026-10 redesign, batch D (detail in ADR-0022, batch D addendum)
- **Readable states**: badge PRÊT / ÉCOUTE / ENREGISTREMENT / TERMINÉ / ANNULÉ ("Ready / Listening / Recording / Done / Cancelled") and its sentence
  in the header; counter in `TimeText` ("0:08", "7.9"); secondary texts in French seconds ("voix de 7,9 s après rognage"); microphone chips "Silence
  / Voix détectée" and "Compression −1,8 dB".
- **Keys with common sense**: M opens the microphone, F12 = STOP, Backspace = new take, Ctrl+S validates, 1 / 2 choose the handle and ← → nudge it
  (0.1 s; Shift 1 s; Ctrl 0.01 s); R, S, Ctrl+R and Shift+← are no longer taken. `VoiceTrackKeyRouting`: Space → flow, arrows → chosen handle
  (`NudgeSelectedCommand`), Alt or unknown combinations → left to the window.
- Result "◁ Réécouter · ↺ Nouvelle prise · ✓ Valider (only green) · Annuler" ("Listen again · New take · Validate · Cancel"); named confirmations
  ("Abandonner l'enregistrement en cours ?", "Abandonner la prise sans la valider ?").

## Addendum of 2026-10-01 (2) — free voice track: before, after or during an item, with sound management

**Origin**: the operator, who is migrating from mAirList: "The idea would be that people can do free voice tracking in the scheduling, adding what
they want before, after or during, with sound management". Until now a voice could only be placed between two items of the on-air playlist
(Ctrl+T), never in an hour scheduled in advance, never over a track, and nothing adjusted the sound.

**Decisions**:
- **Before / after: always an ordinary item.** The voice "before B" or "after A" stays a `Voicetrack` line placed by `VoiceTrackPlanner` (trimming,
  segue = start of the next, revised markers of the previous), in the on-air playlist as in a scheduled hour. It carries two sound settings: the
  **voice gain** (`GainDb` marker of the VT, −12 to +12 dB, `VoiceTrackPlanner.WithSound`) and the **ducking of what plays under it** (`VoiceDuckDto`
  on the VT's line: depth 0 to −30 dB, default −12; descent 400 ms; rise 800 ms; 0 dB = earlier behaviour). The talk-over point remains that of the
  fitting (window handles). The existing markers could not express it (the segue fade leads to silence, the fade-in starts from silence): the
  ducking of the neighbours reuses the voice-over's envelope, computed by the engine from the VT, nothing is written on the neighbours.
- **During: a voice-over, attached to its host line.** This is the only case that goes back on "no special VT object in the automation": a voice over
  a track cannot be a line (it has no place in the segue, must take no air time, must start to the sample in the middle of the host and duck it). The
  September refusal targeted a **second mix logic**; there is none: the voice-over reuses the segue mechanism (an armed player, started by the host's
  audio thread at the right sample) and a player gain envelope. `VoiceOverlayDto` on the line (playlist and log): the voice track (frozen copy,
  `MediaItemId`), its audible start and end, the **offset from the host's cue-in**, the ducking (dB), the descent, the rise, the voice gain. One
  voice-over per line (two voices on the same track: one before or after). A command or a voice track carries no voice.
- **Engine** (`Radio.Audio`): a ducking envelope in `Player` (multiplies the gain, independent of the fades and the fader, S-shaped ramp, reset to
  unity at each start), the `RampGain(target, duration)` command, and `OverlayCue` (immutable, published by reference like `ArmNext`) triggered by the
  host's position: descent at (voice − descent), start of the voice to the sample (same bus, second pass of the bus as for a segue), rise at the end
  of the voice, or extinction (`ReleaseToSilence`) which ends the player like a fade and replaces its segue fade. Two cues per player:
  `ArmOverlay` (its voice) and `ArmDuck` (ducking under a neighbouring VT). Real-time contract held: no allocation (a test at 0 bytes across descent,
  voice, rise, extinction and `RampGain`), no lock.
- **Automation**: a pool of voice players created on demand, per bus (at most one per on-air player, plus one for a voice that finishes alone),
  **preloaded with the host**; the cue is armed on the host's player, its positions count from the start of playback (resumption in the middle of an
  item included). Ducking of a VT's neighbours recomputed at every turn in AUTO, with no allocation: the previous one armed on a ducking VT descends
  before the voice, no longer fades at its segue, stays under the voice and goes out when the VT's next starts (at the end of the voice with no next
  started underneath); the next one started by the VT's segue starts ducked and rises at the end of the voice.
- **Edge cases, rules adopted** (each tested on the real engine in deterministic simulation):
  - host stopped, skipped, cut with a fade, PLAY NEXT, fixed time: the cue is disarmed (a voice not yet started no longer starts, even during the
    host's fade) and a voice that is speaking is cut in **300 ms**; a fading host keeps its ducking (no rise during a fade);
  - **voice longer than what remains of the host**: it continues alone after the next starts, and the next is **not** ducked (it asked for nothing);
    the window says so ("La voix dépasse la fin de « X » de 2,3 s : elle continue seule sur le suivant, qui n'est pas baissé.");
  - next started by hand during a ducking VT: it starts at its level (the voice that justified the ducking is cut);
  - voice file missing or unreadable, no free voice player: incident, the host passes without ducking;
  - resumption after the voice's instant: "reprise" incident, the voice does not play; before: it starts in its place; pause: it freezes with the
    host;
  - live modification (`AutomationEngine.UpdateOverlay`): pending or preloaded, the voice is reloaded; on the air, accepted as long as it has not
    started and the descent has not begun; a voice that is speaking no longer moves, it is removed (cut in 300 ms, the host rises);
  - **air time**: a voice-over adds none (`AirTime`, backtiming and hour duration unchanged); a before / after VT adds some as before;
  - **as-run**: `OverlayEvent` (start, end, cut), separate from `EntryEvent`: the voice changes neither the title on the air (now-playing, encoders)
    nor the "start of item" triggers; server and studio app write it as a `Voicetrack` line attached to the host;
  - recycling a played item: the copy starts without its voice-over (specific to that airing), a VT keeps its ducking setting.
- **Latent defect fixed**: the copy of a previous item with revised markers (`InsertVoiceTrack`) lost its origin, its log time and its break, and the
  plan lost the VT's "manual insertion" origin; all fields are now copied.

- **Server (contract 1.6, compatible additions)**: columns for the voice-over and the ducking on `LogEntries` and `PlaylistEntries` (MariaDB
  migration `VoiceOverlay`; test SQLite through `EnsureCreated`, like the others), copied from the log to the playlist at hour loading and re-read at
  restart. `PUT` / `DELETE S/log/entries/{id}/overlay`: the voice track (`mediaItemId`, recorded alone through `POST S/voicetracks`) is authoritative
  for the path, the title and the duration (never the studio app's path); loaded hour refused (409, the voice is then placed in the playlist through
  `SetOverlay`), line of an integrated break, command or VT refused; no recomputation (no air time), the hour becomes "modified by hand" with a note.
  `POST S/voicetracks` gains `logEntryIdAfter` / `playlistEntryIdAfter` (voice before a line, even when it opens the hour: the VT takes over its fixed
  or soft time, the line segues under the voice; the "before B at the top" limit of the 2026-09-23 addendum falls) and `duck`. **Presenter** role for
  all of this, like voice tracking which already inserted into a scheduled hour; general log editing stays with the music scheduler. A moved line
  keeps its voice, a replaced line loses it (note "voix posée retirée"); the purge keeps the placed voice tracks. CLI: `vt register … --before-log
  <line>` and `--over-log <line> --at <s>`. As-run: `OverlayEvent.ToAsRun`, common to the server and the studio app.
- **Latent defect fixed on the server side**: inserting a VT into a scheduled hour did not mark it "modified by hand" (a "keep the modified hours"
  generation could overwrite it) and did not keep the audit (version, author, studio app); the copy of the previous line lost its break.
- **Studio app**: right-click "Voice track avant…", "Voice track après…", "Voice track pendant…" ("Voice track before / after / during…") in the
  Programmation screen (scheduled hour not loaded, outside a break line) and in the on-air playlist (pending item). Before / after reopen the existing
  voice track window on the line alone (voice "before B" / "after A"), which gains a "Son" ("Sound") button (voice gain, ducking under the voice) next
  to "Valider"; during opens its own window (`VoiceOverWindow`) which reuses the voice track timeline grammar: an "Élément" ("Item") track (real
  waveform, drawn lower and dimmed where it ducks, ramps drawn) and a "Voix" ("Voice") track, drag or ± 0.1 s. The take is made on the same audio
  session: the item on PFL, ducked live when the microphone opens (`IVoiceMonitorDuck`), so the presenter hears what the listener will hear; listening
  back replays the result on the PFL with the same envelope (`IVoiceOverReplay`). "Importer un fichier" ("Import a file") (WAV) replaces the take; an
  imported file is never deleted by Cancel. The voice is first deposited as a voice track (only once, even if the placement is refused then
  revalidated), then placed by `PUT …/overlay` or the `SetOverlay` command. Under the host line, badge "🎙 voix 0:12 à 1:30 · −12 dB" (detail in the
  tooltip), "Modifier…" and "Retirer…" ("Edit…" and "Remove…") (confirmation that names the item); a VT line with ducking carries the chip "dessous
  −12 dB". Demo: local log store and simulated session with no microphone.

**Rejected**: a voice-over as a zero-duration line (it would have triggered the next, the order would have had to carry a position in time); ducking
the next one when a voice overruns its host; several voices per line (overlaps and composed envelopes for a rare need); starting the ducking from the
engine loop (20 ms of jitter: the descent must end exactly at the voice); writing the neighbours' ducking on their lines (it depends on the VT, which
can be removed or moved).

## Addendum of 2026-11-02 — voices prepared in advance: plan, list, fill (contract 1.13, server)

**Origin**: the operator wants the presenter to prepare their voices in the Programmation screen rather than live. Since 2026-10-01, a free voice can
be placed before, after or during a line of a scheduled hour, but nothing allowed **planning** where the voices go, **listing** what remains to be
recorded, or **filling** a planned place while keeping it.

**Decisions**:
- **Plan: a "Voice track" clock slot** (`ClockSlotKind.VoiceTrack` = 8, added at the end of the enum), with an optional label and a planned duration
  (`ClockSlot.DurationMs`, 1 s to 10 min, 20 s by default). Main list only (refused in a break clock).
- **Representation: a "placeholder" log line**, `Kind = Voicetrack` with no media, marked by a column `LogEntries.VoiceSlotMs` (the planned duration).
  The absence of media and the kind were not enough: once filled, the line must remain a placeholder (to be re-recorded or emptied, and listed as
  such, next to free voices and a voice track drawn from a "VT" category), and emptied it must get its planned duration back. MariaDB migration
  `VoiceSlots` (test SQLite through `EnsureCreated`): `ClockSlots.DurationMs`, `LogEntries.VoiceSlotMs` and the revision of the previous item
  (`VoiceSlotPrevEntryId`, `VoiceSlotPrevSegueMs`, `VoiceSlotPrevFadeOutMs`, `VoiceSlotPrevIntroEndMs`). The label is in `SourceLabel`; the author and
  the date stay on the voice track ("VT par …", date added), as for any voice (no dedicated entity).
- **Generation**: the empty placeholder ("Voice track à enregistrer" or its label, empty path) takes its planned duration in the hour's timing; the
  filler that precedes it reserves it; it takes over the slot's fixed time like an item.
- **Fill in the same place** (`VoiceTrackService.FillSlotAsync`, `POST S/voicetracks` with `logEntryIdSlot`, or `PUT S/log/entries/{id}/voicetrack`
  with a voice track already deposited): the placeholder's line becomes the frozen copy of the voice track (same identifier, same position, same
  fixed time). The previous item is revised exactly as for a free voice "after A" (segue, fade, intro brought back); it is the line that is
  **heard** just before in the same hour (neither a command nor an empty placeholder). Its earlier markers are kept on the placeholder:
  **re-recording** restores them before applying the new revision (otherwise successive takes would advance the segue step by step), **emptying**
  (`DELETE`) restores them and gives the planned duration back. The replaced or removed take is no longer referenced: the existing purge removes it
  after its retention. A take that targets a placeholder is checked before writing the file (no orphan for a foreseeable refusal). The hour is
  recomputed (breaks included) and audited, but not marked "modified by hand": its structure stays that of the clock, and it is the recorded voice
  that protects it (below).
- **Air: removal at hour loading, no skipping by the automation.** A placeholder still empty when the hour enters the playlist (`LogLoader`, 15 min
  before) does not enter it: log line in state 3 ("skipped"), fixed time or implicit top carried over to the next line, following starts advanced by
  the planned duration up to the next imposed time, `voicetrack` incident "voice track non enregistrée : 07:12, après « Titre » (libellé)", which
  never makes loading fail. It is the safest place: the real-time engine only sees playable lines (no special case, no extra allocation or mix logic,
  no VT object: the September decision holds), backtiming and the studio app never show a line with no file, and nothing fails at preloading. The
  hour is shorter by the planned duration: the filler before the next fixed time covers it as for any short hour. Once the hour is loaded, the voice
  is placed in the playlist (free voice), as before.
- **Regeneration**: finding, a free voice was only protected by the "keep hours modified by hand" option (a generation without the option, or
  "Régénérer cette heure" ("Regenerate this hour"), erased it). Now an hour that carries **a recorded voice** (filled placeholder, free voice,
  voice-over) is **never** overwritten, whatever the option; the report says why (`HourLocked`, info, "Cette heure contient une voix enregistrée (1
  emplacement rempli) : elle a été conservée telle quelle", advice: empty or remove the voices to regenerate it). An hour with only empty
  placeholders regenerates normally.
- **Read** (`VoiceTrackScheduleService`, `GET S/log/voicetracks`, 14 days at most): hour by hour, empty and filled placeholders, free voices,
  voice-overs; position, planned start, label, state, author and date, duration; previous and next items that are heard (across contiguous hours),
  with their markers — for the previous item of a filled placeholder, those from before the take; totals per hour, day and period; loaded, started
  or past hours cannot be modified (filling and emptying refuse them too, 409).
- **Permissions**: finding, the presenter (Host) could already deposit a voice track, insert it before / after a line of a scheduled hour and place
  or remove a voice during a line; everything else in log editing belonged to the music scheduler. We keep that line: the presenter reads the voices
  (like any observer), fills and empties placeholders, places free voices, on their stations; removing a line (even a free voice or a placeholder),
  replacing, moving, inserting, generating, regenerating, importing and the clocks stay with the music scheduler.
- **Web administration**: "Voice tracks" page (group "Programmation"), read-only for any logged-in account: next 7 days, voices to record per day
  and per hour, empty placeholders with the previous and next items. Recording is done on the studio app.
- **CLI**: `program vt <station> [--date] [--days]`, `vt register … --slot <line>`, `vt clear <station> <line>`.

**Rejected**: a flag with no column (absence of media + kind: a filled placeholder became a free voice again, and its planned duration was lost);
hijacking existing columns (`MaxItems`, voice-over columns) for the duration or the previous item's revision; skipping the placeholder in the
automation (a real-time special case, a line with no file in the playlist, preloading failure, wrong backtiming); re-reading the previous item's
markers in the library to restore them (wrong if the item has changed since generation, impossible for a line outside the library); protecting a
filled hour with "modified by hand" (an emptied placeholder would have left it protected, and the option could be unticked).

**Known limits**: a voice at the top of an hour does not revise the end of the previous hour (the context shows it, the revision does not cross
hours); two consecutive placeholders are filled in order (the second is fitted to the first once filled); emptying or re-recording restores the
previous item as revised by that placeholder, even if another one has touched it up since; a 1.12 studio app displays a placeholder as a voice track
line with no file and does not fill it.

**Consequences**: contract 1.13 (optional additions: `ClockSlotDto.durationMs`, `LogEntryDto.voiceSlotMs`, `RegisterVoiceTrackRequest.logEntryIdSlot`,
`VoiceSlotFillRequest`, `VoiceTrackSchedule*Dto`, entry points `GET S/log/voicetracks`, `PUT` / `DELETE S/log/entries/{id}/voicetrack`); `LogLoader`
receives the on-air service's incident emitter; `Radio.Client.Core` gains `ILogStore.GetVoiceTrackScheduleAsync` / `FillVoiceSlotAsync` /
`ClearVoiceSlotAsync` and `IVoiceTrackStore.CommitToSlotAsync` (default implementations, API implemented). Tests: `VoiceSlotServiceTests`,
`VoiceSlotApiTests`, `VoiceTracksAdminPageTests`, MariaDB migration verified. The studio app (Programmation: plan, list of voices, record onto a
placeholder) is the next step, on the studio app side.
