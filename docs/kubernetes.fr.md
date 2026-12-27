# Serveur d'antenne sous Kubernetes (chart Helm)

[English](kubernetes.md) · **Français**

Le chart `deploy/helm/radio-server` déploie le serveur d'antenne d'**une station** (ou de toutes les stations de sa base, `station.mode: all`) : une seule instance à l'antenne, sa base MariaDB 10.11
(intégrée ou externe), son volume de données, la médiathèque montée au chemin des racines de scan en base, et l'API des postes derrière un
ingress avec un vrai certificat. Décisions et compromis : [ADR-0043](adr/0043-deploiement-helm.fr.md) (chart) et
[ADR-0042](adr/0042-kubernetes.fr.md) (serveur en conteneur). Variables du serveur : [configuration.md](configuration.fr.md). Administration web :
[administration-web.md](administration-web.fr.md). Checklist de mise en
antenne : [mise-en-antenne.md](guide/administration/mise-en-antenne.fr.md).

Plusieurs stations : soit **un pod pour toutes** (`station.mode: all`, [ADR-0049](adr/0049-hebergement-multi-stations.fr.md) : les stations
se créent, s'activent et se désactivent dans l'administration, sans `helm`, voir [Plusieurs stations dans un pod](#plusieurs-stations-dans-un-pod)),
soit plusieurs releases (une par namespace, ou des noms de release différents), chacune avec son fichier de valeurs gardé hors de ce dépôt.

## Ce que fait le chart

| Objet | Rôle |
|---|---|
| Deployment `<release>` (1 réplique, `Recreate`) | `radio-server run <station>` (ou `run --all` en mode `all`) ; conteneur d'initialisation `migrate` : schéma à jour (en attendant la base), station `station.code` créée si elle manque. |
| StatefulSet `<release>-mariadb` | Base intégrée (`mariadb.enabled`, défaut) : MariaDB 10.11, utf8mb4, volume persistant, mots de passe générés une fois et conservés. |
| PVC `<release>-data` | `/var/lib/radio-server` : piges du logger, voice tracks, presets et licence Stereo Tool, flux de mise à jour du poste, certificat TLS propre. |
| Médiathèque | PVC existante, NFS, SMB (pilote CSI : PV + PVC du chart) ou dossier du nœud, montée sur `media.mountPath` (`/srv/audio`). |
| Service `<release>` | `http` 8080 (API, WebSocket, `/updates/`, mandataire Stereo Tool), `probes` 8081 (`/healthz/*` seulement) ; `https` si TLS propre ; `stereotool-ui` 8091 si Stereo Tool. |
| Ingress | Postes en `https://<hôte>` et administration web en `https://<hôte>/admin` ; en option, hôte d'administration séparé et interface Stereo Tool derrière l'authentification externe d'ingress-nginx. |
| NetworkPolicy | API (et interface Stereo Tool) ouvertes au seul contrôleur d'ingress ; base fermée à tout sauf au serveur (et au flux de secours) ; sortie restreinte en option. |
| Secret `<release>` | Mots de passe générés (base intégrée, `admin` initial), gardé à la désinstallation. |
| Icecast (facultatif) | Icecast « maison » : un point de montage `/<code>` par station, sortie « web » créée automatiquement ; en option, Ingress du flux public qui ne publie que les points de montage. |
| Flux de secours (facultatif) | Déploiement `<release>-secours` : `radio-server secours`, repli Icecast et relais des sorties externes, jamais une écriture en base ([plus bas](#flux-de-secours)). |
| PodDisruptionBudget (facultatif) | Bloque les vidages de nœud tant qu'un humain n'a pas déplacé l'antenne. |
| Export Prometheus (facultatif) | Service `<release>-metrics` (ClusterIP, `/metrics` seulement) ; en option, `ServiceMonitor`, `PrometheusRule` et ConfigMap du tableau de bord Grafana. |
| `helm test` | `/api/health` répond 200 par le Service. |

## Prérequis

- Kubernetes ≥ 1.25 ; un CNI qui applique les NetworkPolicy (Calico, Cilium, k3s…) pour que la politique par défaut protège quelque chose.
- Un contrôleur d'ingress (ingress-nginx par défaut, Traefik pris en charge) ; cert-manager et un `ClusterIssuer` pour le certificat de l'hôte
  des postes (ou un secret TLS fourni).
- Une `StorageClass` pour le volume de données et la base (`ReadWriteOnce` suffit : une seule instance).
- La médiathèque : partage NFS, partage SMB avec le pilote [csi-driver-smb](https://github.com/kubernetes-csi/csi-driver-smb), PVC existante,
  ou dossier du nœud (cluster mono-nœud).
- L'image du serveur dans un registre joignable par le cluster (voir [Image](#image)) et un `imagePullSecrets` si ce registre est privé.
- Un nœud capable de tenir de l'audio en temps réel : voir [Précautions](#précautions-et-limites).

## Image

`deploy/docker/Dockerfile` (contexte : racine du dépôt) : SDK .NET 8 pour publier, `aspnet:8.0-bookworm-slim` + ffmpeg + tzdata pour
exécuter, utilisateur `radio` à UID / GID **999**, `/app` dans le `PATH`, sondes sur 8081, `CMD ["run"]` (station : `RADIO_STATION`).

```bash
docker buildx build --platform linux/amd64,linux/arm64 -f deploy/docker/Dockerfile \
  --build-arg RADIO_VERSION=0.1.0 -t registry.example.org/radio-playout/radio-server:0.1.0 --push .
```

Les images publiées par le projet sont dans `ghcr.io/futurmedias-org/radio-server`, et le chart dans
`oci://ghcr.io/futurmedias-org/charts/radio-server`. Pour un registre privé : un secret `kubernetes.io/dockerconfigjson` avec une clé de
lecture seule, `imagePullSecrets: [{ name: … }]`, `image.pullPolicy: IfNotPresent`, et `image.tag` toujours entre guillemets (un commit tout
en chiffres serait lu comme un nombre).

## Installation

```bash
kubectl create namespace radio
# Registre privé (facultatif)
kubectl -n radio create secret docker-registry registre --docker-server=registry.example.org \
  --docker-username=<compte> --docker-password=<jeton>
helm install radio-server deploy/helm/radio-server -n radio -f ma-radio.yaml
# ou, depuis le registre du projet : helm install radio-server oci://ghcr.io/futurmedias-org/charts/radio-server -n radio -f ma-radio.yaml
```

`ma-radio.yaml` minimal (ingress-nginx, cert-manager, médiathèque NFS) :

```yaml
image:
  repository: registry.example.org/radio-playout/radio-server
  tag: "0.1.0"
imagePullSecrets:
  - name: registre
station:
  code: RADIO
  bootstrap:
    name: Ma radio
    timezone: Europe/Paris
media:
  type: nfs
  nfs:
    server: nas.example.org
    path: /export/audio
ingress:
  enabled: true
  host: radio.example.org
  clusterIssuer: letsencrypt
```

Le nom de release `radio-server` donne des objets nommés `radio-server` (Deployment, Service, Ingress) ; un autre nom donne
`<release>-radio-server`. Helm affiche ensuite `NOTES.txt` : journal de l'initialisation, adresse des postes, mot de passe d'`admin`,
premières commandes. Côté poste : adresse `https://radio.example.org`, saisie avec `https://` et sans port ; le certificat est valide, le
poste l'accepte sans épinglage (ADR-0039).

Premières commandes, dans le pod (le binaire est dans le `PATH`) :

```bash
alias rs='kubectl -n radio exec -it deploy/radio-server -c radio-server -- radio-server'
kubectl -n radio get secret radio-server -o jsonpath='{.data.admin-password}' | base64 -d; echo   # mot de passe initial d'admin
rs user set admin --password '…'
rs user add julie --allow 'antenne.*@RADIO,mediatheque.voir@RADIO,mediatheque.ecouter@RADIO' --password '…'   # droits : ADR-0059 ; un compte neuf n'en a aucun
rs user totp-reset julie   # téléphone perdu : efface le code par téléphone du compte (ADR-0056), il le reliera à sa prochaine connexion
rs category add RADIO MUSIQUE Musique --kind Music
rs root add RADIO /srv/audio/musique --kind Music --category MUSIQUE
rs scan RADIO
rs program demo RADIO
```

## Valeurs principales

Les commentaires de `values.yaml` font foi ; `values.schema.json` refuse une clé inconnue et les valeurs hors liste, et le chart refuse les
combinaisons incomplètes avec un message en français (médiathèque NFS sans serveur, base externe sans secret, ports en double…).

| Valeur | Défaut | Rôle |
|---|---|---|
| `image.repository`, `image.tag`, `image.pullPolicy` | registre d'exemple, `appVersion`, `IfNotPresent` | Image du serveur. |
| `station.code` | `RADIO` | Station tenue à l'antenne (`RADIO_STATION`, argument de `run`) ; en mode `all`, première station créée par `bootstrap`. |
| `station.mode` | `single` | `single` : une station (rendu identique à avant) ; `all` : toutes les stations actives de la base (`run --all`, `RADIO_STATIONS`). |
| `stations.max`, `stations.codes` | `10`, `[]` | Mode `all` : `RADIO_MAX_STATIONS` ; `codes` non vide = seulement ces stations (`RADIO_STATIONS=A,B`). |
| `station.bootstrap.*` | activé, `Ma radio`, `Europe/Paris` | Station créée au premier démarrage si elle manque, jamais modifiée ensuite. |
| `station.extraArgs` | `[]` | Arguments de `run`, ex. `["--emergency-category", "SECOURS", "--logger-days", "30"]`. |
| `admin.existingSecret`, `admin.passwordKey` | vide, `admin-password` | Mot de passe initial d'`admin` (`RADIO_ADMIN_PASSWORD`) ; vide : généré et conservé dans le secret du chart. |
| `api.trustedProxies` | `[]` | `RADIO_TRUSTED_PROXIES` ; vide : réseaux privés si un ingress est actif et la NetworkPolicy aussi, sinon aucun. |
| `api.tls.*` | désactivé | HTTPS propre au serveur (exposition directe, sans ingress). |
| `api.secret.existingSecret` | vide | `RADIO_API_SECRET` (sinon généré et gardé en base). |
| `api.totp.enabled` | `true` | `RADIO_TOTP` : code par téléphone aux connexions par mot de passe ([ADR-0056](adr/0056-double-authentification.fr.md)) ; `false` : mot de passe seul pour tout le serveur, enrôlements gardés. |
| `instanceId` | vide (nom de la release) | `RADIO_INSTANCE_ID` ; `pod` : nom du pod. |
| `databaseWaitSeconds` | `300` | `RADIO_DB_WAIT`. |
| `logs.format`, `logs.level`, `logs.file.*` | `json`, `Information`, copie fichier en emptyDir | Journal ; `kubectl logs` reste la source principale. |
| `extraConfig` | `{}` | Variables `RADIO_*` supplémentaires (ConfigMap). |
| `mariadb.enabled`, `mariadb.auth.existingSecret`, `mariadb.persistence.*` | `true`, vide, `10Gi` | Base intégrée. |
| `externalDatabase.*` | — | Base externe : `host`, `port`, `database`, `username`, `existingSecret` + `passwordKey`, ou `connectionStringSecret` ; `options`. |
| `persistence.*` | `50Gi`, `keep: true` | Volume de données (`existingClaim` pour reprendre une PVC). |
| `secretsKey.existingSecret`, `secretsKey.key` | vide, `secrets-key` | `RADIO_SECRETS_KEY`, clé de chiffrement des secrets gardés en base ([stockage S3 des piges](administration-web.fr.md#stockage-s3-des-piges), téléphones reliés aux comptes). Vide : fichier `secrets.key` sur le volume de données. À fournir si le volume n'est pas persistant, ou si plusieurs releases partagent une base, avec le même Secret pour toutes. Clé perdue : plus aucun code par téléphone n'est accepté, voir `rs user totp-reset`. Le flux de secours n'en a pas besoin. La clé secrète S3 elle-même se règle dans l'administration, jamais ici. |
| `media.type` | `none` | `existingClaim`, `nfs`, `smb`, `hostPath` ou `none` (NOTES avertit). |
| `service.type` | `ClusterIP` | `LoadBalancer` / `NodePort` pour une exposition directe. |
| `ingress.*` | désactivé, `nginx` | Hôte des postes, `clusterIssuer`, TLS, `nginxDefaults`, `annotations`. |
| `adminIngress.*`, `stereoToolIngress.*` | désactivés | Facultatifs : deuxième hôte pour `/admin`, interface Stereo Tool sous `/stereotool/`, voir [plus bas](#administration-web-hôte-dadministration-et-interface-stereo-tool). |
| `networkPolicy.*` | activée, namespace `ingress-nginx` | Contrôleur d'ingress autorisé, règles d'entrée et de sortie supplémentaires. |
| `stereoTool.*` | désactivé | Traitement intégré, port de l'interface, origine du binaire. |
| `icecast.*` | désactivé | Icecast maison ; `autoEncoders` (vrai : variables `RADIO_ICECAST_*`), `publicUrl`, `fileserve` (faux), `sourcePasswordKey`. |
| `icecast.ingress.*` | désactivé | Flux public : `host`, `controller` (`ingress-nginx`, `nginx-inc`, `other`), `mounts`, `className`, `clusterIssuer`, `tls`, `name`, `annotations`. |
| `secours.enabled`, `secours.image.tag`, `secours.stations`, `secours.gainDb` | désactivé, vide (obligatoire, jamais `image.tag`), selon le mode, `0` | Flux de secours : voir [plus bas](#flux-de-secours). |
| `secours.image.repository`, `secours.image.pullPolicy` | ceux de `image` | Image du secours. |
| `secours.sameNodeAsServer`, `secours.affinity`, `secours.nodeSelector`, `secours.tolerations`, `secours.priorityClassName` | vrai, vides | Placement ; `affinity` non vide remplace `sameNodeAsServer`. |
| `secours.resources`, `secours.podSecurityContext`, `secours.containerSecurityContext`, `secours.probePort` | 100m / 192 Mi, limite mémoire 512 Mi, « restricted », `8082` | Pas de limite CPU, comme le serveur. |
| `secours.extraArgs`, `secours.extraEnv`, `secours.extraVolumes`, `secours.extraVolumeMounts`, `secours.podAnnotations`, `secours.podLabels` | vides | Extensions (`--rate` si le serveur tourne à une autre fréquence). |
| `resources` | requêtes 1 CPU / 1 Gi, limite mémoire 2 Gi | **Pas de limite CPU**. |
| `probes.*` | port 8081 | Sondes de démarrage, de vivacité, de disponibilité. |
| `metrics.enabled`, `metrics.port` | `false`, `8082` | Export Prometheus (`RADIO_METRICS_PORT`) : port dédié, Service `<release>-metrics`, annotations `prometheus.io/*` ; voir [plus bas](#supervision--prometheus-et-grafana). |
| `metrics.networkPolicy.from` | `[]` | Sources autorisées sur ce port ; vide : aucune. |
| `metrics.serviceMonitor.*` | désactivé, `labels: {}`, `interval: 30s` | `ServiceMonitor` du Prometheus Operator. |
| `metrics.prometheusRule.*` | désactivé, `labels: {}`, `selector: ""`, `minHoursAhead: 24` | Alertes du Prometheus Operator. |
| `metrics.grafanaDashboard.*` | désactivé, `namespace: ""`, `labels: {}`, `annotations: {}` | ConfigMap du tableau de bord pour le sidecar de Grafana. |
| `podDisruptionBudget.enabled` | `false` | `maxUnavailable: 0`. |
| `nodeSelector`, `tolerations`, `affinity`, `priorityClassName` | vides | Placement sur un nœud dédié à l'antenne. |
| `podAnnotations`, `podLabels`, `serviceAccount.*`, `imagePullSecrets` | — | Habituels. |
| `extraEnv`, `extraEnvFrom`, `extraVolumes`, `extraVolumeMounts`, `extraInitContainers` | vides | Extensions. |

Les jeux de `deploy/helm/radio-server/ci/` sont autant d'exemples : `minimal`, `external-db` (base managée, secrets existants, sortie
restreinte, PDB), `nfs` (Stereo Tool, Icecast, nœud dédié), `smb`, `hostpath-traefik` (k3s mono-nœud), `ingress-tls` (TLS propre sur un
LoadBalancer de studios, hôte d'administration), `multi-station` (mode `all`, Icecast
maison et Ingress du flux), `icecast-stream-single` (une station, Ingress du flux en chemin exact repris d'un objet existant), `secours` (flux de secours au tag distinct du serveur), `metrics` (export
Prometheus, ServiceMonitor, alertes, tableau de bord).

## Sondes

Port dédié `probes.port` (`RADIO_PROBE_PORT`, 8081) : il ne sert que `/healthz/live` et `/healthz/ready`, jamais l'API.

- **`/healthz/live`** répond 503 seulement si la santé est **en panne** (horloge audio figée, contrôle en erreur). Base injoignable, encodeur
  coupé ou silence dégradent la santé sans relancer le pod : l'antenne continue et rejoue ses écritures à leur retour.
- **`/healthz/ready`** répond 503 dès le début de l'arrêt : le Service cesse d'envoyer des postes vers un pod qui s'arrête.
- **Démarrage** : toutes les 2 s, 90 échecs permis (3 min : station chargée, encodeurs et Stereo Tool lancés). **Vivacité** : toutes les
  10 s, 6 échecs (une minute de panne avant relance). **Disponibilité** : toutes les 5 s.

`probes.port: 0` place les sondes sur le port de l'API (mêmes chemins).

## Base de données

- **Intégrée** (défaut) : StatefulSet `<release>-mariadb`, Service du même nom, PVC `data-<release>-mariadb-0` (gardée par
  `helm uninstall`, comme le secret des mots de passe). Fixer `mariadb.image.tag` sur une version mineure en production (`10.11.10`).
- **Externe** : `mariadb.enabled: false` et `externalDatabase.host` + `existingSecret` (mot de passe sans guillemet double : il est cité dans
  la chaîne), ou `externalDatabase.connectionStringSecret` (chaîne MySqlConnector complète). Base et utilisateur existent déjà, en utf8mb4.
  TLS vers la base : `options: CharSet=utf8mb4;SslMode=VerifyFull` (avec MySqlConnector ≥ 2.6.1, livré).
- La chaîne `RADIO_DB` est construite dans le pod : `Password="$(DB_PASSWORD)"` est remplacé par Kubernetes depuis le secret, jamais écrit en
  clair dans un objet.
- **Mots de passe générés** (base intégrée, `admin`) : relus dans le secret existant à chaque `helm upgrade` (`lookup`). Avec un rendu côté
  client (`helm template`, Argo CD, Flux sans accès au cluster), `lookup` ne voit rien : fournir `mariadb.auth.existingSecret` et
  `admin.existingSecret`.

## Initialisation et migrations

Le conteneur d'initialisation `migrate` lance, avant chaque démarrage du serveur :

1. `radio-server migrate` : schéma à jour, idempotent (rien ne change sur une base à jour), en attendant la base jusqu'à
   `databaseWaitSeconds` ;
2. si `station.bootstrap.enabled`, `radio-server station add <code> <nom> --tz <fuseau> --if-missing` : une station existante n'est jamais
   modifiée.

**Pourquoi un conteneur d'initialisation et pas un hook Helm** : avec `Recreate`, il s'exécute après l'arrêt de l'ancienne version et avant
le démarrage de la nouvelle, avec la même image — jamais un ancien serveur à l'antenne sur un schéma migré, ce que ferait un hook
`pre-upgrade` (l'ancien pod tourne encore pendant le hook). Il marche aussi à la première installation (un hook `pre-install` passerait avant
la création de la base intégrée) et avec Argo CD ou Flux, sans Job à nettoyer. La contrepartie : une migration en échec laisse la station
hors antenne jusqu'au retour arrière ; d'où la sauvegarde obligatoire avant chaque montée de version.

Le compte `admin` est créé par le serveur lui-même au premier démarrage, seulement si la base n'a aucun compte (`RADIO_ADMIN_PASSWORD`).

## Médiathèque

Les racines de scan sont des chemins absolus en base (`radio-server root add RADIO /srv/audio/musique`). **Le chemin dans le pod doit être
le même** : avec `media.mountPath: /srv/audio`, une racine `/srv/audio/musique` désigne `musique` dans le volume. L'ajout de fichiers depuis
les postes (ADR-0035) exige l'écriture ; `media.readOnly: true` l'interdit (le poste reçoit l'erreur du serveur). Le serveur ne supprime
de fichier que sur une suppression confirmée depuis un poste ou `media delete --confirm` (complément ADR-0035 du 2026-11-07),
et seulement sous une racine de scan ou le dossier des voice tracks ; un fichier lu par une autre station reste. Avec `media.readOnly: true`,
une suppression est refusée (rien n'est supprimé, ni la fiche ni le fichier, et le poste dit pourquoi).

| `media.type` | Valeurs | Droits |
|---|---|---|
| `existingClaim` | `media.existingClaim`, `media.subPath` | Selon le volume ; `fsGroup: 999` s'applique aux volumes qui le gèrent. |
| `nfs` | `media.nfs.server`, `media.nfs.path` | `fsGroup` ne s'applique pas à NFS : fichiers lisibles (et inscriptibles) par l'UID 999, ou `all_squash,anonuid=999,anongid=999` côté serveur NFS. Options de montage : passer par une PVC (`existingClaim`). |
| `smb` | `media.smb.source` (`//hôte/partage`), `media.smb.secretName` (clés `username`, `password`, `domain` facultative) | PV + PVC créés par le chart (pilote `smb.csi.k8s.io`, `Retain`) ; `uid` / `gid` de l'image ajoutés aux options ; `extraMountOptions` pour `vers=3.0`. |
| `hostPath` | `media.hostPath.path` | Cluster mono-nœud : dossier du nœud lisible (inscriptible) par l'UID 999. Interdit par le profil Pod Security « baseline ». |

Secret SMB : `kubectl -n radio create secret generic radio-smb --from-literal=username=radio --from-literal=password='…'`.

## Réseau, ingress et TLS

### Ingress des postes

`ingress.enabled: true`, `ingress.host`, `ingress.clusterIssuer` (cert-manager) ou `ingress.tls.secretName` (certificat fourni). Avec
`className: nginx` et `nginxDefaults: true`, le chart ajoute :

| Annotation ingress-nginx | Valeur | Pourquoi |
|---|---|---|
| `proxy-body-size` | `0` | Ajout de médias depuis les postes (jusqu'à 4 Go), voice tracks, preset STS. |
| `proxy-request-buffering`, `proxy-buffering` | `off` | Envoi en flux : la barre de progression du poste suit l'envoi réel, sans copie disque dans nginx. |
| `proxy-read-timeout`, `proxy-send-timeout` | `3600` | WebSocket des postes (`/ws/`), analyse après réception, téléchargement des piges. |

Les annotations de `ingress.annotations` l'emportent. Le WebSocket passe sans autre réglage. Un ingress à sous-chemin
(`https://hôte/radio/`) n'est pas pris en charge : le poste construit des chemins absolus.

### Traefik (k3s)

Voir `ci/hostpath-traefik-values.yaml` : `className: traefik`, annotations `traefik.ingress.kubernetes.io/router.entrypoints: websecure` et
`router.tls: "true"`, NetworkPolicy ouverte au namespace `kube-system` (pods `app.kubernetes.io/name: traefik`), `api.trustedProxies:
["10.42.0.0/16"]`. Traefik 3 coupe une requête après 60 s de lecture par défaut : un gros envoi depuis un poste lent échouerait. Sur k3s,
relever les délais du point d'entrée (clés du chart Traefik livré par k3s, à vérifier selon sa version) :

```yaml
# /var/lib/rancher/k3s/server/manifests/traefik-config.yaml
apiVersion: helm.cattle.io/v1
kind: HelmChartConfig
metadata:
  name: traefik
  namespace: kube-system
spec:
  valuesContent: |-
    ports:
      websecure:
        transport:
          respondingTimeouts:
            readTimeout: 0
            writeTimeout: 0
            idleTimeout: 3600s
```

Autres contrôleurs (NGINX Inc, HAProxy…) : `nginxDefaults: false` et leurs propres annotations (corps illimité, pas de tampon, délais d'une
heure, WebSocket).

### Mandataires de confiance

L'ingress termine TLS et parle en HTTP au port 8080. Pour que l'audit garde l'adresse du client et qu'une requête arrivée en HTTPS à l'ingress
soit HTTPS pour le serveur (le mandataire de l'interface Stereo Tool l'exige et pose un cookie `Secure`), le serveur doit croire les en-têtes
`X-Forwarded-For` / `X-Forwarded-Proto` de l'ingress, et d'elle seule : `api.trustedProxies` (réseau des pods du contrôleur). Laissée vide,
la liste vaut les réseaux privés quand un ingress du chart est actif **et** la NetworkPolicy aussi (seul le contrôleur joint alors le
pod) ; sans NetworkPolicy, elle reste vide et `NOTES.txt` avertit.

### TLS propre au serveur

Inutile derrière l'ingress (`api.tls.enabled: false`). À activer pour exposer 8443 directement (Service `LoadBalancer` vers un réseau de
studios, sans ingress) : certificat auto-signé généré sur le volume de données (empreinte : `radio-server tls fingerprint`, confiance au
premier contact d'ADR-0039) ou `api.tls.existingSecret` (secret `kubernetes.io/tls`). Ajouter alors une règle `networkPolicy.extraIngress`
(ipBlock du réseau des studios, port `https`).

### NetworkPolicy

Activée par défaut. L'interface web de `stereo_tool_cmd` écoute **sans mot de passe** : sans politique, tout pod du cluster l'atteindrait
par le Service. La politique n'ouvre le port `http` (et `https`, `stereotool-ui` s'ils existent) qu'au namespace du contrôleur d'ingress
(`networkPolicy.ingressController`, à adapter : `ingress-nginx` par défaut, `kube-system` pour Traefik), plus le pod de `helm test`. La base
intégrée n'accepte que le serveur. La sortie reste libre (serveurs de diffusion, DNS, NFS, SMB, base externe) sauf si `networkPolicy.egress`
est rempli : DNS, base intégrée et Icecast intégré sont alors ajoutés d'office, le reste (NFS, SMB, diffusion) est à déclarer. Les sondes
du kubelet et `kubectl port-forward` ne passent pas par ces règles ; une supervision qui interroge le port `probes` depuis un autre
namespace se déclare dans `networkPolicy.extraIngress`. Le port `metrics` ne s'ouvre qu'aux sources de `metrics.networkPolicy.from`
([supervision](#supervision--prometheus-et-grafana)).

Les alertes Discord (ADR-0053, [guide](administration-web.fr.md#alertes-discord)) sortent en HTTPS vers `discord.com`, depuis le pod qui tient l'antenne. Sortie libre : rien à faire. Sortie
restreinte : autoriser TCP 443 (une NetworkPolicy ne filtre pas par nom). Sans cette ouverture, l'antenne n'est pas touchée : les envois échouent, la page « Alertes » et le journal le disent. Sous un mandataire sortant, `HTTPS_PROXY` est respecté.

Le stockage S3 des piges (ADR-0057, [guide](administration-web.fr.md#stockage-s3-des-piges)) sort vers le port de son service, depuis le pod qui tient l'antenne. Sortie restreinte : l'autoriser. Sans cette ouverture, l'antenne et l'enregistrement ne sont pas touchés : les fichiers attendent sur le disque, et la page, une alerte et `radio_aircheck_s3_late` le disent après deux heures.

### Administration web, hôte d'administration et interface Stereo Tool

Le serveur sert son administration web sous `/admin` ([guide](administration-web.fr.md), ADR-0044) sur le port `http` : **l'ingress des postes
la publie déjà**, `https://<ingress.host>/admin`, sans rien régler. C'est l'adresse qu'ouvre l'entrée « Administration » du
poste. Session par cookie, connexion chiffrée exigée : `api.trustedProxies` (ou la valeur par défaut avec la NetworkPolicy) doit couvrir le
contrôleur d'ingress, sinon le serveur voit une requête en clair et répond « Connexion chiffrée requise ». Le chart pose
`RADIO_MEDIA_ROOT` = `media.mountPath` : les racines de scan ajoutées depuis l'administration restent sous la médiathèque montée.

Deux ingress facultatifs, pour qui veut un hôte séparé (par exemple filtré sur un réseau d'exploitation) :

- **`adminIngress`** : deuxième hôte (`adminIngress.host`), chemins `adminIngress.paths` (`/admin`) vers le port `http`. Avec
  `stereoTool.enabled`, le mandataire de l'interface Stereo Tool (`/api/stations/<station.code>/ui/stereotool`) y est routé aussi, pour
  que « Ouvrir l'interface » fonctionne depuis cet hôte. Le reste de l'API n'y est pas publié.
- **`stereoToolIngress`** (ingress-nginx seulement) : interface de `stereo_tool_cmd` sous `/stereotool/`, vers le port `stereotool-ui` du
  Service (`rewrite-target /$2`), derrière l'authentification externe d'ingress-nginx :
  - `auth-url` : `http://<service>.<namespace>.svc.cluster.local:8080/api/admin/auth-check` ; le serveur répond 200 pour une session
    valide de l'administration web (cookie `radio_admin`, chemin `/`, donc reçu sous `/stereotool/`) qui a le droit `traitement.regler` sur la
    station (partout, en mode plusieurs stations), 401 sinon ;
  - `auth-signin` : `https://<hôte>/admin/login?rd=$escaped_request_uri` ; après connexion, le navigateur revient sur `/stereotool/`.

  Hôte : `stereoToolIngress.host`, sinon `adminIngress.host`. **`/admin` doit être servi sur ce même hôte** (`adminIngress` avec le même
  hôte, ou l'hôte de l'ingress des postes) : le cookie de session ne passe pas d'un hôte à l'autre, et le chart refuse sinon. Le certificat
  est celui de l'hôte qui porte `/admin` (un seul ingress le demande à cert-manager). Le chart pose `RADIO_STEREOTOOL_UI_URL` :
  l'administration web affiche le lien `https://<hôte>/stereotool/` à côté de « Ouvrir l'interface ».

Exemples (hôtes fictifs) :

```yaml
# Tout sur l'hôte des postes : https://radio.example.org/admin et https://radio.example.org/stereotool/
ingress:
  enabled: true
  host: radio.example.org
stereoTool:
  enabled: true
stereoToolIngress:
  enabled: true
  host: radio.example.org
```

```yaml
# Hôte d'administration séparé, réservé à un réseau d'exploitation
adminIngress:
  enabled: true
  host: admin.radio.example.org
  annotations:
    nginx.ingress.kubernetes.io/whitelist-source-range: 192.0.2.0/24
stereoToolIngress:
  enabled: true        # hôte : celui d'adminIngress
```

Sans `stereoToolIngress`, l'administration web (et le poste) ouvrent l'interface Stereo Tool par le mandataire authentifié de l'API.

### Connexion d'applications déclarées (OIDC)

Le serveur peut fournir la connexion d'applications web installées à côté de lui (ADR-0058, [guide](administration-web.fr.md#applications-déclarées)) : la connexion n'aboutit que si la session de l'administration est valide. Désactivé par défaut : aucune route `/oidc`, aucun volume, rien de changé dans le pod.

```yaml
oidc:
  enabled: true
  issuer: https://radio.example.org       # adresse vue par le navigateur, celle de /admin
  emailDomain: radio.example.org          # adresse synthétique : <identifiant>@radio.example.org
  clients:
    - id: wiki
      label: Wiki
      url: https://wiki.example.com
      redirectUri: https://wiki.example.com/auth/oidc.callback
      existingSecret: wiki-oidc           # clé client-secret par défaut (secretKey)
```

```bash
kubectl -n <namespace> create secret generic wiki-oidc --from-literal=client-secret="$(openssl rand -hex 32)"
```

- **Qui entre** : un compte qui a le droit `applications.<id>` ([ADR-0059](adr/0059-droits-par-compte.fr.md)), joker `applications.*`. Les comptes d'avant la mise à jour l'ont reçu : ils ouvraient déjà tout. Un compte créé depuis ne l'a pas : à accorder sur sa page. `minRole`, ancien réglage, reste accepté, et s'ajoute au droit (avertissement au journal) ; une valeur sans lui n'a rien à changer.
- **Redémarrage** : `oidc.*` change la ConfigMap, le pod est relancé (quelques secondes hors antenne). Changer le **contenu du Secret** ne relance rien : monté en fichier, relu à chaque échange, il s'applique dès que le kubelet l'a mis à jour (une minute ou deux). Un Secret absent ou une clé fausse n'empêchent pas le pod de démarrer (source `optional`) : l'antenne ne dépend pas de cette connexion. L'application est alors refusée (`invalid_client`), et le journal le dit.
- **Adresses** : le navigateur va sur `https://<issuer>/oidc/authorize`. L'application, côté serveur, appelle `/oidc/token` et `/oidc/userinfo` :
  - par l'adresse publique si elle fait confiance à son certificat (ingress) ;
  - ou, voisine dans le cluster, par le port `http` du Service (`http://<service>.<namespace>.svc.cluster.local:8080/oidc/token`), avec `oidc.plainBackchannel: true`. Le secret voyage alors en clair sur le réseau des pods. L'application doit le faire par configuration explicite des adresses : la découverte annonce l'adresse publique.
- **NetworkPolicy** : l'application voisine est à ouvrir, le chart ne la connaît pas.

  ```yaml
  networkPolicy:
    extraIngress:
      - from:
          - namespaceSelector:
              matchLabels:
                kubernetes.io/metadata.name: wiki
        ports:
          - port: http
            protocol: TCP
  ```

  Cette règle ouvre tout le port de l'API à ce namespace, sans jeton elle n'y fait rien de plus que depuis le VPN ou l'ingress. Avec `networkPolicy.egress` non vide, l'application n'a rien à ajouter côté sortie du serveur : c'est elle qui appelle.
- **Ingress** : l'ingress des postes publie déjà `/oidc` et `/.well-known`. `adminIngress` ne route que ses `paths` : y ajouter `/oidc` et `/.well-known/openid-configuration` pour passer par cet hôte, et `issuer` doit alors être celui de cet hôte (le cookie de session ne passe pas d'un hôte à l'autre).

## Stereo Tool

`stereoTool.enabled: true` pose `RADIO_STEREOTOOL_CMD` (`/opt/stereotool/stereo_tool_cmd`) : le traitement intégré démarre avec le
serveur (ADR-0041). `stereo_tool_cmd` (version console Linux de Stereo Tool) est un **logiciel propriétaire de Thimeo, jamais livré** :
l'exploitant fournit le binaire et sa licence.

- **Dans l'image** (`binary.source: image`) : construite avec `--build-arg STEREOTOOL_CMD_URL=<lien du binaire>` et
  `--build-arg STEREOTOOL_CMD_SHA256=<empreinte>` (contrôle ELF et SHA-256 ; lien protégé : secret BuildKit `stereotool_netrc`), ou avec
  `deploy/docker/Dockerfile.stereotool` depuis un fichier local. Une telle image ne se publie que dans un registre privé.
- **Depuis un volume** : `binary.source: existingClaim` (PVC) ou `hostPath` (dossier du nœud), monté en lecture seule sur `/opt/stereotool` ;
  le fichier doit être exécutable.

Licence et presets se déposent depuis l'administration web (écran Stereo Tool) ; ils vivent sur le volume de données (`/var/lib/radio-server/stereotool`, licence 0600). Le
port de l'interface (`stereoTool.uiPort`, 8091) doit valoir le réglage en base (`radio-server stereotool enable RADIO --port 8091`).
Stereo Tool consomme à lui seul environ deux cœurs : monter `resources.requests.cpu` (3 à 4) et la limite mémoire.

## Icecast maison et flux public

`icecast.enabled: true` : Deployment `libretime/icecast:2.4.4`, Service `<release>-icecast:8000`, configuration complète dans le secret
`<release>-icecast` (générée depuis les valeurs, mots de passe tirés une fois et conservés ; ou `icecast.existingSecret` avec une clé
`icecast.xml`, et `icecast.sourcePasswordKey` pour le mot de passe source). `fileserve` est désactivé (`icecast.fileserve: false`) :
Icecast ne sert plus les fichiers de son webroot, seulement les points de montage et ses pages de statut, qui restent internes.

**Sorties automatiques** (ADR-0049, `icecast.autoEncoders: true`) : le chart remplit `RADIO_ICECAST_HOST` (`<release>-icecast`),
`RADIO_ICECAST_PORT`, `RADIO_ICECAST_SOURCE_PASSWORD` (Secret) et `RADIO_ICECAST_PUBLIC_URL` (`icecast.publicUrl`, sinon
`https://<icecast.ingress.host>`). Au démarrage, chaque station hébergée qui n'a encore aucune sortie vers cet Icecast (même hôte, ou son nom
complet, même port) ni vers son point de montage reçoit une sortie « web » MP3 128 kb/s vers `/<code en minuscules>` ; une sortie réglée à la
main n'est jamais modifiée. L'adresse du flux de chaque station (`streamUrl`, page Stations) en découle. Sortie de contrôle à la main, si
besoin :

```bash
rs encoder add RADIO controle --host radio-server-icecast --port 8000 --mount /controle \
  --password "$(kubectl -n radio get secret radio-server-icecast -o jsonpath='{.data.source-password}' | base64 -d)"
kubectl -n radio port-forward svc/radio-server-icecast 8000   # puis http://localhost:8000/controle
```

**Ingress du flux** (`icecast.ingress.enabled`, hôte distinct de celui des postes) : `https://<host>/<code>` vers l'Icecast, et rien d'autre.

| Cas | Chemins publiés | Contrôleur |
|---|---|---|
| `mounts: ["/radio", "/autre"]` | ces chemins, `Exact` | tous |
| `mounts: []`, `station.mode: single` | `/<station.code en minuscules>`, `Exact` | tous |
| `mounts: []`, `station.mode: all` | `/[a-z0-9][a-z0-9_-]*$` (ancrée en tête par le contrôleur ; Kubernetes refuse un chemin qui ne commence pas par `/`) : tout point de montage de station, y compris ceux créés plus tard | `ingress-nginx` (`use-regex`) ou `nginx-inc` (`nginx.org/path-regex`) ; `other` exige `mounts` |

Jamais `/admin/…`, `/admin.cgi`, `*.xsl` ni `/` : l'administration et les pages de statut d'Icecast ne sont pas publiées ; un chemin qui n'est
pas un point de montage répond 404. Annotations posées selon `controller` : pas de tampon, délais d'une journée (flux continu). Le certificat :
`clusterIssuer` (cert-manager) ou `tls.secretName` existant. Le pod Icecast n'est relancé que par ce qui change `icecast.xml` : publier,
modifier ou retirer l'Ingress du flux ne coupe pas les auditeurs. `<sources>` est porté à `stations.max + 1` en mode `all`, à deux sources par station + 1 avec le [flux de secours](#flux-de-secours), dont l'expression ci-dessus exclut les montages en mode `all`.

### Reprendre un Ingress de flux fait à la main, sans coupure

Cas d'un Ingress `radio-stream` créé hors chart (hôte `stream.example.org`, chemin `/radio`, certificat `radio-stream-tls` géré par un objet
`Certificate` à part) devant `<release>-icecast` :

1. **Fixer l'adresse publique** dans les valeurs : `icecast.publicUrl: https://stream.example.org`, puis `helm upgrade` (au moment d'une mise
   à jour du chart : le pod du serveur redémarre de toute façon pour la nouvelle image). La station déjà réglée garde sa sortie : elle vise
   `<release>-icecast` et son point de montage, rien n'est créé.
2. **Laisser Helm adopter l'objet existant** (Helm 3.2 ou plus) — même nom, donc mise à jour sur place, ni second objet ni collision d'hôte :
   ```bash
   kubectl -n radio annotate ingress radio-stream meta.helm.sh/release-name=radio-server meta.helm.sh/release-namespace=radio --overwrite
   kubectl -n radio label ingress radio-stream app.kubernetes.io/managed-by=Helm --overwrite
   ```
3. **Activer l'Ingress du chart avec ce nom**, en reprenant ce que l'objet faisait :
   ```yaml
   icecast:
     publicUrl: https://stream.example.org
     ingress:
       enabled: true
       name: radio-stream
       controller: nginx-inc        # ou ingress-nginx
       className: nginx
       host: stream.example.org
       mounts: ["/radio"]          # le chemin actuel ; [] plus tard en mode all (expression régulière)
       clusterIssuer: ""
       tls:
         secretName: radio-stream-tls
   ```
   `helm upgrade` : l'Ingress est modifié sur place (le contrôleur recharge sa configuration sans fermer les connexions ouvertes) ; ni le
   serveur ni Icecast ne redémarrent (ConfigMap et `icecast.xml` inchangés).
4. Vérifier : `curl -sI https://stream.example.org/radio` (200, `audio/mpeg`), `curl -so /dev/null -w '%{http_code}' https://stream.example.org/admin/`
   et `…/status.xsl` (404). Retirer l'Ingress du manifeste hors chart (garder l'objet `Certificate`), sans quoi un `kubectl apply` lui
   rendrait son ancien contenu.

Sans adoption (autre nom) : avec ingress-nginx, les deux objets cohabitent le temps de supprimer l'ancien ; avec NGINX Inc, le plus ancien
objet d'un même hôte gagne (l'autre est ignoré, « host collision ») jusqu'à sa suppression : la bascule se fait à `kubectl delete ingress
radio-stream`, au prix d'un rechargement du contrôleur.

## Plusieurs stations dans un pod

`station.mode: all` (ADR-0049) : le serveur fait tourner **toutes les stations actives de sa base** (`run --all`, `RADIO_STATIONS=*` ;
`stations.codes` pour une liste), `stations.max` au plus (`RADIO_MAX_STATIONS`, 10). Chaque station a son propre moteur, son verrou
d'antenne, ses encodeurs, son logger, sa génération automatique.

- **Créer une radio** : administration › Stations › Créer (ou `POST /api/stations`, ou `rs station add CODE "Nom"` dans le pod) : elle
  démarre en quelques secondes, reçoit sa sortie Icecast `/<code>` (et l'Ingress du flux la publie en mode expression régulière) et, avec une
  médiathèque montée, son dossier `<media.mountPath>/<CODE>` comme racine de scan.
- **Désactiver** : son antenne s'arrête proprement (WebSocket des postes fermé, position notée, sorties fermées, verrou rendu) ; **activer** :
  elle redémarre ; **supprimer** (code tapé en confirmation) : arrêt puis effacement de ses données en base, fichiers gardés.
- **États** : à l'antenne, arrêtée, en attente (limite atteinte), en erreur (démarrage en échec, raison écrite ; bouton Réessayer) — page
  Stations, `GET /api/hosting`, `GET /api/stations`. Une station en panne (horloge audio figée 60 s) est redémarrée seule ; la sonde de vivacité
  ne relance le pod que si toutes les stations sont en panne.
- **Ressources** : `resources.requests` pour toutes les stations (moteur, encodeurs, logger : de l'ordre de 0,2 à 0,3 cœur et 150 à 250 Mio
  par station sans Stereo Tool, à mesurer avec `kubectl top pod`). Un `helm upgrade` arrête et redémarre toutes les stations du pod ensemble.
- **Stereo Tool** : `stereoTool.enabled` ne fournit que le binaire ; chaque station s'active à part (`rs stereotool enable CODE`, environ deux
  cœurs par instance), interface sur le port `8091 + id − 1`, ouverte par l'administration (mandataire de l'API) ; `stereoToolIngress`
  (port unique) ne convient qu'à une station.
- **GPIO et console DHD** (`--gpio`, `--console`) : ignorés en mode `all` (le matériel d'un studio se rattache à une station).

### Passer un déploiement d'une station en mode `all`

1. **Sauvegarder la base** (voir [Sauvegardes](#sauvegardes)).
2. Si le traitement Stereo Tool était actif par `stereoTool.enabled` (variable `RADIO_STEREOTOOL_CMD`), l'activer en base pour la station, car
   en mode `all` la variable ne fait plus que donner le binaire : `kubectl -n radio exec deploy/radio-server -c radio-server -- radio-server
   stereotool enable RADIO`. Son port d'interface reste `8091` s'il est réglé en base ; sinon `8091 + id − 1` (8091 pour la première station).
3. Valeurs : `station.mode: all`, `stations.max` (par exemple 5), `station.code` inchangé (station créée par `bootstrap`), `resources`
   relevées ; avec un Icecast maison et un Ingress de flux, `icecast.publicUrl` fixé (étape 1 de la section précédente).
4. `helm upgrade` : quelques secondes hors antenne, comme toute mise à jour. La station déjà installée **garde ses chemins** : sa racine de
   scan (`/srv/audio`, par exemple) ne change pas, ses piges restent dans `logger/<CODE>`, ses voice tracks dans `voicetracks/<CODE>`, ses
   presets dans `stereotool/<CODE>` ; sa sortie Icecast existante est reconnue (aucune sortie en double). Les autres stations actives de la
   base démarrent aussi ; une station sans racine reçoit `/srv/audio/<CODE>`, que le scan de la station installée saute désormais.
5. Contrôler : page Stations (états, raisons, flux), `kubectl logs deploy/radio-server | grep -i "station"` (« Station X à l'antenne »).
   Désactiver dans l'administration une station qui ne doit pas tourner.
6. Retour arrière : `station.mode: single`, `helm upgrade` ; seule `station.code` retourne à l'antenne, les autres restent en base.

## Flux de secours

`secours.enabled: true` ([ADR-0051](adr/0051-flux-de-secours.fr.md)) : quand le serveur redémarre ou plante, les auditeurs passent sur `/<station>-secours` (repli d'Icecast, `fallback-override`) et entendent **la même
musique, au même endroit du titre**, après un silence de 0,3 à 0,9 s au lieu de 11 à 13 s. Un déploiement à part, `<release>-secours`, lance `radio-server secours` : il **n'écrit jamais en base**, tient
un encodeur en silence sur le montage de secours, et reprend le titre à la position du serveur dès que la source de `/<station>` disparaît. Quand elle revient, Icecast y ramène les auditeurs.
Le serveur de retour reprend là où en est la suite : si le titre a fini pendant l'arrêt, ce que le secours a enchaîné n'est pas rejoué (note « passé pendant l'arrêt (flux de secours) » sur la ligne, liste dans l'incident de reprise,
pas d'as-run, un incident par ligne avec son type) ; il reste ~2 s réentendues au passage, le retard du routeur ([complément ADR-0051 du 2026-11-08](adr/0051-flux-de-secours.fr.md)).
Il ne le fait que si le secours tourne : au démarrage, il vérifie qu'une source tient `/<station>-secours` sur l'Icecast local (journal « Flux de secours en marche … » ou,
en avertissement, « Flux de secours sans effet sur la reprise … »).

```yaml
icecast:
  enabled: true
secours:
  enabled: true
  image:
    tag: "abc1234"       # obligatoire, jamais repris de image.tag : c'est ce qui le fait survivre à une mise à jour du serveur
  stations: [RADIO, AUTRE]   # mode all : obligatoire ; mode single : station.code par défaut
  gainDb: 0              # le son n'a pas Stereo Tool : à caler à l'oreille
```

**Limite du son** : le secours n'a pas Stereo Tool. Pendant une coupure le son est **moins traité** (ni compression, ni égalisation, ni limiteur de Stereo Tool), et le serveur de retour donne encore 5 s de brut, au niveau réglé, le temps que
Stereo Tool se calibre. `secours.gainDb` cale le niveau pour que le passage s'entende le moins possible.

**Ce qui ne redémarre plus** : Icecast et MariaDB ne suivent plus `image.tag` ni la version du chart ; le secours non plus (variables en clair, étiquettes stables, tag à part). Une mise à jour du serveur ne touche
que le serveur. Si une version du chart change un de leurs gabarits, ils redémarrent aussi : le voir avant (`helm diff`, ou comparer deux `helm template`).

**Ne pas changer `image.tag` et `secours.image.tag` dans le même `helm upgrade`** : le serveur serait coupé alors que le secours redémarre, sans instantané. Mettre à jour le serveur d'abord (il migre le schéma), puis le secours, seul,
à un moment calme. Le secours lit seulement les colonnes qu'il connaît : il peut rester en retard sur le serveur tant qu'une migration n'en retire aucune ; si la base devient illisible pour lui (colonne absente), il le dit au journal
(« base illisible, dernier instantane garde ») et continue avec ce qu'il a. Le serveur relancé ne se connecte à Icecast qu'avec du son à envoyer (ADR-0051, complément du 2026-11-05) : avec `instanceId: pod`, qui attend la fin du bail (10 s), les auditeurs restent sur le secours jusque-là.

**Ce qu'un `icecast.existingSecret` doit contenir** : le chart ne touche pas à ce xml et ne relance pas le pod. Ajouter, par station, puis relancer Icecast :

```xml
<limits><sources>…</sources></limits>  <!-- deux sources par station + 1 -->
<mount type="normal">
    <mount-name>/radio</mount-name>
    <fallback-mount>/radio-secours</fallback-mount>
    <fallback-override>1</fallback-override>
</mount>
<mount type="normal">
    <mount-name>/radio-secours</mount-name>
    <hidden>1</hidden>
</mount>
```

**Une station créée à chaud** (mode `all`) n'est couverte qu'une fois ajoutée à `secours.stations` : Icecast n'a pas de repli par motif, et il faut le relancer.

**Sans source, il le dit.** Le secours ne protège une station que si sa sortie locale vers `/<code en minuscules>` est active. Sinon : « Secours inactif » au tableau de bord de l'administration, alerte `Flux de secours sans source` sur les webhooks, `radio_station_secours_ready{station="…"} 0`, et dans le journal du pod, après une minute, un avertissement `sans source depuis … s`. Le serveur apprend les stations couvertes par `RADIO_SECOURS_STATIONS` dans sa ConfigMap : activer ou désactiver `secours.enabled` relance donc le serveur une fois. Le pod du secours n'en dépend pas et ne redémarre pas.

**Volumes et nœuds** : médiathèque et données sont montées en lecture seule (mêmes chemins que le serveur : les fichiers et voice tracks des lignes s'y trouvent). `secours.sameNodeAsServer` (vrai) place le pod sur le nœud du serveur. Sur un cluster de plusieurs nœuds avec un volume
RWO, le secours retient le volume sur ce nœud : un serveur replanifié ailleurs ne l'attacherait pas. Fixer les deux (`nodeSelector` et `secours.nodeSelector`), ou passer en RWX (NFS, SMB) et `sameNodeAsServer: false`.

**Vérifier** : `kubectl logs deploy/<release>-secours` dit « source /radio vue, en veille » et, chaque minute, l'état de l'encodeur et des relais. Essai réel : `kubectl delete pod -l app.kubernetes.io/component=server`, à l'écoute.

### Relais vers un Icecast externe

Le flux public réel part souvent vers un hébergeur, avec une seule connexion source : le repli local ne le protège pas. Sortie relayée : le secours recopie le montage local vers cette sortie (`ffmpeg -c copy`, rien n'est réencodé) et le serveur ne l'encode plus. Comme ffmpeg
est un auditeur de `/<station>`, il passe au secours avec les autres : la connexion vers l'hébergeur ne tombe plus quand le serveur redémarre.

- Administration : Diffusion › la sortie › « Relayée depuis le montage local » (`/radio`), ou `rs encoder relay RADIO externe /radio` (`off` pour retirer). Codec, débit, fréquence, canaux, signal doivent être ceux de la sortie locale, MP3 ou AAC : refus clair sinon.
- **Une coupure d'environ 1 à 3 s sur cette sortie, une fois, à l'activation**, et elle est inévitable : l'hébergeur n'accepte qu'une source ; le serveur ferme la sienne, le relais prend la place. Sans repli chez l'hébergeur, ses auditeurs sont déconnectés et leurs lecteurs se reconnectent. Depuis
  l'administration, le serveur s'arrête tout de suite ; en ligne de commande, il ne le voit qu'à sa relecture (60 s au plus) et le relais patiente.
- **Sans flux de secours en marche, une sortie relayée ne diffuse rien.** Une mise à jour du secours (`secours.image.tag`) coupe les relais quelques secondes (un `helm upgrade` du serveur, non). Retirer le relais d'abord pour désactiver le secours.
- Sortie restreinte (`networkPolicy.egress` non vide) : y autoriser l'hébergeur.
- **Retour arrière** du serveur vers une version sans relais : elle encoderait aussi la sortie relayée (montage occupé, nouvel essai sans fin des deux côtés) : retirer le relais avant.
## Supervision : Prometheus et Grafana

Le serveur expose ses métriques sur un port à part (ADR-0052) : `GET /metrics`, format texte de Prometheus, HTTP en clair, **sans authentification**. La sortie ne contient ni secret, ni chemin,
ni identifiant, ni titre ; ce port ne sert rien d'autre, et `/metrics` n'existe sur aucun autre. L'export ne ralentit pas l'antenne : valeurs en mémoire lues directement, lectures en base en
tâche de fond et gardées une minute, base en panne sans effet sur la réponse.

### Activer

```yaml
metrics:
  enabled: true                 # relance le pod : quelques secondes hors antenne, le titre reprend à sa position
  networkPolicy:
    from:                       # sans cela, la NetworkPolicy ferme le port
      - namespaceSelector:
          matchLabels:
            kubernetes.io/metadata.name: monitoring
  serviceMonitor:
    enabled: true               # exige les CRD du Prometheus Operator
    labels:
      release: kube-prometheus-stack   # ce qu'attend le serviceMonitorSelector de votre Prometheus
  prometheusRule:
    enabled: true
    labels:
      release: kube-prometheus-stack   # ce qu'attend son ruleSelector
  grafanaDashboard:
    enabled: true
    namespace: monitoring       # celui où le sidecar de Grafana cherche ; vide : celui de la release
```

**Seul `metrics.enabled` touche au pod** (ConfigMap, annotations, port) : il redémarre une fois, stratégie `Recreate`. Tout le reste (`networkPolicy.from`, `serviceMonitor`, `prometheusRule`,
`grafanaDashboard`) se pose ensuite sans coupure : à régler à part si l'on veut changer ces objets hors des créneaux de maintenance. L'image doit contenir l'export : sur une image plus ancienne, `RADIO_METRICS_PORT` est ignorée.

Essai sans Prometheus :

```bash
kubectl -n <namespace> port-forward svc/<release>-metrics 8082
curl -s http://localhost:8082/metrics
```

Hors Prometheus Operator, un Prometheus configuré pour les annotations découvre seul le pod (`prometheus.io/scrape`, `port`, `path`). S'il lit à la fois les annotations et un `ServiceMonitor`, retirer l'un des deux : chaque série serait relevée deux fois.

### Grafana

- **Sidecar** (kube-prometheus-stack et chart officiel de Grafana) : `metrics.grafanaDashboard.enabled` crée un ConfigMap étiqueté `grafana_dashboard: "1"`. Le sidecar le reprend s'il cherche dans ce
  namespace (`metrics.grafanaDashboard.namespace`, ou `sidecar.dashboards.searchNamespace` côté Grafana). Dossier : `annotations: {grafana_folder: Radio}` si le sidecar lit cette annotation.
- **À la main** : Dashboards, New, Import, fichier [`deploy/grafana/radio-playout.json`](../deploy/grafana/radio-playout.json), sans autre réglage : la source de données se choisit dans la barre du tableau de bord.
  Conçu pour Grafana 10 ou plus récent.

Le tableau de bord : état de toutes les stations, puis pour la station choisie l'antenne, les niveaux, une frise de ce qui s'est passé, la grille, les incidents, les sorties, le traitement et le processus.

### Depuis un autre cluster

Le port n'a pas d'authentification : **ne jamais le publier tel quel** par un NodePort, un LoadBalancer ou un Ingress ouvert. Quatre façons de le relire de loin, de la plus recommandable à la moins :

| Option | Comment | Pour | Contre |
|---|---|---|---|
| **Écriture distante** (`remote_write`) | Un Prometheus en mode agent (ou Grafana Alloy, vmagent) dans le cluster de la radio lit le `ServiceMonitor` ou les annotations et pousse vers le Prometheus, Mimir ou Thanos central. | Rien d'ouvert en entrée côté radio. Sortie seule, en TLS. Les données patientent sur disque si le lien tombe : pas de trou à la reprise. | Un composant de plus dans le cluster. |
| **Réseau privé** (WireGuard, maillage) | Le Prometheus central lit directement le Service `<release>-metrics` à travers le VPN. `metrics.networkPolicy.from` : `ipBlock` du réseau du VPN. | Rien à ajouter si le VPN existe. Un seul Prometheus, une seule configuration. | Le relevé dépend du lien : VPN coupé, trou dans les courbes et `RadioServerDown` à tort. Il faut router le réseau des Services ou des pods, et lire en clair à l'intérieur du tunnel. |
| **Fédération** | Le Prometheus central lit `/federate` d'un Prometheus local, avec `match[]={__name__=~"radio_.*"}`. | Alertes locales qui survivent à la perte du lien. | Deux Prometheus à tenir, un `/federate` à protéger lui aussi (TLS et authentification), et le central ne voit que le dernier point de chaque relevé. |
| **Ingress avec authentification** | Un Ingress à vous vers `<release>-metrics` : TLS, authentification (`auth-type: basic` sur ingress-nginx), liste blanche d'adresses. `metrics.networkPolicy.from` : le contrôleur d'ingress. Le chart ne le crée pas. | Un simple `scrape_configs` avec `basic_auth`, sans VPN ni composant. | Une porte de plus sur Internet, un secret à faire tourner, et un relevé qui dépend du lien, comme par VPN. |

Dans tous les cas, `prometheusRule` ne se rend que là où vit un Prometheus Operator : avec un Prometheus central, copier les règles de `templates/metrics-prometheusrule.yaml` chez lui et régler le filtre (`metrics.prometheusRule.selector`, `namespace` par défaut, qu'un `scrape_config` à la main ne pose pas forcément). Grafana n'a besoin d'accéder qu'au Prometheus qui reçoit les données, jamais au serveur d'antenne.

### Alertes

`metrics.prometheusRule.enabled` crée les alertes de ce tableau. Le filtre `metrics.prometheusRule.selector` vaut par défaut `namespace="<namespace de la release>"`, étiquette posée par un `ServiceMonitor`.

| Alerte | Quand | Gravité |
|---|---|---|
| `RadioServerDown` | Plus aucune métrique depuis 5 min (pod arrêté, port injoignable) : les autres alertes ne peuvent plus se déclencher. | `critical` |
| `RadioStationOffAir` | Ni le serveur ni un studio ne tient l'antenne depuis 1 min, station en erreur comprise. | `critical` |
| `RadioStationSilence` | Le serveur tient l'antenne, bus en silence depuis plus de 1 min (après les 10 s du détecteur). | `critical` |
| `RadioEncoderDisconnected` | Une sortie n'envoie plus rien depuis 2 min. | `warning` |
| `RadioStationFewHoursAhead` | Moins de `minHoursAhead` heures générées d'avance depuis 30 min (24 par défaut ; 0 : pas d'alerte, la règle n'est pas créée). | `warning` |
| `RadioSecoursWithoutSource` | Avec `secours.enabled` seulement : une station couverte sans sortie locale active depuis 5 min. | `warning` |
| `RadioAircheckS3Late` | Les piges d'une station ne partent plus vers le stockage S3 (ADR-0057). L'antenne et l'enregistrement continuent ; le disque se remplit. | `warning` |

### Métriques

Étiquette `station` : code de la station. Étiquette `encoder` : nom de la sortie. Rien d'autre que des constantes du code dans les autres étiquettes.

| Métrique | Type | Contenu |
|---|---|---|
| `radio_station_hosted` | jauge | 1 : le moteur tourne ici ; 0 : il devrait (`station.mode: all`, station en démarrage, en attente ou en erreur). |
| `radio_station_on_air` | jauge | 1 : le serveur tient l'antenne. |
| `radio_station_studio_on_air` | jauge | 1 : un poste studio tient l'antenne, serveur en veille chaude. |
| `radio_station_mode{mode}` | jauge | 1 pour le mode en cours : `auto`, `assist`, `live`. |
| `radio_station_health_status` | jauge | Santé : 0 ok, 1 dégradée, 2 en panne. |
| `radio_station_health_check_status{check}` | jauge | Même échelle, par contrôle : `audio`, `base`, `silence`, `encodeurs`, `traitement`, `logger`. |
| `radio_station_silence_active` | jauge | 1 : le serveur tient l'antenne et son bus est en silence. |
| `radio_station_silence_duration_seconds` | jauge | Durée du silence en cours. |
| `radio_station_air_peak_dbfs{channel}`, `radio_station_air_rms_dbfs{channel}` | jauge | Crête et RMS du bus d'antenne, sur 50 ms au moment du relevé ; -200 : silence. `channel` : `left`, `right`. |
| `radio_station_item_remaining_seconds` | jauge | Reste de l'élément à l'antenne. |
| `radio_station_schedule_offset_seconds` | jauge | Décalage sur la grille, positif en retard. |
| `radio_station_pending_items` | jauge | Éléments à venir dans la playlist. |
| `radio_station_listeners` | jauge | Auditeurs connectés, quand le sondage les connaît. |
| `radio_station_database_up` | jauge | 1 : écritures différées à jour et dernière lecture de l'export réussie. |
| `radio_station_database_pending_writes` | jauge | Écritures différées en attente. |
| `radio_station_scheduled_ahead_seconds` | jauge | Programmation générée d'avance sans trou, liste principale (lue en base, ~60 s). |
| `radio_station_media_missing_items` | jauge | Éléments de la médiathèque dont le fichier manque (lu en base, ~60 s). |
| `radio_station_secours_ready` | jauge | Par station couverte par le flux de secours : 1 s'il a une source, 0 sinon (lu en base, ~60 s). Absente sans `secours.enabled`. |
| `radio_aircheck_s3_pending_files`, `radio_aircheck_s3_pending_bytes`, `radio_aircheck_s3_oldest_pending_age_seconds` | jauge | Stockage S3 des piges (ADR-0057), séries présentes seulement quand l'envoi est actif : ce qui attend de partir. |
| `radio_aircheck_s3_late`, `radio_aircheck_s3_low_disk` | jauge | 1 : retard significatif ; espace libre bas avec des fichiers en attente. |
| `radio_aircheck_s3_remote_files`, `radio_aircheck_s3_missing_files` | jauge | Heures connues dans le bucket ; heures envoyées absentes du dernier inventaire. |
| `radio_aircheck_s3_uploaded_files_total`, `radio_aircheck_s3_uploaded_bytes_total`, `radio_aircheck_s3_failures_total` | compteur | Envois vérifiés et échecs depuis le démarrage. |
| `radio_aircheck_s3_last_upload_timestamp_seconds`, `radio_aircheck_local_free_bytes` | jauge | Dernier envoi vérifié ; espace libre du volume des piges. |
| `radio_incidents_total{kind}` | compteur | Incidents par nature, depuis le démarrage de l'API ou de la station. |
| `radio_encoder_connected{encoder}` | jauge | 1 : sortie connectée, et ses octets avancent. |
| `radio_encoder_sent_bytes_total{encoder}` | compteur | Octets envoyés au serveur de flux. |
| `radio_encoder_reconnects_total{encoder}`, `radio_encoder_restarts_total{encoder}` | compteur | Reconnexions ; relances par le chien de garde. |
| `radio_encoder_dropped_blocks_total{encoder}` | compteur | Blocs audio perdus par la sortie. |
| `radio_processing_state{state}` | jauge | Stereo Tool, 1 pour l'état en cours : `off`, `processed`, `bypass`, `failsafe`, `starting`. |
| `radio_processing_output_level_db` | jauge | Niveau du traité servi aux sorties. |
| `radio_processing_restarts_total` | compteur | Relances de Stereo Tool. |
| `radio_server_info{version,contract}` | jauge | Version du serveur et contrat de l'API du poste ; toujours 1. |
| `radio_server_uptime_seconds` | jauge | Durée de fonctionnement. |
| `radio_server_database_cache_age_seconds` | jauge | Âge des valeurs lues en base. |
| `radio_metrics_collect_errors_total` | compteur | Sections de l'export en erreur. |
| `process_start_time_seconds`, `process_cpu_seconds_total`, `process_resident_memory_bytes`, `process_num_threads` | | Processus, noms standard ; sous-processus (ffmpeg, Stereo Tool) non compris. |
| `dotnet_total_memory_bytes`, `dotnet_threadpool_threads`, `dotnet_gc_collections_total{generation}`, `dotnet_gc_pause_seconds_total` | | Runtime .NET. |

## Flux de mise à jour des postes

Le serveur sert le flux de mise à jour du poste, Windows et macOS, sous `/updates/`, sans jeton (dossier `/var/lib/radio-server/updates` du volume de données). Le serveur s'en remplit seul à partir d'une source ([ADR-0055](adr/0055-le-serveur-reprend-les-versions-du-poste.fr.md)) :

```yaml
updates:
  source:
    url: "https://telechargement.example.org/poste/"   # dossier où la CI du poste publie poste.<canal>.json et ses fichiers, sans identifiant dans l'adresse
    intervalMinutes: 15
    existingSecret: ""                                  # compte de lecture, s'il en faut un (clés user et password)
```

- Le serveur lit la source peu après son démarrage, puis à cet intervalle, et ne reprend une version que si elle va avec lui : même majeur du contrat d'API, mineur pas plus récent que le sien. Sinon elle reste de côté. Déployer un serveur amène donc le poste qui l'attendait, à la reprise suivante.
- Une reprise ne touche pas à l'antenne. Il faut 2 Go libres en plus du téléchargement. Tout échec s'arrête au journal, et la page **Postes** de l'administration le montre.
- **Figer les postes** : retirer `updates.source.url`. Le flux reste sur la dernière version reprise.
- **Sans source**, le dossier se remplit à la main, avec les paquets d'une version publiée du poste :
  `kubectl -n radio cp ./client-releases/. <pod>:/var/lib/radio-server/updates -c radio-server`.

Les postes relisent le flux au lancement, à la connexion et toutes les six heures. Une nouvelle version s'applique à leur sortie, jamais pendant l'antenne. Le premier poste s'installe depuis `/admin/telecharger`.

## Mises à jour

- **Avant** : sauvegarder la base (les migrations EF ne se défont pas) et lire les notes de version.
- `helm upgrade radio-server deploy/helm/radio-server -n radio -f ma-radio.yaml` relance le pod : l'ancien s'arrête d'abord (SIGTERM :
  position du titre à l'antenne notée, verrou rendu), le conteneur `migrate` met le schéma à jour, puis le nouveau serveur **reprend le titre
  à sa position** (ou enchaîne si sa fin était trop proche). **Quelques secondes hors antenne** : arrêt, tirage de l'image s'il n'est pas en
  cache, démarrage. Éviter les minutes qui précèdent une heure fixe ; pré-tirer l'image sur le nœud réduit la coupure.
- Une modification de la configuration (ConfigMap) relance aussi le pod (annotation `checksum/config`). Icecast, MariaDB et le flux de secours ne suivent plus le tag du serveur ni la version du chart : seul un réglage qui change leur propre gabarit les relance.
- Avec le [flux de secours](#flux-de-secours), les auditeurs n'entendent qu'un silence de moins d'une seconde, puis le titre sans traitement jusqu'au retour du serveur. Ne jamais changer `image.tag` et `secours.image.tag` dans le même `helm upgrade`.
- **Retour arrière** : `helm rollback` remet l'image et les valeurs précédentes, mais pas le schéma : si la nouvelle version a migré la base,
  restaurer la sauvegarde prise avant la mise à jour (serveur arrêté).

## Sauvegardes

Rien n'est sauvegardé par le chart.

- **Base intégrée** : `kubectl -n radio exec radio-server-mariadb-0 -- sh -c 'mariadb-dump --single-transaction --routines -uroot -p"$MARIADB_ROOT_PASSWORD" radio' > radio-$(date +%F).sql`,
  ou un instantané de la PVC `data-radio-server-mariadb-0` (CSI, Velero). Restauration serveur arrêté :
  `kubectl -n radio scale deploy/radio-server --replicas=0`, `mariadb … radio < dump.sql`, puis `--replicas=1`.
- **Volume de données** (`radio-server-data`) : piges (obligation légale de conservation), voice tracks, licence et presets Stereo Tool, flux
  du poste. Instantané CSI, Velero / restic, ou `kubectl cp` des dossiers `stereotool` et `voicetracks` au minimum.
- **Médiathèque** : sauvegardée là où elle vit (NAS, partage).

## Désinstallation

`helm uninstall radio-server -n radio` retire le serveur, la base et les Services, mais **garde** la PVC de données
(`persistence.keep`), la PVC de la base (StatefulSet) et le secret des mots de passe (pour qu'une réinstallation retrouve la base). Les
supprimer à la main pour tout effacer.

## Précautions et limites

- **Audio temps réel sur un nœud partagé** : le serveur produit le son au rythme de son horloge logicielle ; un nœud saturé (autres charges,
  voisins bruyants, swap) provoque des trous dans le flux. Réserver un nœud à l'antenne (`nodeSelector` + `tolerations` sur un nœud teinté),
  donner une `priorityClassName` élevée, garder des requêtes CPU généreuses.
- **Pas de limite CPU** par défaut : avec une limite, le quota CFS suspend tout le processus jusqu'à la fin de la période (100 ms) dès que le
  quota est consommé ; une rafale (analyse d'un fichier, encodeurs, Stereo Tool, ramasse-miettes) devient un trou audio. La requête réserve la
  part de CPU (poids cgroup). Pour des cœurs exclusifs : QoS Guaranteed (requêtes = limites, CPU entiers) et `cpuManagerPolicy: static` sur
  le nœud, à mesurer avant.
- **Mémoire** : la limite couvre aussi les sous-processus ffmpeg et `stereo_tool_cmd` ; un dépassement tue le pod (OOMKilled), relancé à sa
  position. Ajuster après mesure (`kubectl top pod`).
- **Une seule réplique** du serveur, jamais plus : la haute disponibilité n'est pas un second serveur (le verrou d'antenne le refuserait, ADR-0008) mais un
  redémarrage rapide et, si `secours.enabled`, le [flux de secours](#flux-de-secours) pendant ce redémarrage : la même musique au même endroit du titre, sans traitement, par un processus qui n'écrit jamais en base et ne
  prend pas le verrou. Il ne couvre ni le nœud, ni Icecast. Nœud perdu : Kubernetes recrée le pod ailleurs après la tolérance `unreachable` (5 min par défaut) ; la réduire
  (`tolerations` `node.kubernetes.io/unreachable`, `tolerationSeconds: 30`) raccourcit la coupure, avec des volumes qui peuvent se
  rattacher ailleurs (pas `local-path`).
- **Identité dans le verrou d'antenne** : par défaut le nom de la release, stable, pour reprendre l'antenne sans attendre la fin du bail
  après un arrêt brutal. Revers : un pod fantôme sur un nœud isolé (réseau coupé, kubelet figé) et son remplaçant ont la même identité.
  `instanceId: pod` donne à chaque pod la sienne : le remplaçant attend la fin du bail (10 s) mais ne peut jamais prendre l'antenne en double.
- **Vidages de nœud** (mises à jour automatiques du cluster) : sans budget, l'antenne coupe quelques secondes au moment du vidage ;
  `podDisruptionBudget.enabled: true` bloque le vidage jusqu'à ce qu'un humain déplace le pod au bon moment.
- **Stockage éphémère** : la copie fichier des journaux vit dans un emptyDir sans limite par défaut ; une `logs.file.sizeLimit` dépassée
  évincerait le pod (coupure d'antenne). `logs.file.enabled: false` la supprime (la sortie standard reste).
- **Pod Security** : le chart respecte le profil « restricted », sauf `hostPath` (médiathèque ou Stereo Tool), qui exige « privileged »
  pour le namespace.
- **`kubectl exec` sur un hôte Ubuntu 26.04 (noyau 7.0)** : containerd y donne aux processus lancés à côté du processus principal le profil
  AppArmor empilé `cri-containerd.apparmor.d//&unconfined`, qui interdit à un processus de signaler ses propres threads. Le
  ramasse-miettes .NET suspend les threads par signal : une commande qui alloue beaucoup (`migrate-mairlist`, `scan`, `analyze`) s'arrête
  après quelques secondes, sans message, code 139 (`dmesg` : `.NET BGC … general protection fault … in libc.so.6`, dotnet/runtime#136603).
  Le serveur lui-même (processus principal) n'est pas touché ; la commande l'annonce au démarrage (« Profil AppArmor empile »). Deux
  issues : lancer la commande comme processus principal d'un **pod ponctuel** (même image, mêmes variables `RADIO_DB`, médiathèque montée
  si besoin, étiquette autorisée par la NetworkPolicy de la base), ou poser `podSecurityContext.appArmorProfile.type: Unconfined` (pod
  recréé, donc coupure brève ; `kubectl exec` fonctionne ensuite).
- **Console DHD, GPIO série** (`--console`, `--gpio`) : la console est jointe en TCP (sortie autorisée par défaut) ; un boîtier GPIO USB
  exige un accès au périphérique du nœud, non prévu par le chart.
