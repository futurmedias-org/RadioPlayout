# ADR-0042 — On-air server on Kubernetes: one pod per station, dedicated probes, TLS at the Ingress

**English** · [Français](0042-kubernetes.fr.md)

**Status**: Accepted (2026-10-21); **partly superseded by ADR-0043** (2026-10-30, "Helm deployment, Kustomize removed",
[0043-deploiement-helm.md](0043-deploiement-helm.md)). The Kustomize manifests described here (`deploy/k8s`: base, Icecast component,
per-station overlays) are removed from the repository and replaced by the Helm chart `deploy/helm/radio-server`; the `.deb` is removed too. All the
server-side decisions remain valid: a single instance on the air, probes `/healthz/live` and `/healthz/ready` on
`RADIO_PROBE_PORT`, `RADIO_TRUSTED_PROXIES`, `RADIO_INSTANCE_ID`, `RADIO_DB_WAIT`, `RADIO_ADMIN_PASSWORD`, JSON logs on standard
output, TLS terminated at the Ingress, no CPU limit. Installation guide: `docs/kubernetes.md`.

**Context**: the operating target moves from a Debian VPS (`.deb` + systemd, ADR-0017) to a Kubernetes cluster, for everything that runs
on the server side: on-air server, MariaDB and, optionally, Icecast. The code audit (October 2026) found what prevented a clean
installation there:

- the image no longer built (`Radio.sln` copied whereas the repository only has `RadioServer.sln`) and the CI never built it;
- a single health probe (`/api/health`), at 200 during shutdown and reachable in clear only if `RADIO_API_HTTP=public`;
- no handling of a reverse proxy: behind an Ingress that terminates TLS, the audit records the Ingress's address and the
  Stereo Tool interface proxy refuses everything ("encrypted connection required", the request arrives over HTTP);
- the server's identity in the on-air lock is the machine name, which changes with each pod: the relaunched server does not recognise
  its own lease and waits for it to expire (10 more seconds without air);
- `run` and `migrate` fail if the database is not ready yet (CrashLoopBackOff at cluster startup);
- the initial `admin` password exists only in the log; logs also go to files.

## Decision

### Topology

- **A StatefulSet with one replica per station** (`deploy/k8s/base/radio-server.yaml`): never two engines at once (two pods
  would push to the same mount points and write the same air-check recordings; the on-air lock in the database is not an election). An
  update stops the old pod (clean stop, position noted, ADR-0008) before starting the new one. No PodDisruptionBudget: it
  would block node drains, and the server resumes by itself at the current time.
- **Volumes**: `data` (RWO, per pod) for `/var/lib/radio-server` — voice tracks, air-check recordings (30 days, legal obligation), studio app update feed,
  TLS certificate, Stereo Tool presets and licence; `radio-media` (RWX) mounted under `/srv/audio`, writable for adding from
  the studio app (the paths in the database must be identical to those of the pod).
- **MariaDB 10.11** as a StatefulSet (replaceable by an operator or a managed database: only the connection string changes), reachable by the
  server alone (NetworkPolicy). The `RADIO_DB` string is composed in the manifest from MariaDB's secret: a single password.
- **Schema**: init container `radio-server migrate` before each start (idempotent).
- **Icecast**: optional kustomize component (`deploy/k8s/components/icecast`); public broadcasting can stay with a host.
- **Stereo Tool**: proprietary binary never published in the base image; derived image `deploy/docker/Dockerfile.stereotool` for a
  private registry. The web interface (8091, no password) is only reachable through the server's proxy: the NetworkPolicy only opens
  8080, 8443 and 8081 (replaces the `.deb`'s nftables rule).
- **Real time**: `CAP_SYS_NICE` (audio thread priority), **no CPU limit** (the CFS quota chokes the audio thread in bursts),
  request of 2 cores (4 with Stereo Tool), memory limit = request.

### Server code

| Variable | Role |
|---|---|
| `RADIO_PROBE_PORT` | Plain HTTP listener that only serves `/healthz/live` and `/healthz/ready` (404 for everything else); 0 = none. 8081 in the image. |
| `RADIO_TRUSTED_PROXIES` | Addresses or CIDRs (comma-separated) whose `X-Forwarded-For` / `X-Forwarded-Proto` headers are trusted; an unreadable entry stops startup. |
| `RADIO_INSTANCE_ID` | Stable identity of the server in the on-air lock (default: machine name). |
| `RADIO_DB_WAIT` | Seconds to wait for the database at startup of `run` and `migrate` (MariaDB only; default 0). |
| `RADIO_ADMIN_PASSWORD` | Initial `admin` password if the database has no account; never written to the log. |
| `RADIO_LOG_FORMAT` | `json`: one JSON line per event on standard output (full timestamp, properties). |
| `RADIO_LOG_LEVEL` | Minimum level (`Debug`, `Information`, `Warning`…). |
| `RADIO_Logging__Directory=off` | No log files (container: standard output is enough). |

- **`/healthz/live`**: 503 only if health is **down** (frozen audio clock, check in error) — the systemd watchdog's rule.
  Unreachable database, cut encoder or silence never restart the pod: the air continues and replays its writes. The manifest's liveness probe
  tolerates 60 s of failure (`WatchdogSec=60`).
- **`/healthz/ready`**: 503 from the start of shutdown, so that the Service stops sending studio apps there. `/api/health` does not change.
- Without `RADIO_TRUSTED_PROXIES`, the `X-Forwarded-*` headers are ignored as before.

### Studio app access

- **TLS terminated at the Ingress** (cert-manager, public authority) and `RADIO_API_TLS=off`: the studio app accepts a valid certificate without
  pinning (`ServerCertificatePolicy`, ADR-0039), rotation every 60 to 90 days is transparent, and `/api/health` no longer announces a
  TLS port (the studio app stays on the `https://…` address it was given instead of switching to `:8443`). Studio apps are configured with
  `https://<station>.<domain>`, without a port.
- **Ingress annotations**: unlimited and unbuffered body (adding media up to 4 GB, voice tracks, STS preset), timeouts
  of one hour (WebSocket, analysis after reception).
- A sub-path Ingress (`https://host/radio/`) is not supported: the studio app builds absolute paths (`/api/…`, `/ws/…`).
- Alternative not chosen by default: end-to-end TLS (TCP LoadBalancer, the server's self-signed certificate on the `data` volume);
  it keeps first-contact pinning but exposes the pod directly.

### Studio app ↔ server link (same delivery)

- Compressed WebSocket (permessage-deflate) when the studio app offers it; compressed JSON responses (Brotli / gzip, never authentication nor
  audio); each WebSocket message encoded once for all studio apps; levels (10 Hz) in a separate slot, which no longer pushes out
  an incident or a queue state.
- Media download: ETag and Last-Modified (revalidation, safe resume). Voice tracks: limit raised to 1 GB (30 MB / 128 MB before).
- Studio app: the full state is no longer reread every second in remote control mode as long as the WebSocket pushes it; the heartbeat starts even if the
  server does not answer at first contact (pod being relaunched); WebSocket reconnection capped at 10 s with ±25% jitter (not all
  studio apps come back in the same second); messages decoded as whole UTF-8 (an accent split between two fragments is no longer damaged);
  `Accept-Encoding` gzip / br.

## Consequences

- A relaunched pod resumes the air in a few seconds (stable identity, lease recognised); meanwhile, a studio app in **local studio mode**
  loses its 5 s lease and hands control back to the server (to be revisited: restart grace or longer lease).
- The WebSocket token still goes through `?access_token=`: it appears in the Ingress's access logs. To be disabled in the
  logs or moved to the `Authorization` header (already accepted by the server).
- The CI builds the image, runs it (schema and station on SQLite, read-only file system) and validates the manifests
  (`kubectl kustomize` + kubeconform); publishing to a registry remains to be wired.
- Backups: `data` volume and database, as before (nothing is shipped for this).
