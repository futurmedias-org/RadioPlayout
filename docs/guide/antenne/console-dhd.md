# The DHD RM2200D console

**English** · [Français](console-dhd.fr.md)

The studio app listens to the DHD RM2200D studio console over the network and reacts to what it sends: a fader that opens starts a deck, a fader that closes stops it, a key triggers a
cart or a server action. As in mAirList, the link is one-way: nothing is sent back to the console.

## Connecting the console

1. Find the IP address: in `RM2200D.exe` (the DHD configuration tool), the TCP connection to the chassis shows it. The port is **2200** (do not change it). **Rechercher sur le réseau**
   ("Search the network") also listens for UDP 2201 announcements and offers the addresses it has seen.
2. **Paramètres › Console de studio** ("Settings › Studio console"): driver "DHD RM2200D", IP address, port 2200, framing **"DHD (FD + longueur, recommandé)"** ("DHD (FD + length,
   recommended)").
3. **Connecter** ("Connect"): the link line reads "Connectée depuis …" ("Connected since …"), the number of frames and the last decoded frame ("Fader 2 : à l'antenne (ON, ouvert)").
4. **Enregistrer** ("Save"). The studio app reconnects by itself at launch (retries from 1 s to 30 s if the console is off). The **CONSOLE** chip in the status bar turns amber when the
   link is lost.

If the studio app cannot get a connection, close `RM2200D.exe` during the attempt: the chassis may only serve one TCP client at a time.

## Setting up the faders

The section shows **the rules first**; "Réglages et diagnostic ▸" ("Settings and diagnostics ▸") expands driver, address, framing, search, capture and monitor.

1. **Add a rule**: "Fader 1 ouvert", trigger **Fader à l'antenne (ouvert et ON)**, action **Deck A : PLAY**, mode **Suivi** (STOP on close).
2. Not sure of the number? Click **Écouter** ("Listen") next to the fader number, then open or close the fader you want (or press its ON key): "Fader 5 détecté (à l'antenne)" appears and
   the number is filled in (20 s at most).
3. **Tester** ("Test") runs the rule as if the console had just sent it.
4. Repeat for fader 2 (Deck B), then **Enregistrer**. **Dupliquer pour les faders 3–16** ("Duplicate for faders 3–16") adds one disabled rule per fader.

| Trigger | When |
|---|---|
| **Fader à l'antenne** (default) | the fader opens with its channel ON / closes or the channel goes OFF |
| **Touche ON du fader** | the channel goes ON / OFF, fader open or not |
| **Touche** | any key, by its identifier (**Écouter la touche** fills it in) |
| **Trame apprise** (legacy) | learning by example, for keys that are not identified |

| Action | Effect |
|---|---|
| Deck A / B : PLAY | Suivi (STOP or FADE on close) or Impulsion |
| Deck A / B : PFL | headphone preview |
| Cart wall slot | Impulsion = one press, Suivi = starts / stops |
| PLAY NEXT, FADE, STOP | transport of the air |
| Mode AUTO / ASSIST / LIVE | mode change |
| Déclencheur serveur | a list of server actions, wired by `binding add RADIO Rest <key> --actions "…"` |

The rules only run when an air is open on the studio app, with the same guards as the screen (the studio app that holds the air, A / B exclusivity). **In AUTO, transport rules are ignored**
(and logged); PFL, cart wall, modes and server triggers stay active. A fader found closed at connection produces a harmless STOP. Each execution is written to `ui-errors.log`.

## Diagnostics

- **Plain-language monitor**: the last decoded frame, the meters (raw values, four times a second), the last twelve events ("16:34:16.770 Fader 2 : à l'antenne (ON, ouvert)").
- **Capture frames to a file**: `%LocalAppData%\RadioPlayout\console\capture-<date>.log`, created as soon as the box is checked; **Copier les dernières trames** ("Copy the last
  frames") puts the last 300 decoded events on the clipboard.

## Server side

`radio-server run RADIO --console dhd:<console-ip>` listens to the same console and raises typed `Gpio` triggers: `dhd:fader:<n>:open|close` (on air), `dhd:fader:<n>:on|off` (channel ON),
`dhd:key:<id>:down|up`, `dhd:onkey:<n>:down|up`, plus `dhd:frame:<hex>` for each raw frame. `--console-mapping console.json` (exported from Paramètres › Console de studio) adds
`dhd:<rule>:up|down`. Example: `binding add RADIO Gpio dhd:fader:3:open --actions "…"`.

## What is still unknown

The meaning of the C8 message (shown for information), the scale of the meters, the keys of the channel strips other than ON and those of the centre section (to be listened for by identifier),
and any feedback from the studio app to the console (LEDs, CUE).

Decision and protocol format: [ADR-0038](../../adr/0038-integration-console-dhd-rm2200d.md).
