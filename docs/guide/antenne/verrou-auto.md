# The transport lock in AUTO

**English** · [Français](verrou-auto.fr.md)

In AUTO, the automation holds the air alone: no action should be able to interrupt it by accident. PLAY NEXT, FADE, STOP, ON and the deck transport are disabled in AUTO, everywhere.

> [!NOTE]
> **To act: first switch to ASSIST (Ctrl+2) or LIVE (Ctrl+3).** Everything is re-enabled as soon as the mode arrives (immediately in local studio and demo mode, when the server state comes back in
> remote control mode).

## Why

A request from operations: "AUTO = we disable PLAY NEXT, FADE and STOP (even on player A / B), as a safety measure." A Space, an F12 or a fader closed by mistake used to cut the current track.

## What is disabled in AUTO

| Where | Disabled |
|---|---|
| Air bar | PLAY NEXT, FADE, STOP |
| Playlist | ON (row button and right-click) |
| Decks A and B | PLAY, PAUSE / REPRENDRE, FADE, STOP |
| Keys | Space, F10, F12, Ctrl+Enter (and the keys assigned to them in Paramètres › Raccourcis) |
| DHD console | opening / closing a deck fader, the console's PLAY NEXT, FADE, STOP keys |
| Server (API) | commands `PlayNext`, `Fade`, `Stop`, `StopEntry`, `FadeEntry`, `Pause`, `Unpause`, `Resume`, `PlayNow` |

On screen: grey buttons (STOP is no longer red), a tooltip and a line under the decks with a padlock: "Désactivé en AUTO (sécurité) : passez en ASSIST (Ctrl+2) ou LIVE (Ctrl+3)" ("Disabled in AUTO
(safety): switch to ASSIST (Ctrl+2) or LIVE (Ctrl+3)"). A locked key does nothing and the sentence is written in the latest information, with no window to close. The console logs
"Console : « Fader 1 ouvert » ignoré en AUTO" ("Console: "Fader 1 ouvert" ignored in AUTO").

## What stays active in AUTO

PFL, cart wall and STOP CARTS, mode change, Play next, Remove, Recycle, Move up / down, Load the next hour, Remove played rows, Empty the playlist (with its confirmation), cue and mix editors, voice
track. On the console side: PFL, cart wall, modes and server actions.

## What is not concerned

The lock applies to actions, not to the engine. The segue at the mix point, fixed times, the filler, the fallback takeover, the server takeover after a studio is lost and **scheduled actions** (an
event or a trigger that does PLAY NEXT) go straight through the automation.

## Good to know

- **An older studio app is protected too**: the server applies the same rule to any command received through the API, and each refusal is traced in the audit.
- **In local studio mode**, the studio app applies the same rule to its air.
- **Pause**: an air paused in ASSIST and then switched to AUTO stays paused; switch back to ASSIST to resume it.

Decision: [ADR-0008](../../adr/0008-automation-partagee-et-verrou-antenne.md), addendum "AUTO locks the transport".
