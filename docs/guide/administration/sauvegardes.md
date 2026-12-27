# Backups and rollback

**English** · [Français](sauvegardes.fr.md)

The server ships no automatic backup: operations must organise it. This page says what to back up, how to
restore, and how to go back to the old system on cut-over day.

> [!WARNING]
> **Nothing is provided for backups.** A daily MariaDB dump and a copy of the data volume off the machine, with a
> restore tested once, are still to be set up.

## What to back up

| Data | Where | Why |
|---|---|---|
| The database | MariaDB, `radio` database | library, markers, scheduling, playlist, airing history, accounts, settings |
| Voice tracks | `/var/lib/radio-server/voicetracks/` | the presenters' takes |
| Air-check recordings | `/var/lib/radio-server/logger/` | legal retention (30 days minimum) |
| TLS certificate | `/var/lib/radio-server/tls/` | losing it changes the fingerprint: every studio app would refuse the connection |
| Stereo Tool licence and presets | `/var/lib/radio-server/stereotool/` | the processing chain |
| Encryption key | `RADIO_SECRETS_KEY`, or `secrets.key` in `RADIO_TLS_DIR` | keep it **apart from the database**: without it, every account has to link their phone again |
| Configuration | the Compose `.env`, or the chart values and their Secrets | contains passwords: protect it |
| Library | the scan roots (`/srv/audio/…`) | the audio files themselves |

## Example

```bash
# Kubernetes, bundled database
kubectl -n radio exec radio-server-mariadb-0 -- sh -c 'mariadb-dump --single-transaction --routines -uroot -p"$MARIADB_ROOT_PASSWORD" radio' > radio-$(date +%F).sql
```

The data volume: a CSI snapshot, Velero or restic on Kubernetes, a copy of the Docker volume on Compose. Take a dump before every deployment that touches the schema or scheduling.

## Restore

1. Stop the server: `kubectl -n radio scale deploy/radio-server --replicas=0`, or `docker compose stop radio-server`.
2. Reload the dump into the database: `mariadb … radio < radio-AAAA-MM-JJ.sql`.
3. Restore `tls/` from the data volume (otherwise: `radio-server tls renew` and **Oublier l'empreinte** ("Forget the fingerprint") on every studio app).
4. Restart: `--replicas=1`, or `docker compose up -d`. The schema is migrated at start if the image is newer than the dump.

## Rolling back on cut-over day

1. Switch the input of the processor or transmitter back to the old system (a manual operation, under a minute).
2. Stop the server; the data stays in place (database, data volume).
3. Note the time and export the logs **before any fix**: `kubectl -n radio logs deploy/radio-server -c radio-server --since=2h > incident.log`, or `docker compose logs --since 2h radio-server > incident.log`.

See also [Going live checklist](mise-en-antenne.md).
