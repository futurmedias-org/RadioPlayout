# ADR-0031 — Log hour audit and listeners in the as-run log

**English** · [Français](0031-audit-heures-auditeurs.fr.md)

**Date**: 2026-09-22 · **Status**: Accepted · **Origin**: analysis of a production mAirList database

## Context
For each log hour, mAirList keeps a version, the editor and the workstation (`playlist_info`) and, in `playlistlog`, the number
of Icecast listeners at the start and end of each item: you know who touched what, and which track made the audience drop.
On our side, an hour only carried a "hand-edited" flag and the as-run log knew nothing about the audience.

## Decision
- **Version, editor, workstation, date on each log hour** (`LogHour.Version`, `EditedBy`, `EditedFrom`, `EditedAtUtc`): v1 at
  generation (editor = the user who requested the generation, otherwise "génération"), +1 at each edit (replace, remove, insert,
  move, import) and at each regeneration. The API passes **the name of the authenticated user and the address of the workstation**; the CLI and
  tests pass "opérateur" by default. The edit note written in conflicts says "par julie (studio-1) · v4". The client
  displays "v4 · julie (10.0.0.12) · 22/09 14:05" at the top of the hour.
- **Listeners at the start and end of each item** (`AsRun.ListenersStart` / `ListenersEnd`, null = unknown, never an invented
  zero). The server reads the counter at the start of the item (Started event) and at its end; a studio that pushes its as-run log
  can supply them too (`AsRunDto`). Source: **`ListenerPoller`**, polling every 15 s the station's stream servers
  (Icecast 2 `status-json.xsl`, source whose `listenurl` ends with the mount point; SHOUTcast v2 `stats?json=1`, v1 `7.html`),
  sum of the active encoders. The as-run report (generic CSV, XML) carries two more columns; the royalty formats (SACEM, SABAM,
  SUISA) do not change.
- **No version history**: the version and the last editor are enough to know who touched the hour last; the
  edits themselves remain traced line by line by the notes ("ajouté à la main", "remplacé", "déplacé") and by the as-run log.

## Rejected
- **Complete edit log** (diff table): heavy for an occasional audit need; to be added if the studio asks for it.
- **Counting listeners in the encoder itself** (Icecast response to SOURCE): Icecast does not send the counter back to the source
  stream; public HTTP polling is the only way without administration credentials.
- **A listener count per item to the second**: 15 s polling is enough for an audience × track report; a finer step
  would needlessly load the stream server.

## Consequences
- EF migration `HourAuditListeners` (columns on `LogHours` and `AsRun`); compatible contract (`LogHourDto`, `AsRunDto`,
  `AsRunReportLineDto` with optional parameters).
- `SchedulingService`: `GenerationOptions.RequestedBy / RequestedFrom`, `editedBy` / `editedFrom` on edits; `ApiServer` fills them
  in. `StationPlayoutService.ListenerCount`; `ListenerPoller` plugged into the host service.
- Client: `LogHourViewModel.AuditText`. Tests: service (versions, editor), report (CSV / XML columns), API (pushed listeners),
  reading of the three counter formats.
