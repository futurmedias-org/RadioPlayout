# On-air server on Kubernetes (Helm chart)

**English** · [Français](kubernetes.fr.md)

The chart `deploy/helm/radio-server` deploys the on-air server of **one station** (or of all the stations of its database, `station.mode: all`): a single instance on air, its MariaDB 10.11 database
(built-in or external), its data volume, the library mounted at the path of the scan roots in the database, and the studio app API behind an
ingress with a real certificate. Decisions and trade-offs: [ADR-0043](adr/0043-deploiement-helm.md) (chart) and
[ADR-0042](adr/0042-kubernetes.md) (server in a container). Server variables: [configuration.md](configuration.md). Web administration:
[administration-web.md](administration-web.md). Going-live checklist:
[mise-en-antenne.md](guide/administration/mise-en-antenne.md).

Several stations: either **one pod for all** (`station.mode: all`, [ADR-0049](adr/0049-hebergement-multi-stations.md): stations
are created, activated and deactivated in the administration, without `helm`, see [Several stations in one pod](#several-stations-in-one-pod)),
or several releases (one per namespace, or different release names), each with its values file kept outside this repository.

## What the chart does

| Object | Role |
|---|---|
| Deployment `<release>` (1 replica, `Recreate`) | `radio-server run <station>` (or `run --all` in `all` mode); `migrate` init container: schema up to date (waiting for the database), station `station.code` created if missing. |
| StatefulSet `<release>-mariadb` | Built-in database (`mariadb.enabled`, default): MariaDB 10.11, utf8mb4, persistent volume, passwords generated once and kept. |
| PVC `<release>-data` | `/var/lib/radio-server`: air-check recordings of the logger, voice tracks, Stereo Tool presets and licence, studio app update feed, own TLS certificate. |
| Library | Existing PVC, NFS, SMB (CSI driver: PV + PVC from the chart) or node folder, mounted at `media.mountPath` (`/srv/audio`). |
| Service `<release>` | `http` 8080 (API, WebSocket, `/updates/`, Stereo Tool proxy), `probes` 8081 (`/healthz/*` only); `https` if own TLS; `stereotool-ui` 8091 if Stereo Tool. |
| Ingress | Studio apps at `https://<host>` and web administration at `https://<host>/admin`; optionally, a separate administration host and the Stereo Tool interface behind ingress-nginx external authentication. |
| NetworkPolicy | API (and Stereo Tool interface) open to the ingress controller only; database closed to everything except the server (and the fallback stream); restricted egress as an option. |
| Secret `<release>` | Generated passwords (built-in database, initial `admin`), kept on uninstall. |
| Icecast (optional) | Home-run Icecast: one `/<code>` mount point per station, "web" output created automatically; optionally, an Ingress for the public stream that publishes only the mount points. |
| Fallback stream (optional) | Deployment `<release>-secours`: `radio-server secours`, Icecast fallback and relay of external outputs, never a write to the database ([further down](#fallback-stream)). |
| PodDisruptionBudget (optional) | Blocks node drains until a human has moved the air. |
| Prometheus export (optional) | Service `<release>-metrics` (ClusterIP, `/metrics` only); optionally, `ServiceMonitor`, `PrometheusRule` and Grafana dashboard ConfigMap. |
| `helm test` | `/api/health` answers 200 through the Service. |

## Prerequisites

- Kubernetes ≥ 1.25; a CNI that enforces NetworkPolicy (Calico, Cilium, k3s…) so that the default policy protects something.
- An ingress controller (ingress-nginx by default, Traefik supported); cert-manager and a `ClusterIssuer` for the certificate of the studio app
  host (or a TLS secret you provide).
- A `StorageClass` for the data volume and the database (`ReadWriteOnce` is enough: a single instance).
- The library: NFS share, SMB share with the [csi-driver-smb](https://github.com/kubernetes-csi/csi-driver-smb) driver, existing PVC,
  or node folder (single-node cluster).
- The server image in a registry the cluster can reach (see [Image](#image)) and an `imagePullSecrets` if this registry is private.
- A node able to hold real-time audio: see [Precautions](#precautions-and-limits).

## Image

`deploy/docker/Dockerfile` (context: repository root): .NET 8 SDK to publish, `aspnet:8.0-bookworm-slim` + ffmpeg + tzdata to
run, user `radio` with UID / GID **999**, `/app` in the `PATH`, probes on 8081, `CMD ["run"]` (station: `RADIO_STATION`).

```bash
docker buildx build --platform linux/amd64,linux/arm64 -f deploy/docker/Dockerfile \
  --build-arg RADIO_VERSION=0.1.0 -t registry.example.org/radio-playout/radio-server:0.1.0 --push .
```

The images published by the project are in `ghcr.io/futurmedias-org/radio-server`, and the chart in
`oci://ghcr.io/futurmedias-org/charts/radio-server`. For a private registry: a `kubernetes.io/dockerconfigjson` secret with a
read-only key, `imagePullSecrets: [{ name: … }]`, `image.pullPolicy: IfNotPresent`, and `image.tag` always in quotes (an all-digit
commit would be read as a number).

## Installation

```bash
kubectl create namespace radio
# Private registry (optional)
kubectl -n radio create secret docker-registry registre --docker-server=registry.example.org \
  --docker-username=<account> --docker-password=<token>
helm install radio-server deploy/helm/radio-server -n radio -f ma-radio.yaml
# or, from the project registry: helm install radio-server oci://ghcr.io/futurmedias-org/charts/radio-server -n radio -f ma-radio.yaml
```

Minimal `ma-radio.yaml` (ingress-nginx, cert-manager, NFS library):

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

The release name `radio-server` gives objects named `radio-server` (Deployment, Service, Ingress); any other name gives
`<release>-radio-server`. Helm then prints `NOTES.txt`: initialisation log, studio app address, `admin` password,
first commands. On the studio app side: address `https://radio.example.org`, entered with `https://` and without a port; the certificate is valid, so the
studio app accepts it without pinning (ADR-0039).

First commands, in the pod (the binary is in the `PATH`):

```bash
alias rs='kubectl -n radio exec -it deploy/radio-server -c radio-server -- radio-server'
kubectl -n radio get secret radio-server -o jsonpath='{.data.admin-password}' | base64 -d; echo   # initial admin password
rs user set admin --password '…'
rs user add julie --allow 'antenne.*@RADIO,mediatheque.voir@RADIO,mediatheque.ecouter@RADIO' --password '…'   # permissions: ADR-0059; a new account has none
rs user totp-reset julie   # lost phone: clears the account's phone code (ADR-0056), it will link it again at its next login
rs category add RADIO MUSIQUE Musique --kind Music
rs root add RADIO /srv/audio/musique --kind Music --category MUSIQUE
rs scan RADIO
rs program demo RADIO
```

## Main values

The comments in `values.yaml` are authoritative; `values.schema.json` rejects an unknown key and values outside the list, and the chart rejects
incomplete combinations with a message in French (NFS library without a server, external database without a secret, duplicate ports…).

| Value | Default | Role |
|---|---|---|
| `image.repository`, `image.tag`, `image.pullPolicy` | example registry, `appVersion`, `IfNotPresent` | Server image. |
| `station.code` | `RADIO` | Station held on air (`RADIO_STATION`, argument of `run`); in `all` mode, first station created by `bootstrap`. |
| `station.mode` | `single` | `single`: one station (same rendering as before); `all`: all the active stations of the database (`run --all`, `RADIO_STATIONS`). |
| `stations.max`, `stations.codes` | `10`, `[]` | `all` mode: `RADIO_MAX_STATIONS`; non-empty `codes` = only these stations (`RADIO_STATIONS=A,B`). |
| `station.bootstrap.*` | enabled, `Ma radio`, `Europe/Paris` | Station created at first start if missing, never modified afterwards. |
| `station.extraArgs` | `[]` | Arguments of `run`, e.g. `["--emergency-category", "SECOURS", "--logger-days", "30"]`. |
| `admin.existingSecret`, `admin.passwordKey` | empty, `admin-password` | Initial password of `admin` (`RADIO_ADMIN_PASSWORD`); empty: generated and kept in the chart's secret. |
| `api.trustedProxies` | `[]` | `RADIO_TRUSTED_PROXIES`; empty: private networks if an ingress is active and the NetworkPolicy too, otherwise none. |
| `api.tls.*` | disabled | The server's own HTTPS (direct exposure, no ingress). |
| `api.secret.existingSecret` | empty | `RADIO_API_SECRET` (otherwise generated and kept in the database). |
| `api.totp.enabled` | `true` | `RADIO_TOTP`: phone code for password logins ([ADR-0056](adr/0056-double-authentification.md)); `false`: password only for the whole server, enrolments kept. |
| `instanceId` | empty (release name) | `RADIO_INSTANCE_ID`; `pod`: pod name. |
| `databaseWaitSeconds` | `300` | `RADIO_DB_WAIT`. |
| `logs.format`, `logs.level`, `logs.file.*` | `json`, `Information`, file copy in emptyDir | Logs; `kubectl logs` remains the main source. |
| `extraConfig` | `{}` | Extra `RADIO_*` variables (ConfigMap). |
| `mariadb.enabled`, `mariadb.auth.existingSecret`, `mariadb.persistence.*` | `true`, empty, `10Gi` | Built-in database. |
| `externalDatabase.*` | — | External database: `host`, `port`, `database`, `username`, `existingSecret` + `passwordKey`, or `connectionStringSecret`; `options`. |
| `persistence.*` | `50Gi`, `keep: true` | Data volume (`existingClaim` to reuse a PVC). |
| `secretsKey.existingSecret`, `secretsKey.key` | empty, `secrets-key` | `RADIO_SECRETS_KEY`, encryption key for the secrets kept in the database ([S3 storage of air-check recordings](administration-web.md#s3-storage-of-air-check-recordings), phones linked to accounts). Empty: `secrets.key` file on the data volume. Provide it if the volume is not persistent, or if several releases share a database, with the same Secret for all. Lost key: no phone code is accepted any more, see `rs user totp-reset`. The fallback stream does not need it. The S3 secret key itself is set in the administration, never here. |
| `media.type` | `none` | `existingClaim`, `nfs`, `smb`, `hostPath` or `none` (NOTES warns). |
| `service.type` | `ClusterIP` | `LoadBalancer` / `NodePort` for direct exposure. |
| `ingress.*` | disabled, `nginx` | Studio app host, `clusterIssuer`, TLS, `nginxDefaults`, `annotations`. |
| `adminIngress.*`, `stereoToolIngress.*` | disabled | Optional: second host for `/admin`, Stereo Tool interface under `/stereotool/`, see [further down](#web-administration-administration-host-and-stereo-tool-interface). |
| `networkPolicy.*` | enabled, namespace `ingress-nginx` | Allowed ingress controller, extra ingress and egress rules. |
| `stereoTool.*` | disabled | Built-in processing, interface port, origin of the binary. |
| `icecast.*` | disabled | Home-run Icecast; `autoEncoders` (true: `RADIO_ICECAST_*` variables), `publicUrl`, `fileserve` (false), `sourcePasswordKey`. |
| `icecast.ingress.*` | disabled | Public stream: `host`, `controller` (`ingress-nginx`, `nginx-inc`, `other`), `mounts`, `className`, `clusterIssuer`, `tls`, `name`, `annotations`. |
| `secours.enabled`, `secours.image.tag`, `secours.stations`, `secours.gainDb` | disabled, empty (required, never `image.tag`), depends on the mode, `0` | Fallback stream: see [further down](#fallback-stream). |
| `secours.image.repository`, `secours.image.pullPolicy` | those of `image` | Fallback image. |
| `secours.sameNodeAsServer`, `secours.affinity`, `secours.nodeSelector`, `secours.tolerations`, `secours.priorityClassName` | true, empty | Placement; non-empty `affinity` replaces `sameNodeAsServer`. |
| `secours.resources`, `secours.podSecurityContext`, `secours.containerSecurityContext`, `secours.probePort` | 100m / 192 Mi, memory limit 512 Mi, "restricted", `8082` | No CPU limit, like the server. |
| `secours.extraArgs`, `secours.extraEnv`, `secours.extraVolumes`, `secours.extraVolumeMounts`, `secours.podAnnotations`, `secours.podLabels` | empty | Extensions (`--rate` if the server runs at another frequency). |
| `resources` | requests 1 CPU / 1 Gi, memory limit 2 Gi | **No CPU limit**. |
| `probes.*` | port 8081 | Startup, liveness and readiness probes. |
| `metrics.enabled`, `metrics.port` | `false`, `8082` | Prometheus export (`RADIO_METRICS_PORT`): dedicated port, Service `<release>-metrics`, `prometheus.io/*` annotations; see [further down](#monitoring-prometheus-and-grafana). |
| `metrics.networkPolicy.from` | `[]` | Sources allowed on this port; empty: none. |
| `metrics.serviceMonitor.*` | disabled, `labels: {}`, `interval: 30s` | Prometheus Operator `ServiceMonitor`. |
| `metrics.prometheusRule.*` | disabled, `labels: {}`, `selector: ""`, `minHoursAhead: 24` | Prometheus Operator alerts. |
| `metrics.grafanaDashboard.*` | disabled, `namespace: ""`, `labels: {}`, `annotations: {}` | Dashboard ConfigMap for the Grafana sidecar. |
| `podDisruptionBudget.enabled` | `false` | `maxUnavailable: 0`. |
| `nodeSelector`, `tolerations`, `affinity`, `priorityClassName` | empty | Placement on a node dedicated to the air. |
| `podAnnotations`, `podLabels`, `serviceAccount.*`, `imagePullSecrets` | — | The usual ones. |
| `extraEnv`, `extraEnvFrom`, `extraVolumes`, `extraVolumeMounts`, `extraInitContainers` | empty | Extensions. |

The sets in `deploy/helm/radio-server/ci/` are so many examples: `minimal`, `external-db` (managed database, existing secrets, restricted
egress, PDB), `nfs` (Stereo Tool, Icecast, dedicated node), `smb`, `hostpath-traefik` (single-node k3s), `ingress-tls` (own TLS on a
studio LoadBalancer, administration host), `multi-station` (`all` mode, home-run Icecast
and stream Ingress), `icecast-stream-single` (one station, stream Ingress on an exact path taken over from an existing object), `secours` (fallback stream with a tag distinct from the server's), `metrics` (Prometheus
export, ServiceMonitor, alerts, dashboard).

## Probes

Dedicated port `probes.port` (`RADIO_PROBE_PORT`, 8081): it serves only `/healthz/live` and `/healthz/ready`, never the API.

- **`/healthz/live`** answers 503 only if health is **down** (frozen audio clock, check in error). Unreachable database, cut encoder
  or silence degrade health without restarting the pod: the air continues and replays its writes when they return.
- **`/healthz/ready`** answers 503 as soon as shutdown begins: the Service stops sending studio apps to a pod that is stopping.
- **Startup**: every 2 s, 90 failures allowed (3 min: station loaded, encoders and Stereo Tool started). **Liveness**: every
  10 s, 6 failures (one minute of failure before restart). **Readiness**: every 5 s.

`probes.port: 0` puts the probes on the API port (same paths).

## Database

- **Built-in** (default): StatefulSet `<release>-mariadb`, Service of the same name, PVC `data-<release>-mariadb-0` (kept by
  `helm uninstall`, like the passwords secret). Pin `mariadb.image.tag` to a minor version in production (`10.11.10`).
- **External**: `mariadb.enabled: false` and `externalDatabase.host` + `existingSecret` (password without a double quote: it is quoted in
  the string), or `externalDatabase.connectionStringSecret` (full MySqlConnector string). Database and user already exist, in utf8mb4.
  TLS to the database: `options: CharSet=utf8mb4;SslMode=VerifyFull` (with MySqlConnector ≥ 2.6.1, shipped).
- The `RADIO_DB` string is built in the pod: `Password="$(DB_PASSWORD)"` is replaced by Kubernetes from the secret, never written in
  clear in an object.
- **Generated passwords** (built-in database, `admin`): read back from the existing secret at each `helm upgrade` (`lookup`). With client-side
  rendering (`helm template`, Argo CD, Flux without cluster access), `lookup` sees nothing: provide `mariadb.auth.existingSecret` and
  `admin.existingSecret`.

## Initialisation and migrations

The `migrate` init container runs, before each server start:

1. `radio-server migrate`: schema up to date, idempotent (nothing changes on an up-to-date database), waiting for the database for up to
   `databaseWaitSeconds`;
2. if `station.bootstrap.enabled`, `radio-server station add <code> <name> --tz <timezone> --if-missing`: an existing station is never
   modified.

**Why an init container and not a Helm hook**: with `Recreate`, it runs after the old version has stopped and before
the new one starts, with the same image — never an old server on the air with a migrated schema, which a `pre-upgrade`
hook would allow (the old pod is still running during the hook). It also works at first installation (a `pre-install` hook would run before
the built-in database is created) and with Argo CD or Flux, with no Job to clean up. The trade-off: a failed migration leaves the station
off the air until you roll back; hence the mandatory backup before each version upgrade.

The `admin` account is created by the server itself at first start, only if the database has no account (`RADIO_ADMIN_PASSWORD`).

## Library

Scan roots are absolute paths in the database (`radio-server root add RADIO /srv/audio/musique`). **The path in the pod must be
the same**: with `media.mountPath: /srv/audio`, a root `/srv/audio/musique` means `musique` in the volume. Adding files from
the studio apps (ADR-0035) requires write access; `media.readOnly: true` forbids it (the studio app receives the server's error). The server deletes
a file only on a deletion confirmed from a studio app or `media delete --confirm` (addendum to ADR-0035 of 2026-11-07),
and only under a scan root or the voice tracks folder; a file read by another station stays. With `media.readOnly: true`,
a deletion is refused (nothing is deleted, neither the item details nor the file, and the studio app says why).

| `media.type` | Values | Permissions |
|---|---|---|
| `existingClaim` | `media.existingClaim`, `media.subPath` | Depends on the volume; `fsGroup: 999` applies to volumes that handle it. |
| `nfs` | `media.nfs.server`, `media.nfs.path` | `fsGroup` does not apply to NFS: files readable (and writable) by UID 999, or `all_squash,anonuid=999,anongid=999` on the NFS server side. Mount options: go through a PVC (`existingClaim`). |
| `smb` | `media.smb.source` (`//host/share`), `media.smb.secretName` (keys `username`, `password`, optional `domain`) | PV + PVC created by the chart (driver `smb.csi.k8s.io`, `Retain`); the image's `uid` / `gid` added to the options; `extraMountOptions` for `vers=3.0`. |
| `hostPath` | `media.hostPath.path` | Single-node cluster: node folder readable (writable) by UID 999. Forbidden by the Pod Security "baseline" profile. |

SMB secret: `kubectl -n radio create secret generic radio-smb --from-literal=username=radio --from-literal=password='…'`.

## Network, ingress and TLS

### Studio app ingress

`ingress.enabled: true`, `ingress.host`, `ingress.clusterIssuer` (cert-manager) or `ingress.tls.secretName` (certificate provided). With
`className: nginx` and `nginxDefaults: true`, the chart adds:

| ingress-nginx annotation | Value | Why |
|---|---|---|
| `proxy-body-size` | `0` | Adding media from the studio apps (up to 4 GB), voice tracks, STS preset. |
| `proxy-request-buffering`, `proxy-buffering` | `off` | Streamed upload: the studio app's progress bar follows the real upload, with no disk copy in nginx. |
| `proxy-read-timeout`, `proxy-send-timeout` | `3600` | Studio app WebSocket (`/ws/`), analysis after reception, download of air-check recordings. |

Annotations in `ingress.annotations` take precedence. The WebSocket works with no other setting. An ingress on a subpath
(`https://host/radio/`) is not supported: the studio app builds absolute paths.

### Traefik (k3s)

See `ci/hostpath-traefik-values.yaml`: `className: traefik`, annotations `traefik.ingress.kubernetes.io/router.entrypoints: websecure` and
`router.tls: "true"`, NetworkPolicy open to the `kube-system` namespace (pods `app.kubernetes.io/name: traefik`), `api.trustedProxies:
["10.42.0.0/16"]`. Traefik 3 cuts a request after 60 s of reading by default: a large upload from a slow studio app would fail. On k3s,
raise the entry point timeouts (keys of the Traefik chart shipped with k3s, to check against its version):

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

Other controllers (NGINX Inc, HAProxy…): `nginxDefaults: false` and their own annotations (unlimited body, no buffering, one-hour
timeouts, WebSocket).

### Trusted proxies

The ingress ends TLS and speaks HTTP to port 8080. So that the audit keeps the client address and that a request that reached the ingress over HTTPS
is HTTPS for the server (the Stereo Tool interface proxy requires it and sets a `Secure` cookie), the server must trust the
`X-Forwarded-For` / `X-Forwarded-Proto` headers of the ingress, and of the ingress alone: `api.trustedProxies` (pod network of the controller). Left empty,
the list is the private networks when a chart ingress is active **and** the NetworkPolicy too (only the controller then reaches the
pod); without a NetworkPolicy, it stays empty and `NOTES.txt` warns.

### The server's own TLS

Useless behind the ingress (`api.tls.enabled: false`). Enable it to expose 8443 directly (`LoadBalancer` Service towards a studio
network, without an ingress): self-signed certificate generated on the data volume (fingerprint: `radio-server tls fingerprint`, trust on
first contact of ADR-0039) or `api.tls.existingSecret` (`kubernetes.io/tls` secret). Then add a `networkPolicy.extraIngress` rule
(ipBlock of the studio network, port `https`).

### NetworkPolicy

Enabled by default. The web interface of `stereo_tool_cmd` listens **with no password**: without a policy, any pod in the cluster could reach it
through the Service. The policy opens the `http` port (and `https`, `stereotool-ui` if they exist) only to the namespace of the ingress controller
(`networkPolicy.ingressController`, to adapt: `ingress-nginx` by default, `kube-system` for Traefik), plus the `helm test` pod. The built-in
database accepts only the server. Egress stays free (broadcast servers, DNS, NFS, SMB, external database) unless `networkPolicy.egress`
is filled in: DNS, built-in database and built-in Icecast are then added automatically, the rest (NFS, SMB, broadcast) must be declared. The kubelet
probes and `kubectl port-forward` do not go through these rules; a monitoring system that queries the `probes` port from another
namespace is declared in `networkPolicy.extraIngress`. The `metrics` port opens only to the sources of `metrics.networkPolicy.from`
([monitoring](#monitoring-prometheus-and-grafana)).

Discord alerts (ADR-0053, [guide](administration-web.md#discord-alerts)) go out over HTTPS to `discord.com`, from the pod that holds the air. Free egress: nothing to do. Restricted
egress: allow TCP 443 (a NetworkPolicy does not filter by name). Without this opening, the air is not affected: sends fail, and the "Alertes" page and the log say so. Behind an outgoing proxy, `HTTPS_PROXY` is honoured.

S3 storage of air-check recordings (ADR-0057, [guide](administration-web.md#s3-storage-of-air-check-recordings)) goes out to the port of its service, from the pod that holds the air. Restricted egress: allow it. Without this opening, the air and the recording are not affected: files wait on the disk, and the page, an alert and `radio_aircheck_s3_late` say so after two hours.

### Web administration, administration host and Stereo Tool interface

The server serves its web administration under `/admin` ([guide](administration-web.md), ADR-0044) on the `http` port: **the studio app ingress
already publishes it**, `https://<ingress.host>/admin`, with no setting. This is the address that the "Administration" entry of the
studio app opens. Cookie session, encrypted connection required: `api.trustedProxies` (or the default value with the NetworkPolicy) must cover the
ingress controller, otherwise the server sees a plain request and answers "Connexion chiffrée requise". The chart sets
`RADIO_MEDIA_ROOT` = `media.mountPath`: scan roots added from the administration stay under the mounted library.

Two optional ingresses, for those who want a separate host (for example filtered to an operations network):

- **`adminIngress`**: second host (`adminIngress.host`), paths `adminIngress.paths` (`/admin`) to the `http` port. With
  `stereoTool.enabled`, the Stereo Tool interface proxy (`/api/stations/<station.code>/ui/stereotool`) is routed there too, so
  that "Ouvrir l'interface" works from this host. The rest of the API is not published there.
- **`stereoToolIngress`** (ingress-nginx only): `stereo_tool_cmd` interface under `/stereotool/`, to the `stereotool-ui` port of the
  Service (`rewrite-target /$2`), behind ingress-nginx external authentication:
  - `auth-url`: `http://<service>.<namespace>.svc.cluster.local:8080/api/admin/auth-check`; the server answers 200 for a valid
    web administration session (cookie `radio_admin`, path `/`, so received under `/stereotool/`) that has the `traitement.regler` permission on the
    station (everywhere, in multi-station mode), 401 otherwise;
  - `auth-signin`: `https://<host>/admin/login?rd=$escaped_request_uri`; after login, the browser returns to `/stereotool/`.

  Host: `stereoToolIngress.host`, otherwise `adminIngress.host`. **`/admin` must be served on this same host** (`adminIngress` with the same
  host, or the studio app ingress host): the session cookie does not pass from one host to another, and the chart refuses otherwise. The certificate
  is that of the host that carries `/admin` (a single ingress asks cert-manager for it). The chart sets `RADIO_STEREOTOOL_UI_URL`:
  the web administration shows the link `https://<host>/stereotool/` next to "Ouvrir l'interface".

Examples (fictional hosts):

```yaml
# Everything on the studio app host: https://radio.example.org/admin and https://radio.example.org/stereotool/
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
# Separate administration host, reserved for an operations network
adminIngress:
  enabled: true
  host: admin.radio.example.org
  annotations:
    nginx.ingress.kubernetes.io/whitelist-source-range: 192.0.2.0/24
stereoToolIngress:
  enabled: true        # host: that of adminIngress
```

Without `stereoToolIngress`, the web administration (and the studio app) open the Stereo Tool interface through the API's authenticated proxy.

### Login for declared applications (OIDC)

The server can provide login for web applications installed next to it (ADR-0058, [guide](administration-web.md#declared-applications)): login succeeds only if the administration session is valid. Disabled by default: no `/oidc` route, no volume, nothing changed in the pod.

```yaml
oidc:
  enabled: true
  issuer: https://radio.example.org       # address seen by the browser, that of /admin
  emailDomain: radio.example.org          # synthetic address: <identifier>@radio.example.org
  clients:
    - id: wiki
      label: Wiki
      url: https://wiki.example.com
      redirectUri: https://wiki.example.com/auth/oidc.callback
      existingSecret: wiki-oidc           # default key client-secret (secretKey)
```

```bash
kubectl -n <namespace> create secret generic wiki-oidc --from-literal=client-secret="$(openssl rand -hex 32)"
```

- **Who gets in**: an account that has the `applications.<id>` permission ([ADR-0059](adr/0059-droits-par-compte.md)), wildcard `applications.*`. Accounts that existed before the update received it: they could already open everything. An account created since does not have it: grant it on its page. `minRole`, an old setting, is still accepted, and added to the permission (warning in the log); a value without it has nothing to change.
- **Restart**: `oidc.*` changes the ConfigMap, the pod is restarted (a few seconds off the air). Changing the **content of the Secret** restarts nothing: mounted as a file, read again at each exchange, it applies as soon as the kubelet has updated it (a minute or two). A missing Secret or a wrong key does not prevent the pod from starting (`optional` source): the air does not depend on this login. The application is then refused (`invalid_client`), and the log says so.
- **Addresses**: the browser goes to `https://<issuer>/oidc/authorize`. The application, on its server side, calls `/oidc/token` and `/oidc/userinfo`:
  - through the public address if it trusts its certificate (ingress);
  - or, if it is a neighbour in the cluster, through the `http` port of the Service (`http://<service>.<namespace>.svc.cluster.local:8080/oidc/token`), with `oidc.plainBackchannel: true`. The secret then travels in clear over the pod network. The application must do this through explicit configuration of the addresses: discovery announces the public address.
- **NetworkPolicy**: the neighbouring application must be opened, the chart does not know it.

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

  This rule opens the whole API port to this namespace; without a token it does nothing more there than from the VPN or the ingress. With a non-empty `networkPolicy.egress`, the application has nothing to add on the server's egress side: it is the one that calls.
- **Ingress**: the studio app ingress already publishes `/oidc` and `/.well-known`. `adminIngress` routes only its `paths`: add `/oidc` and `/.well-known/openid-configuration` there to go through this host, and `issuer` must then be that of this host (the session cookie does not pass from one host to another).

## Stereo Tool

`stereoTool.enabled: true` sets `RADIO_STEREOTOOL_CMD` (`/opt/stereotool/stereo_tool_cmd`): the built-in processing starts with the
server (ADR-0041). `stereo_tool_cmd` (the Linux console version of Stereo Tool) is **proprietary software from Thimeo, never shipped**:
the operator provides the binary and its licence.

- **In the image** (`binary.source: image`): built with `--build-arg STEREOTOOL_CMD_URL=<binary link>` and
  `--build-arg STEREOTOOL_CMD_SHA256=<fingerprint>` (ELF and SHA-256 check; protected link: BuildKit secret `stereotool_netrc`), or with
  `deploy/docker/Dockerfile.stereotool` from a local file. Such an image is published only to a private registry.
- **From a volume**: `binary.source: existingClaim` (PVC) or `hostPath` (node folder), mounted read-only on `/opt/stereotool`;
  the file must be executable.

Licence and presets are uploaded from the web administration (Stereo Tool screen); they live on the data volume (`/var/lib/radio-server/stereotool`, licence 0600). The
interface port (`stereoTool.uiPort`, 8091) must equal the setting in the database (`radio-server stereotool enable RADIO --port 8091`).
Stereo Tool alone consumes about two cores: raise `resources.requests.cpu` (3 to 4) and the memory limit.

## Home-run Icecast and public stream

`icecast.enabled: true`: Deployment `libretime/icecast:2.4.4`, Service `<release>-icecast:8000`, full configuration in the secret
`<release>-icecast` (generated from the values, passwords drawn once and kept; or `icecast.existingSecret` with an
`icecast.xml` key, and `icecast.sourcePasswordKey` for the source password). `fileserve` is disabled (`icecast.fileserve: false`):
Icecast no longer serves the files of its webroot, only the mount points and its status pages, which stay internal.

**Automatic outputs** (ADR-0049, `icecast.autoEncoders: true`): the chart fills in `RADIO_ICECAST_HOST` (`<release>-icecast`),
`RADIO_ICECAST_PORT`, `RADIO_ICECAST_SOURCE_PASSWORD` (Secret) and `RADIO_ICECAST_PUBLIC_URL` (`icecast.publicUrl`, otherwise
`https://<icecast.ingress.host>`). At startup, each hosted station that has no output yet to this Icecast (same host, or its full
name, same port) or to its mount point gets a "web" MP3 128 kb/s output to `/<lowercase code>`; an output set by
hand is never modified. The stream address of each station (`streamUrl`, Stations page) follows from it. Monitoring output by hand, if
needed:

```bash
rs encoder add RADIO controle --host radio-server-icecast --port 8000 --mount /controle \
  --password "$(kubectl -n radio get secret radio-server-icecast -o jsonpath='{.data.source-password}' | base64 -d)"
kubectl -n radio port-forward svc/radio-server-icecast 8000   # then http://localhost:8000/controle
```

**Stream ingress** (`icecast.ingress.enabled`, a host distinct from the studio apps'): `https://<host>/<code>` to Icecast, and nothing else.

| Case | Published paths | Controller |
|---|---|---|
| `mounts: ["/radio", "/autre"]` | these paths, `Exact` | all |
| `mounts: []`, `station.mode: single` | `/<station.code in lowercase>`, `Exact` | all |
| `mounts: []`, `station.mode: all` | `/[a-z0-9][a-z0-9_-]*$` (anchored at the start by the controller; Kubernetes refuses a path that does not start with `/`): any station mount point, including those created later | `ingress-nginx` (`use-regex`) or `nginx-inc` (`nginx.org/path-regex`); `other` requires `mounts` |

Never `/admin/…`, `/admin.cgi`, `*.xsl` or `/`: Icecast's administration and status pages are not published; a path that is not
a mount point answers 404. Annotations are set according to `controller`: no buffering, one-day timeouts (continuous stream). The certificate:
`clusterIssuer` (cert-manager) or an existing `tls.secretName`. The Icecast pod is restarted only by what changes `icecast.xml`: publishing,
changing or removing the stream Ingress does not cut the listeners. `<sources>` is raised to `stations.max + 1` in `all` mode, to two sources per station + 1 with the [fallback stream](#fallback-stream), whose mounts the expression above excludes in `all` mode.

### Taking over a hand-made stream Ingress, without an outage

Case of an Ingress `radio-stream` created outside the chart (host `stream.example.org`, path `/radio`, certificate `radio-stream-tls` managed by a separate
`Certificate` object) in front of `<release>-icecast`:

1. **Fix the public address** in the values: `icecast.publicUrl: https://stream.example.org`, then `helm upgrade` (at the time of a chart
   update: the server pod restarts anyway for the new image). The station already set up keeps its output: it points to
   `<release>-icecast` and its mount point, nothing is created.
2. **Let Helm adopt the existing object** (Helm 3.2 or later) — same name, so an in-place update, no second object or host collision:
   ```bash
   kubectl -n radio annotate ingress radio-stream meta.helm.sh/release-name=radio-server meta.helm.sh/release-namespace=radio --overwrite
   kubectl -n radio label ingress radio-stream app.kubernetes.io/managed-by=Helm --overwrite
   ```
3. **Enable the chart's Ingress with this name**, taking over what the object did:
   ```yaml
   icecast:
     publicUrl: https://stream.example.org
     ingress:
       enabled: true
       name: radio-stream
       controller: nginx-inc        # or ingress-nginx
       className: nginx
       host: stream.example.org
       mounts: ["/radio"]          # the current path; [] later in all mode (regular expression)
       clusterIssuer: ""
       tls:
         secretName: radio-stream-tls
   ```
   `helm upgrade`: the Ingress is modified in place (the controller reloads its configuration without closing open connections); neither the
   server nor Icecast restarts (ConfigMap and `icecast.xml` unchanged).
4. Check: `curl -sI https://stream.example.org/radio` (200, `audio/mpeg`), `curl -so /dev/null -w '%{http_code}' https://stream.example.org/admin/`
   and `…/status.xsl` (404). Remove the Ingress from the manifest outside the chart (keep the `Certificate` object), otherwise a `kubectl apply` would
   give it back its old content.

Without adoption (another name): with ingress-nginx, the two objects coexist while you delete the old one; with NGINX Inc, the oldest
object of a host wins (the other is ignored, "host collision") until it is deleted: the switch happens at `kubectl delete ingress
radio-stream`, at the cost of a controller reload.

## Several stations in one pod

`station.mode: all` (ADR-0049): the server runs **all the active stations of its database** (`run --all`, `RADIO_STATIONS=*`;
`stations.codes` for a list), `stations.max` at most (`RADIO_MAX_STATIONS`, 10). Each station has its own engine, its on-air
lock, its encoders, its logger, its automatic generation.

- **Creating a radio**: administration › Stations › Créer (or `POST /api/stations`, or `rs station add CODE "Name"` in the pod): it
  starts within a few seconds, gets its Icecast output `/<code>` (and the stream Ingress publishes it in regular expression mode) and, with a mounted
  library, its folder `<media.mountPath>/<CODE>` as a scan root.
- **Deactivating**: its air stops cleanly (studio app WebSocket closed, position noted, outputs closed, lock handed back); **activating**:
  it restarts; **deleting** (code typed as confirmation): stop, then erasure of its data in the database, files kept.
- **States**: on air, stopped, waiting (limit reached), in error (startup failed, reason written; Réessayer button) — Stations
  page, `GET /api/hosting`, `GET /api/stations`. A failed station (audio clock frozen for 60 s) is restarted by itself; the liveness probe
  restarts the pod only if all the stations are down.
- **Resources**: `resources.requests` for all the stations (engine, encoders, logger: about 0.2 to 0.3 core and 150 to 250 MiB
  per station without Stereo Tool, to measure with `kubectl top pod`). A `helm upgrade` stops and restarts all the stations of the pod together.
- **Stereo Tool**: `stereoTool.enabled` provides only the binary; each station is enabled separately (`rs stereotool enable CODE`, about two
  cores per instance), interface on port `8091 + id − 1`, opened by the administration (API proxy); `stereoToolIngress`
  (single port) suits only one station.
- **GPIO and DHD console** (`--gpio`, `--console`): ignored in `all` mode (a studio's hardware attaches to one station).

### Moving a single-station deployment to `all` mode

1. **Back up the database** (see [Backups](#backups)).
2. If Stereo Tool processing was active through `stereoTool.enabled` (variable `RADIO_STEREOTOOL_CMD`), enable it in the database for the station, because
   in `all` mode the variable only gives the binary: `kubectl -n radio exec deploy/radio-server -c radio-server -- radio-server
   stereotool enable RADIO`. Its interface port stays `8091` if it is set in the database; otherwise `8091 + id − 1` (8091 for the first station).
3. Values: `station.mode: all`, `stations.max` (for example 5), `station.code` unchanged (station created by `bootstrap`), `resources`
   raised; with a home-run Icecast and a stream Ingress, `icecast.publicUrl` fixed (step 1 of the previous section).
4. `helm upgrade`: a few seconds off the air, like any update. The station already installed **keeps its paths**: its scan
   root (`/srv/audio`, for example) does not change, its air-check recordings stay in `logger/<CODE>`, its voice tracks in `voicetracks/<CODE>`, its
   presets in `stereotool/<CODE>`; its existing Icecast output is recognised (no duplicate output). The other active stations of the
   database start too; a station without a root gets `/srv/audio/<CODE>`, which the installed station's scan now skips.
5. Check: Stations page (states, reasons, streams), `kubectl logs deploy/radio-server | grep -i "station"` ("Station X à l'antenne").
   Deactivate in the administration a station that must not run.
6. Rollback: `station.mode: single`, `helm upgrade`; only `station.code` goes back on air, the others stay in the database.

## Fallback stream

`secours.enabled: true` ([ADR-0051](adr/0051-flux-de-secours.md)): when the server restarts or crashes, listeners move to `/<station>-secours` (Icecast fallback, `fallback-override`) and hear **the same
music, at the same place in the track**, after a silence of 0.3 to 0.9 s instead of 11 to 13 s. A separate deployment, `<release>-secours`, runs `radio-server secours`: it **never writes to the database**, holds
an encoder in silence on the fallback mount, and picks the track up at the server's position as soon as the source of `/<station>` disappears. When it comes back, Icecast brings the listeners back to it.
The returning server picks up where the sequence is: if the track ended during the outage, what the fallback chained is not replayed (note "passé pendant l'arrêt (flux de secours)" on the line, list in the resume incident,
no as-run, one incident per line with its type); about 2 s are heard again at the switch, the router's delay ([addendum to ADR-0051 of 2026-11-08](adr/0051-flux-de-secours.md)).
It does this only if the fallback is running: at startup, it checks that a source holds `/<station>-secours` on the local Icecast (log "Flux de secours en marche …" or,
as a warning, "Flux de secours sans effet sur la reprise …").

```yaml
icecast:
  enabled: true
secours:
  enabled: true
  image:
    tag: "abc1234"       # required, never taken from image.tag: this is what makes it survive a server update
  stations: [RADIO, AUTRE]   # all mode: required; single mode: station.code by default
  gainDb: 0              # the sound has no Stereo Tool: to set by ear
```

**Sound limit**: the fallback has no Stereo Tool. During an outage the sound is **less processed** (no Stereo Tool compression, equalisation or limiter), and the returning server still gives 5 s of raw sound, at the set level, while
Stereo Tool calibrates. `secours.gainDb` sets the level so that the switch is as hard to hear as possible.

**What no longer restarts**: Icecast and MariaDB no longer follow `image.tag` or the chart version; neither does the fallback (variables in clear, stable labels, separate tag). A server update touches
only the server. If a chart version changes one of their templates, they restart too: check beforehand (`helm diff`, or compare two `helm template`).

**Do not change `image.tag` and `secours.image.tag` in the same `helm upgrade`**: the server would be cut while the fallback restarts, with no snapshot. Update the server first (it migrates the schema), then the fallback, alone,
at a quiet time. The fallback reads only the columns it knows: it can stay behind the server as long as a migration removes none; if the database becomes unreadable for it (missing column), it says so in the log
("base illisible, dernier instantane garde") and continues with what it has. The restarted server connects to Icecast only with sound to send (ADR-0051, addendum of 2026-11-05): with `instanceId: pod`, which waits for the lease to end (10 s), listeners stay on the fallback until then.

**What an `icecast.existingSecret` must contain**: the chart does not touch this xml and does not restart the pod. Add, per station, then restart Icecast:

```xml
<limits><sources>…</sources></limits>  <!-- two sources per station + 1 -->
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

**A station created live** (`all` mode) is covered only once added to `secours.stations`: Icecast has no pattern-based fallback, and it must be restarted.

**Without a source, it says so.** The fallback protects a station only if its local output to `/<lowercase code>` is active. Otherwise: "Secours inactif" on the administration dashboard, alert `Flux de secours sans source` on the webhooks, `radio_station_secours_ready{station="…"} 0`, and in the pod log, after a minute, a `sans source depuis … s` warning. The server learns the covered stations through `RADIO_SECOURS_STATIONS` in its ConfigMap: enabling or disabling `secours.enabled` therefore restarts the server once. The fallback pod does not depend on it and does not restart.

**Volumes and nodes**: library and data are mounted read-only (same paths as the server: the files and voice tracks of the lines are there). `secours.sameNodeAsServer` (true) places the pod on the server's node. On a multi-node cluster with an
RWO volume, the fallback holds the volume on this node: a server rescheduled elsewhere would not attach it. Set both (`nodeSelector` and `secours.nodeSelector`), or switch to RWX (NFS, SMB) and `sameNodeAsServer: false`.

**Check**: `kubectl logs deploy/<release>-secours` says "source /radio vue, en veille" and, every minute, the state of the encoder and relays. Real test: `kubectl delete pod -l app.kubernetes.io/component=server`, while listening.

### Relay to an external Icecast

The real public stream often goes to a host, with a single source connection: the local fallback does not protect it. Relayed output: the fallback copies the local mount to this output (`ffmpeg -c copy`, nothing is re-encoded) and the server no longer encodes it. Since ffmpeg
is a listener of `/<station>`, it moves to the fallback with the others: the connection to the host no longer drops when the server restarts.

- Administration: Diffusion › the output › "Relayée depuis le montage local" (`/radio`), or `rs encoder relay RADIO externe /radio` (`off` to remove). Codec, bitrate, frequency, channels and signal must be those of the local output, MP3 or AAC: a clear refusal otherwise.
- **An outage of about 1 to 3 s on this output, once, at activation**, and it is unavoidable: the host accepts only one source; the server closes its own, the relay takes its place. Without a fallback at the host, its listeners are disconnected and their players reconnect. From
  the administration, the server stops at once; from the command line, it notices only at its next read (60 s at most) and the relay waits.
- **Without a running fallback stream, a relayed output broadcasts nothing.** An update of the fallback (`secours.image.tag`) cuts the relays for a few seconds (a server `helm upgrade` does not). Remove the relay first to disable the fallback.
- Restricted egress (`networkPolicy.egress` non-empty): allow the host there.
- **Rollback** of the server to a version without relays: it would also encode the relayed output (mount busy, endless retries on both sides): remove the relay beforehand.

## Monitoring: Prometheus and Grafana

The server exposes its metrics on a separate port (ADR-0052): `GET /metrics`, Prometheus text format, plain HTTP, **no authentication**. The output contains no secret, path,
identifier or title; this port serves nothing else, and `/metrics` exists on no other. The export does not slow down the air: values in memory read directly, database reads in a
background task and kept for a minute, a database failure has no effect on the response.

### Enabling

```yaml
metrics:
  enabled: true                 # restarts the pod: a few seconds off the air, the track resumes at its position
  networkPolicy:
    from:                       # without this, the NetworkPolicy closes the port
      - namespaceSelector:
          matchLabels:
            kubernetes.io/metadata.name: monitoring
  serviceMonitor:
    enabled: true               # requires the Prometheus Operator CRDs
    labels:
      release: kube-prometheus-stack   # what the serviceMonitorSelector of your Prometheus expects
  prometheusRule:
    enabled: true
    labels:
      release: kube-prometheus-stack   # what its ruleSelector expects
  grafanaDashboard:
    enabled: true
    namespace: monitoring       # the one where the Grafana sidecar looks; empty: the release's
```

**Only `metrics.enabled` touches the pod** (ConfigMap, annotations, port): it restarts once, `Recreate` strategy. Everything else (`networkPolicy.from`, `serviceMonitor`, `prometheusRule`,
`grafanaDashboard`) is applied afterwards without an outage: set it separately if you want to change these objects outside maintenance windows. The image must contain the export: on an older image, `RADIO_METRICS_PORT` is ignored.

Trial without Prometheus:

```bash
kubectl -n <namespace> port-forward svc/<release>-metrics 8082
curl -s http://localhost:8082/metrics
```

Without the Prometheus Operator, a Prometheus configured for annotations discovers the pod by itself (`prometheus.io/scrape`, `port`, `path`). If it reads both the annotations and a `ServiceMonitor`, remove one of the two: each series would be scraped twice.

### Grafana

- **Sidecar** (kube-prometheus-stack and the official Grafana chart): `metrics.grafanaDashboard.enabled` creates a ConfigMap labelled `grafana_dashboard: "1"`. The sidecar picks it up if it looks in this
  namespace (`metrics.grafanaDashboard.namespace`, or `sidecar.dashboards.searchNamespace` on the Grafana side). Folder: `annotations: {grafana_folder: Radio}` if the sidecar reads this annotation.
- **By hand**: Dashboards, New, Import, file [`deploy/grafana/radio-playout.json`](../deploy/grafana/radio-playout.json), with no other setting: the data source is chosen in the dashboard bar.
  Designed for Grafana 10 or newer.

The dashboard: state of all the stations, then for the chosen station the air, the levels, a timeline of what happened, the weekly grid, incidents, outputs, processing and the process.

### From another cluster

The port has no authentication: **never publish it as is** through a NodePort, a LoadBalancer or an open Ingress. Four ways to read it remotely, from the most to the least recommended:

| Option | How | Pros | Cons |
|---|---|---|---|
| **Remote write** (`remote_write`) | A Prometheus in agent mode (or Grafana Alloy, vmagent) in the radio's cluster reads the `ServiceMonitor` or the annotations and pushes to the central Prometheus, Mimir or Thanos. | Nothing open inbound on the radio side. Outbound only, over TLS. Data waits on disk if the link drops: no gap on recovery. | One more component in the cluster. |
| **Private network** (WireGuard, mesh) | The central Prometheus reads the `<release>-metrics` Service directly through the VPN. `metrics.networkPolicy.from`: `ipBlock` of the VPN network. | Nothing to add if the VPN exists. One Prometheus, one configuration. | Scraping depends on the link: VPN down, gaps in the curves and a false `RadioServerDown`. The Services or pods network must be routed, and read in clear inside the tunnel. |
| **Federation** | The central Prometheus reads `/federate` of a local Prometheus, with `match[]={__name__=~"radio_.*"}`. | Local alerts that survive the loss of the link. | Two Prometheus to maintain, a `/federate` to protect too (TLS and authentication), and the central one sees only the last point of each scrape. |
| **Ingress with authentication** | An Ingress of your own to `<release>-metrics`: TLS, authentication (`auth-type: basic` on ingress-nginx), address allowlist. `metrics.networkPolicy.from`: the ingress controller. The chart does not create it. | A simple `scrape_configs` with `basic_auth`, no VPN or component. | One more door on the Internet, a secret to rotate, and scraping that depends on the link, as with a VPN. |

In all cases, `prometheusRule` is rendered only where a Prometheus Operator lives: with a central Prometheus, copy the rules of `templates/metrics-prometheusrule.yaml` into it and set the filter (`metrics.prometheusRule.selector`, `namespace` by default, which a hand-written `scrape_config` does not necessarily set). Grafana needs access only to the Prometheus that receives the data, never to the on-air server.

### Alerts

`metrics.prometheusRule.enabled` creates the alerts in this table. The `metrics.prometheusRule.selector` filter defaults to `namespace="<release namespace>"`, a label set by a `ServiceMonitor`.

| Alert | When | Severity |
|---|---|---|
| `RadioServerDown` | No metric for 5 min (pod stopped, port unreachable): the other alerts can no longer fire. | `critical` |
| `RadioStationOffAir` | Neither the server nor a studio has held the air for 1 min, station in error included. | `critical` |
| `RadioStationSilence` | The server holds the air, bus silent for more than 1 min (after the detector's 10 s). | `critical` |
| `RadioEncoderDisconnected` | An output has sent nothing for 2 min. | `warning` |
| `RadioStationFewHoursAhead` | Fewer than `minHoursAhead` hours generated ahead for 30 min (24 by default; 0: no alert, the rule is not created). | `warning` |
| `RadioSecoursWithoutSource` | With `secours.enabled` only: a covered station with no active local output for 5 min. | `warning` |
| `RadioAircheckS3Late` | A station's air-check recordings are no longer going to S3 storage (ADR-0057). The air and the recording continue; the disk fills up. | `warning` |

### Metrics

`station` label: code of the station. `encoder` label: name of the output. Nothing but constants from the code in the other labels.

| Metric | Type | Content |
|---|---|---|
| `radio_station_hosted` | gauge | 1: the engine runs here; 0: it should (`station.mode: all`, station starting, waiting or in error). |
| `radio_station_on_air` | gauge | 1: the server holds the air. |
| `radio_station_studio_on_air` | gauge | 1: a studio app holds the air, server on hot standby. |
| `radio_station_mode{mode}` | gauge | 1 for the current mode: `auto`, `assist`, `live`. |
| `radio_station_health_status` | gauge | Health: 0 ok, 1 degraded, 2 down. |
| `radio_station_health_check_status{check}` | gauge | Same scale, per check: `audio`, `base`, `silence`, `encodeurs`, `traitement`, `logger`. |
| `radio_station_silence_active` | gauge | 1: the server holds the air and its bus is silent. |
| `radio_station_silence_duration_seconds` | gauge | Duration of the current silence. |
| `radio_station_air_peak_dbfs{channel}`, `radio_station_air_rms_dbfs{channel}` | gauge | Peak and RMS of the air bus, over 50 ms at scrape time; -200: silence. `channel`: `left`, `right`. |
| `radio_station_item_remaining_seconds` | gauge | Time left of the item on air. |
| `radio_station_schedule_offset_seconds` | gauge | Offset from the weekly grid, positive when late. |
| `radio_station_pending_items` | gauge | Upcoming items in the playlist. |
| `radio_station_listeners` | gauge | Connected listeners, when the poll knows them. |
| `radio_station_database_up` | gauge | 1: deferred writes up to date and the export's last read succeeded. |
| `radio_station_database_pending_writes` | gauge | Deferred writes waiting. |
| `radio_station_scheduled_ahead_seconds` | gauge | Scheduling generated ahead with no gap, main list (read from the database, ~60 s). |
| `radio_station_media_missing_items` | gauge | Library items whose file is missing (read from the database, ~60 s). |
| `radio_station_secours_ready` | gauge | Per station covered by the fallback stream: 1 if it has a source, 0 otherwise (read from the database, ~60 s). Absent without `secours.enabled`. |
| `radio_aircheck_s3_pending_files`, `radio_aircheck_s3_pending_bytes`, `radio_aircheck_s3_oldest_pending_age_seconds` | gauge | S3 storage of air-check recordings (ADR-0057), series present only when upload is active: what is waiting to go. |
| `radio_aircheck_s3_late`, `radio_aircheck_s3_low_disk` | gauge | 1: significant delay; low free space with files waiting. |
| `radio_aircheck_s3_remote_files`, `radio_aircheck_s3_missing_files` | gauge | Hours known in the bucket; uploaded hours missing from the last inventory. |
| `radio_aircheck_s3_uploaded_files_total`, `radio_aircheck_s3_uploaded_bytes_total`, `radio_aircheck_s3_failures_total` | counter | Verified uploads and failures since startup. |
| `radio_aircheck_s3_last_upload_timestamp_seconds`, `radio_aircheck_local_free_bytes` | gauge | Last verified upload; free space of the air-check volume. |
| `radio_incidents_total{kind}` | counter | Incidents by kind, since the API or the station started. |
| `radio_encoder_connected{encoder}` | gauge | 1: output connected, and its bytes are moving. |
| `radio_encoder_sent_bytes_total{encoder}` | counter | Bytes sent to the stream server. |
| `radio_encoder_reconnects_total{encoder}`, `radio_encoder_restarts_total{encoder}` | counter | Reconnections; restarts by the watchdog. |
| `radio_encoder_dropped_blocks_total{encoder}` | counter | Audio blocks lost by the output. |
| `radio_processing_state{state}` | gauge | Stereo Tool, 1 for the current state: `off`, `processed`, `bypass`, `failsafe`, `starting`. |
| `radio_processing_output_level_db` | gauge | Level of the processed signal served to the outputs. |
| `radio_processing_restarts_total` | counter | Stereo Tool restarts. |
| `radio_server_info{version,contract}` | gauge | Server version and studio app API contract; always 1. |
| `radio_server_uptime_seconds` | gauge | Uptime. |
| `radio_server_database_cache_age_seconds` | gauge | Age of the values read from the database. |
| `radio_metrics_collect_errors_total` | counter | Export sections in error. |
| `process_start_time_seconds`, `process_cpu_seconds_total`, `process_resident_memory_bytes`, `process_num_threads` | | Process, standard names; subprocesses (ffmpeg, Stereo Tool) not included. |
| `dotnet_total_memory_bytes`, `dotnet_threadpool_threads`, `dotnet_gc_collections_total{generation}`, `dotnet_gc_pause_seconds_total` | | .NET runtime. |

## Studio app update feed

The server serves the studio app update feed, Windows and macOS, under `/updates/`, with no token (folder `/var/lib/radio-server/updates` of the data volume). The server fills it by itself from a source ([ADR-0055](adr/0055-le-serveur-reprend-les-versions-du-poste.md)):

```yaml
updates:
  source:
    url: "https://telechargement.example.org/poste/"   # folder where the studio app CI publishes poste.<channel>.json and its files, no credentials in the address
    intervalMinutes: 15
    existingSecret: ""                                  # read account, if one is needed (keys user and password)
```

- The server reads the source shortly after startup, then at this interval, and picks up a version only if it goes with it: same major of the API contract, minor no newer than its own. Otherwise it is set aside. Deploying a server therefore brings in the studio app that was waiting for it, at the next pick-up.
- A pick-up does not touch the air. It needs 2 GB free on top of the download. Any failure stops in the log, and the **Postes** page of the administration shows it.
- **Freezing the studio apps**: remove `updates.source.url`. The feed stays on the last version picked up.
- **Without a source**, the folder is filled by hand, with the packages of a published studio app version:
  `kubectl -n radio cp ./client-releases/. <pod>:/var/lib/radio-server/updates -c radio-server`.

Studio apps read the feed again at launch, at login and every six hours. A new version applies when they exit, never during the air. The first studio app is installed from `/admin/telecharger`.

## Upgrades

- **Before**: back up the database (EF migrations cannot be undone) and read the release notes.
- `helm upgrade radio-server deploy/helm/radio-server -n radio -f ma-radio.yaml` restarts the pod: the old one stops first (SIGTERM:
  position of the track on air noted, lock handed back), the `migrate` container updates the schema, then the new server **resumes the track
  at its position** (or segues if its end was too close). **A few seconds off the air**: stop, image pull if not
  cached, startup. Avoid the minutes before a fixed time; pre-pulling the image on the node shortens the gap.
- A configuration change (ConfigMap) also restarts the pod (`checksum/config` annotation). Icecast, MariaDB and the fallback stream no longer follow the server tag or the chart version: only a setting that changes their own template restarts them.
- With the [fallback stream](#fallback-stream), listeners hear only a silence of less than a second, then the track without processing until the server returns. Never change `image.tag` and `secours.image.tag` in the same `helm upgrade`.
- **Rollback**: `helm rollback` restores the previous image and values, but not the schema: if the new version migrated the database,
  restore the backup taken before the upgrade (server stopped).

## Backups

The chart backs nothing up.

- **Built-in database**: `kubectl -n radio exec radio-server-mariadb-0 -- sh -c 'mariadb-dump --single-transaction --routines -uroot -p"$MARIADB_ROOT_PASSWORD" radio' > radio-$(date +%F).sql`,
  or a snapshot of the PVC `data-radio-server-mariadb-0` (CSI, Velero). Restore with the server stopped:
  `kubectl -n radio scale deploy/radio-server --replicas=0`, `mariadb … radio < dump.sql`, then `--replicas=1`.
- **Data volume** (`radio-server-data`): air-check recordings (legal retention requirement), voice tracks, Stereo Tool licence and presets, studio app
  feed. CSI snapshot, Velero / restic, or `kubectl cp` of the `stereotool` and `voicetracks` folders at the very least.
- **Library**: backed up where it lives (NAS, share).

## Uninstalling

`helm uninstall radio-server -n radio` removes the server, the database and the Services, but **keeps** the data PVC
(`persistence.keep`), the database PVC (StatefulSet) and the passwords secret (so that a reinstall finds the database again). Delete
them by hand to erase everything.

## Precautions and limits

- **Real-time audio on a shared node**: the server produces sound at the pace of its software clock; a saturated node (other workloads,
  noisy neighbours, swap) causes gaps in the stream. Reserve a node for the air (`nodeSelector` + `tolerations` on a tainted node),
  give a high `priorityClassName`, keep generous CPU requests.
- **No CPU limit** by default: with a limit, the CFS quota suspends the whole process until the end of the period (100 ms) as soon as the
  quota is used up; a burst (analysing a file, encoders, Stereo Tool, garbage collector) becomes an audio gap. The request reserves the
  CPU share (cgroup weight). For exclusive cores: Guaranteed QoS (requests = limits, whole CPUs) and `cpuManagerPolicy: static` on
  the node, to measure beforehand.
- **Memory**: the limit also covers the ffmpeg and `stereo_tool_cmd` subprocesses; going over it kills the pod (OOMKilled), restarted at its
  position. Adjust after measuring (`kubectl top pod`).
- **A single replica** of the server, never more: high availability is not a second server (the on-air lock would refuse it, ADR-0008) but a
  fast restart and, if `secours.enabled`, the [fallback stream](#fallback-stream) during this restart: the same music at the same place in the track, without processing, from a process that never writes to the database and does not
  take the lock. It covers neither the node nor Icecast. Lost node: Kubernetes recreates the pod elsewhere after the `unreachable` toleration (5 min by default); reducing it
  (`tolerations` `node.kubernetes.io/unreachable`, `tolerationSeconds: 30`) shortens the gap, with volumes that can
  attach elsewhere (not `local-path`).
- **Identity in the on-air lock**: by default the release name, stable, to take the air back without waiting for the lease to end
  after a hard stop. Downside: a ghost pod on an isolated node (network cut, frozen kubelet) and its replacement have the same identity.
  `instanceId: pod` gives each pod its own: the replacement waits for the lease to end (10 s) but can never take the air twice.
- **Node drains** (automatic cluster updates): without a budget, the air cuts for a few seconds at drain time;
  `podDisruptionBudget.enabled: true` blocks the drain until a human moves the pod at the right moment.
- **Ephemeral storage**: the file copy of the logs lives in an emptyDir with no limit by default; an exceeded `logs.file.sizeLimit`
  would evict the pod (off-air gap). `logs.file.enabled: false` removes it (standard output stays).
- **Pod Security**: the chart respects the "restricted" profile, except `hostPath` (library or Stereo Tool), which requires "privileged"
  for the namespace.
- **`kubectl exec` on an Ubuntu 26.04 host (kernel 7.0)**: containerd gives processes started alongside the main process the stacked
  AppArmor profile `cri-containerd.apparmor.d//&unconfined`, which forbids a process from signalling its own threads. The
  .NET garbage collector suspends threads by signal: a command that allocates a lot (`migrate-mairlist`, `scan`, `analyze`) stops
  after a few seconds, with no message, code 139 (`dmesg`: `.NET BGC … general protection fault … in libc.so.6`, dotnet/runtime#136603).
  The server itself (main process) is not affected; the command announces it at startup ("Profil AppArmor empile"). Two
  ways out: run the command as the main process of a **one-off pod** (same image, same `RADIO_DB` variables, library mounted
  if needed, label allowed by the database's NetworkPolicy), or set `podSecurityContext.appArmorProfile.type: Unconfined` (pod
  recreated, so a brief gap; `kubectl exec` then works).
- **DHD console, serial GPIO** (`--console`, `--gpio`): the console is reached over TCP (egress allowed by default); a USB GPIO box
  requires access to the node's device, which the chart does not provide for.
