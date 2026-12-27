# Decks A and B

**English** · [Français](decks.fr.md)

Two decks, like a studio with two players: two identical cards, the same height in every state, whose state is read from a coloured bar, a letter tile and a written badge. The automation
always segues from one player to the other.

## One card, six states

| State | Bar and badge | Time shown |
|---|---|---|
| On air | red, **ON AIR** | the time remaining "−3:26", tenths under 10 s ("−7.9"), amber under 10 s, red under 3 s; below it "fin 13:47:12" ("ends 13:47:12") |
| Ready | green, **PRÊT** | the duration "3:31" in small type; below it "attend la fin du deck A" ("waiting for deck A to end") if the other one is playing |
| Paused | amber, **PAUSE** | frozen counters |
| Fading | amber, **FONDU** | the remaining time keeps running until the end of the fade |
| Error | dark red, **ERREUR** | "FICHIER MANQUANT" ("MISSING FILE"); the LIRE QUAND MÊME ("Play anyway") button is inactive |
| Empty | grey, **VIDE** | — |

The time remaining on air is the only large figure in the window (38 px, fixed-width font, never blinking). The surface of the card stays neutral: the state is never a colour wash.

## What the card shows

- **Title** (20 px), artist, full name in the tooltip.
- **Live chips** under the title: the kind, the duration, **INTRO 0:07** (counts down to the next second, only during the intro, towards the next intro point 1, 2 or 3), OUTRO,
  ENCHAÎNEMENT ("segue"), FICHIER MANQUANT ("missing file").
- **Waveform** at full width: the played part in a muted tint, the remaining part bright, the letters S · O · OUT at the markers. With no known waveform, a plain progress bar.
- **VU meter** at constant width: two bars, green / amber / red, peak held for 1.5 s and then falling, saturation dot, graduations 0 / −12 / −40 written out. In remote control mode, the
  levels come from the server over the WebSocket (10 times a second).

## The buttons

| Deck | Buttons |
|---|---|
| On air | **PAUSE** · **FADE** (F10) · **STOP** (F12, desaturated red) |
| Paused | **REPRENDRE** ("Resume") · FADE · STOP |
| Ready or empty | **PLAY** · **PFL** (purple while previewing) |

- STOP and FADE of a deck only act on **its** row (commands `StopEntry` / `FadeEntry`), and are refused if it is not on air. In ASSIST and LIVE, nothing restarts by itself after a STOP.
- **A / B exclusivity**: PLAY on a deck is refused while the other one holds the air ("attend la fin du deck A"). The automation, on the other hand, always segues.
- **In AUTO**, PLAY, PAUSE / REPRENDRE, FADE and STOP of the decks are disabled ([transport lock](verrou-auto.md)).
- **Fader** (−∞ to +6 dB): local studio mode only, reset to 0 dB at the next track, hidden in remote control mode.

## One sound card per player

In local studio mode, Paramètres › Audio › **Player B** ("Settings › Audio › Player B") lets you send deck B to another sound card ("Comme le player A" = a single air bus). The local engine
then creates two slots on two buses and the deck follows its slot. The change takes effect **at the next launch** of the studio app.

Decisions: [ADR-0022](../../adr/0022-refonte-ui.md) (addendum "fixed-height decks"), [ADR-0023](../../adr/0023-carte-son-par-player.md)
(two exclusive players, one sound card per player).
