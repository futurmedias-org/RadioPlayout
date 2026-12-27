# ADR-0030 — Éléments « Flux » et « Commande » dans la playlist

[English](0030-flux-et-commande.md) · **Français**

**Date** : 2026-09-22 · **Statut** : accepté · **Origine** : analyse d'une base mAirList de production

## Contexte
La base de la station pilote contient quatre éléments `Stream` (flux Liquidsoap relayés) et treize éléments `Command` (commandes d'écran) : chez
mAirList, une ligne de playlist peut être une URL relayée ou une liste d'actions exécutée quand son tour vient. Chez nous, une ligne
était toujours un fichier.

## Décision
- **Flux** : `ItemKind.Stream`, le chemin est l'URL (`http(s)://`, `icecast://`, `srt://`, `rtmp://`, `rtsp://`, `udp://`). Le décodeur
  FFmpeg accepte les URL sans vérifier de fichier, ajoute la reconnexion automatique (`-reconnect`, 5 s max) et un délai de lecture borné ;
  aucun seek dans un direct. La ligne porte une **durée nominale** (backtiming, 60 min par défaut, réglable) et se termine plus tôt si le
  flux tombe : fin de décodage → fin d'élément → **la suite de la playlist reprend d'elle-même** (reprise après trou), la surveillance du
  silence (ADR-0015) couvrant le reste. L'automation n'exige jamais que le chemin d'un flux existe sur disque.
- **Commande** : `ItemKind.Command`, chemin `command:<texte d'actions>` (syntaxe des listes d'actions, ADR-0012). Jamais chargée dans un
  player, **0 ms de backtiming**. Elle s'exécute **quand son tour vient** : au départ de l'élément qui la suit (segue conservé : l'automation
  arme le prochain élément jouable), à la fin de l'élément précédent s'il n'y a pas de suivant armé, avant un lancement manuel
  (`PlayNext`) si elle est en tête, ou à son heure fixe si elle en porte une (l'antenne ne bouge pas). Les actions passent par le moteur
  d'actions de la station (`AutomationEngine.CommandRunner`, branché sur `StationActionsRunner`) ; elles courent hors du tick, leurs
  erreurs deviennent des incidents. Sans exécuteur (poste sans moteur d'actions) : sautée avec un incident écrit.
- **Deux objets de médiathèque** : `stream add <station> <nom> <url> [--duration 3600] [--category CODE]` et `command add <station>
  <nom> --actions "…" [--category CODE]` créent des `MediaItem` (Kind Flux / Commande) sélectionnables comme n'importe quel élément :
  créneau `Item` d'horloge, `InsertMedia id=…`, médiathèque, cartwall. Le scanner ne les touche pas (aucune racine ne contient une URL).
  `InsertMedia file=http://…` et `InsertMedia file=command:…` créent la ligne sans passer par la médiathèque.
- **Affichage** : types `FLUX` et `CMD`, pastilles « Flux » et « Commandes » dans la médiathèque.

## Écarté
- **Détection de silence propre au flux** dans le player : la reconnexion FFmpeg + la fin d'élément + la surveillance du silence de la
  station suffisent ; un détecteur par player doublerait le chemin RT pour le seul cas des flux.
- **Exécuter une commande dès qu'elle devient « suivante »** : trop tôt (dès le départ de l'élément précédent) ; l'exécution au départ de
  l'élément suivant est le moment que l'opérateur attend en la plaçant là.
- **Arrêter l'antenne quand une commande est sautée** : une commande absente ne justifie jamais un silence ; l'incident suffit.

## Conséquences
- Contrat : `ItemKind.Stream = 9`, `ItemKind.Command = 10` (compatibles). `PlaylistEntry.IsCommand / CommandText / IsStream / IsUrlPath`,
  `CommandEntry`, `StreamEntry`. `FfmpegDecoderFactory.IsUrl`.
- `AutomationEngine.CommandRunner`, `RunCommandsBefore`, `RunLeadingCommands`, `RunCommandEntry` ; préchargement et vérification de
  fichier ignorés pour les commandes et les flux.
- Serveur : `ServerActionHost` crée directement les lignes `command:` et URL ; `Program` branche le `CommandRunner` ; CLI `stream add`,
  `command add`. Client : types `FLUX` / `CMD`, pastilles.
- Tests : moteur (commande exécutée au départ du suivant, en tête avant PlayNext, sautée sans exécuteur), modèle, fabrique FFmpeg.
