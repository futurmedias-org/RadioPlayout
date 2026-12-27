# Events, actions, streams and commands

**English** · [Français](evenements-actions.fr.md)

A single action engine reacts to everything: a time (event), a button, a key, a GPIO, an API call, the end of an item, a silence. It inserts
items, ad breaks and hooks, and changes mode. Two special item natures are added to it: the **Stream** (a relayed URL) and the **Command** (a
list of actions played like a line).

## Actions

| Action | Effect |
|---|---|
| `InsertMedia` | Inserts an item (by `id=` or `file=`) at the head, next or at the end; Normal, fixed or soft time at the nominal time ± offset. |
| `InsertFromSource` | Inserts the N least recently aired items of a category or folder. |
| `InsertList` | Inserts the scheduled hour of a separate list (ad break): `InsertList list=PUB15 timing=Hard offset=900`. |
| `InsertHook` | Inserts upcoming hooks (see below): `InsertHook count=3`. |
| `PlayNext`, `Fade`, `Stop`, `SkipNext`, `Resume` | Air transport (not affected by the AUTO lock when they come from a scheduled action). |
| `SetMode` | AUTO, ASSIST or LIVE. |
| `TriggerCart`, `StopCarts` | Cart wall (studio only). |
| `Log` | Writes to the log file; Warning and Error become incidents. |
| `RunList` | Runs a named action list (bounded depth, loops refused). |

Text syntax: `InsertMedia id=12 timing=Hard; PlayNext`. Lists are exported as versioned XML.

## Triggers

| Trigger | Key |
|---|---|
| Time | a scheduled event (once, daily, weekly; hours, minutes, second, date range) |
| Button, Hotkey | a button or a key |
| Gpio | `device:pin:up` or `:down` (USB serial box), or `dhd:fader:3:open` (DHD console) |
| Rest | `POST /api/stations/{code}/triggers/Rest/{key}` (IP desk, "server trigger" rule of the console) |
| ItemStart, ItemEnd | `*`, a nature, or `id:N` |
| Silence, Startup, ModeChanged | the on-air safety, the server start, a mode change |

## Engine rules

- **Scheduling in the station's local time**, computed in UTC: a non-existent hour (switch to summer time) is skipped, an ambiguous hour is
  drawn once.
- **Lead** (`--lead`): actions start before the nominal time; an insertion at a fixed time keeps **the nominal time** as its fixed time.
- **Never a double fire, never a late replay**: an event missed by more than 60 s becomes an incident, not an execution out of time (a 10:00
  news flash launched at 10:12 is worse than nothing).
- **Each action is isolated**: an error is written, the following ones run, nothing cuts the sound.
- Definitions in the database, read again every 60 s by the server; full XML import / export per station.

## On the command line

```bash
radio-server event add RADIO "Top horaire" --hourly 0 --lead 120 --actions "InsertMedia id=7 position=Top timing=Hard; InsertFromSource category=4 count=2"
radio-server event add RADIO Journal --at 07:00:00 --days semaine --actions "..."
radio-server event test RADIO Journal                 # the next 5 occurrences
radio-server event list RADIO
radio-server event export RADIO events.xml
radio-server event import RADIO events.xml --replace
radio-server binding add RADIO ItemEnd News --actions "SetMode mode=Auto"
radio-server binding add RADIO Startup "*" --actions "Resume"
radio-server binding add RADIO Gpio pupitre:3:up --actions "PlayNext"
radio-server actionlist add RADIO Habillage --actions "..."
```

Serial GPIO: `run --gpio "COM3:9600:pupitre;/dev/ttyUSB0:115200:regie"` (tolerant lines `GPI 3 ON`, `3:1`, `I3+`…), automatic reconnection if the
port disappears.

## Upcoming hooks

The "Extraits à venir" ("Upcoming hooks") item plays the hook of the next N tracks, chained with a 1 s fade: the "coming up" teaser makes
itself.

- Path `hook:N` (N = 1 to 10, 3 by default), nominal length 8 s × N for backtiming.
- Mixed by FFmpeg **at preload**, outside the audio thread, with the next N tracks waiting that have a hook; the line's note says
  "extraits : titre A · titre B".
- Not ready in time, no FFmpeg, no track with a hook: **skipped with an incident**, never silence.
- Three doors: the clock slot "Extraits à venir", the action `InsertHook count=3`, `InsertMedia file=hook:3` (also from a cart through
  `TriggerCart`).

## Streams

A **Stream** item relays a URL (`http(s)://`, `icecast://`, `srt://`, `rtmp://`, `rtsp://`, `udp://`) through FFmpeg: an outside broadcast, a
relay of another air.

- Automatic reconnection (5 s), bounded read timeout, no seeking in a live stream.
- **Nominal length** for backtiming (60 min by default). If the stream drops, the item ends and the rest of the playlist resumes by itself;
  silence monitoring covers the rest.

```bash
radio-server stream add RADIO "Direct extérieur" http://<encoder>:8000/live --duration 1800 --category FLUX
```

## Command

A **Command** item is a list of actions played like a playlist line: 0 s of backtiming, never in a player. It runs **when its turn comes**: at
the start of the item that follows it (the segue is kept), at the end of the previous one otherwise, before PLAY NEXT if it is at the head, or
at its fixed time. Its errors are incidents.

```bash
radio-server command add RADIO "Écran H15" --actions "InsertList list=PUB15; PlayNext"
```

Streams and commands are ordinary library items ("Élément fixe" slot, `InsertMedia id=…`, cart wall). mAirList commands (`.mls` scripts) and its
streams without a URL are imported **disabled**: they have to be recreated as actions.

Decisions: [ADR-0012](../../adr/0012-evenements-et-actions.md), [ADR-0029](../../adr/0029-extraits-a-venir.md),
[ADR-0030](../../adr/0030-flux-et-commande.md), [ADR-0016](../../adr/0016-api-rest-websocket-securite.md) (GPIO).
