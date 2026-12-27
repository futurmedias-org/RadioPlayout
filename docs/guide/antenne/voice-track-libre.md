# Voice track before, after, during

**English** · [Français](voice-track-libre.fr.md)

A voice goes wherever you want: **before**, **after** or **during** an item, in the air playlist as in a scheduled hour of Programmation, with the sound ducked underneath.

> [!NOTE]
> The original request: "que les gens puissent faire du voicetrack libre dans la programmation, ils rajoutent ce qu'ils veulent avant, après ou pendant avec une gestion du son" ("that people can do
> free voice tracking in scheduling, adding what they want before, after or during with sound management").

## Where

Right-click an item:

- in the **air playlist** (pending item);
- in **Programmation**, LOG tab (scheduled hour, **not yet loaded**; never on an ad-break row).

Menus: **Voice track avant…** ("before…"), **Voice track après…** ("after…"), **Voice track pendant…** ("during…"), and always "Voice track entre cet élément et le suivant" ("between this item and
the next", Ctrl+T). Permission `voix.enregistrer`.

## Before and after: one more row

The voice becomes a **row** of the log or the playlist, placed by the [voice tracking](voice-tracking.md) window on a single item ("VT : avant B" / "VT : après A", i.e. "VT: before B" /
"VT: after A"). A voice before the first row of an hour takes over its fixed time: the voice starts at the top of the hour, and the row segues under it.

The **Son · dessous −12 dB** ("Sound · under −12 dB") button, next to Valider ("Confirm"), sets:

| Setting | Default | Range |
|---|---|---|
| Voice gain | 0 dB | −12 to +12 dB |
| Ducking of what plays under the voice | −12 dB | 0 to −30 dB (0 = no ducking) |
| Ramp down before the voice | 0.4 s | 0 to 5 s |
| Ramp up after the voice | 0.8 s | 0 to 5 s |

A VT row with ducking carries the chip "dessous −12 dB" ("under −12 dB").

## During: a voice laid over the item

**Voice track pendant…** opens a dedicated window: the item and the voice on the same timeline.

- The music is drawn lower where it ducks, with the ramps traced.
- The voice is dragged with the mouse or nudged with ← / → (0.1 s; Shift 1 s; Ctrl 0.01 s).
- Settings: ducking of the item, ramp down, ramp up, voice gain.
- **During the take, the item plays in the headphones and ducks as soon as the microphone opens**: you hear what the listeners will hear. The playback replays the result with the same ducking.
- **Importer un fichier…** ("Import a file…", Ctrl+I, WAV) replaces the take.
- Keys: Space (next step), P (listen to the item 5 s before the voice), M (microphone), F12 (stop), Backspace (new take), Ctrl+S (place the voice), Esc (abandon).

Under the host row, the badge **"🎙 voix 0:12 à 1:30 · −12 dB"** ("voice 0:12 to 1:30 · −12 dB"); "Modifier…" ("Edit…") reopens the window, "Retirer…" ("Remove…") deletes it after confirmation.

## On the air

- The server starts the voice **to the sample** in the middle of the item and ducks it smoothly; a placed voice **adds no duration** to the hour.
- If the item is skipped, stopped, faded, cut by a fixed time or replaced by PLAY NEXT, a voice that is speaking stops within 300 ms and the sound comes back; a voice that has not started yet
  no longer starts.
- **Voice longer than what remains of the item**: it carries on alone and the next one is **not** ducked; the window announces it.
- Voice file missing: incident, the item plays without ducking.
- A placed voice can be edited until it has started; a voice that is speaking can no longer be moved, only removed.
- The airing history writes the voice as a Voice track row attached to its item; it changes neither the title sent to the encoders nor the "item start" triggers.

## Limits

- Only one "during" voice per item (two voices on one track: one before or after).
- An hour that is already loaded can no longer be modified in Programmation: the voice is then placed in the air playlist.
- An older studio app works with this server but does not see "during" voices (and, in local studio mode, does not play them).
- XML and M3U export / import of an hour does not carry voices yet.
- A recycled item starts again without its placed voice (it belongs to a single airing).

Decision: [ADR-0014](../../adr/0014-voice-tracking.md), addendum "free voice track".
