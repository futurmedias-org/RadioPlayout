# Installer le serveur

[English](installation-serveur.md) · **Français**

Le serveur tourne en conteneur : **Docker Compose** sur une machine (petites stations, essais), ou **chart Helm** sur Kubernetes (production). Les deux sont dans ce dépôt :
`deploy/docker/` et `deploy/helm/radio-server`.

Guides complets : [Kubernetes](../../kubernetes.fr.md), [Configuration](../../configuration.fr.md), [Mise en antenne](mise-en-antenne.fr.md).

## La machine

| Besoin | Valeur |
|---|---|
| Conteneurs | Docker avec Compose 2.23 ou plus, ou Kubernetes 1.25 ou plus avec Helm 3 ; image pour amd64 ou arm64 |
| Processeur, mémoire | 2 cœurs réservés et 2 Go (4 cœurs avec Stereo Tool) ; sous Kubernetes, **pas de limite CPU** sur le serveur : le quota étrangle le thread audio |
| Disque | Volume de données : prévoir les piges (≈ 41 Go pour 30 jours à 128 kb/s) |
| Horloge | synchronisée par NTP sur l'hôte ou les nœuds : les heures fixes partent à la seconde |
| Base | MariaDB 10.11 en utf8mb4, fournie par Compose et par le chart, ou base existante. À partir de MariaDB 11.6.2, lui donner `innodb_snapshot_isolation=OFF` : le serveur compte sur le comportement de la 10.11 |
| Médiathèque | montée sous `/srv/audio`, au même chemin que celui des racines de scan ; inscriptible par l'UID 999 si les postes y ajoutent des fichiers |

## Docker Compose

```bash
cd deploy/docker
cp .env.example .env          # mots de passe, code et nom de la station, dossier audio (MEDIA_DIR)
docker compose up -d --build  # MariaDB, initialisation (schéma, station), serveur ; --profile icecast pour un Icecast de contrôle
docker compose logs -f radio-server
```

Puis ouvrir `https://<machine>:8443/admin` (certificat auto-signé) et se connecter en `admin` avec `RADIO_ADMIN_PASSWORD`. Les postes se connectent à `https://<machine>:8443` et épinglent l'empreinte du certificat au
premier contact : à comparer une fois avec `radio-server tls fingerprint`. Voir [TLS de l'API](tls.fr.md).

## Kubernetes

```bash
helm install radio-server deploy/helm/radio-server -n radio --create-namespace -f ma-radio.yaml
helm test radio-server -n radio
```

```yaml
# ma-radio.yaml, gardé hors du dépôt
image:
  repository: ghcr.io/futurmedias-org/radio-server
  tag: "0.6.0"
station:
  code: RADIO
  bootstrap:
    name: Ma radio
media:
  type: nfs                      # existingClaim | nfs | smb (pilote CSI SMB) | hostPath
  nfs:
    server: nas.example.org
    path: /export/audio
ingress:
  enabled: true
  className: nginx
  host: radio.example.org
  clusterIssuer: letsencrypt     # cert-manager ; ou ingress.tls.secretName
```

Une seule instance à l'antenne (stratégie `Recreate`), migrations dans un conteneur d'initialisation, MariaDB intégrée ou externe. `station.mode: all` tient toutes les stations de la base dans le même pod. Les postes se
connectent à `https://radio.example.org`, sans port : un certificat valide est accepté sans épinglage.

## Ensuite

Les commandes `radio-server …` se lancent **dans le conteneur** :

```bash
alias radio-server='docker compose exec radio-server /app/radio-server'                              # Docker Compose (dans deploy/docker/)
alias radio-server='kubectl -n radio exec -i deploy/radio-server -c radio-server -- /app/radio-server' # Kubernetes
```

1. **Schéma et station** : faits à chaque démarrage par le service `init` de Compose et par le conteneur d'initialisation du chart. Contrôle : `radio-server station list`.
2. **Médiathèque** : catégories, racines, scan, depuis l'administration web ou par [la ligne de commande](cli.fr.md). Voir [Médiathèque côté serveur](mediatheque-serveur.fr.md).
3. **Programmation de départ** : `radio-server program demo RADIO` (horloge standard sur toute la grille, à retoucher depuis un poste), ou la [migration mAirList](../../migration-mairlist.fr.md).
4. **Flux** : une sortie vers Icecast, dans l'administration web (écran Diffusion). Voir [Encodeurs et Icecast](encodeurs.fr.md).
5. **Premier accès** : `RADIO_ADMIN_PASSWORD` (chart : `admin.existingSecret`) fixe le mot de passe initial d'`admin` quand la base n'a aucun compte. Sans lui, le serveur en tire un au sort et l'écrit **une fois** au journal. Le changer, puis créer les comptes studio :

   ```bash
   radio-server user set admin --password '…'
   radio-server user add julie --allow 'antenne.*@RADIO,mediatheque.voir@RADIO' --password '…'
   ```

La programmation des 14 prochains jours est générée au démarrage, puis chaque nuit.

## Ce qui vit où

| Chemin dans le conteneur | Contenu |
|---|---|
| `/app/radio-server` | le binaire ; utilisateur `radio`, UID / GID 999 |
| `/var/lib/radio-server/` | volume de données : piges, voice tracks, licence et presets Stereo Tool, flux de mise à jour du poste, certificat TLS |
| `/srv/audio` | la médiathèque |

La configuration passe par des variables `RADIO_*` : `.env` sous Compose, valeurs du chart sous Kubernetes. Voir [Configuration et variables](../../configuration.fr.md).

## Santé et relance

Sonde `/healthz/live` sur le port 8081 : 503 seulement si l'audio n'avance plus. `restart: always` et le `HEALTHCHECK` de l'image sous Compose, la sonde de vivacité sous Kubernetes relancent alors le serveur, qui reprend le titre à sa position.
Voir [Supervision](supervision.fr.md).
