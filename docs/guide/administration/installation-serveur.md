# Install the server

**English** · [Français](installation-serveur.fr.md)

The server runs in a container: **Docker Compose** on one machine (small stations, trials), or a **Helm chart** on Kubernetes (production). Both are in this repository:
`deploy/docker/` and `deploy/helm/radio-server`.

Full guides: [Kubernetes](../../kubernetes.md), [Configuration](../../configuration.md), [Going live](mise-en-antenne.md).

## The machine

| Need | Value |
|---|---|
| Containers | Docker with Compose 2.23 or later, or Kubernetes 1.25 or later with Helm 3; image for amd64 or arm64 |
| CPU, memory | 2 reserved cores and 2 GB (4 cores with Stereo Tool); on Kubernetes, **no CPU limit** on the server: the quota chokes the audio thread |
| Disk | Data volume: plan for the air-check recordings (≈ 41 GB for 30 days at 128 kb/s) |
| Clock | synchronised by NTP on the host or nodes: fixed times start to the second |
| Database | MariaDB 10.11 in utf8mb4, provided by Compose and by the chart, or an existing database. From MariaDB 11.6.2, give it `innodb_snapshot_isolation=OFF`: the server relies on the behaviour of 10.11 |
| Library | mounted under `/srv/audio`, at the same path as the scan roots; writable by UID 999 if the studio apps add files to it |

## Docker Compose

```bash
cd deploy/docker
cp .env.example .env          # passwords, station code and name, audio folder (MEDIA_DIR)
docker compose up -d --build  # MariaDB, initialisation (schema, station), server; --profile icecast for a test Icecast
docker compose logs -f radio-server
```

Then open `https://<machine>:8443/admin` (self-signed certificate) and sign in as `admin` with `RADIO_ADMIN_PASSWORD`. The studio apps connect to `https://<machine>:8443` and pin the certificate fingerprint on
first contact: compare it once with `radio-server tls fingerprint`. See [API TLS](tls.md).

## Kubernetes

```bash
helm install radio-server deploy/helm/radio-server -n radio --create-namespace -f ma-radio.yaml
helm test radio-server -n radio
```

```yaml
# ma-radio.yaml, kept out of the repository
image:
  repository: ghcr.io/futurmedias-org/radio-server
  tag: "0.6.0"
station:
  code: RADIO
  bootstrap:
    name: Ma radio
media:
  type: nfs                      # existingClaim | nfs | smb (SMB CSI driver) | hostPath
  nfs:
    server: nas.example.org
    path: /export/audio
ingress:
  enabled: true
  className: nginx
  host: radio.example.org
  clusterIssuer: letsencrypt     # cert-manager; or ingress.tls.secretName
```

One single instance on the air (`Recreate` strategy), migrations in an init container, bundled or external MariaDB. `station.mode: all` runs all the stations of the database in the same pod. The studio apps
connect to `https://radio.example.org`, without a port: a valid certificate is accepted without pinning.

## Next

The `radio-server …` commands are run **inside the container**:

```bash
alias radio-server='docker compose exec radio-server /app/radio-server'                              # Docker Compose (in deploy/docker/)
alias radio-server='kubectl -n radio exec -i deploy/radio-server -c radio-server -- /app/radio-server' # Kubernetes
```

1. **Schema and station**: done at every start by the Compose `init` service and by the chart's init container. Check: `radio-server station list`.
2. **Library**: categories, roots, scan, from the web administration or through [the command line](cli.md). See [The library on the server side](mediatheque-serveur.md).
3. **Starter scheduling**: `radio-server program demo RADIO` (a standard clock over the whole weekly grid, to be adjusted from a studio app), or the [mAirList migration](../../migration-mairlist.md).
4. **Streams**: an output to Icecast, in the web administration (Diffusion (Broadcast) screen). See [Encoders and Icecast](encodeurs.md).
5. **First access**: `RADIO_ADMIN_PASSWORD` (chart: `admin.existingSecret`) sets the initial password of `admin` when the database has no account. Without it, the server draws one at random and writes it **once** to the log. Change it, then create the studio accounts:

   ```bash
   radio-server user set admin --password '…'
   radio-server user add julie --allow 'antenne.*@RADIO,mediatheque.voir@RADIO' --password '…'
   ```

The scheduling for the next 14 days is generated at start, then every night.

## What lives where

| Path in the container | Contents |
|---|---|
| `/app/radio-server` | the binary; user `radio`, UID / GID 999 |
| `/var/lib/radio-server/` | data volume: air-check recordings, voice tracks, Stereo Tool licence and presets, studio app update feed, TLS certificate |
| `/srv/audio` | the library |

Configuration goes through `RADIO_*` variables: `.env` on Compose, chart values on Kubernetes. See [Configuration and variables](../../configuration.md).

## Health and restart

A `/healthz/live` probe on port 8081: 503 only if the audio stops advancing. `restart: always` and the image `HEALTHCHECK` on Compose, the liveness probe on Kubernetes then restart the server, which resumes the track at its position.
See [Monitoring](supervision.md).
