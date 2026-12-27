# Mise en antenne : checklist

[English](mise-en-antenne.md) · **Français**

À cocher dans l'ordre, de l'installation à la bascule. Chaque ligne se vérifie par la commande ou l'observation indiquée : rien n'est
« supposé ». Présentation du produit et démarrage rapide : [README](../../../README.fr.md) ; variables d'environnement :
[configuration.md](../../configuration.fr.md) ; installation sur Kubernetes : [kubernetes.md](../../kubernetes.fr.md).

**Conventions de ce document** : station de code `RADIO` nommée « Ma radio », fuseau `Europe/Paris`, médiathèque sous `/srv/audio`,
adresse publique `radio.example.org`. Remplacer par les valeurs de la station.

Les commandes `radio-server …` se lancent **dans le conteneur du serveur**. Pour les écrire telles quelles :

```bash
# Docker Compose (dans deploy/docker/)
alias radio-server='docker compose exec radio-server /app/radio-server'
# Kubernetes (release « radio-server » dans l'espace de noms « radio », voir docs/kubernetes.md)
alias radio-server='kubectl -n radio exec -i deploy/radio-server -c radio-server -- /app/radio-server'
```

Journal du serveur : `docker compose logs -f radio-server` ou `kubectl -n radio logs -f deploy/radio-server -c radio-server`
(`RADIO_LOG_FORMAT=json` : une ligne JSON par événement, voir [configuration.md](../../configuration.fr.md)).

## Prérequis

- **Calcul** : 2 cœurs réservés et 2 Go de mémoire pour le serveur ; 4 cœurs avec Stereo Tool intégré. MariaDB : 0,25 cœur et 512 Mo à
  1 Go. Sous Kubernetes, **pas de limite CPU** sur le serveur (le quota CFS étrangle le thread audio par rafales : overruns sur le flux).
- **Horloge** synchronisée (NTP) sur l'hôte ou les nœuds : les heures fixes partent à la seconde. Le fuseau d'antenne est celui de la
  station en base (`station add … --tz`), pas celui de la machine.
- **Base** : MariaDB 10.11, jeu de caractères `utf8mb4` (intégrée au Compose et au chart, ou base externe).
- **Stockage** :
  - volume de données `/var/lib/radio-server` : piges (logger d'antenne), voice tracks, flux de mise à jour des postes, certificat TLS
    auto-signé, presets et licence de Stereo Tool. À sauvegarder avec la base ;
  - médiathèque montée sous `/srv/audio` (disque local, NFS, SMB), **au même chemin** que celui déclaré en base par `root add` ; en
    écriture pour l'utilisateur du conteneur (UID / GID 999) si les postes y ajoutent des fichiers.

  Encombrement des piges (MP3 à débit constant, une heure par fichier, 30 jours de rétention par défaut, minimum légal en France) :

  | Qualité | Une heure | 30 jours |
  |---|---|---|
  | 64 kb/s (voix) | ≈ 29 Mo | ≈ 21 Go |
  | 128 kb/s (défaut, recommandé) | ≈ 58 Mo | ≈ 41 Go |
  | 192 kb/s | ≈ 86 Mo | ≈ 62 Go |
  | 320 kb/s (maximum) | ≈ 144 Mo | ≈ 104 Go |

  Avec le [stockage S3 des piges](../../administration-web.fr.md#stockage-s3-des-piges), le disque ne garde que la conservation locale (48 h par défaut, soit ≈ 2,8 Go à 128 kb/s). Gardez de quoi tenir une panne du service de plusieurs jours : une heure attend sur le disque tant qu'elle n'est pas partie, et le logger s'arrête sous 2 Go libres. Le bucket garde la rétention entière.

- **Réseau** : API (REST, WebSocket, `/updates/`) joignable par les studios seulement (8443 en HTTPS sous Compose, ou l'Ingress sous
  Kubernetes) ; interface web de Stereo Tool (8091, sans mot de passe) **jamais** exposée directement ; sortie vers les serveurs Icecast /
  SHOUTcast de diffusion, et vers le service S3 des piges s'il est utilisé.

## Installation

- [ ] **Docker Compose** (une machine, petites stations) : `deploy/docker/`, démarrage en cinq minutes décrit dans le [README](../../../README.fr.md).
- [ ] **Kubernetes** (production) : chart Helm `deploy/helm/radio-server`, guide complet dans [kubernetes.md](../../kubernetes.fr.md) (base intégrée
  ou externe, médiathèque, Ingress et TLS, NetworkPolicy, Stereo Tool, Icecast de contrôle).
- [ ] Schéma à jour : `radio-server migrate` → « Schema pret (0 migration(s) en attente) » (fait à chaque démarrage par le service `init`
  de Compose et par le conteneur d'initialisation du chart).
- [ ] Station créée : `radio-server station add RADIO "Ma radio" --tz Europe/Paris --if-missing`, puis `radio-server station list` (Compose
  et le chart la créent au premier démarrage).
- [ ] Compte de départ : `RADIO_ADMIN_PASSWORD` fixe le mot de passe initial d'`admin`, super administrateur, quand la base n'a aucun compte (jamais écrit
  au journal) ; sans lui, le serveur en tire un au sort et l'écrit **une fois** au journal (« Aucun compte : administrateur « admin » cree
  avec le mot de passe … »). Le changer : `radio-server user set admin --password '…'`.
- [ ] Comptes studio : page Comptes de l'administration web, ou `radio-server user add julie --allow 'antenne.*@RADIO,mediatheque.voir@RADIO,mediatheque.ecouter@RADIO' --password '…'`. Un compte neuf n'a aucun droit ; les droits se règlent par catégorie, droit par droit et par station ([ADR-0059](../../adr/0059-droits-par-compte.fr.md)). `--role host --stations RADIO` reste accepté par les anciens scripts : il écrit les règles de cet ancien rôle.
- [ ] Code par téléphone (ADR-0056, `RADIO_TOTP`, actif par défaut) : à sa première connexion par mot de passe, poste comme administration web, chaque compte relie une appli de son téléphone,
  instructions à l'écran. Prévenez les studios. Notez où sont les codes de secours d'au moins un super administrateur ; sinon `radio-server user totp-reset <compte>` sur le serveur. Les téléphones reliés sont chiffrés avec `RADIO_SECRETS_KEY` (ou `secrets.key`) : à sauvegarder à part de la base ; sans elle, tous les comptes sont à réinitialiser.

## Accès des postes et TLS de l'API (ADR-0039, ADR-0042)

- **Kubernetes** : TLS terminé à l'Ingress avec un certificat public (cert-manager) et `RADIO_API_TLS=off`. Les postes se connectent à
  `https://radio.example.org`, sans port ; un certificat valide est accepté sans épinglage et son renouvellement est transparent.
  `RADIO_TRUSTED_PROXIES` désigne le réseau du contrôleur d'Ingress (adresse réelle des postes dans l'audit, HTTPS reconnu).
- **Docker Compose** : HTTPS sur 8443 avec un **certificat auto-signé** généré au premier démarrage dans le volume de données
  (`RADIO_TLS_DIR`, défaut `/var/lib/radio-server/tls`). Au premier contact, chaque poste enregistre l'empreinte SHA-256 du certificat
  (confiance au premier contact) et l'affiche dans ses paramètres : la comparer une fois à `radio-server tls fingerprint`. Un poste qui voit
  une autre empreinte refuse la connexion et le dit.
  - Certificat fourni plutôt qu'auto-signé : `RADIO_API_TLS=/chemin/cert.pem` + `RADIO_API_TLS_KEY=/chemin/key.pem`, ou un `.pfx` +
    `RADIO_API_TLS_PFX_PASSWORD`.
  - HTTP en clair (`RADIO_API_PORT`, 8080) : `RADIO_API_HTTP=local` le limite à la boucle locale du conteneur, `off` l'éteint.
  - Renouvellement : `radio-server tls renew`, redémarrer le serveur, puis sur chaque poste « oublier l'empreinte » et se reconnecter.
- **Flux de mise à jour des postes** : le serveur sert sous `/updates/` le contenu de `RADIO_UPDATES_ROOT` (défaut
  `/var/lib/radio-server/updates`, sur le volume de données). Avec `RADIO_UPDATES_SOURCE` (chart : `updates.source.url`), le serveur y reprend seul les versions du poste
  compatibles avec lui (ADR-0055) ; sans source, on les y dépose à la main ([Proposer une version du poste](publication-poste.fr.md)). Les postes s'y mettent à jour seuls, jamais pendant
  l'antenne. Le premier poste s'installe depuis `/admin/telecharger`.

## Médiathèque

- [ ] Médiathèque montée sous `/srv/audio` dans le conteneur ; lecture vérifiée :
  `docker compose exec radio-server ls /srv/audio | head` (ou `kubectl -n radio exec deploy/radio-server -c radio-server -- ls /srv/audio`).
- [ ] Catégories créées **avant** les racines (une racine refuse un code de catégorie inconnu) :
  `radio-server category add RADIO MUSIQUE "Musique" --kind Music`, `radio-server category add RADIO ID "Identifiants" --kind Id`,
  `radio-server category add RADIO PUB "Publicité" --kind Ad`.
- [ ] Racines déclarées et scan complet : `radio-server root add RADIO /srv/audio/musique --kind Music --category MUSIQUE`, puis
  `radio-server scan RADIO` (long sur une grosse médiathèque : tags, empreintes, sonie EBU R128, marqueurs, formes d'onde) ;
  `radio-server stats RADIO` : aucun fichier manquant, analyse faite.
- [ ] Ajout depuis les postes (ADR-0035) : la racine de la catégorie est inscriptible par l'utilisateur du conteneur (UID / GID 999 ;
  sous Kubernetes, `fsGroup` ou options de montage SMB, voir [kubernetes.md](../../kubernetes.fr.md)).

## Migration depuis mAirList (ADR-0032)

Facultatif : reprise d'une base mAirList existante (catégories, médiathèque, marqueurs, masques, règles, séquences, horloges, grille,
écrans, campagnes, historique de diffusion). Les correspondances (dossiers mAirList → natures de catégorie, écrans publicitaires) se
règlent par options ou par fichier de correspondance : [migration-mairlist.md](../../migration-mairlist.fr.md).

1. **Médias** : copier le stockage mAirList sous une racine stable de la médiathèque (`rsync`, `rclone`), par exemple `/srv/audio`.
2. **Base source** : vider les tables utiles de la base mAirList (`mariadb-dump --single-transaction --quick <base> items item_folders
   folders item_cuemarkers item_attributes item_restrictions playlistlog playlist_info folder_config config station_config musictemplates
   musictemplate_assignment templates template_assignment subplaylists item_campaigns item_campaign_entries item_campaign_stations storages`,
   sans la table `playlist`), puis la charger dans une base `mairlist_src` lisible par le compte du serveur (`GRANT SELECT`).
3. **Import à blanc** : `radio-server migrate-mairlist RADIO --source "Server=…;Database=mairlist_src;User=…;Password=…;CharSet=utf8mb4"
   --root /srv/audio --dry-run` ; lire le rapport (compteurs et avertissements, écrit aussi dans `/tmp/migrate-mairlist-<date>.txt` du
   conteneur) : éléments ignorés, commandes et flux désactivés, cases « Special », correspondance appliquée (familles des dossiers,
   écrans). Le dossier commun des stockages mAirList est déduit de la base (`--prefix` pour le forcer) ; `--print-mapping` puis
   `--mapping` pour corriger la correspondance ([migration-mairlist.md](../../migration-mairlist.fr.md)) ; `--no-check-files` si la copie des
   médias n'est pas finie.
4. **Import** : la même commande sans `--dry-run` (relancer = mise à jour, idempotent).
5. **Scan** : `radio-server scan RADIO --keep-metadata` (format, sonie, forme d'onde, fichiers manquants) **sans écraser** les titres et
   artistes curés dans mAirList.
6. **Vérifier** : `program clocks RADIO`, `program sequences RADIO`, `program campaigns RADIO`, `program rules RADIO`,
   `program category-rules RADIO`, puis `program generate RADIO <date> 24` et comparer une journée aux heures mAirList de la même date
   (dossiers aux mêmes positions, durées d'écran, séparations).

## Programmation

- [ ] Règles de rotation : `radio-server program rules RADIO --artist 60 --title 180` ; surcharges par catégorie :
  `radio-server program category-rule RADIO ID --title 0 --artist 0 --track 0 --album 0`.
- [ ] Horloges et grille : `radio-server program demo RADIO` pour partir d'une horloge standard sur toute la grille, puis l'ajuster depuis
  un poste ; relecture `radio-server program clocks RADIO`.
- [ ] Génération d'essai : `radio-server program generate RADIO <yyyy-MM-dd> 24` → aucune erreur, alertes lues et comprises
  (`radio-server program log RADIO <yyyy-MM-dd> <heure>`).
- [ ] Événements et actions (jingle du top horaire, flash, écrans) : `radio-server event list RADIO`, essai à blanc
  `radio-server event test RADIO <nom>`.

### Heures complètes et écrans dans l'heure (compléments ADR-0011 / ADR-0020)

Une heure d'antenne fait **60:00 écrans compris** (−5 s / +10 s). Un écran publicitaire est une **liste séparée** avec sa minute et sa
durée cible : `radio-server program list add RADIO ECRAN15 --name "Écran H15" --minute 15 --target 90`. « Générer » produit d'abord les
écrans (spots réservés par les campagnes, comblés jusqu'à la durée cible), **puis** la liste principale, qui leur réserve leur place.

- **Écran intégré à l'heure** : un créneau d'horloge « Écran (liste séparée) » recopie les lignes de l'écran à sa place dans l'heure
  principale ; l'écran est alors visible d'avance dans la programmation et dans la playlist (bandeau « ÉCRAN H15 · 1:35 »), et son événement
  ne l'insère pas une seconde fois.
- **Écran inséré par événement** : sans créneau Écran, un événement l'insère à sa minute :
  `radio-server event add RADIO "Écran H15" --hourly 15 --actions "InsertList list=ECRAN15"`. Garder ces événements tant qu'une horloge de
  la grille n'a pas ses créneaux Écran : ils ne doublent jamais un écran intégré. Un écran planifié qu'aucun événement n'insère et
  qu'aucun créneau n'intègre est signalé sur l'heure principale (« Écran non inséré »).
- **Contrôle** : `radio-server program log RADIO <date> <heure>` écrit l'écart de l'heure (« +0:04 (ecrans integres : 02:55) ») entre
  −0:05 et +0:10 ; `--list ECRAN15` montre l'heure de l'écran (« INTEGREE a l'heure principale »). À l'antenne, le journal écrit à chaque
  écran « InsertList ECRAN15 : écran intégré à l'heure principale … : pas de seconde insertion ».
- **Régénérer** les heures futures non chargées après un changement d'horloge : `radio-server program generate RADIO <date> <heures>
  --keep-manual` (toutes les listes, écrans d'abord ; `--keep-manual` garde les heures retouchées à la main). Les heures déjà chargées
  dans la playlist ne sont jamais régénérées (« Heure déjà à l'antenne »). Une seule génération à la fois par station : si la génération
  automatique tourne, la commande attend jusqu'à 2 min.

**Génération automatique** (par défaut, rien à régler) : chaque nuit à 03:30 heure locale de la station, toutes les listes de l'heure
suivante à J+14, sans toucher aux heures existantes ; rattrapage au démarrage de `run` si moins de 14 jours sont planifiés ; incident au
poste si la programmation s'arrête dans moins de 7 jours ou si une génération échoue. Réglages à chaud :
`radio-server station set RADIO --auto-generate on --auto-generate-at 03:30 --auto-generate-days 14 --auto-generate-alert 7`, relecture
`radio-server station show RADIO` (`default` rend une valeur par défaut ; `run --no-autogenerate` pour un lancement seulement).

### Bouche-trous et secours (compléments ADR-0011 / ADR-0015)

Un trou avant une heure fixe est comblé par un **bouche-trou** ; un silence d'antenne en AUTO déclenche la **reprise de secours**.
Sources par station, en base, lues à chaque demande (aucun redémarrage) :

- [ ] `radio-server station set RADIO --filler-short COMBLAGES --filler-long default --emergency-category SECOURS` (codes de catégories de
  la station ; `default` ou `-` rend la valeur par défaut : courts aucun, longs « musique de l'heure », secours = longs puis toute la
  musique), puis `radio-server station show RADIO`. Le même résumé est écrit au journal au démarrage de `run` (« Bouche-trous … »). Un code
  inconnu est refusé.
- **Règles** : un trou de 3 à 60 s prend d'abord les comblages courts (tout élément de la catégorie configurée, même de nature Pub), au
  plus juste ; au-delà, la musique de l'heure (catégories musicales du log de l'heure, sinon de son horloge), puis le secours, puis toute
  la musique, plusieurs titres enchaînés jusqu'au top si nécessaire, seul le dernier coupé en fondu. Toujours de la musique hors comblage
  configuré, 7 min au plus par élément, rotation de la station respectée ; jamais une fiche hors diffusion ni une catégorie hors antenne par
  convention de nommage (nom ou code commençant par « > », ou par « Z » suivi d'un séparateur, comme « Z ARCHIVES ») sauf si elle est
  configurée explicitement.
- **Contrôle** : le journal écrit « Bouche-trou (catégorie …, 1 titre) avant l'heure fixe 19:00 : trou de 0:42 », « Secours : 5 titre(s)
  de catégorie de secours … » ; jamais un tapis seul ni une émission d'une heure.

## Diffusion

- [ ] Encodeurs : `radio-server encoder add RADIO principal --kind icecast2 --host icecast.example.org --port 8000 --mount /live
  --password '…' --codec mp3 --bitrate 128`, puis `radio-server encoder test RADIO principal` ; source visible dans l'administration
  Icecast. Les sorties se règlent aussi depuis l'administration web (`/admin`, écran Diffusion, droit `diffusion.sorties` : nom, serveur, point de montage, mot de passe en écriture
  seule, codec, signal traité ou brut, « Tester la connexion »). Icecast de contrôle dans le cluster : option `icecast` du chart.
- [ ] Métadonnées : titre visible dans un lecteur à chaque départ ; export now-playing si besoin
  (`radio-server nowplaying RADIO --json /var/lib/radio-server/nowplaying.json` ou `--webhook <url>`).
- [ ] Logger d'antenne : une pige par heure sous `RADIO_LOGGER_ROOT` (défaut `/var/lib/radio-server/logger/RADIO/<aaaa-MM-jj>/<HH>.mp3`),
  rétention et qualité réglables depuis l'administration web (écran Piges, droit `piges.regler`) ; espace disque suffisant (tableau des prérequis).
- [ ] Piges sur S3, si utilisé (écran Stockage S3 des piges, droit `serveur.stockage`) : **Tester** réussit sur le vrai service ; après une heure ronde, l'objet est dans le bucket et le tableau État indique ce dernier envoi ; une heure effacée du disque s'écoute depuis un poste. Le test de bout en bout sur chaque fournisseur reste à faire ici : le dépôt ne l'essaie que contre un faux service.
- [ ] Relevés de droits : colonnes et formats dans [reporting.md](../../reporting.fr.md).

## Traitement Stereo Tool intégré (ADR-0041)

Stereo Tool tourne **dans** `radio-server` (`stereo_tool_cmd` en tube, supervisé) : s'il s'arrête ou se bloque, les sorties « traité »
passent au **son brut aligné** (fondu de 40 ms), un incident « traitement » est levé et Stereo Tool est relancé ; le flux ne s'arrête
jamais à cause de lui. Activation, bypass, preset STS, licence et interface web se règlent depuis l'administration web (`/admin`, écran
Stereo Tool, droit `traitement.regler`). Désactivé tant
qu'on ne l'active pas.

**Stereo Tool est un logiciel propriétaire (Thimeo), jamais livré avec Radio Playout** : l'exploitant fournit le binaire et la licence.

1. **Binaire** `stereo_tool_cmd` Linux 64 bits (version console de Stereo Tool, site de Thimeo), au choix :
   - dans l'image, à la construction : argument `STEREOTOOL_CMD_URL` (lien du binaire, avec son empreinte SHA-256 si possible) du
     `deploy/docker/Dockerfile`. L'image obtenue contient un logiciel tiers : la garder dans un registre privé ;
   - par un volume monté (option `stereoTool` du chart, ou volume Compose), sans reconstruire l'image.

   `RADIO_STEREOTOOL_CMD` (par exemple `/opt/stereotool/stereo_tool_cmd`) active le traitement au démarrage ; ou
   `radio-server stereotool enable RADIO --cmd /opt/stereotool/stereo_tool_cmd` (à chaud, conservé en base). Contrôle :
   `docker compose exec radio-server /opt/stereotool/stereo_tool_cmd -h` affiche l'aide.
2. **Interface web** (8091 par défaut, sans mot de passe, ouverte sur toutes les interfaces du conteneur) : ne jamais publier ce port.
   L'administration web l'ouvre par le mandataire authentifié de l'API, avec sa session ; sous Kubernetes, la NetworkPolicy du chart n'ouvre les ports qu'au
   contrôleur d'Ingress. `--port 0` : aucune interface.
3. **Preset et licence** (avant ou après l'activation ; aussi depuis l'administration web) : `radio-server stereotool sts RADIO
   /srv/audio/presets/mon-preset.sts` (le fichier est copié sur le volume de données, avec les 9 précédents) ;
   `radio-server stereotool licence RADIO` lit la clé sur l'entrée standard, jamais en argument :
   `docker compose exec -T radio-server /app/radio-server stereotool licence RADIO < licence.txt`. Licence et presets vivent sous
   `RADIO_STEREOTOOL_DIR` (défaut `/var/lib/radio-server/stereotool`), sur le volume de données : ils survivent aux mises à jour.
4. **Activation** : le serveur démarre Stereo Tool sous 2 s, **calibre sa latence** (environ 4 à 5 s, brut aligné en attendant), puis passe
   en TRAITÉ. Défauts de `stereotool enable` : `--port 8091 --delay 2000 --low-latency 0` (ne pas passer `-l`, voir ci-dessous).
5. **Contrôle** : `radio-server stereotool status RADIO` (« Etat (serveur) : TRAITÉ — Traité par Stereo Tool (latence calibrée … ms, marge
   … ms) ») ; journal « latence calibree … ms », ligne OnAir « | traitement TRAITÉ » ; les 20 premières lignes d'erreur de Stereo Tool
   sont au journal.
6. **Sorties** : chacune prend le **traité** (défaut) ou le **brut** (`encoder add … --source traite|brut`, ou depuis l'administration web).

**Latence calibrée** : à chaque démarrage de Stereo Tool (activation, preset, licence, relance), le serveur lui donne 2,4 s de signal de
mesure (silence, balayage 60 Hz → 8 kHz à −14 dBFS, silence) **à la place** du son de l'antenne, retrouve ce balayage dans sa sortie et en
déduit sa latence à l'échantillon. Ce signal ne part jamais vers les sorties (brut aligné pendant ce temps) et la latence ne change plus
pendant l'antenne ; la mesure sur la musique n'est qu'un diagnostic au journal. Stereo Tool est relancé sans couture pour recalibrer si
son entrée sature, si sa sortie déborde ou si le nombre d'échantillons dérive. Balayage introuvable deux fois (preset avec porte de
bruit ?) : incident « Latence de Stereo Tool non calibrée ». `-l` (faible latence) n'est pas passé : Stereo Tool en tube ne prend que
3 à 5 % d'un cœur et le retard de 2 s couvre sa latence.

**Réglages faits dans l'interface web** : ils vivent dans le processus et sont **perdus** au prochain redémarrage de Stereo Tool (nouveau
preset, licence, panne). Les reporter dans un preset : « Télécharger » le preset actif depuis l'administration web (ou `stereotool sts RADIO --export
<fichier>`), modifier, renvoyer.

**Son traité trop fort** : « Niveau de sortie » dans la page Stereo Tool de l'administration, ou `radio-server stereotool reduce RADIO 3`.
Les sorties « traité » baissent de 0 à 24 dB, tout de suite et en fondu court, et le réglage survit aux redémarrages. Il vaut aussi pour le brut qui remplace
Stereo Tool (démarrage, panne, bypass) : ni un clic sur bypass ni une panne n'envoient plus fort à l'antenne. Les sorties « brut » gardent le bus intact.

**En cas de doute à l'antenne** : BYPASS (depuis l'administration web ou `radio-server stereotool bypass RADIO on`) : son brut aligné, Stereo Tool
continue de tourner ; `radio-server stereotool disable RADIO` l'arrête.

## J-7 — Serveur

- [ ] Installation, station, comptes et médiathèque faits (sections ci-dessus) ; `radio-server stats RADIO` sans manquant.
- [ ] Sauvegarde organisée et **restauration testée une fois** : dump MariaDB quotidien (`mariadb-dump --single-transaction radio`) et copie
  du volume de données hors de la machine ou du cluster. Rien n'est livré pour cela : outil de sauvegarde de l'exploitation.
- [ ] Supervision : santé `GET /api/health` (sans authentification : `Ok`, `Degraded` ou en panne, détail par contrôle), incidents
  (silence, flux coupé, logger arrêté, génération en échec) et espace disque du volume de données remontés à l'outil d'alerte.

## J-5 — Programmation et habillage

- [ ] Programmation, écrans, bouche-trous et secours réglés (section « Programmation ») ; 24 h générées sans erreur.
- [ ] Encodeurs, métadonnées, logger vérifiés (section « Diffusion »).
- [ ] Stereo Tool, s'il est utilisé : TRAITÉ, preset et licence enregistrés, BYPASS essayé puis retiré ; test de secours : arrêter le
  processus `stereo_tool_cmd` (`docker compose exec radio-server bash -c 'kill -9 $(pidof stereo_tool_cmd)'`) → SECOURS BRUT puis TRAITÉ sans coupure du flux,
  incident « traitement » visible au poste.

## J-2 — Antenne à blanc

- [ ] Serveur démarré (`run RADIO`) : le journal montre « automation demarree », « API a l'ecoute » et, sous Compose, « API chiffree a
  l'ecoute … empreinte SHA-256 », sans avertissement répété.
- [ ] Santé : `curl -sk https://localhost:8443/api/health` (Compose) ou `curl -s https://radio.example.org/api/health` (Kubernetes) →
  `"status":"Ok"` ; sondes `/healthz/live` et `/healthz/ready` à 200 sur `RADIO_PROBE_PORT` (8081 dans l'image).
- [ ] Empreinte du certificat notée pour les studios (Compose : `radio-server tls fingerprint`).
- [ ] Test de silence : couper la source (playlist vide) → escalade au journal, alerte SILENCE au poste, puis reprise de secours.
- [ ] Chiens de garde des sorties (complément ADR-0013) : un flux connecté qui n'envoie plus rien pendant 5 s est relancé (« Encodeur … :
  BLOQUÉ : aucun octet envoyé depuis 6 s ; relance n° 1 », incident « Flux « … » coupé » puis « rétabli ») ; une source fermée par Icecast
  est reconnectée tout de suite ; une pige immobile 10 s relance le logger. Diagnostic sans vrai Icecast :
  `radio-server encoder listen --port 8001 --strict` (mini Icecast aussi strict que le vrai).
- [ ] Test d'arrêt brutal : Compose, `sudo kill -9 "$(docker inspect -f '{{.State.Pid}}' "$(docker compose ps -q radio-server)")"` →
  Docker relance le conteneur (politique de redémarrage du Compose) ; Kubernetes, `kubectl -n radio delete pod <pod du serveur>
  --grace-period=0 --force` → nouveau pod. L'antenne reprend à l'heure courante.
- [ ] Reprise du titre en cours (complément ADR-0008) : en plein titre, redémarrer proprement (`docker compose restart radio-server` ou
  `kubectl -n radio rollout restart deploy/radio-server`) → le même titre repart à sa position ; journal « Reprise après redémarrage : « … »
  à 2:13 (arrêt de 6 s) », un seul passage dans l'as-run (note « repris après redémarrage »). À moins de 3 s de sa fin, ou si une heure fixe
  est tombée pendant l'arrêt, c'est la suite qui part. Une identité stable (`RADIO_INSTANCE_ID`) évite d'attendre l'expiration du bail.
  Avec le flux de secours (Kubernetes), redémarrer dans les dernières secondes d'un titre : le serveur de retour reprend là où en est la suite
  (« Reprise d'antenne sur « … » à +00:0x (passé pendant l'arrêt : « … ») »), pas au début du titre suivant.
- [ ] Test de coupure de la base : arrêter MariaDB deux minutes (Compose : `docker compose stop mariadb` puis `start` ; Kubernetes : base à 0
  réplique puis 1) → l'antenne continue, `BASE PERDUE` au poste, écritures rejouées au retour sans intervention.
- [ ] 24 h d'antenne à blanc sur un flux de test, écoute par sondage, `radio-server report summary RADIO <j> <j+1>` cohérent.

## J-1 — Postes studio

Côté serveur, il faut :

- [ ] l'adresse que les postes utiliseront (`https://radio.example.org`, ou `https://<serveur>:8443` sous Compose) et, sous Compose,
  l'empreinte du certificat à comparer une fois sur chaque poste ;
- [ ] les comptes studio créés, avec leurs stations ;
- [ ] la version du poste servie par le serveur : `/admin/postes` (installation et mises à jour par `/updates/`) ;
- [ ] si la médiathèque est montée sur une lettre réseau au studio, la correspondance de chemins réglée dans chaque poste.

Sur chaque poste ([Installer le poste](../antenne/installation-poste.fr.md), [Paramètres](../antenne/parametres.fr.md)) :

- [ ] poste installé, nommé, connecté avec le compte du studio, empreinte du certificat comparée s'il est auto-signé ;
- [ ] sorties audio réglées (antenne en studio local, pré-écoute au casque, cartoucheur) et essayées avec **Tester** ; carte son en 48 kHz ;
- [ ] pré-écoute, un cart, un voice track et, en studio local, la prise puis le rendu de l'antenne essayés ;
- [ ] serveur coupé une minute en studio local : le poste continue de jouer et se reconnecte seul ;
- [ ] mise en veille de l'ordinateur et mises à jour automatiques du système désactivées pendant les heures d'antenne.

## Jour J — Bascule

- [ ] Heure de bascule choisie sur un top horaire ; ancien système prêt à reprendre.
- [ ] Playlist chargée deux heures à l'avance (`radio-server program load RADIO`), premier élément et premier événement vérifiés.
- [ ] Entrée du processeur ou de l'émetteur basculée sur le nouveau flux ; écoute hors antenne du flux réel.
- [ ] 30 minutes d'observation : décalage inférieur à 30 s, aucun incident, encodeurs connectés, logger qui écrit
  (`ls -la /var/lib/radio-server/logger/RADIO/$(date +%F)` dans le conteneur).
- [ ] Message aux personnes à l'antenne : comptes, raccourcis du poste ; en AUTO, le transport (PLAY NEXT, FADE, STOP, ON) est verrouillé : passer en
  ASSIST ou LIVE pour agir.

## J+1 et suite

- [ ] Rapport as-run de la première journée exporté (`radio-server report export RADIO <de> <a> --format csv`), comparé au conducteur.
- [ ] Journal des incidents relu ; chaque incident a une cause ou un ticket.
- [ ] Rétention vérifiée au-delà de la durée réglée : purge du logger effective, espace disque stable.
- [ ] Piges sur S3, si utilisé : au-delà de la conservation locale, fichiers effacés du disque et toujours écoutables ; au-delà de la rétention, objets effacés du bucket ; la clé `secrets.key` (ou `RADIO_SECRETS_KEY`) est sauvegardée à part de la base.
- [ ] Endurance : mémoire du serveur stable sur plusieurs jours (`run --gc-minutes`, `tools/endurance.sh`).

## Retour arrière

1. Rebasculer l'entrée du processeur ou de l'émetteur sur l'ancien système (opération manuelle, moins d'une minute).
2. Arrêter le serveur (`docker compose stop radio-server`, ou `kubectl -n radio scale deploy/radio-server --replicas=0`) ; base et volume
   de données restent en place.
3. Noter l'heure et exporter le journal (`docker compose logs --since 2h radio-server > incident.log`, ou
   `kubectl -n radio logs deploy/radio-server -c radio-server --since=2h > incident.log`) avant toute correction.
