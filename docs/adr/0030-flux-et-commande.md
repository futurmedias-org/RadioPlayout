# ADR-0030 — "Stream" and "Command" items in the playlist

**English** · [Français](0030-flux-et-commande.fr.md)

**Date**: 2026-09-22 · **Status**: Accepted · **Origin**: analysis of a production mAirList database

## Context
The pilot station's database contains four `Stream` items (relayed Liquidsoap streams) and thirteen `Command` items (screen commands): in
mAirList, a playlist line can be a relayed URL or an action list executed when its turn comes. On our side, a line
was always a file.

## Decision
- **Stream**: `ItemKind.Stream`, the path is the URL (`http(s)://`, `icecast://`, `srt://`, `rtmp://`, `rtsp://`, `udp://`). The FFmpeg
  decoder accepts URLs without checking for a file, adds automatic reconnection (`-reconnect`, 5 s max) and a bounded read timeout;
  no seek in a live stream. The line carries a **nominal duration** (backtiming, 60 min by default, adjustable) and ends earlier if the
  stream drops: end of decoding → end of item → **the rest of the playlist resumes by itself** (recovery after a gap), silence
  monitoring (ADR-0015) covering the rest. The automation never requires a stream's path to exist on disk.
- **Command**: `ItemKind.Command`, path `command:<action text>` (action list syntax, ADR-0012). Never loaded into a
  player, **0 ms of backtiming**. It runs **when its turn comes**: at the start of the item that follows it (segue kept: the automation
  arms the next playable item), at the end of the previous item if no next one is armed, before a manual launch
  (`PlayNext`) if it is at the head, or at its fixed time if it has one (the air does not move). The actions go through the station's
  action engine (`AutomationEngine.CommandRunner`, plugged into `StationActionsRunner`); they run outside the tick, their
  errors become incidents. Without a runner (client without an action engine): skipped with a written incident.
- **Two library objects**: `stream add <station> <name> <url> [--duration 3600] [--category CODE]` and `command add <station>
  <name> --actions "…" [--category CODE]` create `MediaItem`s (Kind Stream / Command) selectable like any item:
  `Item` clock slot, `InsertMedia id=…`, library, cart wall. The scanner does not touch them (no root contains a URL).
  `InsertMedia file=http://…` and `InsertMedia file=command:…` create the line without going through the library.
- **Display**: `FLUX` and `CMD` types, "Flux" and "Commandes" chips in the library.

## Rejected
- **Stream-specific silence detection** in the player: FFmpeg reconnection + end of item + the station's silence
  monitoring are enough; a detector per player would double the RT path for the sole case of streams.
- **Running a command as soon as it becomes "next"**: too early (as soon as the previous item starts); running at the start of
  the next item is the moment the operator expects by placing it there.
- **Stopping the air when a command is skipped**: a missing command never justifies silence; the incident is enough.

## Consequences
- Contract: `ItemKind.Stream = 9`, `ItemKind.Command = 10` (compatible). `PlaylistEntry.IsCommand / CommandText / IsStream / IsUrlPath`,
  `CommandEntry`, `StreamEntry`. `FfmpegDecoderFactory.IsUrl`.
- `AutomationEngine.CommandRunner`, `RunCommandsBefore`, `RunLeadingCommands`, `RunCommandEntry`; preload and file check
  ignored for commands and streams.
- Server: `ServerActionHost` directly creates the `command:` and URL lines; `Program` plugs in the `CommandRunner`; CLI `stream add`,
  `command add`. Client: `FLUX` / `CMD` types, chips.
- Tests: engine (command run at the start of the next one, at the head before PlayNext, skipped without a runner), model, FFmpeg factory.
