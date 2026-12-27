# ADR-0042 — Serveur d'antenne sur Kubernetes : un pod par station, sondes dédiées, TLS à l'Ingress

[English](0042-kubernetes.md) · **Français**

**Statut** : accepté (2026-10-21) ; **remplacé en partie par ADR-0043** (2026-10-30, « Déploiement Helm, Kustomize retiré »,
[0043-deploiement-helm.md](0043-deploiement-helm.fr.md)). Les manifestes Kustomize décrits ici (`deploy/k8s` : base, composant Icecast,
overlays par station) sont retirés du dépôt et remplacés par le chart Helm `deploy/helm/radio-server` ; le `.deb` est retiré aussi. Restent
valables toutes les décisions côté serveur : une seule instance à l'antenne, sondes `/healthz/live` et `/healthz/ready` sur
`RADIO_PROBE_PORT`, `RADIO_TRUSTED_PROXIES`, `RADIO_INSTANCE_ID`, `RADIO_DB_WAIT`, `RADIO_ADMIN_PASSWORD`, journaux JSON sur la sortie
standard, TLS terminé à l'Ingress, pas de limite CPU. Guide d'installation : `docs/kubernetes.md`.

**Contexte** : la cible d'exploitation passe d'un VPS Debian (`.deb` + systemd, ADR-0017) à un cluster Kubernetes, pour tout ce qui tourne
côté serveur : serveur d'antenne, MariaDB et, au choix, Icecast. L'audit du code (octobre 2026) a relevé ce qui empêchait de s'y installer
proprement :

- l'image ne se construisait plus (`Radio.sln` copié alors que le dépôt n'a plus que `RadioServer.sln`) et la CI ne la construisait jamais ;
- une seule sonde de santé (`/api/health`), à 200 pendant l'arrêt et joignable en clair seulement si `RADIO_API_HTTP=public` ;
- aucune prise en compte d'un mandataire inverse : derrière un Ingress qui termine TLS, l'audit note l'adresse de l'Ingress et le
  mandataire de l'interface Stereo Tool refuse tout (« connexion chiffrée requise », la requête arrive en HTTP) ;
- l'identité du serveur dans le verrou d'antenne est le nom de la machine, qui change à chaque pod : le serveur relancé ne reconnaît
  pas son propre bail et attend son expiration (10 s de plus sans antenne) ;
- `run` et `migrate` échouent si la base n'est pas encore prête (CrashLoopBackOff au démarrage du cluster) ;
- le mot de passe initial d'`admin` n'existe que dans le journal ; les journaux vont aussi dans des fichiers.

## Décision

### Topologie

- **Un StatefulSet à une réplique par station** (`deploy/k8s/base/radio-server.yaml`) : jamais deux moteurs à la fois (deux pods
  pousseraient sur les mêmes points de montage et écriraient les mêmes piges ; le verrou d'antenne en base n'est pas une élection). Une
  mise à jour arrête l'ancien pod (arrêt propre, position notée, ADR-0008) avant de démarrer le nouveau. Pas de PodDisruptionBudget : il
  bloquerait les vidanges de nœud, et le serveur reprend tout seul à l'heure courante.
- **Volumes** : `data` (RWO, par pod) pour `/var/lib/radio-server` — voice tracks, piges (30 jours, obligation légale), flux de mise à jour
  des postes, certificat TLS, presets et licence Stereo Tool ; `radio-media` (RWX) monté sous `/srv/audio`, en écriture pour l'ajout depuis
  le poste (les chemins en base doivent être identiques à ceux du pod).
- **MariaDB 10.11** en StatefulSet (remplaçable par un opérateur ou une base managée : seule la chaîne de connexion change), joignable par le
  seul serveur (NetworkPolicy). La chaîne `RADIO_DB` est composée dans le manifeste à partir du secret de MariaDB : un seul mot de passe.
- **Schéma** : conteneur d'initialisation `radio-server migrate` avant chaque démarrage (idempotent).
- **Icecast** : composant kustomize facultatif (`deploy/k8s/components/icecast`) ; la diffusion publique peut rester chez un hébergeur.
- **Stereo Tool** : binaire propriétaire jamais publié dans l'image de base ; image dérivée `deploy/docker/Dockerfile.stereotool` pour un
  registre privé. L'interface web (8091, sans mot de passe) n'est joignable que par le mandataire du serveur : la NetworkPolicy n'ouvre que
  8080, 8443 et 8081 (remplace la règle nftables du `.deb`).
- **Temps réel** : `CAP_SYS_NICE` (priorité des threads audio), **pas de limite CPU** (le quota CFS étrangle le thread audio par rafales),
  requête de 2 cœurs (4 avec Stereo Tool), mémoire limitée = demandée.

### Code du serveur

| Variable | Rôle |
|---|---|
| `RADIO_PROBE_PORT` | Écouteur HTTP en clair qui ne sert que `/healthz/live` et `/healthz/ready` (404 pour tout le reste) ; 0 = aucun. 8081 dans l'image. |
| `RADIO_TRUSTED_PROXIES` | Adresses ou CIDR (séparés par des virgules) dont les en-têtes `X-Forwarded-For` / `X-Forwarded-Proto` sont crus ; une entrée illisible arrête le démarrage. |
| `RADIO_INSTANCE_ID` | Identité stable du serveur dans le verrou d'antenne (défaut : nom de la machine). |
| `RADIO_DB_WAIT` | Secondes d'attente de la base au démarrage de `run` et `migrate` (MariaDB seulement ; défaut 0). |
| `RADIO_ADMIN_PASSWORD` | Mot de passe initial d'`admin` si la base n'a aucun compte ; jamais écrit au journal. |
| `RADIO_LOG_FORMAT` | `json` : une ligne JSON par événement sur la sortie standard (horodatage complet, propriétés). |
| `RADIO_LOG_LEVEL` | Niveau minimal (`Debug`, `Information`, `Warning`…). |
| `RADIO_Logging__Directory=off` | Pas de fichiers journaux (conteneur : la sortie standard suffit). |

- **`/healthz/live`** : 503 seulement si la santé est **en panne** (horloge audio figée, contrôle en erreur) — la règle du watchdog systemd.
  Base injoignable, encodeur coupé ou silence ne relancent jamais le pod : l'antenne continue et rejoue ses écritures. La sonde de vivacité
  du manifeste tolère 60 s d'échec (`WatchdogSec=60`).
- **`/healthz/ready`** : 503 dès le début de l'arrêt, pour que le Service cesse d'y envoyer des postes. `/api/health` ne change pas.
- Sans `RADIO_TRUSTED_PROXIES`, les en-têtes `X-Forwarded-*` sont ignorés comme avant.

### Accès des postes

- **TLS terminé à l'Ingress** (cert-manager, autorité publique) et `RADIO_API_TLS=off` : le poste accepte un certificat valide sans
  épinglage (`ServerCertificatePolicy`, ADR-0039), la rotation tous les 60 à 90 jours est transparente, et `/api/health` n'annonce plus de
  port TLS (le poste reste sur l'adresse `https://…` qu'on lui a donnée au lieu de basculer sur `:8443`). Les postes sont configurés avec
  `https://<station>.<domaine>`, sans port.
- **Annotations de l'Ingress** : corps illimité et sans mise en tampon (ajout de médias jusqu'à 4 Go, voice tracks, preset STS), délais
  d'une heure (WebSocket, analyse après réception).
- Un Ingress à sous-chemin (`https://hote/radio/`) n'est pas pris en charge : le poste construit des chemins absolus (`/api/…`, `/ws/…`).
- Alternative non retenue par défaut : TLS de bout en bout (LoadBalancer en TCP, certificat auto-signé du serveur sur le volume `data`) ;
  elle garde l'épinglage du premier contact mais expose le pod directement.

### Lien poste ↔ serveur (même livraison)

- WebSocket compressé (permessage-deflate) quand le poste le propose ; réponses JSON compressées (Brotli / gzip, jamais l'authentification ni
  l'audio) ; chaque message du WebSocket encodé une fois pour tous les postes ; les niveaux (10 Hz) dans une case à part, qui ne chasse plus
  un incident ou un état de la file.
- Téléchargement d'un média : ETag et Last-Modified (revalidation, reprise sûre). Voice tracks : limite portée à 1 Go (30 Mo / 128 Mo avant).
- Poste : l'état complet n'est plus relu chaque seconde en télécommande tant que le WebSocket le pousse ; le heartbeat démarre même si le
  serveur ne répond pas au premier contact (pod en cours de relance) ; reconnexion du WebSocket bornée à 10 s avec ±25 % d'aléa (tous les
  postes ne reviennent pas à la même seconde) ; messages décodés en UTF-8 entiers (un accent coupé entre deux fragments n'est plus abîmé) ;
  `Accept-Encoding` gzip / br.

## Conséquences

- Un pod relancé reprend l'antenne en quelques secondes (identité stable, bail reconnu) ; pendant ce temps, un poste en **studio local**
  perd son bail de 5 s et rend la main au serveur (à revoir : grâce au redémarrage ou bail plus long).
- Le jeton du WebSocket passe encore en `?access_token=` : il apparaît dans les journaux d'accès de l'Ingress. À désactiver dans les
  journaux ou à déplacer dans l'en-tête `Authorization` (déjà accepté par le serveur).
- La CI construit l'image, la lance (schéma et station sur SQLite, système de fichiers en lecture seule) et valide les manifestes
  (`kubectl kustomize` + kubeconform) ; la publication dans un registre reste à brancher.
- Sauvegardes : volume `data` et base, comme avant (rien n'est livré pour cela).
