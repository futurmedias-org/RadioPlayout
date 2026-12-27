# Événements, actions, flux et commandes

[English](evenements-actions.md) · **Français**

Un seul moteur d'actions réagit à tout : une heure (événement), un bouton, une touche, un GPIO, un appel d'API, la fin d'un élément, un
silence. Il insère des éléments, des écrans, des extraits, change de mode. Deux natures d'éléments spéciales s'y ajoutent : le **Flux**
(une URL relayée) et la **Commande** (une liste d'actions jouée comme une ligne).

## Les actions

| Action | Effet |
|---|---|
| `InsertMedia` | Insère un élément (par `id=` ou `file=`) en tête, en suivant ou en fin ; Normal, heure fixe ou souple à l'heure nominale ± décalage. |
| `InsertFromSource` | Insère les N éléments les moins récemment diffusés d'une catégorie ou d'un dossier. |
| `InsertList` | Insère l'heure planifiée d'une liste séparée (écran pub) : `InsertList list=PUB15 timing=Hard offset=900`. |
| `InsertHook` | Insère des extraits à venir (voir plus bas) : `InsertHook count=3`. |
| `PlayNext`, `Fade`, `Stop`, `SkipNext`, `Resume` | Transport de l'antenne (non concernés par le verrou AUTO quand ils viennent d'une action programmée). |
| `SetMode` | AUTO, ASSIST ou LIVE. |
| `TriggerCart`, `StopCarts` | Cartwall (studio seulement). |
| `Log` | Écrit dans le journal ; Warning et Error deviennent des incidents. |
| `RunList` | Exécute une liste d'actions nommée (profondeur bornée, boucles refusées). |

Syntaxe texte : `InsertMedia id=12 timing=Hard; PlayNext`. Les listes s'exportent en XML versionné.

## Les déclencheurs

| Déclencheur | Clé |
|---|---|
| Time | un événement planifié (une fois, quotidien, hebdomadaire ; heures, minutes, seconde, plage de dates) |
| Button, Hotkey | un bouton ou une touche |
| Gpio | `périphérique:broche:up` ou `:down` (boîtier série USB), ou `dhd:fader:3:open` (console DHD) |
| Rest | `POST /api/stations/{code}/triggers/Rest/{clé}` (pupitre IP, règle « déclencheur serveur » de la console) |
| ItemStart, ItemEnd | `*`, une nature, ou `id:N` |
| Silence, Startup, ModeChanged | la sécurité d'antenne, le démarrage du serveur, un changement de mode |

## Les règles du moteur

- **Planification en heure locale** de la station, calcul en UTC : une heure inexistante (passage à l'heure d'été) est sautée, une heure
  ambiguë tirée une fois.
- **Avance** (`--lead`) : les actions partent avant l'heure nominale ; une insertion à heure fixe garde **l'heure nominale** comme heure fixe.
- **Jamais de double tir, jamais de rejeu tardif** : un événement raté de plus de 60 s devient un incident, pas une exécution à contretemps
  (un flash de 10 h lancé à 10 h 12 est pire que rien).
- **Chaque action est isolée** : une erreur est écrite, les suivantes s'exécutent, rien ne coupe le son.
- Définitions en base, relues toutes les 60 s par le serveur ; import / export XML complet par station.

## En ligne de commande

```bash
radio-server event add RADIO "Top horaire" --hourly 0 --lead 120 --actions "InsertMedia id=7 position=Top timing=Hard; InsertFromSource category=4 count=2"
radio-server event add RADIO Journal --at 07:00:00 --days semaine --actions "..."
radio-server event test RADIO Journal                 # les 5 prochaines occurrences
radio-server event list RADIO
radio-server event export RADIO events.xml
radio-server event import RADIO events.xml --replace
radio-server binding add RADIO ItemEnd News --actions "SetMode mode=Auto"
radio-server binding add RADIO Startup "*" --actions "Resume"
radio-server binding add RADIO Gpio pupitre:3:up --actions "PlayNext"
radio-server actionlist add RADIO Habillage --actions "..."
```

GPIO série : `run --gpio "COM3:9600:pupitre;/dev/ttyUSB0:115200:regie"` (lignes tolérantes `GPI 3 ON`, `3:1`, `I3+`…), reconnexion
automatique si le port disparaît.

## Extraits à venir

L'élément « Extraits à venir » joue l'extrait (le hook) des N prochains titres, enchaînés avec un fondu de 1 s : le « dans un instant » se
fabrique tout seul.

- Chemin `hook:N` (N = 1 à 10, 3 par défaut), durée nominale 8 s × N pour le backtiming.
- Monté par FFmpeg **au préchargement**, hors du thread audio, avec les N prochains titres en attente qui ont un extrait ; la note de la
  ligne dit « extraits : titre A · titre B ».
- Pas prêt à temps, pas de FFmpeg, pas de titre porteur d'extrait : **sauté avec un incident**, jamais de silence.
- Trois portes : créneau d'horloge « Extraits à venir », action `InsertHook count=3`, `InsertMedia file=hook:3` (aussi depuis un cart par
  `TriggerCart`).

## Flux

Un élément **Flux** relaie une URL (`http(s)://`, `icecast://`, `srt://`, `rtmp://`, `rtsp://`, `udp://`) par FFmpeg : direct extérieur,
relais d'une autre antenne.

- Reconnexion automatique (5 s), délai de lecture borné, pas de déplacement dans un direct.
- **Durée nominale** pour le backtiming (60 min par défaut) ; si le flux tombe, l'élément se termine et la suite de la playlist reprend
  d'elle-même ; la surveillance du silence couvre le reste.

```bash
radio-server stream add RADIO "Direct extérieur" http://<encodeur>:8000/live --duration 1800 --category FLUX
```

## Commande

Un élément **Commande** est une liste d'actions jouée comme une ligne de playlist : 0 s de backtiming, jamais dans un player. Elle
s'exécute **quand son tour vient** : au départ de l'élément qui la suit (l'enchaînement est conservé), à la fin du précédent sinon, avant
PLAY NEXT si elle est en tête, ou à son heure fixe. Ses erreurs sont des incidents.

```bash
radio-server command add RADIO "Écran H15" --actions "InsertList list=PUB15; PlayNext"
```

Flux et commandes sont des éléments de médiathèque ordinaires (créneau Élément fixe, `InsertMedia id=…`, cartwall). Les commandes
mAirList (scripts `.mls`) et ses flux sans URL sont importés **désactivés** : ils sont à recréer en actions.

Décisions : [ADR-0012](../../adr/0012-evenements-et-actions.fr.md), [ADR-0029](../../adr/0029-extraits-a-venir.fr.md),
[ADR-0030](../../adr/0030-flux-et-commande.fr.md), [ADR-0016](../../adr/0016-api-rest-websocket-securite.fr.md) (GPIO).
