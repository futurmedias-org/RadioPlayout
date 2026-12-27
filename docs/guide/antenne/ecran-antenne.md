# The Antenne screen

**English** · [Français](ecran-antenne.fr.md)

The air window is split into three bands: the state at the top, the playlist on the left, the decks and the cart wall on the right, and a single action bar at the bottom. One hour of
playlist fits on screen without scrolling.

## What you read first

The hierarchy is strict, in this order:

1. **The deck on air**: red bar and ON AIR badge, the **only large figure** in the window (the time remaining, "−3:03", amber under 10 s, red under 3 s), "fin 18:09:00" ("ends 18:09:00")
   below it.
2. **The next deck**: green bar, PRÊT ("ready") badge, duration in small type.
3. **Alerts**: a full-width amber band under the status bar, **nothing** when there are none.
4. **The playlist** and the decks.
5. **The cart wall**, the tools, the status bar.

## The zones

| Zone | Content |
|---|---|
| **Title bar** | From left to right: the open station and your account; **the account's stations** (see [Switching station](#switching-station)); the air mode (AUTO, ASSIST, LIVE) and **Télécommande · Studio local** (remote control · local studio); outside the Antenne screen, what is on air and its time remaining; Détacher ("Detach"), the command palette (Ctrl+K), the server link, the time and **Se déconnecter** ("Sign out"). The screens (Programmation, Médiathèque, Piges, Paramètres, Aide…) are in the rail on the left. |
| **Status bar** | The mode as a solid block, the station and who holds the air, then **TECHNIQUE OK** when server, database, encoders, logger, processing and console are all fine (details in a tooltip); otherwise each fault is written in amber (SERVEUR PERDU, SESSION EXPIRÉE, BASE PERDUE, "Contribution COUPÉ", "icecast BLOQUÉ", LOGGER COUPÉ, TRAITEMENT : BYPASS / SECOURS BRUT, CONSOLE PERDUE). Read-only: you set all of this in the server administration. The offset, the clock and the date are on the right. |
| **Playlist** (left) | The current hour: past rows greyed out, the row on air, what follows. See [The playlist](playlist.md). |
| **Decks A and B** (right) | Two cards of the same height, the state told by a coloured bar and a badge. See [The decks](decks.md). |
| **Cart wall** (under the decks) | Pages of jingles and effects, F1–F9, F11 and Shift+F1–F12. See [The cart wall](cartwall.md). |
| **Air bar** (bottom) | PLAY NEXT (the only green one, Space) · FADE (F10) · STOP (F12) · the latest information · AUTO / ASSIST / LIVE. |

> [!WARNING]
> In **AUTO**, PLAY NEXT, FADE and STOP of the bar, ON and the deck transport are disabled (greyed out, with a padlock and the sentence
> "Désactivé en AUTO (sécurité) : passez en ASSIST (Ctrl+2) ou LIVE (Ctrl+3)", meaning "Disabled in AUTO (safety): switch to ASSIST (Ctrl+2) or LIVE (Ctrl+3)"). See
> [The transport lock in AUTO](verrou-auto.md).

## Switching station

A studio app linked to an account with several stations shows them all in the title bar, on a single track. The open station stands out in relief; **one click** on another one switches to it,
in remote control mode (nothing changes on the air). Taking or handing back the air, or leaving a station whose air this studio app holds, always asks for confirmation; an open microphone
blocks the action.

In front of each station, **a dot tells the state of its air**, and its tooltip spells it out:

| Dot | State |
|---|---|
| Green, solid | On air (for the open station: with its mode, "À L'ANTENNE · AUTO") |
| Blue, ring | Starting or stopping on the server |
| Amber | Stopped or waiting (ring); paused, nothing on air, link lost or session expired (open station) |
| Pink, solid | In error on the server, or silence on air (open station) |
| Grey, ring | State unknown (older server) |

The state of the other stations is refreshed every 30 seconds. When they do not all fit in the bar, the open station stays visible and **"+N"** opens the list of the others, with their name
and state; the labels of the buttons on the right fold into icons before the stations do.

### Putting the stations in order

The order of the stations is that of **this studio app** (for example, the studio's own station first):

- **drag** a station sideways: a blue line shows where it will land; a drag never switches station;
- **right-click** a station: **Mettre en premier** ("Move to first"), **Décaler à gauche** ("Move left"), **Décaler à droite** ("Move right"), **Ordre des stations…** ("Station order…");
- **Paramètres › Connexion au serveur › Ordre des stations**: the list, to drag or to move with the arrows and **Mettre en premier**.

The order is saved immediately, on this studio app only (the other studio apps keep their own). A station added to the account later goes to the end; a station removed from the account
keeps its place if it comes back. The sign-in screen follows the same order and offers the last station opened on this studio app, otherwise the first in the order.

## Read-only

When this studio app does not hold the air (another studio holds it), all the air controls are disabled and the status bar says so in amber. The current air is always written out in full.

## Server administration

**Administration du serveur…** ("Server administration…", in Paramètres, or through the command palette) opens the server's web administration in the default browser, at the server address
followed by `/admin/` (for example `https://<server>:8443/admin/`): broadcast outputs, Stereo Tool (bypass, preset, licence, tuning interface), accounts and station settings. Everyone sees
only what their permissions open up. The status bar keeps showing the state of the processing and of the outputs.

> [!NOTE]
> Server with a self-signed certificate: the browser warns you on the first visit. Accept it if it carries the same fingerprint as the one in Paramètres › Connexion au serveur
> (`radio-server tls fingerprint` on the server).

## Screen size and themes

- The window is at least **1280 × 720**. Above that, the Antenne screen grows with it, and a large screen shows more playlist rows.
- **Détacher** opens the current screen in a second window, for a second monitor.
- **Themes**: the original theme, or a custom theme, applied live from Paramètres › Apparence et accessibilité ("Settings › Appearance and accessibility"). Ctrl+K opens the command palette.

## Studio density

The scale is that of a studio, "like mAirList, one notch up": body text 15 px, secondary 12 px, playlist rows 28 px, buttons 32 px, air buttons 48 px, deck times 38 px. The criterion that
sets it: **a full hour of playlist fits from top to bottom without scrolling** on the studio screen (1440 px high).

Decisions: [ADR-0022](../../adr/0022-refonte-ui.md) (interface redesign), [ADR-0023](../../adr/0023-carte-son-par-player.md) (two players,
navigation bar), [ADR-0024](../../adr/0024-densite-regie.md) (studio density).
