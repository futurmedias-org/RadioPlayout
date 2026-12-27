# ADR-0015 — Sécurité d'antenne, logger d'antenne, santé et reporting

[English](0015-securite-antenne-logger-reporting.md) · **Français**

**Statut** : accepté (2026-09-21). **Mise à jour du 2026-10-30** (ADR-0043) : l'unité `deploy/radio-server.service` et le paquet `.deb` sont
retirés du dépôt. En conteneur, la sonde de vivacité `/healthz/live` (ADR-0042) applique la même règle que l'ancien watchdog systemd : elle
n'échoue que si la santé est en panne (horloge audio figée), et Kubernetes relance alors le pod. Les décisions sur le logger, la santé et le
reporting restent valables.

**Décisions** :
- **Détection de silence hors du thread audio** : un consommateur de prise de bus (`SilenceDetector`) mesure la crête par
  bloc, déclare le silence après 10 s sous −50 dBFS (réglable) et le retour après 1 s de signal ; une sortie qui ne rend plus
  de blocs depuis une seconde est aussi un silence. Rien n'est ajouté au chemin RT.
- **Escalade bornée et explicite** (`AirSafetyMonitor`) quand le serveur tient l'antenne en AUTO : 1) déclencheur `Silence` du
  moteur d'actions (l'exploitant décide en premier), 2) après 5 s de grâce : élément suivant, ou reprise si rien ne joue,
  3) playlist vide : remplissage de secours (catégorie `--emergency-category`, sinon les titres les moins récemment diffusés),
  4) nouveau palier toutes les 15 s tant que le silence dure. Chaque étape est un incident ; le retour du son journalise la
  durée du trou. En ASSIST / LIVE ou quand un studio tient l'antenne : incident seulement, jamais d'action (l'humain a la main).
- **Logger d'antenne** (`AudioLogger`) sur la même prise que les encodeurs : un MP3 64 kb/s par heure locale
  (`<racine>/<station>/<aaaa-MM-jj>/<HH>.mp3`, ~28 Mo/h), rotation à la frontière de l'heure sans perte (la prise tamponne
  pendant le redémarrage de FFmpeg), rétention 62 jours (obligation légale de deux mois en France : conservation d'un mois
  minimum, on garde large), suspension avec incident si l'espace disque passe sous 2 Go.
- **Santé et watchdog** (`HealthMonitor`, `SystemdNotifier`) : contrôles nommés (audio qui avance, base dégradée, silence,
  encodeurs, logger) ; le watchdog systemd n'est nourri que si aucun contrôle n'est en panne. Unité `deploy/radio-server.service`
  (`Type=notify`, `WatchdogSec=60`, `Restart=always`, GC borné à 2 tas, gen0 32 Mo) : un serveur dont l'audio ne rend plus de
  blocs est relancé par systemd et reprend à l'heure courante (playlist persistante, reprise déjà en place depuis le jalon 3).
  sd_notify est implémenté en datagrammes Unix sans dépendance native ; no-op sous Windows ou hors systemd.
- **Reporting** (`ReportService`) : as-run croisé avec la médiathèque (auteur, compositeur, éditeur, label, ISRC : champs
  `Author` / `Composer` ajoutés, migration `Reporting`, jamais écrasés par un scan), exports CSV générique, XML, et relevés
  SACEM / SABAM / SUISA en CSV point-virgule UTF-8 BOM à colonnes fixes (documentés dans `docs/reporting.md`) ; résumé avec
  compteur des titres sans données de droits.
- **Endurance** : scripts `tools/endurance.ps1` / `.sh` (N heures, mini Icecast, mémoire par minute, rapport) prêts ; exécution
  au jalon 13 comme convenu.

**Alternatives écartées** : détecteur de silence dans la chaîne DSP (contrainte RT inutile pour une mesure à 100 ms) ;
action automatique en ASSIST / LIVE (l'animateur peut vouloir un silence) ; escalade illimitée ou immédiate (les actions
configurées doivent avoir le temps d'agir) ; logger en WAV (700 Mo/h) ; gabarits « officiels » codés en dur des sociétés de
gestion (ils changent et diffèrent par portail : rendu pur et testé, facile à ajuster).

**Complément du 2026-09-24 — piges téléchargeables et rétention réglable** : le logger d'antenne devient la source des **piges** demandées par la
direction (« enregistrer chaque heure côté serveur, pouvoir les télécharger depuis le client, rétention 30 jours modifiable côté client »).
- **Rétention** : 30 jours par défaut (le minimum légal en France ; les 62 jours de la décision initiale restent atteignables, jusqu'à 365), portée
  par un réglage serveur persistant (`ServerSettings`, clé `logger.retentionDays:<STATION>`) lu au démarrage. `--logger-days` initialise la clé au
  premier lancement et, s'il est passé, l'emporte pour ce lancement sans l'écraser. `AudioLogger.RetentionDays` est modifiable à chaud
  (thread-safe) et lu par chaque purge : un changement s'applique à la **rotation suivante** (heure ronde), jamais en cours d'heure, pour laisser
  le temps de corriger une saisie trop courte avant qu'elle ne supprime des fichiers.
- **Qualité** (même jour, retour de la direction : la pige téléchargée à 64 kb/s est « médiocre ») : 128 kb/s par défaut, réglage serveur persistant
  `logger.bitrateKbps:<STATION>` parmi 64 / 96 / 128 / 160 / 192 / 256 / 320 (pas de valeur libre), `--logger-bitrate` aux mêmes règles que
  `--logger-days` ; `AudioLogger.BitrateKbps` modifiable à chaud et lu à chaque rotation pour l'encodeur du nouveau fichier : l'heure en cours garde
  son débit d'un bout à l'autre, rien n'est réencodé, le client règle les deux valeurs d'un seul envoi et affiche l'encombrement estimé.
- **Catalogue** (`AircheckCatalog`) séparé du logger : il lit l'arborescence sans rien écrire, marque l'heure en cours (le fichier encore écrit,
  jamais téléchargeable : 409), déclare incomplète une heure achevée sous 1 Mo (~2 min : serveur relancé en cours d'heure), mesure l'occupation.
  Il existe même avec `--no-logger` (les fichiers des lancements précédents restent listables).
- **API** : `GET S/airchecks`, `GET S/airchecks/{date}/{heure}` (fichier en plages HTTP pour la reprise et la lecture directe, nom
  `RADIO_2026-09-23_21h.mp3`), `GET/PUT S/airchecks/settings`. Liste et téléchargement au rôle **Host** (l'animateur récupère sa pige), rétention au
  rôle **Programmer** ; téléchargements (début seulement, pas les plages de reprise) et changements de rétention audités.
- **Client** : fenêtre « Piges » (Ctrl+G), une colonne : état, journées, grille des 24 heures, téléchargements (deux à la fois, `.part` repris par
  `Range`), rétention. Aucun fichier n'est lu sur le serveur autrement que par l'API : pas de partage réseau à monter pour les piges.

**Alternatives écartées (complément)** : purge immédiate à l'enregistrement de la rétention (irréversible : une faute de frappe effacerait un mois de
piges) ; téléchargement de l'heure en cours (MP3 tronqué et en mouvement : on attend l'heure ronde) ; découpage à la demande d'un extrait (un fichier
par heure suffit à l'usage légal et aux réécoutes ; un lecteur qui se déplace utilise les plages HTTP) ; rétention seulement en ligne de commande
(elle doit se régler depuis le poste, sans redémarrage) ; rôle Observer pour la liste (la pige est un document de la station, pas un état d'antenne).

**Complément du 2026-09-29 — reprise de secours sans émission ni bed** (journal du serveur d'essai : la reprise de secours a lancé « LA VOYANCE EM03P1 »,
une émission d'une heure, à 18:33 ; le remplissage prenait `--emergency-category`, sinon **toute la médiathèque**, les moins récemment diffusés
d'abord, donc les éléments jamais diffusés : beds, émissions, catégories hors diffusion).
- **Source** : la catégorie de secours — `--emergency-category` du lancement, sinon le réglage serveur `emergencyCategory:<STATION>` (à chaud,
  `radio-server station set <STATION> --emergency-category CODE`) —, puis les bouche-trous longs (`filler.longCategories:<STATION>`, défaut : la
  musique de l'heure en cours), puis toute la musique. Même service que les bouche-trous avant une heure fixe (`AirFillService`, complément
  ADR-0011 du même jour) et mêmes règles : éléments *Music* seulement, **7 min au plus** (jamais une émission), jamais de bed / jingle / voicetrack /
  pub / flux / commande, jamais la corbeille ni une catégorie « > » ou « Z_ » non configurée, rotation de la station (séparations et pénalités de
  la génération, as-run et playlist compris), aucune ligne déjà en attente. Une catégorie de secours qui ne contient que des émissions ne donne rien :
  la musique prend le relais. Les éléments insérés portent la note « secours : catégorie de secours SECOURS » ; journal « Secours : 5 titre(s) de … ».
- **Écarté** : un secours « le plus long possible » pour tenir longtemps (c'est ce qui choisissait l'émission) ; garder toute la médiathèque en
  dernier recours (la musique suffit et ne surprend jamais l'antenne).
- **Tests** : secours sans configuration (musique seulement, ni « Z_ » ni « > »), catégorie de secours en réglage puis option de lancement
  prioritaire, catégorie de secours d'émissions (repli sur la musique), assemblage serveur avec une catégorie de secours de jingles.
