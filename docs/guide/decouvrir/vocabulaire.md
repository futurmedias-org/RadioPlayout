# Concepts and vocabulary

**English** · [Français](vocabulaire.fr.md)

One word per notion, the same in every window, in French: that is the rule of the studio app. The interface is in French, so this page gives each French word
as it appears on screen, followed by its English meaning and what it covers.

## Writing rules

- **French everywhere**, with accents on capitals too ("PRÊT" (ready), "ÉCRAN" (break)). The terms that presenters say as they are stay in English or as they are:
  *playlist*, *cartwall*, *cart*, *jingle*, *voice track*, *LOG*.
- **Capitals are reserved** for states, modes and on-air buttons: ON AIR, PLAY NEXT, PLAY, FADE, STOP, ON, PFL, AUTO, ASSIST,
  LIVE. Everything else is in sentence case ("Enregistrer" (Save), "Supprimer définitivement" (Delete permanently)).
- **An item is named "Artiste — Titre"** (artist — title, with an em dash), or the title alone if it has no artist.
- **Times**: time of day "13:21:00", duration "3:14" ("1:02:50" beyond one hour), offset "+0:12" / "−1:30", remaining time
  "−3:03" then "−7.9" under 10 s, hundredth-of-a-second precision "2:35.12" reserved for the cue and mix editors.

## Markers of a file

| Notion | On screen (French) | Technical term | Letter in the cue editor |
|---|---|---|---|
| First audible moment | **début** (start) | cue-in | I |
| Last useful moment | **fin** (end) | cue-out | O |
| Point where the next item starts | **enchaînement** (segue) | segue | S |
| End of the intro (you can talk until then) | **fin d'intro** (end of intro); countdown "INTRO 0:07" on the deck | ramp | N |
| Start of the final part | **outro** | outro | R |
| Teaser passage of a track | **extrait** (hook) (début, fin d'extrait: start, end of hook) | hook | H / J |
| Loop of a bed, anchor point | **boucle** (loop), **ancre** (anchor) | loop, anchor | L / A |
| Gradual lowering | **fondu** (fade) (de sortie, d'entrée: fade-out, fade-in); the on-air button stays **FADE** | fade | F |
| Perceived level (EBU R128) | **sonie** (loudness) ("−14 LUFS") | loudness | — |

## Item kinds

| Badge | Name | Note |
|---|---|---|
| MUS | Musique (music) | the only items drawn by the filler and the fallback |
| JIN | Jingle | imaging |
| PUB | Pub (ad) | spots, placed by the campaigns |
| INFO | Info (news) | news flashes, bulletins |
| VT | Voice track | the presenter's voice recording, an item like any other |
| TAPIS | Tapis (bed) | bed, can loop |
| EXTR | Extraits à venir (upcoming hooks) | item assembled on the fly with the hooks of the next tracks |
| FLUX | Flux (stream) | a relayed URL (external live feed) |
| CMD | Commande (command) | a list of actions run when its turn comes |

In the library, **Identifiant** (station ID) and **Virgule sonore** (sweeper) are added. The colour of a kind is always carried by a labelled badge
and a 3 px line, never by colour alone.

## Scheduling

| Word | What it is |
|---|---|
| **LOG** | The programme of a day, hour by hour, generated in advance. |
| **Liste** (list) | An airing list: the main list, or a separate list (ad break PUB15, PUB45). |
| **Écran** (break) | A separate list copied into the hour ("Écran pub H15" (H15 ad break)); clock kind "Écran (liste séparée)" (break (separate list)). |
| **Spots** | The ads reserved by the campaigns, placed by the slot "Spots (bloc pub)" (spots (ad block)). |
| **Horloge** (clock) | The template of an hour: a series of slots. |
| **Créneau** (slot) | A clock line: drawn track, fixed item, sequence block, time marker, filling, spots, upcoming hooks, break. |
| **Séquence musicale** (music sequence) | Per block, the order of categories to draw in a loop (the "colour" of the hour). |
| **Grille** (weekly grid) | The assignment of a clock + sequence to the 168 hours of the week, with rotations and exceptions. |
| **Règles** (rules) | The separations (artist, title, file, album) and the relaxing of the draw. |
| **Générer / régénérer** (generate / regenerate) | Produce the hours of the LOG; redo a period that was already generated. |
| **Numéro de tirage** (draw number) | The value that makes a generation reproducible (under "Avancé" (Advanced)). |
| **Heure fixe / souple** (fixed / soft time) | H: starts on time and cuts what precedes; S: waits for the end of what is playing, never before its time. |
| **Top** | The start of an hour ("top 16:00:00"). |
| **Trou / débordement / écart** (gap / overrun / offset) | Ends too early, ends too late, signed value of the difference. |
| **À corriger · à vérifier · info** (to fix · to check · info) | The three severities of a scheduling conflict. |
| **Chargée** (loaded) | An hour already moved into the on-air playlist: it is no longer regenerated. |

## On air and operations

| Word | What it is |
|---|---|
| **Pré-écoute** (headphone preview; button **PFL**) | Listening on headphones, on an output that is never the air. |
| **Piges** (air-check recordings) | The recording of the air, one MP3 file per hour, on the server. |
| **Historique de diffusion** (airing history) | What actually aired (the as-run), the source of the royalty reports. |
| **Télécommande / studio local** (remote control mode / local studio mode) | The server plays and the studio app drives it / the studio app plays on its sound card. |
| **Verrou d'antenne** (on-air lock) | The rule "only one source holds the air at a time". |
| **Bouche-trou** (filler) | The music added by the automation to fill a gap before a fixed time. |
| **Secours** (fallback) | The music restarted by the server after a silence on the air. |
| **Prise** (take) | A recording of a voice track. |
| **Voix posée** (voice-over) | A voice over an item ("Voice track pendant…" (Voice track during…)). |
| **Baisse** (ducking) | What plays under a voice goes down by a few dB (down, back up). |
| **Thème** (theme) | The look of the studio app: the original theme, or a custom theme (Paramètres › Apparence et accessibilité: Settings › Appearance and accessibility). |
| **Console, fader, voie ON** (console, fader, channel ON) | The DHD RM2200D console; a fader "on air" is open with its channel ON. |

## Accounts

| Word | What it is |
|---|---|
| **Compte** (account) | A person; they sign in to the studio app and to the web administration with it. |
| **Droit** (permission) | An action allowed or denied, per category of functions, for all stations or for one. There is no ready-made role. |
| **Super administrateur** (super administrator) | An account that has all permissions, everywhere. |

See [Accounts and permissions](../administration/comptes-droits.md).
