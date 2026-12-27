# ADR-0012 — Timestamped events and the Actions engine

**English** · [Français](0012-evenements-et-actions.fr.md)

**Status**: accepted (2026-09-21)

**Decisions**:
- **A single engine** (`Radio.Automation.Actions.ActionEngine`, shared) for all triggers: time (event scheduler), button, shortcut, GPIO, REST, start
  / end of an item, silence, startup, mode change. Effects go through `IActionHost`: the headless server implements it on its air, the local studio
  will implement it on its own. The engine never touches the audio directly.
- **Typed actions, versioned XML lists** (`<ActionList version="1">`) with an equivalent text syntax for the CLI and the API (`InsertMedia id=12
  timing=Hard; PlayNext`). Twelve actions in V1: InsertMedia, InsertFromSource, PlayNext, Fade, Stop, SkipNext, Resume, SetMode, TriggerCart, StopCarts,
  Log, RunList (named lists, bounded depth, loops refused). No user scripting (out of V1 scope): an unknown action is refused at save time.
- **Scheduling in the station's local time** (once, daily, weekly; hour mask, list of minutes, second, date range), computed in UTC: a nonexistent hour
  is skipped, an ambiguous hour fires once. `LeadSeconds` makes actions start before the nominal time; a Hard / Soft insertion keeps **the nominal
  time** as its fixed time (backtiming makes the playlist float ahead of it).
- **Never a double fire, never a late replay**: the fired occurrence is remembered (it survives a reload of the definitions), an event missed by more
  than 60 s is an incident and not an execution out of time; at startup, only what was missed within the window is caught up.
- **Each action is isolated**: a host exception is an error in the report, the following actions run, and lists run one at a time. Errors go up as an
  on-air incident; nothing cuts the sound.
- **Definitions in the database** (events, bindings, lists), reloaded every 60 s by the server; full XML import / export per station for backup and for
  the test server.

**Alternatives rejected**: a scheduler separate from the actions engine (two paths for the same effect); actions as free text scripts (impossible to
validate, migrate or display); replaying missed events (a news flash at 10:00 started at 10:12 is worse than nothing); fire time = fixed time (the
playlist would not have time to float).

**Not covered here**: physical GPIO and REST (transport at milestone 11; the trigger and the binding already exist), silence detection (milestone 10,
calls `OnSilence`), cart wall on the server (does not exist: a studio action).
