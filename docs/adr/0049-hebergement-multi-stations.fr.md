# ADR-0049 — Un serveur héberge toutes les stations actives de sa base

[English](0049-hebergement-multi-stations.md) · **Français**

**Date** : 2026-11-04 · **Statut** : accepté · **Contrat** : 1.15 · **Complète** ADR-0008 (verrou d'antenne), ADR-0013 (encodeurs),
ADR-0042 / ADR-0043 (Kubernetes, chart Helm), ADR-0044 (administration web), ADR-0048 (synchronisation).

## Contexte

- « L'administration peut servir à plusieurs radios, et tout doit être géré automatiquement : déploiement, Icecast… »
- Jusqu'ici un processus `radio-server run <code>` (ou `RADIO_STATION`) ne tenait qu'**une** station : un seul `StationRuntime`, et l'API
  répondait 404 « station non tenue par ce serveur » pour les autres. L'administration permettait de créer des stations en base, mais rien ne
  les faisait tourner : une station créée sur le déploiement de démonstration affichait « SERVEUR PERDU » sur le poste.
- Un déploiement Kubernetes par station (un chart, une base, un Icecast, un ingress chacun) ne se gère pas « automatiquement » depuis
  l'administration : il faut un humain et `helm` pour chaque nouvelle radio.
- Contraintes : le moteur temps réel n'alloue ni ne verrouille sur le thread de rendu ; une station en panne ne doit pas couper les autres ;
  `run <code>` doit rester exactement ce qu'il est ; aucun chemin d'une station déjà installée ne bouge.

## Décision

### Hébergement
- **Deux modes** dans le même binaire :
  - `single` : `run <code>` ou `RADIO_STATION` — une station, comportement d'avant (la station tenue ne dépend pas de son activation, les
    autres répondent `station_not_hosted`, `--gpio` et `--console` s'y rattachent) ;
  - `all` / `list` : `run --all`, ou `RADIO_STATIONS=*` (ou `A,B`) — toutes les stations actives de la base (ou cette liste).
  - Ordre de lecture : `run <code>`, puis `--all`, puis `RADIO_STATIONS` non vide, puis `RADIO_STATION`. Un déploiement existant ne définit
    jamais `RADIO_STATIONS` : il reste en mode une station.
- **Un `StationHost` par station** : son propre `AudioEngine` (horloge logicielle, bus ON AIR), service d'antenne et verrou, moteur d'actions,
  encodeurs, Stereo Tool, silence et sécurité d'antenne, logger de piges, santé, chargement du log, génération automatique, purge des voice
  tracks, et sa boucle de fond. C'est le contenu de l'ancienne boucle de `run`, déplacé tel quel ; le mode une station l'utilise aussi.
  Aucune station n'attend une autre : rien n'est partagé sur le chemin temps réel.
- **`StationHostManager`** (mode plusieurs stations) relit la table des stations toutes les 3 s, et tout de suite quand ce processus crée,
  modifie ou supprime une station (signal en mémoire `StationChanges`, levé par `StationAdminService`). Une création faite par la ligne de
  commande dans le pod (autre processus) est donc vue en quelques secondes, sans dépendre d'un poste connecté (ADR-0048 ne lit sa table que
  quand un poste écoute, et une station créée n'a encore aucune version).
  - créée ou activée → démarrée à chaud ; désactivée → arrêtée proprement (WebSocket fermé, moteur arrêté : position notée, encodeurs
    fermés, verrou d'antenne rendu) ; supprimée → arrêtée puis effacée ;
  - limite **`RADIO_MAX_STATIONS`** (10) : au-delà, la station reste **en attente** avec la raison et démarre dès qu'une place se libère ;
  - une station qui ne démarre pas reste **en erreur** avec la raison (l'exception du démarrage), sans bloquer les autres ; pas de nouvel
    essai automatique : l'administration le demande (bouton Réessayer, `POST /api/stations/{code}/retry`), ou une désactivation puis
    réactivation ;
  - une station dont la santé reste « en panne » (horloge audio figée) 60 s est redémarrée seule ; `/healthz/live` et le watchdog systemd ne
    signalent le processus en panne que si **toutes** ses stations le sont.
- **États** (contrat 1.15) : `onAir`, `starting`, `stopping`, `stopped`, `pending`, `error`, avec `stateReason` en français.
- **API** : chaque point d'entrée d'antenne `/api/stations/{code}/…` et le WebSocket `/ws/stations/{code}` trouvent le runtime par code
  (`IStationHosting.Get`). Un `WsHub` par station, créé à son démarrage, fermé (1001 `station_not_hosted`) avant son arrêt. Le 404 d'une
  station dont l'antenne ne tourne pas ici porte le code stable `station_not_hosted`, que le poste distingue d'une panne.

### Fichiers par station
- Piges (`RADIO_LOGGER_ROOT/<CODE>`), voice tracks (`RADIO_VT_ROOT/<CODE>/…`) et presets Stereo Tool (`RADIO_STEREOTOOL_DIR/<CODE>`) étaient
  déjà rangés par code : rien ne change pour une station déjà installée.
- Médiathèque : les racines de scan restent en base, par station. En mode plusieurs stations, une station **sans aucune racine** reçoit
  `RADIO_MEDIA_ROOT/<CODE>` (créé, musique, récursif). Une station qui a déjà une racine n'est jamais touchée : la station installée en mode
  une station garde la sienne, même si c'est `/srv/audio` tout entier.
- Isolation : une racine ne peut être ni celle d'une autre station, ni couvrir des fichiers déjà indexés par une autre station (refus clair,
  ligne de commande comprise) ; le scan et la surveillance d'une racine sautent les racines d'autres stations rangées dessous
  (`/srv/audio/AUTRE` sous le `/srv/audio` de la station installée) : ni indexées deux fois, ni marquées manquantes.

### Icecast maison
- Variables `RADIO_ICECAST_HOST`, `RADIO_ICECAST_PORT` (8000), `RADIO_ICECAST_SOURCE_PASSWORD`, `RADIO_ICECAST_SOURCE_USER` (source),
  `RADIO_ICECAST_PUBLIC_URL`, remplies par le chart quand `icecast.enabled`.
- Au démarrage de chaque station hébergée (dans les deux modes), si elle n'a encore **aucune sortie vers cet Icecast** (même hôte, ou son nom
  complet, et même port) **ni vers son point de montage**, une sortie « web » MP3 128 kb/s vers `/<code en minuscules>` est créée
  (« web-auto » si le nom est pris). Une sortie réglée à la main n'est jamais modifiée. La sortie créée ici, tant que personne ne l'a
  retouchée (date d'enregistrement notée dans `icecast.autoEncoder:CODE`), suit un changement d'hôte, de port ou de mot de passe ; supprimée,
  elle revient au démarrage suivant (la désactiver pour s'en passer).
- Adresse du flux d'une station : `RADIO_ICECAST_PUBLIC_URL` + le point de montage de sa première sortie active vers l'Icecast maison.

### Stereo Tool
- Mode une station : inchangé (`RADIO_STEREOTOOL_CMD` active le traitement).
- Plusieurs stations : `RADIO_STEREOTOOL_CMD` ne donne que le binaire ; chaque station s'active à part (`stereotool enable CODE`,
  administration), environ deux cœurs par instance ; port d'interface par défaut `8091 + id − 1` (un par station), passé par le mandataire
  de l'API. L'ingress Stereo Tool direct du chart ne vise qu'un port : en mode plusieurs stations, seul un administrateur sans restriction
  de station y entre.

### Suppression d'une station
- Administration (code tapé en confirmation) ou `DELETE /api/stations/{code}?confirm=CODE`. La station s'arrête d'abord ; puis, dans une
  transaction, toutes ses lignes quittent la base, enfants d'abord (sans compter sur une cascade : catégories et dossiers auto-référencés,
  SQLite) ; refusée tant qu'un serveur ou un studio tient son verrou. Les **fichiers** ne sont jamais effacés. L'audit garde ses lignes.

### Chart Helm
- `station.mode: single|all` (`single` par défaut : rendu inchangé), `stations.max`, `stations.codes`.
- Icecast : variables `RADIO_ICECAST_*` (mot de passe par le Secret), `<sources>` porté à `stations.max + 1` en mode all, `fileserve`
  désactivé ; checksum du pod Icecast limité à ce qui change `icecast.xml` (publier l'ingress ne coupe pas les auditeurs).
- `icecast.ingress` : flux public `https://<host>/<code>` ; chemins exacts (`mounts`, ou celui de `station.code` en mode single), ou en mode
  all l'expression régulière `/[a-z0-9][a-z0-9_-]*$` (ancrée en tête par le contrôleur ; Kubernetes refuse un chemin qui ne commence pas par `/`) (ingress-nginx ou NGINX Inc) : ni `/admin/…`, ni `*.xsl`, ni `/`. Nom réglable pour
  reprendre un Ingress existant sans coupure.

## Conséquences
- Un seul pod pour plusieurs radios : une nouvelle radio se crée dans l'administration, démarre seule, reçoit son flux et son dossier.
  Les ressources du pod se dimensionnent pour toutes (un moteur, un encodeur par sortie, le logger : environ 0,2 à 0,3 cœur par station
  sans Stereo Tool, à mesurer) ; la limite protège le nœud.
- Toutes les stations d'un pod s'arrêtent ensemble à un `helm upgrade` ou un redémarrage du pod (Recreate) ; une station seule s'arrête et
  redémarre sans toucher aux autres.
- Le poste (contrat 1.15) peut distinguer « station arrêtée / en attente / en erreur » d'une panne du serveur (`station_not_hosted`,
  `GET /api/stations`) au lieu d'afficher « SERVEUR PERDU ».
- Pas de changement de schéma : aucune migration.
- Le WebSocket termine maintenant toujours sa fermeture (avant : la lecture annulée abandonnait la connexion sans trame de fermeture, à
  l'arrêt du serveur comme à l'arrêt d'une station).


## Complément du 2026-11-05 : la clé de `PlaylistEntries`, et une écriture refusée ne bloque plus la file

**Constat.** Banc SQLite à 3 stations : « Base de données DÉGRADÉ, 7 écriture(s) en attente », resté affiché, base en parfaite santé. Reproduit par un test (`Two_stations_can_number_their_lines_alike_in_one_database`), joué aussi sur une vraie MariaDB 10.11 : **ce n'est pas propre à SQLite**.

**Cause.** Chaque playlist numérote ses lignes (`Playlist.NewId`, repris après le plus grand identifiant de la station), mais la clé primaire de `PlaylistEntries` ne portait que sur `Id`. Dès que deux stations utilisent le même numéro, la ligne de la seconde est refusée (doublon). `DurableWriter` gardait toute opération en échec en tête de file : plus rien ne passait pour cette station, ni playlist, ni as-run, ni incidents, et un redémarrage perdait la file. L'état disait « base dégradée », l'alerte « Base de données injoignable » suivait. La file ne repartait que le jour où l'autre station purgeait sa ligne de même numéro.

**Décisions.**
- **Clé `(StationId, Id)`** : migration `PlaylistEntryStationKey` (MariaDB ; SQLite : table recopiée par `migrate`, lignes et index compris). **Indispensable** : l'autre solution, sans migration, était de réserver une plage d'identifiants à chaque station. Écartée parce que `SecoursPlayout` et `PlaylistStore` avancent leur compteur un par un jusqu'au plus grand identifiant lu (`while (NewId() <= maxId)`) : avec des identifiants de l'ordre de 2^40, un secours d'une version antérieure, qu'on ne relance pas avec le serveur (`secours.image.tag`), resterait figé des heures à la première coupure. La migration, elle, ne change aucun identifiant : un secours plus ancien lit les mêmes lignes de la même façon, sans lecture suivie.
- **Une écriture que la base refuse n'attend plus indéfiniment.** Doublon, clé étrangère, colonne obligatoire, valeur hors bornes, ligne disparue (`DbErrors.IsRefusedWrite`) : trois essais rapprochés, puis écartée, écrite en erreur au journal avec sa nature, comptée dans le contrôle de santé « Base de données » (« ok, 1 écriture(s) refusée(s) »). Ce n'est pas une panne : l'état reste à jour, pas d'alerte. Tout le reste (coupure, délai, verrou, disque plein, lecture seule) continue d'attendre sans limite de temps : rien n'est perdu pendant une vraie panne.

**Limite.** Les écritures restées en file avant le correctif sont perdues au redémarrage qui l'installe : as-run et incidents de la station bloquée, depuis le blocage.
