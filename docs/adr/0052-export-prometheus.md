# ADR-0052 — Prometheus export: a dedicated port, a hand-written exposition, a Grafana dashboard

**English** · [Français](0052-export-prometheus.fr.md)

**Date**: 2026-11-05 · **Status**: Accepted · **Origin**: being able to plug the on-air server into Grafana from the Helm chart. Before this ADR, the server exposed
no metric: only `/api/health`, the probes (ADR-0042) and its log.

## Context
- The chart is deployed in production on a single pod with a `Recreate` strategy: any change to the pod cuts the air for a few seconds. The export must therefore be off by
  default and change nothing in the rendering until it is enabled.
- The server can hold several stations in one process (ADR-0049); a station in error has no engine any more, so nothing more to read.
- Prometheus reads over HTTP, most often without authentication, from the cluster network or elsewhere. The server handles titles, paths, output passwords,
  error messages that contain all of this.
- Nothing must be able to slow down the air, nor stop the server from starting because of a monitoring setting.

## Decisions

### A dedicated port that serves only `GET /metrics`
`RADIO_METRICS_PORT` (0 by default: no listener, as before) opens a plain HTTP listener on `RADIO_API_BIND`, like the probe port (ADR-0042). This port answers 404 to everything
else, and `/metrics` exists on no other port: the API stays on tokens and TLS, this port gives no access to it. Handling comes before the rest of the pipeline (no contract, no
authentication, no compression). `/metrics` is not the studio app API: no change to `Radio.Contracts`.

**A badly set port does not stop the server**: same port as the API or the probes, port already taken, port out of range: error in the log, the API starts without the export. Without this, a
monitoring error put the on-air process down at startup, in a loop.

### No data in the labels
No authentication on this port, so nothing sensitive: no secret, no path, no identifier, no title, no stream server address, no error message. The label values are the station
code, the name of the output chosen by the operator, and constants of the code (`mode`, `state`, `check`, `kind`, `channel`, `generation`, `version`, `contract`). A test re-reads the real output
of a server filled with recognisable data and looks for each of them in it.

The nature of an incident (`kind`) is a constant of the code, but still goes through a guard: limited form, at most 40 natures per station, the rest in `autre` ("other"). A cardinality that runs away
is costly for a Prometheus and hard to repair.

### No dependency: a small class rather than a library
`PrometheusExposition` writes the 0.0.4 text format: `# HELP`, `# TYPE`, grouping by family, escaping. About 70 lines. The libraries (`prometheus-net`, OpenTelemetry) bring
registries and background collectors that we do not need: here each scrape reads the state at the moment it is asked for, there is nothing to register in between. The day
histograms are needed, the question will come up again.

### The air never waits for the export
- In-memory values are read directly, the same reads as the WebSocket (4 times per second) and the probes: playlist lock that never touches the audio thread, level meter and silence detector
  already off the audio thread.
- Database reads (hours generated in advance, missing items, active stations) go in a background task: only one at a time, limited to 10 s, values kept ~60 s. A scrape waits for them at
  most 2 s, then answers with the last known ones. Database down: 15 s between two tries, `radio_station_database_up` at 0, and the hours ahead keep decreasing from the last horizon read.
- A scrape is computed at most once per second, whatever the number of requests: this port has no authentication.
- A section in error does not prevent the others from coming out; `radio_metrics_collect_errors_total` counts it, and the log says it, at most every 5 minutes.

### Incidents are counted in memory
`radio_incidents_total` subscribes to `IncidentRaised` rather than counting the `Incidents` table: no query on a growing table, no dependency on the database precisely when it goes down. Counters
reset at restart, which `rate()` and `increase()` handle. Accepted limit: an incident raised before the API starts (resumption after a restart) is not counted. The known natures
start at 0: a counter that exists only after its first incident hides that incident from `increase()`.

### "Off air" must survive the outage it announces
A station in error or pending (ADR-0049) has no engine any more: its series would disappear, and its alert would go out by itself. So it comes out at 0 (`radio_station_hosted`, `radio_station_on_air`,
`radio_station_studio_on_air`). In single-station mode, the other stations of the database are held elsewhere: they do not appear.

Off air is written `radio_station_on_air == 0 and radio_station_studio_on_air == 0`: a studio app that holds the air, the server on hot standby, is not an outage. For the same reason,
`radio_station_silence_active` is 1 only if the server holds the air, like the health check: on hot standby, its bus is mute by construction.

### Base units
`radio_station_scheduled_ahead_seconds` rather than hours, following Prometheus conventions; the dashboard and the alert convert. An accepted exception: audio levels stay in
`_dbfs` and `_db`, the trade's unit, with no useful base equivalent. Process metrics take the standard names (`process_*`), so that generic dashboards understand them.

### Chart
- `metrics.enabled` false: identical rendering, byte for byte, ConfigMap checksum included; checked against the earlier rendering on all the sets of `ci/`.
- **A separate Service, always ClusterIP** (`<release>-metrics`), rather than one more port on the main Service: the latter may be a LoadBalancer or a NodePort towards a studio network, and
  this port has no authentication.
- NetworkPolicy: the port opens only to the sources of `metrics.networkPolicy.from`. Empty list: no rule, because a rule without `from` would open the port to everybody.
- `serviceMonitor`, `prometheusRule` and `grafanaDashboard` are optional and **do not touch the pod**: only `metrics.enabled` restarts it, once.
- The dashboard lives in two copies (`deploy/grafana/` to import it, `deploy/helm/radio-server/dashboards/` for the chart, which reads only its own files); a test keeps them identical.

### Dashboard
A data source variable and a `station` variable, no hard-coded station name, no `__inputs` (Grafana's sidecar cannot fill them). Shapes chosen according to what the operator must
read: tiles for a state (always a label in addition to the colour), a table to compare stations and outputs, a timeline to see what happened and when, ranked bars for incidents
by nature, never two scales on one chart. The blue and orange pair passes the colour-blindness check on Grafana's light and dark backgrounds.

### Addendum of 2026-11-05: the fallback stream
`radio_station_secours_ready{station}` (ADR-0051): 1 if the fallback stream of a covered station has a source, 0 otherwise. The series does not exist without `secours.enabled`: a server without fallback has nothing to alert on. Read from the database with the rest (~60 s); database silent: the last known value. Optional alert `RadioSecoursWithoutSource`, rendered only with the fallback. The Grafana dashboard has not changed.

## Consequences
- Enabling the export restarts the pod once: a few seconds off air. The rest then plugs in without a cut.
- Audio levels are a 50 ms sample at each scrape, not a continuous measurement: they show a live or dead air, not a loudness.
- `--no-api` also turns off the export.
- Two servers with the same station code in one Prometheus get mixed in the dashboard: it filters on `station` alone.

## Alternatives ruled out
- **On the API port, with a token**: the API is public behind the ingress, and distributing a token to Prometheus brings nothing as long as the output contains nothing sensitive.
- **On the probe port**: the kubelet does not need the metrics, and opening them to Prometheus would also open the probes.
- **OpenTelemetry in push mode**: one more dependency and one more collector, for a server that a simple `GET` is enough to read.
- **Counting incidents in the database**: see above.
