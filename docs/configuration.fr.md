# Configuration du serveur

[English](configuration.md) · **Français**

Le serveur se configure **par variables d'environnement** `RADIO_*`, lues au démarrage de chaque commande `radio-server` (il n'y a
pas de fichier de configuration). Les options de la ligne de commande, quand elles existent (`--api-port`, `--logger-root`…),
l'emportent sur la variable pour ce lancement. Les réglages d'exploitation (rétention des piges, génération automatique,
bouche-trous, Stereo Tool, sorties de diffusion, comptes, stations…) sont **en base** : ils se changent depuis l'administration web
(`https://<hôte>/admin`, [guide](administration-web.fr.md)), depuis un poste ou par la ligne de commande (`station set`, `stereotool …`),
sans redémarrer.

Cette liste est tirée du code (`src/Server/Radio.Server.Host/Program.cs` et des bibliothèques qu'il appelle) : toute variable
absente ici n'est pas lue par le serveur.

## Variables `RADIO_*`

« Défaut » : valeur quand la variable est absente, hors image. « Image » : valeur posée par l'image Docker
(`deploy/docker/Dockerfile`), reprise par Docker Compose et par le chart Helm. `<binaire>` désigne le dossier de l'exécutable.

### Base de données

| Variable | Défaut | Image | Rôle | Commandes |
|---|---|---|---|---|
| `RADIO_DB` | MariaDB : `Server=localhost;Port=3306;Database=radio;User=radio;Password=radio` ; SQLite : `Data Source=radio.db` | — | Chaîne de connexion (MySqlConnector pour MariaDB, Microsoft.Data.Sqlite pour SQLite). Ajouter `CharSet=utf8mb4` pour MariaDB. Lue aussi par `dotnet ef` (fabrique de conception des migrations). | toutes |
| `RADIO_DB_PROVIDER` | `mariadb` | `mariadb` | `mariadb` (ou `mysql`) en production, `sqlite` pour le développement et les essais. | toutes |
| `RADIO_DB_WAIT` | `0` | — | Secondes d'attente de la base au démarrage de `migrate` et de `run` (nouvel essai toutes les 1 à 10 s), plutôt qu'un échec immédiat : utile quand la base démarre après le serveur (Compose, Kubernetes). Ignorée avec SQLite. | `migrate`, `run` |

### Antenne

| Variable | Défaut | Image | Rôle | Commandes |
|---|---|---|---|---|
| `RADIO_STATION` | — | — | Code de la station tenue par `run` quand la commande ne la donne pas (`radio-server run`) : mode une station. | `run` |
| `RADIO_STATIONS` | — | — | Plusieurs stations dans le processus (ADR-0049) : `*` (ou `all`) = toutes les stations actives de la base, `A,B` = ces codes. Non vide, l'emporte sur `RADIO_STATION` (ordre : `run CODE`, `run --all`, `RADIO_STATIONS`, `RADIO_STATION`). Une station créée ou activée démarre à chaud, désactivée elle s'arrête. `--gpio` et `--console` sont alors ignorés. | `run` |
| `RADIO_MAX_STATIONS` | `10` | — | Limite du mode plusieurs stations (`--max-stations`) : au-delà, une station active reste « en attente » avec la raison et démarre dès qu'une place se libère. | `run` |
| `RADIO_INSTANCE_ID` | nom de la machine | — | Identité du serveur dans le verrou d'antenne (ADR-0008). À fixer en conteneur (le nom d'hôte change à chaque pod) : le serveur relancé reconnaît son propre bail et reprend l'antenne sans attendre son expiration. Deux serveurs actifs ne doivent jamais partager la même valeur. | `run` |
| `RADIO_ADMIN_PASSWORD` | — | — | Mot de passe du compte `admin`, super administrateur, créé au premier démarrage, **seulement si la base n'a encore aucun compte** ; jamais écrit au journal. Absent : un mot de passe est tiré au sort et écrit une fois au journal (`Aucun compte : administrateur « admin » cree avec le mot de passe …`). Sans effet ensuite (`user set admin --password …`). | `run` |
| `RADIO_ALERTS` | `on` | — | `off` : aucune alerte Discord pour ce processus (`run --no-alerts`), par exemple pour un essai sur une copie de la base. Les webhooks se règlent dans l'administration web (ADR-0053). | `run` |
| `RADIO_AIRCHECK_S3` | `on` | — | `off` : ni envoi ni purge S3 des piges pour ce processus (`run --no-aircheck-s3`) ; indispensable pour un essai sur une copie de la base, qui sinon enverrait dans le bucket de production et y purgerait. Le stockage se règle dans l'administration web (ADR-0057). | `run` |
| `RADIO_SECRETS_KEY` | fichier `secrets.key` tiré au sort dans `RADIO_TLS_DIR` au premier besoin (droits 600) | — | Clé de chiffrement des secrets gardés en base (ADR-0057) : la clé secrète du stockage S3 des piges et les téléphones reliés aux comptes ([ADR-0056](adr/0056-double-authentification.fr.md)). Texte de 32 caractères au moins. Sans clé utilisable, un tel secret n'est pas enregistré, jamais écrit en clair. À fixer si `RADIO_TLS_DIR` n'est pas persistant, et à partager entre tous les processus `run` d'une même base (pas le flux de secours, qui n'en a pas besoin). Si elle change ou se perd, la clé secrète S3 est à ressaisir, et plus aucun code par téléphone n'est accepté : chaque compte passe par un code de secours, ou se réinitialise (page du compte, `radio-server user totp-reset`) et relie de nouveau son téléphone. À sauvegarder à part de la base. | `run` |
| `RADIO_FFMPEG` | recherche : dossier du binaire, `<binaire>/ffmpeg/`, `tools/ffmpeg/<rid>/` d'un dépôt parent, puis `PATH` | `/usr/bin/ffmpeg` | Chemin de `ffmpeg` (décodage, analyse, encodeurs, logger d'antenne, flux, extraits à venir). `run` s'arrête s'il est introuvable. Lue aussi par les tests. | `run`, `scan`, `analyze`, `encoder test` |

### API REST + WebSocket

| Variable | Défaut | Image | Rôle | Commandes |
|---|---|---|---|---|
| `RADIO_API_PORT` | `8080` | `8080` | Port HTTP en clair de l'API (`--api-port`). | `run` |
| `RADIO_API_BIND` | `0.0.0.0` | `0.0.0.0` | Adresse d'écoute de l'API et du port des sondes (`--api-bind`). | `run` |
| `RADIO_API_HTTP` | `public` | — | Exposition du HTTP en clair (`--api-http`) : `public` (adresse d'écoute ; derrière un ingress ou un mandataire), `local` (127.0.0.1 seulement), `off`. `off` avec `RADIO_API_TLS=off` est refusé (rien à écouter). | `run` |
| `RADIO_API_TLS` | `auto` | — | HTTPS propre au serveur (ADR-0039, `--api-tls`) : `auto` (certificat auto-signé généré au premier démarrage dans `RADIO_TLS_DIR`, empreinte épinglée par les postes), `off` (TLS terminé par un ingress ou un mandataire), ou le chemin d'un certificat `.pem` (avec `RADIO_API_TLS_KEY`) ou `.pfx` (avec `RADIO_API_TLS_PFX_PASSWORD`). | `run` |
| `RADIO_API_TLS_PORT` | `8443` | — | Port HTTPS (`--api-tls-port`). | `run` |
| `RADIO_API_TLS_KEY` | — | — | Clé privée PEM du certificat donné par `RADIO_API_TLS`. | `run` |
| `RADIO_API_TLS_PFX_PASSWORD` | — | — | Mot de passe du certificat `.pfx` donné par `RADIO_API_TLS`. | `run` |
| `RADIO_API_SECRET` | généré (48 octets aléatoires) et gardé en base au premier démarrage | — | Secret de signature des jetons des postes. Le fixer permet de restaurer ou de déplacer une base sans déconnecter les postes. Le changer ferme les sessions des postes et les connexions en cours de saisie du code ; les téléphones reliés n'en dépendent pas (`RADIO_SECRETS_KEY`). | `run` |
| `RADIO_TOTP` | `on` | — (chart : `api.totp.enabled`, vrai par défaut) | Code par téléphone aux connexions par mot de passe, poste et administration web ([ADR-0056](adr/0056-double-authentification.fr.md)). `off` : tout le serveur repasse au mot de passe seul, enrôlements gardés ; c'est l'**issue de secours** (téléphones inutilisables, horloge du serveur décalée, `RADIO_SECRETS_KEY` perdue). Autre valeur : le démarrage s'arrête. Les sessions ouvertes n'en dépendent jamais. | `run` |
| `RADIO_TOTP_REVERIFY` | `2h` | — (chart : `api.totp.reverify`) | Code du téléphone **redemandé sur une session de poste ouverte**, à cet intervalle (contrat 1.23, [ADR-0056](adr/0056-double-authentification.fr.md), complément du 2026-11-07) : `2h`, `90m`, `1d`… (de 5 min à 7 jours), ou `off` (le code ne se donne qu'à la connexion, comme avant). Jamais le mot de passe. Passé l'échéance, la session n'est ni coupée ni expirée : elle ne garde que ses lectures (antenne, médiathèque, programmation, voix, cartwall, diffusion, traitement), l'antenne qu'elle tient en studio local continue par son bail, et tout geste répond 403 `totp_session_required` jusqu'au code. Sans effet si `RADIO_TOTP=off`. Valeur illisible : le démarrage s'arrête. | `run` |
| `RADIO_SESSION_REMEMBER` | `30d` | — (chart : `api.session.remember`) | Durée d'une session « **Rester connecté** » d'un poste sans reprise (contrat 1.23) : chaque démarrage du poste la repousse ; au-delà, le mot de passe est redemandé. De 1 h à 366 jours (`12h`, `30d`…). `off` : « Rester connecté » refusé sur ce serveur, aucun jeton de renouvellement n'est donné et ceux déjà donnés ne valent plus. Valeur illisible : le démarrage s'arrête. | `run` |
| `RADIO_PROBE_PORT` | `0` (aucun) | `8081` | Port des sondes : HTTP en clair qui ne sert que `/healthz/live` (503 seulement si la santé est en panne : horloge audio figée) et `/healthz/ready` (503 pendant l'arrêt) ; tout autre chemin y répond 404. Les mêmes chemins restent servis sur le port de l'API. | `run` |
| `RADIO_METRICS_PORT` | `0` (aucun) | `0` | Port de l'export Prometheus (ADR-0052) : HTTP en clair, sans authentification, sur `RADIO_API_BIND`, qui ne sert que `GET /metrics` ; tout autre chemin y répond 404, et `/metrics` n'existe sur aucun autre port. Aucun secret, chemin, identifiant ni titre dans la sortie. Un port inutilisable est signalé au journal et n'empêche pas l'API de démarrer. | `run` |
| `RADIO_TRUSTED_PROXIES` | — (en-têtes ignorés) | — | Mandataires dont les en-têtes `X-Forwarded-For` / `X-Forwarded-Proto` sont crus, séparés par des virgules : adresses (`10.0.0.5`) ou réseaux CIDR (`10.42.0.0/16`), par exemple le réseau des pods du contrôleur d'ingress. Une entrée illisible arrête le démarrage. Indispensable derrière un mandataire qui chiffre : l'administration web (`/admin`) n'accepte qu'une requête chiffrée ou locale, et pose alors un cookie `Secure`. | `run` |

### Administration web (`/admin`)

Servie par `run` sur les mêmes ports que l'API (ADR-0044, [guide](administration-web.fr.md)), avec les comptes de la base ; aucune variable
n'est nécessaire. Session et jetons antiforgery utilisent des clés gardées en base (`ServerSettings`, `dataprotection.key:…`). Limitation
des tentatives de connexion (poste et web) : 5 échecs par compte et par adresse, 20 par adresse, en 15 minutes, puis 15 minutes de blocage.

| Variable | Défaut | Image | Rôle | Commandes |
|---|---|---|---|---|
| `RADIO_MEDIA_ROOT` | — | — (Compose : `/srv/audio` ; chart : `media.mountPath`) | Médiathèque montée : l'administration web n'accepte une racine de scan que dessous (un chemin relatif s'y rattache, le dossier doit exister). Absente : les racines ne s'ajoutent qu'en ligne de commande (`root add`). | `run` |
| `RADIO_STEREOTOOL_UI_URL` | — | — (posée par le chart avec `stereoToolIngress`) | Adresse https de l'interface Stereo Tool publiée par l'ingress d'administration, affichée par l'administration web à côté de « Ouvrir l'interface ». | `run` |

### Applications déclarées (`/oidc`)

Le serveur fournit la connexion d'applications déclarées à partir de la session de l'administration web, en OpenID Connect ([ADR-0058](adr/0058-connexion-des-applications-par-la-session-d-administration.fr.md), [guide](administration-web.fr.md#applications-déclarées)). **Sans `RADIO_OIDC_CLIENTS`, aucune route n'existe.** Une déclaration fausse est signalée au journal et n'empêche jamais le serveur de démarrer : l'application fautive (ou tout le module, si l'émetteur ou le domaine sont faux) reste éteinte.

| Variable | Défaut | Image | Rôle | Commandes |
|---|---|---|---|---|
| `RADIO_OIDC_CLIENTS` | — | — (chart : `oidc.clients`) | Applications déclarées, en JSON : `[{"id":"wiki","redirectUri":"https://wiki.example.org/auth/oidc.callback","secretFile":"/run/secrets/wiki","label":"Wiki","url":"https://wiki.example.org"}]`. `id` : minuscules, chiffres, `.`, `_`, `-`. `redirectUri` : comparée à l'identique. `secretFile` : fichier du secret, 16 caractères au moins, relu à chaque échange (le changer ne demande pas de redémarrage). Un compte l'ouvre s'il a le droit `applications.<id>` (joker `applications.*`, [ADR-0059](adr/0059-droits-par-compte.fr.md)). `minRole`, ancien réglage, reste lu et s'ajoute au droit, avec un avertissement au journal. `label` et `url` : entrée du menu de l'administration, absente sans `url`. | `run` |
| `RADIO_OIDC_ISSUER` | — (obligatoire avec des applications) | — (chart : `oidc.issuer`) | Adresse du serveur telle que la voit le navigateur, sans chemin : `https://radio.example.org`. Jamais déduite de la requête. | `run` |
| `RADIO_OIDC_EMAIL_DOMAIN` | — (obligatoire avec des applications) | — (chart : `oidc.emailDomain`) | Domaine de l'adresse de courriel synthétique des comptes, qui n'en ont pas : `<identifiant>@<domaine>`. Aucun courrier n'y arrive. | `run` |
| `RADIO_OIDC_ACCESS_TOKEN_MINUTES` | `5` | — (chart : `oidc.accessTokenMinutes`) | Durée du jeton d'accès, de 1 à 720. Une application qui revérifie son jeton sur `userinfo` perd sa session quand il expire, et repasse par la session de l'administration. | `run` |
| `RADIO_OIDC_PLAIN_BACKCHANNEL` | `false` | — (chart : `oidc.plainBackchannel`) | `true` : `token` et `userinfo` acceptent le HTTP en clair depuis le réseau, pour une application voisine dans le cluster, qui évite ainsi le certificat auto-signé. Le secret de l'application voyage alors en clair sur le réseau des pods. `authorize`, qui porte le cookie de session, reste chiffré. | `run` |

### Dossiers de données

À sauvegarder avec la base (sauf les journaux). Dans l'image, tous sont sous le volume `/var/lib/radio-server`.

| Variable | Défaut | Image | Contenu | Commandes |
|---|---|---|---|---|
| `RADIO_VT_ROOT` | `<binaire>/voicetracks` | `/var/lib/radio-server/voicetracks` | Voice tracks enregistrés depuis les postes (voix libres, emplacements remplis). `run` purge chaque jour ceux de plus de `--vt-days` jours (30) qui ne sont plus référencés, dont les prises remplacées ou retirées d'un emplacement. | `run`, `vt …` |
| `RADIO_LOGGER_ROOT` | `<binaire>/airlog` | `/var/lib/radio-server/logger` | Piges du logger d'antenne (un fichier par heure, 30 jours par défaut, réglable depuis un poste) ; `--logger-root` l'emporte. Avec le [stockage S3 des piges](administration-web.fr.md#stockage-s3-des-piges), seule la conservation locale y reste. | `run` |
| `RADIO_UPDATES_ROOT` | `<binaire>/updates` | `/var/lib/radio-server/updates` | Flux de mise à jour du poste, Windows et macOS, servi sous `/updates/`. | `run` |
| `RADIO_UPDATES_SOURCE` | (aucune) | (aucune) | Dossier HTTP où le serveur reprend les versions du poste compatibles avec lui (ADR-0055), sans identifiants dans l'adresse. Vide : le flux se remplit à la main. | `run` |
| `RADIO_UPDATES_SOURCE_USER`, `RADIO_UPDATES_SOURCE_PASSWORD` | (aucun) | (aucun) | Compte de lecture de cette source, s'il en faut un. | `run` |
| `RADIO_UPDATES_SOURCE_MINUTES` | `15` | `15` | Période de la reprise. | `run` |
| `RADIO_TLS_DIR` | `<binaire>/tls` | `/var/lib/radio-server/tls` | Certificat auto-signé de l'API (`server.crt`, `server.key`) en mode `RADIO_API_TLS=auto` ; `--dir` l'emporte pour `tls`. | `run`, `tls fingerprint`, `tls renew` |
| `RADIO_STEREOTOOL_DIR` | `<binaire>/stereotool` | `/var/lib/radio-server/stereotool` | Presets (10 derniers gardés), licence (fichier 0600) et état du traitement Stereo Tool intégré, un dossier par station. | `run`, `stereotool …` |

### Journal

| Variable | Défaut | Image | Rôle | Commandes |
|---|---|---|---|---|
| `RADIO_LOG_FORMAT` | texte (`HH:mm:ss NIV message`) | — | `json` : une ligne JSON par événement sur la sortie standard (horodatage complet, propriétés structurées), pour une collecte (Loki, Elasticsearch…). | toutes |
| `RADIO_LOG_LEVEL` | `Information` | — | Niveau minimal : `Verbose`, `Debug`, `Information`, `Warning`, `Error`, `Fatal`. EF Core et ASP.NET Core restent à `Warning`. | toutes |
| `RADIO_Logging__Directory` | `<binaire>/logs` | `/var/log/radio-server` | Copie fichier du journal, un fichier par jour, 30 jours gardés ; `off` : sortie standard seulement (conteneur collecté par le cluster). | toutes |

### Stereo Tool intégré

| Variable | Défaut | Image | Rôle | Commandes |
|---|---|---|---|---|
| `RADIO_STEREOTOOL_CMD` | — | — | Chemin de `stereo_tool_cmd` (binaire fourni par l'exploitant, jamais livré). Non vide, il **active** le traitement intégré au démarrage quel que soit le réglage en base (`stereotool disable` le signale) ; sinon le traitement suit `stereotool enable` / `disable` et son `--cmd` (défaut `/opt/stereotool/stereo_tool_cmd`). Licence et preset s'envoient depuis un poste ou par `stereotool licence` / `stereotool sts`. **Plusieurs stations** (ADR-0049) : chemin du binaire seulement ; chaque station s'active à part (`stereotool enable CODE`), port d'interface par défaut `8091 + id − 1`. | `run`, `stereotool status` |

### Icecast maison (ADR-0049)

Remplies par le chart quand `icecast.enabled` (et `icecast.autoEncoders`, vrai par défaut). Avec un hôte connu, chaque station hébergée
reçoit au démarrage, si elle n'a encore aucune sortie vers cet Icecast ni vers son point de montage, une sortie « web » MP3 128 kb/s vers
`/<code en minuscules>`. Une sortie réglée à la main n'est jamais modifiée.

| Variable | Défaut | Image | Rôle | Commandes |
|---|---|---|---|---|
| `RADIO_ICECAST_HOST` | — | — (chart : `<release>-icecast`) | Hôte de l'Icecast maison. Absent : aucune sortie automatique. | `run`, `secours` |
| `RADIO_ICECAST_PORT` | `8000` | — | Port. | `run`, `secours` |
| `RADIO_ICECAST_SOURCE_PASSWORD` | — | — (chart : Secret, clé `source-password`) | Mot de passe source ; absent, la sortie n'est pas créée (journal). Jamais écrit au journal ni rendu par l'API. | `run` |
| `RADIO_ICECAST_SOURCE_USER` | `source` | — | Utilisateur source. | `run` |
| `RADIO_ICECAST_PUBLIC_URL` | — | — (chart : `icecast.publicUrl`, sinon `https://<icecast.ingress.host>`) | Adresse publique des points de montage : `streamUrl` des stations (API, administration) = cette adresse + le point de montage. | `run` |

### Flux de secours (ADR-0051)

Lues par `radio-server secours` (chart : `secours.*`). Il n'a besoin que de la base (lecture seule), de `RADIO_FFMPEG` et de `RADIO_ICECAST_HOST` / `RADIO_ICECAST_PORT`. `run` lit aussi `RADIO_SECOURS_STATIONS` (chart : posée dans sa ConfigMap quand `secours.enabled`) : il avertit quand une station de cette liste n'a plus de sortie locale active (administration, alerte, métrique). Sans elle, il n'en parle pas.

| Variable | Défaut | Image | Rôle | Commandes |
|---|---|---|---|---|
| `RADIO_SECOURS_STATIONS` | `RADIO_STATIONS`, sinon `RADIO_STATION` | — (chart : `secours.stations`) | Stations couvertes : `A,B`, ou `*` (toutes les stations actives). Option `--stations`. | `secours` |
| `RADIO_SECOURS_GAIN_DB` | `0` | — (chart : `secours.gainDb`) | Gain du signal de secours, −40 à 12 dB, limiteur à −1 dBFS compris. Option `--gain-db`. | `secours` |
| `RADIO_SECOURS_PROBE_PORT` | aucune sonde | — (chart : `secours.probePort`) | Port de `/healthz/live` et `/healthz/ready`. Option `--probe-port`. | `secours` |

## Autres variables

| Variable | Rôle |
|---|---|
| `TZ` | Fuseau du processus (horodatage du journal). Le fuseau d'antenne est celui de chaque station, en base ; `station add` sans `--tz` prend `TZ` s'il désigne un fuseau IANA connu, sinon `Europe/Paris`. Image : `Europe/Paris`. |
| `NOTIFY_SOCKET`, `WATCHDOG_USEC` | Posées par systemd pour une unité `Type=notify` avec `WatchdogSec=` : `run` signale alors qu'il est prêt et nourrit le chien de garde tant que la santé n'est pas en panne. Sans elles (conteneur), rien n'est envoyé. |
| `DOTNET_gcServer=1`, `DOTNET_GCHeapCount=2`, `DOTNET_GCgen0size=0x2000000` | Posées par l'image : ramasse-miettes serveur borné à deux tas, première génération de 32 Mio (pauses courtes, mémoire contenue ; le binaire fixe aussi `System.GC.HeapCount=2`). |
| `DOTNET_CLI_TELEMETRY_OPTOUT=1` | Posée par l'image et la CI. |
| `RADIO_TEST_MARIADB` | Tests seulement : chaîne de connexion vers une base MariaDB jetable, avant Testcontainers et MariaDB portable (ADR-0007). |

## Exemples

Développement sur SQLite :

```bash
export RADIO_DB_PROVIDER=sqlite RADIO_DB="Data Source=radio-dev.db" RADIO_Logging__Directory=off
radio-server migrate && radio-server station add RADIO "Ma radio" && radio-server run RADIO
```

Chaque connexion SQLite passe la base en journal WAL (les lectures ne bloquent plus l'écriture) et attend jusqu'à `Default Timeout`
secondes (chaîne de connexion, 30 par défaut) un verrou d'écriture pris par une autre connexion. Le fichier doit être sur un disque
local : sur un partage réseau, SQLite garde son journal classique.

Conteneur derrière un ingress qui termine TLS (ce que fait le chart Helm) :

```bash
RADIO_DB="Server=mariadb;Port=3306;Database=radio;User=radio;Password=…;CharSet=utf8mb4"
RADIO_DB_WAIT=120
RADIO_STATION=RADIO
RADIO_INSTANCE_ID=radio-server
RADIO_API_TLS=off
RADIO_API_HTTP=public
RADIO_PROBE_PORT=8081
RADIO_TRUSTED_PROXIES=10.42.0.0/16
RADIO_MEDIA_ROOT=/srv/audio
RADIO_LOG_FORMAT=json
RADIO_Logging__Directory=off
```
