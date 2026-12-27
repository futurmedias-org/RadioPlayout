# ADR-0043 — Helm deployment, Kustomize removed

**English** · [Français](0043-deploiement-helm.fr.md)

**Status**: Accepted (2026-10-30). **Partly supersedes** ADR-0042 (Kustomize manifests `deploy/k8s`) and ADR-0017 (`.deb` package, systemd
unit). The server-side decisions of ADR-0042 remain valid: a single instance on the air, probes `/healthz/live` and
`/healthz/ready` on `RADIO_PROBE_PORT`, `RADIO_TRUSTED_PROXIES`, `RADIO_INSTANCE_ID`, `RADIO_DB_WAIT`, `RADIO_ADMIN_PASSWORD`, JSON
logs on standard output, TLS terminated at the ingress, no CPU limit.

**Context**: Radio Playout is a generic product, meant to be rented to many stations; the first stations deployed are
only some operations among others. Yet the repository carried:

- **per-station Kustomize overlays** (`deploy/k8s/overlays/<station>`): names, domains, registry, nodes, volume sizes and
  particularities of a given cluster, versioned with the product;
- a barely configurable **Kustomize base**: each variant (external database, NFS or SMB library, Traefik, Stereo Tool, Icecast) required
  a JSON patch written by hand by the operator;
- **three ways of installing** the server (`.deb` + systemd, Docker Compose, Kubernetes), each with its own documentation and scripts, plus
  the files of the external Stereo Tool chain of ADR-0040 (installer, unit, nftables rule), since replaced by the built-in
  processing of ADR-0041.

A first attempt at a Helm chart (local branch `archive/helm-chart`, predating the forge's Kubernetes work) had good
choices (Recreate, generated and kept secrets, library modes, prepared administration ingress), but relied on a variable
`RADIO_API_FORWARDED_HEADERS` since replaced by `RADIO_TRUSTED_PROXIES`, on `/api/health` as a probe and on a database wait script.

## Decision

### Two installation methods, a single image

- **Kubernetes: Helm chart `deploy/helm/radio-server`**, the production method. Generic (station `RADIO`, "Ma radio", `/srv/audio`,
  `radio.example.org`), safe by default, verified by `helm lint --strict` and `helm template` on six value sets (`ci/`), published in the
  forge's Helm registry on each `vX.Y.Z` tag.
- **Docker Compose `deploy/docker`**, to try on a machine or equip a small station: MariaDB, `init` service, server, control Icecast
  in a profile.
- **Removed**: `deploy/k8s` (Kustomize), `deploy/deb`, `tools/deb-check.sh`, `deploy/radio-server.service`, `deploy/stereotool`, and the
  corresponding CI jobs. The code no longer knows the `.deb` tree; configuration goes through the `RADIO_*` variables alone
  (`docs/configuration.md`).
- **Station values live outside the repository** (the operator's repository or infrastructure folder); the two existing overlays were
  converted into Helm values files outside the repository, with their mapping and the switch procedure.

### Chart choices

- **Single-replica Deployment, `Recreate` strategy** (not StatefulSet): Kubernetes stops the old pod (clean stop: position noted,
  lock released) before creating the new one; a StatefulSet does not offer `Recreate` and brings nothing to a single replica whose data
  volume is a PVC of the chart. No value allows more than one replica.
- **Migrations in an init container** (`radio-server migrate`, then `station add --if-missing`), rather than a `pre-upgrade`
  hook:
  - they run **after the old version has stopped and before the new one starts**, with the same image: never an old server
    on the air on an already migrated schema (which a `pre-upgrade` hook would cause, the old pod still running during the hook);
  - they work **on first installation**: a `pre-install` hook would run before the built-in database exists;
  - they work with **client-side rendering** (Argo CD, Flux), which translates Helm hooks poorly, and without a Job or cleanup to manage;
  - `migrate` is idempotent and fast on an up-to-date schema: rerunning it at each pod start costs nothing; it waits for the database
    (`RADIO_DB_WAIT`) instead of looping in CrashLoopBackOff.
  Trade-off: a failed migration leaves the station off the air until rollback (restoring the backup taken before the
  version upgrade); the guide requires it before each `helm upgrade`.
- **Secure by default**: non-root (UID / GID 999 of the image), `fsGroup`, read-only root, no capabilities (`SYS_NICE` has no
  effect for a non-root process under Kubernetes, for lack of ambient capabilities), seccomp `RuntimeDefault`, service account token
  not mounted, `enableServiceLinks: false`. Compatible with the "restricted" Pod Security profile, except library or Stereo Tool as `hostPath`.
- **NetworkPolicy enabled by default**: the API and the `stereo_tool_cmd` web interface (no password) are only open to the ingress
  controller; the built-in database only to the server. When this is the case, `RADIO_TRUSTED_PROXIES` defaults to the private networks (only the ingress
  can then talk to the pod); otherwise it must be filled in.
- **Secrets**: passwords of the built-in database and initial `admin` password (`RADIO_ADMIN_PASSWORD`) supplied by an existing secret
  or generated once and kept (`lookup`, `helm.sh/resource-policy: keep`); the `RADIO_DB` string is composed in the pod by
  the `$(DB_PASSWORD)` expansion, never written in clear in an object.
- **No CPU limit** by default (CFS quota: gaps in the stream), request of one core, memory limit; the guide explains how to size
  with Stereo Tool.
- **Library**: existing PVC, NFS, SMB (CSI driver, PV + PVC created by the chart, uid / gid of the image in the mount options) or
  node folder, always mounted at the path of the scan roots in the database.
- **Identity in the on-air lock**: release name by default (immediate takeover after a hard stop, decision of ADR-0042);
  `instanceId: pod` for the pod name when the risk of a ghost pod on an isolated node prevails.
- **Prepared, disabled**: administration host (`/admin`) and Stereo Tool interface under `/stereotool/` behind ingress-nginx's external
  authentication, for the upcoming web administration interface. *Addendum of 2026-10-31* (ADR-0044): web administration is
  delivered and already goes through the studio apps' ingress (`https://<host>/admin`); `adminIngress` (which also routes the Stereo Tool proxy) and
  `stereoToolIngress` (auth-url `/api/admin/auth-check`, auth-signin `/admin/login`) work and remain optional.

### CI

A single job on the forge's runner: build, three test suites, `helm lint` / `helm template` of each `ci/` set,
`docker-compose config`, amd64 image (BuildKit) loaded into the cluster and pushed to the registry on `main` and the tags, chart published on
the tags.

## Consequences

- A station is installed with `helm install … -f values.yaml`; its particularities fit in its values file, outside the product.
- Switching stations already deployed with Kustomize requires an intervention (Kustomize objects removed one by one, PVCs taken over by
  `existingClaim`, database transferred or kept external), described with their values outside the repository.
- There is no longer a `.deb` package: an installation without containers remains possible (.NET publish, `RADIO_*` variables, service unit
  written by the operator; `run` can talk to systemd through `NOTIFY_SOCKET`), but is no longer shipped nor documented step by step.
- The Icecast image (`libretime/icecast`) and the behaviour of the official MariaDB image in read-only mode remain to be validated on a real
  cluster; the chart leaves MariaDB's root writable.
- Guide: `docs/kubernetes.md`; Compose start: `README.md`.
