# Voice tracking between two items

**English** · [Français](voice-tracking.fr.md)

Voice tracking records the presenter's voice between two items, listening to the end of the previous one and the start of the next one as on the air. Everything is driven with the space bar, in
four steps. The take becomes an ordinary playlist item.

## Opening

- **Ctrl+T** on the selected item (A): voice **between A and B** if a next item is pending, voice **after A** otherwise.
- **Right-click › Voice track avant… / après…**: a voice fitted to a single item. **Voice track pendant…** lays a voice over an item: see [Voice track before, after, during](voice-track-libre.md).

## The four steps (Space)

The banner at the top reads "1 DÉPART · 2 PARLER · 3 LANCER · 4 STOP · ÉCOUTER · VALIDER" ("1 START · 2 SPEAK · 3 LAUNCH · 4 STOP · LISTEN · CONFIRM"); a sentence below always says what the next
key will do.

| Step | Key | What happens | Counter |
|---|---|---|---|
| 1. **DÉPART** | Space (or P) | The end of A plays in the headphones from 8 s before its segue. | "fin de A dans 8.0" ("end of A in 8.0") |
| 2. **PARLER** | Space (or M) | The microphone opens, the music ducks; the "Voix" track is drawn live. | "voix 0:03" ("voice 0:03") |
| 3. **LANCER** | Space | B starts under the voice. | "intro restante 0:12" ("intro remaining 0:12"), amber under 3 s, red with "vous parlez sur le chant" ("you are talking over the vocals") |
| 4. **STOP** | Space (or F12) | End of the take. The same picture becomes the result. | "prise" ("take") |

M opens the microphone directly, without listening to A. In the "after A" case, there is no LANCER step: the take stops at STOP and the VT segues at its end. In the "before B" case, there is no
listening: the take starts at PARLER and Space launches B.

## The timeline

An axis in seconds (0 = the segue of A) and three tracks, a single playhead:

- **A — fin** (end): the real waveform of the previous item, "segue" and "end" markers, drawn lower and dimmed where it ducks under the voice;
- **VOIX** (voice): the take, built live from the microphone's real peaks (gate silences dimmed), recomputed from the WAV file after STOP;
- **B — intro**: the next item from its start, "end of intro" marker, ghosted until it is launched.

The microphone has its VU meter with three written zones (trop bas · bon · trop fort, i.e. too low · good · too loud) and two chips: "Silence / Voix détectée" ("Silence / Voice detected", the
gate) and "Compression −1,8 dB".

## Adjusting, listening again, confirming

- **Drag** the voice (relative to A) or the start of B (within the voice) with the mouse; or choose the handle (**1** the voice, **2** the start of B) and nudge it with ← / → (0.1 s; Shift 1 s;
  Ctrl 0.01 s). A refused move is explained in one sentence.
- **◁ Réécouter** ("Listen again", Space): the result as on the air, from 3 s before the voice (three chained players in the headphones).
- **↺ Nouvelle prise** ("New take", Backspace), **✓ Valider** ("Confirm", Ctrl+S: inserts into the playlist and closes), **Annuler** ("Cancel", Esc; confirmation only if a take would be lost).
- **Son · dessous −12 dB**: voice gain and ducking of what plays under it (see [free voice track](voice-track-libre.md)).

The state is written in the header: PRÊT, ÉCOUTE, ENREGISTREMENT, TERMINÉ, ANNULÉ (ready, listening, recording, finished, cancelled), with its sentence.

## What becomes of the take

- An **ordinary playlist item** (kind Voice track, 24-bit WAV file): start and end trimmed of silences, **segue = the moment B starts** (talk-over on the intro). The automation replays exactly what
  the presenter heard.
- The markers **of this airing** of A are revised (segue moved up to the start of the voice, 2 s fade if the voice cuts the end); the track A in the library is not modified.
- On the server side, the WAV becomes an item of the station (folder `voicetracks/<station>/<yyyy>/<mm>/`), the author in the comment. Unused voice tracks older than 30 days are purged once a day.
- Microphone chain: 80 Hz low-cut, gate, light compressor, limiter; adjustable in Paramètres › Voice tracking.
- Warnings in sentences: "La voix dépasse la fin d'intro de « B » de 2 s : le début du chant sera couvert." ("The voice runs 2 s past the end of the intro of "B": the start of the vocals will be
  covered.")

Decision: [ADR-0014](../../adr/0014-voice-tracking.md).
