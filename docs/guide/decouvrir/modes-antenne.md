# The AUTO, ASSIST and LIVE modes

**English** · [Français](modes-antenne.fr.md)

The mode says who decides the next start: the automation (AUTO), the presenter on a prepared playlist (ASSIST), or the presenter alone
(LIVE). You change mode on the fly, without a gap, with Ctrl+1, Ctrl+2 and Ctrl+3.

## The three modes

| Mode | Key | What happens |
|---|---|---|
| **AUTO** | Ctrl+1 | The automation segues by itself at the segue point, to the sample. Fixed times, filler and fallback recovery are active. **The transport is locked**: PLAY NEXT, FADE, STOP and ON do nothing. |
| **ASSIST** | Ctrl+2 | The automation loads the next item; the presenter starts it (PLAY NEXT, Space). Nothing restarts by itself after a STOP. |
| **LIVE** | Ctrl+3 | Nothing starts by itself. The presenter starts each item. |

> [!WARNING]
> **In AUTO, you cannot cut the air by mistake.** PLAY NEXT, FADE, STOP, ON and the transport of decks A / B are disabled,
> their keys do nothing, the console ignores them and the server refuses them. To act, first switch to ASSIST (Ctrl+2) or LIVE
> (Ctrl+3). Details: [The transport lock in AUTO](../antenne/verrou-auto.md).

## What stays automatic in each mode

| Mechanism | AUTO | ASSIST | LIVE |
|---|---|---|---|
| Segue at the mix point | yes | no (the next item waits) | no |
| Fixed-time barrier (nothing from the next hour before the top) | yes | no: PLAY NEXT stays free and takes priority | no: PLAY NEXT stays free and takes priority |
| Filler before a fixed time | yes (server) | no | no |
| Fallback recovery after 10 s of silence | yes (server) | incident only | incident only |
| Scheduled actions (events) | yes | yes | yes |
| Loading the next hour around H:45 | yes | yes | yes |

On-air safety **never** acts in ASSIST or LIVE: the presenter may want a silence. It writes an incident and the SILENCE alert is shown.

## Which mode for what

- **AUTO**: nights, weekends, any slot without a presenter. This is the server's default mode.
- **ASSIST**: a presented show on a prepared playlist; the presenter keeps control of every start.
- **LIVE**: a free-form show, a live broadcast, an interview; the presenter plays what they want, when they want.

## Pause

Pause (the PAUSE / REPRENDRE (Resume) button on the deck on air) freezes playback to the sample. It is only possible in ASSIST or LIVE.
An air paused in ASSIST and then switched to AUTO stays paused: switch back to ASSIST to resume it.

Decisions: [ADR-0008](../../adr/0008-automation-partagee-et-verrou-antenne.md) (shared automation and lock),
[ADR-0015](../../adr/0015-securite-antenne-logger-reporting.md) (on-air safety).
