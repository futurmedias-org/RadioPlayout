# Monitoring, logs and incidents

**English** · [Français](supervision.fr.md)

The server watches its own health, writes its incidents to the studio app and answers its container's probes. It also exposes `/api/health`, a Prometheus export and optional Discord alerts.

## Health

Named checks: **audio advancing**, **database**, **silence**, **encoders**, **air-check recordings**. Probes on port 8081:

- `/healthz/live` answers 503 only if the audio stops advancing: `restart: always` and the image `HEALTHCHECK` on Compose, the liveness probe on Kubernetes restart the server, which resumes the track at its position;
- `/healthz/ready` answers 503 during shutdown: the Service no longer sends studio apps to this pod.

```bash
curl -sk https://<server>/api/health | jq     # status, uptimeSeconds, station, airState, tls
```

Detail per station (permission `antenne.voir`): `GET /api/stations/<STATION>/health`, `/encoders/status`, `/silence`, `/logger`.

## Logs

| Where | What |
|---|---|
| `kubectl logs`, `docker compose logs` | the server's standard output: start, hour loads, fillers, fallback, incidents, generations, Stereo Tool; one JSON line per event with `RADIO_LOG_FORMAT=json` |
| `RADIO_Logging__Directory` | daily file copy, optional |
| `ui-errors.log` in the studio app folder | studio app errors, console rule runs, update failures |

Useful searches (`LOGS`: `kubectl -n radio logs deploy/radio-server -c radio-server`, or `docker compose logs radio-server`):

```bash
$LOGS | grep -E "Bouche-trou|Secours"
$LOGS | grep InsertList
$LOGS | grep -E "Génération automatique|À CORRIGER|Incident programmation"
$LOGS | grep empreinte
```

## Incidents

On-air incidents are written to the database and pushed to the studio apps over the WebSocket (amber alert bar):

| Incident | Origin |
|---|---|
| Silence, fallback recovery | silence detector (10 s below −50 dBFS), steps every 15 s |
| Missing or unreadable file | the item is skipped |
| Stream cut / restored | encoder |
| Client lost, takeover by the server | on-air lock |
| Event missed by more than 60 s | action engine (never replayed) |
| Upcoming hooks not assembled | skipped |
| Scheduling: horizon under 7 days, generation failed | automatic generation |
| Air-check recording disk under 2 GB | recording suspended |
| Gap before a fixed time | filler inserted |

## Alerts

- **Discord**: webhooks in the web administration, Alertes (Alerts) screen ([Discord alerts](../../administration-web.md#discord-alerts)).
- **Prometheus and Grafana**: the chart's `metrics.enabled`, with its alert rules and its dashboard (ADR-0052). List of alerts and metrics: [Monitoring](../../kubernetes.md#monitoring-prometheus-and-grafana).

## Memory

`run --gc-minutes N` writes a periodic memory report (heap retained after a full collection, working set). It is used for endurance tests (`tools/endurance.sh`).

Decision: [ADR-0015](../../adr/0015-securite-antenne-logger-reporting.md).
