# ADR-0029 — "Upcoming hooks": hooks of the next tracks assembled on the fly

**English** · [Français](0029-extraits-a-venir.fr.md)

**Date**: 2026-09-22 · **Status**: Accepted · **Origin**: analysis of a production mAirList database

## Context
mAirList's `AutoHookContainer` plays, when it starts, the hook (`HookIn` → `HookOut`) of the next N tracks with an internal fade:
the "coming up" teaser builds itself. Our markers already carry the hooks (contract 1.1, detected or set in the cue editor),
but nothing chained them on air.

## Decision
- **A playlist item "to be rendered"**: `Kind = Hook`, path `hook:N` (N tracks, 1 to 10, 3 by default), nominal duration
  8 s × N for backtiming. It is written like any other line (generated log, action, insertion), is persisted as is and is
  resolved at the last moment.
- **The assembly happens at preload, off the audio thread.** When the automation is about to load the item (preload tick:
  a few items before the air), it takes the next N **waiting music tracks that have a hook**, starts the rendering as a background
  task (`IHookRenderer`), then replaces the line's path, duration and markers as soon as the file is ready. A manual launch or
  a fixed time that falls before the rendering ends waits at most 1.5 s, otherwise the item is **skipped with a written incident**
  (never silence); same without a rendering engine (FFmpeg missing) or without a next track carrying a hook.
- **FFmpeg rendering** (`FfmpegHookRenderer`, like decoding, ADR-0003): cut at input (`-ss`/`-t`), `acrossfade` chaining
  (1 s by default, `AutomationOptions.HookCrossfadeMs`), 48 kHz stereo WAV in a working folder purged after one day; the actual
  duration comes from the file size. Hooks shorter than the fade are discarded when there is a chain.
- **Three entry points**: `AutoHook` clock slot (MaxItems = N, Label = displayed title) for the generator; `InsertHook count=3 [position] [timing]`
  action for an event, a button, a key, a GPIO or a cart (via `TriggerCart` of an action
  list); `InsertMedia file=hook:3` is still accepted (same path). The server creates the item itself without going through the library.
- **Display**: `HOOK` type (badge and colour of the imaging family), note "extraits : titre A · titre B" ("hooks: title A · title B") written at assembly.

## Rejected
- **Rendering when the item starts** (word for word mAirList): FFmpeg rendering takes a fraction of a second to a few seconds;
  at preload, it is ready well before and the list almost never moves in the meantime. If it does move, the assembly reflects the state
  at rendering time: acceptable and traced in the note.
- **Chaining the hooks live in the player** (multi-segment playback): more elegant, but a new path in the RT core
  (zero allocation, internal fades, multiple seeks) for a rare use; the rendered file reuses everything that exists.
- **A dedicated cart wall item**: a cart holds one media item; a cart that triggers `InsertHook` covers the need without a new engine.

## Consequences
- Contract: `ItemKind.Hook = 8`, `ClockSlotKind.AutoHook = 6` (compatible). `PlaylistEntry.DurationMs` becomes editable
  (`HookPlaceholder`, `IsHookPlaceholder`, `HookCount`). `AutomationOptions.HookRenderer` / `HookCrossfadeMs`.
- `Radio.Audio.Rendering` (`IHookRenderer`, `HookSource`, `HookRender`, `FfmpegHookRenderer`); `AutomationEngine.PrepareHook`;
  `IActionHost.InsertHookAsync` (default = `InsertMedia hook:N`), `InsertHookAction`; `LogGenerator.PlaceHook`; server and client
  plug in the renderer when FFmpeg is found.
- Tests: engine (rendering at preload, skip with incident), generator, actions (XML round trip), real FFmpeg rendering on WAV.
