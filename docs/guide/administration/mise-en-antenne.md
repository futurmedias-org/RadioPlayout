# Going live: checklist

**English** · [Français](mise-en-antenne.fr.md)

To be ticked in order, from installation to cut-over. Each line is checked with the command or observation given: nothing is
"assumed". Product overview and quick start: [README](../../../README.md); environment variables:
[configuration.md](../../configuration.md); installation on Kubernetes: [kubernetes.md](../../kubernetes.md).

**Conventions of this document**: a station with code `RADIO` named "Ma radio", time zone `Europe/Paris`, library under `/srv/audio`,
public address `radio.example.org`. Replace them with the station's values.

The `radio-server …` commands are run **inside the server container**. To type them as they are:

```bash
# Docker Compose (in deploy/docker/)
alias radio-server='docker compose exec radio-server /app/radio-server'
# Kubernetes (release "radio-server" in the namespace "radio", see docs/kubernetes.md)
alias radio-server='kubectl -n radio exec -i deploy/radio-server -c radio-server -- /app/radio-server'
```

Server log: `docker compose logs -f radio-server` or `kubectl -n radio logs -f deploy/radio-server -c radio-server`
(`RADIO_LOG_FORMAT=json`: one JSON line per event, see [configuration.md](../../configuration.md)).

## Prerequisites

- **Compute**: 2 reserved cores and 2 GB of memory for the server; 4 cores with the built-in Stereo Tool. MariaDB: 0.25 core and 512 MB to
  1 GB. On Kubernetes, **no CPU limit** on the server (the CFS quota chokes the audio thread in bursts: overruns on the stream).
- **Clock** synchronised (NTP) on the host or nodes: fixed times start to the second. The air's time zone is the station's
  in the database (`station add … --tz`), not the machine's.
- **Database**: MariaDB 10.11, `utf8mb4` character set (bundled with Compose and the chart, or an external database).
- **Storage**:
  - data volume `/var/lib/radio-server`: air-check recordings (air logger), voice tracks, studio app update feed, self-signed
    TLS certificate, Stereo Tool presets and licence. To be backed up with the database;
  - library mounted under `/srv/audio` (local disk, NFS, SMB), **at the same path** as the one declared in the database by `root add`; writable
    by the container user (UID / GID 999) if the studio apps add files to it.

  Size of the air-check recordings (constant-bitrate MP3, one hour per file, 30 days of retention by default, the legal minimum in France):

  | Quality | One hour | 30 days |
  |---|---|---|
  | 64 kb/s (voice) | ≈ 29 MB | ≈ 21 GB |
  | 128 kb/s (default, recommended) | ≈ 58 MB | ≈ 41 GB |
  | 192 kb/s | ≈ 86 MB | ≈ 62 GB |
  | 320 kb/s (maximum) | ≈ 144 MB | ≈ 104 GB |

  With [S3 storage of the air-check recordings](../../administration-web.md#s3-storage-of-air-check-recordings), the disk only keeps the local retention (48 h by default, i.e. ≈ 2.8 GB at 128 kb/s). Keep enough to ride out a service outage of several days: an hour waits on the disk until it has been uploaded, and the logger stops under 2 GB free. The bucket keeps the full retention.

- **Network**: API (REST, WebSocket, `/updates/`) reachable by the studios only (8443 over HTTPS on Compose, or the Ingress on
  Kubernetes); Stereo Tool's web interface (8091, no password) **never** exposed directly; outbound to the broadcast Icecast /
  SHOUTcast servers, and to the S3 service for the air-check recordings if it is used.

## Installation

- [ ] **Docker Compose** (one machine, small stations): `deploy/docker/`, five-minute start described in the [README](../../../README.md).
- [ ] **Kubernetes** (production): Helm chart `deploy/helm/radio-server`, full guide in [kubernetes.md](../../kubernetes.md) (bundled
  or external database, library, Ingress and TLS, NetworkPolicy, Stereo Tool, test Icecast).
- [ ] Schema up to date: `radio-server migrate` → "Schema pret (0 migration(s) en attente)" (done at every start by the `init` service
  of Compose and by the chart's init container).
- [ ] Station created: `radio-server station add RADIO "Ma radio" --tz Europe/Paris --if-missing`, then `radio-server station list` (Compose
  and the chart create it at the first start).
- [ ] Starter account: `RADIO_ADMIN_PASSWORD` sets the initial password of `admin`, a super administrator, when the database has no account (never written
  to the log); without it, the server draws one at random and writes it **once** to the log ("Aucun compte : administrateur « admin » cree
  avec le mot de passe …"). Change it: `radio-server user set admin --password '…'`.
- [ ] Studio accounts: the Comptes (Accounts) page of the web administration, or `radio-server user add julie --allow 'antenne.*@RADIO,mediatheque.voir@RADIO,mediatheque.ecouter@RADIO' --password '…'`. A new account has no permission; permissions are set by category, permission by permission and per station ([ADR-0059](../../adr/0059-droits-par-compte.md)). `--role host --stations RADIO` is still accepted by old scripts: it writes the rules of that old role.
- [ ] Phone code (ADR-0056, `RADIO_TOTP`, on by default): at its first password sign-in, studio app or web administration, each account links an app on their phone,
  instructions on screen. Warn the studios. Note where the recovery codes of at least one super administrator are; otherwise `radio-server user totp-reset <account>` on the server. Linked phones are encrypted with `RADIO_SECRETS_KEY` (or `secrets.key`): back it up apart from the database; without it, all the accounts have to be reset.

## Studio app access and API TLS (ADR-0039, ADR-0042)

- **Kubernetes**: TLS terminated at the Ingress with a public certificate (cert-manager) and `RADIO_API_TLS=off`. The studio apps connect to
  `https://radio.example.org`, without a port; a valid certificate is accepted without pinning and its renewal is transparent.
  `RADIO_TRUSTED_PROXIES` names the Ingress controller's network (real address of the studio apps in the audit, HTTPS recognised).
- **Docker Compose**: HTTPS on 8443 with a **self-signed certificate** generated at the first start in the data volume
  (`RADIO_TLS_DIR`, default `/var/lib/radio-server/tls`). On first contact, each studio app records the certificate's SHA-256 fingerprint
  (trust on first contact) and shows it in its settings: compare it once with `radio-server tls fingerprint`. A studio app that sees
  another fingerprint refuses the connection and says so.
  - Supplied certificate instead of self-signed: `RADIO_API_TLS=/path/cert.pem` + `RADIO_API_TLS_KEY=/path/key.pem`, or a `.pfx` +
    `RADIO_API_TLS_PFX_PASSWORD`.
  - Plain HTTP (`RADIO_API_PORT`, 8080): `RADIO_API_HTTP=local` limits it to the container's loopback, `off` turns it off.
  - Renewal: `radio-server tls renew`, restart the server, then on each studio app "forget the fingerprint" and sign in again.
- **Studio app update feed**: the server serves the contents of `RADIO_UPDATES_ROOT` under `/updates/` (default
  `/var/lib/radio-server/updates`, on the data volume). With `RADIO_UPDATES_SOURCE` (chart: `updates.source.url`), the server picks up by itself the studio app versions
  compatible with it (ADR-0055); without a source, you drop them there by hand ([Publish a studio app version](publication-poste.md)). The studio apps update themselves from it, never during
  the air. The first studio app is installed from `/admin/telecharger`.

## Library

- [ ] Library mounted under `/srv/audio` in the container; reading checked:
  `docker compose exec radio-server ls /srv/audio | head` (or `kubectl -n radio exec deploy/radio-server -c radio-server -- ls /srv/audio`).
- [ ] Categories created **before** the roots (a root refuses an unknown category code):
  `radio-server category add RADIO MUSIQUE "Musique" --kind Music`, `radio-server category add RADIO ID "Identifiants" --kind Id`,
  `radio-server category add RADIO PUB "Publicité" --kind Ad`.
- [ ] Roots declared and full scan: `radio-server root add RADIO /srv/audio/musique --kind Music --category MUSIQUE`, then
  `radio-server scan RADIO` (long on a large library: tags, fingerprints, EBU R128 loudness, markers, waveforms);
  `radio-server stats RADIO`: no missing file, analysis done.
- [ ] Adding from the studio apps (ADR-0035): the root of the category is writable by the container user (UID / GID 999;
  on Kubernetes, `fsGroup` or SMB mount options, see [kubernetes.md](../../kubernetes.md)).

## Migration from mAirList (ADR-0032)

Optional: taking over an existing mAirList database (categories, library, markers, masks, rules, sequences, clocks, weekly grid,
breaks, campaigns, airing history). The mappings (mAirList folders → category kinds, ad breaks) are
set by options or by a mapping file: [migration-mairlist.md](../../migration-mairlist.md).

1. **Media**: copy the mAirList storage under a stable root of the library (`rsync`, `rclone`), for example `/srv/audio`.
2. **Source database**: dump the useful tables of the mAirList database (`mariadb-dump --single-transaction --quick <database> items item_folders
   folders item_cuemarkers item_attributes item_restrictions playlistlog playlist_info folder_config config station_config musictemplates
   musictemplate_assignment templates template_assignment subplaylists item_campaigns item_campaign_entries item_campaign_stations storages`,
   without the `playlist` table), then load it into a `mairlist_src` database readable by the server's account (`GRANT SELECT`).
3. **Dry-run import**: `radio-server migrate-mairlist RADIO --source "Server=…;Database=mairlist_src;User=…;Password=…;CharSet=utf8mb4"
   --root /srv/audio --dry-run`; read the report (counters and warnings, also written to `/tmp/migrate-mairlist-<date>.txt` in the
   container): ignored items, disabled commands and streams, "Special" slots, mapping applied (folder families,
   breaks). The common folder of the mAirList storages is deduced from the database (`--prefix` to force it); `--print-mapping` then
   `--mapping` to correct the mapping ([migration-mairlist.md](../../migration-mairlist.md)); `--no-check-files` if the copy of the
   media is not finished.
4. **Import**: the same command without `--dry-run` (running it again = update, idempotent).
5. **Scan**: `radio-server scan RADIO --keep-metadata` (format, loudness, waveform, missing files) **without overwriting** the titles and
   artists curated in mAirList.
6. **Check**: `program clocks RADIO`, `program sequences RADIO`, `program campaigns RADIO`, `program rules RADIO`,
   `program category-rules RADIO`, then `program generate RADIO <date> 24` and compare one day with the mAirList hours of the same date
   (folders at the same positions, break durations, separations).

## Scheduling

- [ ] Rotation rules: `radio-server program rules RADIO --artist 60 --title 180`; per-category overrides:
  `radio-server program category-rule RADIO ID --title 0 --artist 0 --track 0 --album 0`.
- [ ] Clocks and weekly grid: `radio-server program demo RADIO` to start from a standard clock over the whole grid, then adjust it from
  a studio app; check with `radio-server program clocks RADIO`.
- [ ] Trial generation: `radio-server program generate RADIO <yyyy-MM-dd> 24` → no error, alerts read and understood
  (`radio-server program log RADIO <yyyy-MM-dd> <hour>`).
- [ ] Events and actions (top-of-the-hour jingle, news flash, breaks): `radio-server event list RADIO`, dry-run test
  `radio-server event test RADIO <name>`.

### Full hours and breaks within the hour (additions to ADR-0011 / ADR-0020)

An air hour is **60:00 long, breaks included** (−5 s / +10 s). An ad break is a **separate list** with its minute and its
target duration: `radio-server program list add RADIO ECRAN15 --name "Écran H15" --minute 15 --target 90`. "Générer" (Generate) first produces the
breaks (spots reserved by the campaigns, filled up to the target duration), **then** the main list, which reserves their place for them.

- **Break merged into the hour**: a clock slot "Écran (liste séparée)" (break (separate list)) copies the lines of the break into their place in the main
  hour; the break is then visible in advance in scheduling and in the playlist (banner "ÉCRAN H15 · 1:35"), and its event
  does not insert it a second time.
- **Break inserted by an event**: without a Break slot, an event inserts it at its minute:
  `radio-server event add RADIO "Écran H15" --hourly 15 --actions "InsertList list=ECRAN15"`. Keep these events as long as a clock of
  the weekly grid does not have its Break slots: they never double a merged break. A planned break that no event inserts and
  no slot merges is flagged on the main hour ("Écran non inséré" (Break not inserted)).
- **Check**: `radio-server program log RADIO <date> <hour>` writes the offset of the hour ("+0:04 (ecrans integres : 02:55)") between
  −0:05 and +0:10; `--list ECRAN15` shows the break's hour ("INTEGREE a l'heure principale"). On the air, the log writes for each
  break "InsertList ECRAN15 : écran intégré à l'heure principale … : pas de seconde insertion".
- **Regenerate** the future hours that are not loaded after a clock change: `radio-server program generate RADIO <date> <hours>
  --keep-manual` (all the lists, breaks first; `--keep-manual` keeps the hours edited by hand). Hours already loaded
  into the playlist are never regenerated ("Heure déjà à l'antenne" (Hour already on air)). Only one generation at a time per station: if automatic generation
  is running, the command waits up to 2 min.

**Automatic generation** (by default, nothing to set): every night at 03:30 local time of the station, all the lists of the following
hour up to D+14, without touching existing hours; catch-up at the start of `run` if fewer than 14 days are scheduled; an incident in the studio
app if scheduling stops in less than 7 days or if a generation fails. Settings on the fly:
`radio-server station set RADIO --auto-generate on --auto-generate-at 03:30 --auto-generate-days 14 --auto-generate-alert 7`, check with
`radio-server station show RADIO` (`default` restores a default value; `run --no-autogenerate` for one launch only).

### Filler and fallback (additions to ADR-0011 / ADR-0015)

A gap before a fixed time is filled by a **filler**; dead air in AUTO triggers the **fallback recovery**.
Sources per station, in the database, read on every request (no restart):

- [ ] `radio-server station set RADIO --filler-short COMBLAGES --filler-long default --emergency-category SECOURS` (category codes of
  the station; `default` or `-` restores the default value: short ones none, long ones "music of the hour", fallback = long ones then all
  the music), then `radio-server station show RADIO`. The same summary is written to the log at the start of `run` ("Bouche-trous …"). An unknown code
  is refused.
- **Rules**: a gap of 3 to 60 s first takes the short fillers (any item of the configured category, even of kind Ad), as close
  as possible; beyond that, the music of the hour (music categories of the hour's log, otherwise of its clock), then the fallback, then all
  the music, several tracks chained until the top if needed, only the last one faded out. Always music outside the configured filler, 7 min at most per item, the station's rotation respected; never an item taken off air nor a category kept off the air by
  naming convention (name or code starting with ">", or with "Z" followed by a separator, such as "Z ARCHIVES") unless it is configured
  explicitly.
- **Check**: the log writes "Bouche-trou (catégorie …, 1 titre) avant l'heure fixe 19:00 : trou de 0:42", "Secours : 5 titre(s)
  de catégorie de secours …"; never a bed alone nor a one-hour show.

## Broadcast

- [ ] Encoders: `radio-server encoder add RADIO principal --kind icecast2 --host icecast.example.org --port 8000 --mount /live
  --password '…' --codec mp3 --bitrate 128`, then `radio-server encoder test RADIO principal`; source visible in the Icecast
  administration. Outputs can also be set from the web administration (`/admin`, Diffusion (Broadcast) screen, permission `diffusion.sorties`: name, server, mount point, write-only
  password, codec, processed or raw signal, **Tester la connexion** ("Test the connection")). Test Icecast in the cluster: the chart's `icecast` option.
- [ ] Metadata: title visible in a player at each start; now-playing export if needed
  (`radio-server nowplaying RADIO --json /var/lib/radio-server/nowplaying.json` or `--webhook <url>`).
- [ ] Air logger: one air-check recording per hour under `RADIO_LOGGER_ROOT` (default `/var/lib/radio-server/logger/RADIO/<yyyy-MM-dd>/<HH>.mp3`),
  retention and quality adjustable from the web administration (Piges (Air-check recordings) screen, permission `piges.regler`); enough disk space (prerequisites table).
- [ ] Air-check recordings on S3, if used (Stockage S3 des piges (S3 storage of the air-check recordings) screen, permission `serveur.stockage`): **Tester** ("Test") succeeds on the real service; after a full hour, the object is in the bucket and the État (Status) table shows this last upload; an hour deleted from the disk can be played from a studio app. The end-to-end test on each provider is still to be done here: the repository only tries it against a fake service.
- [ ] Royalty reports: columns and formats in [reporting.md](../../reporting.md).

## Built-in Stereo Tool processing (ADR-0041)

Stereo Tool runs **inside** `radio-server` (`stereo_tool_cmd` in a pipe, supervised): if it stops or hangs, the "processed" outputs
switch to the **aligned raw sound** (40 ms fade), a "traitement" (processing) incident is raised and Stereo Tool is restarted; the stream never stops
because of it. Activation, bypass, STS preset, licence and web interface are set from the web administration (`/admin`, Stereo Tool
screen, permission `traitement.regler`). Disabled until
you enable it.

**Stereo Tool is proprietary software (Thimeo), never shipped with Radio Playout**: the operator supplies the binary and the licence.

1. **Binary** `stereo_tool_cmd` Linux 64-bit (the console version of Stereo Tool, from Thimeo's site), either:
   - in the image, at build time: the `STEREOTOOL_CMD_URL` argument (link to the binary, with its SHA-256 fingerprint if possible) of
     `deploy/docker/Dockerfile`. The resulting image contains third-party software: keep it in a private registry;
   - through a mounted volume (the chart's `stereoTool` option, or a Compose volume), without rebuilding the image.

   `RADIO_STEREOTOOL_CMD` (for example `/opt/stereotool/stereo_tool_cmd`) enables processing at start; or
   `radio-server stereotool enable RADIO --cmd /opt/stereotool/stereo_tool_cmd` (on the fly, kept in the database). Check:
   `docker compose exec radio-server /opt/stereotool/stereo_tool_cmd -h` prints the help.
2. **Web interface** (8091 by default, no password, open on all the container's interfaces): never publish this port.
   The web administration opens it through the API's authenticated proxy, with its session; on Kubernetes, the chart's NetworkPolicy only opens the ports to the
   Ingress controller. `--port 0`: no interface.
3. **Preset and licence** (before or after activation; also from the web administration): `radio-server stereotool sts RADIO
   /srv/audio/presets/mon-preset.sts` (the file is copied to the data volume, with the 9 previous ones);
   `radio-server stereotool licence RADIO` reads the key on standard input, never as an argument:
   `docker compose exec -T radio-server /app/radio-server stereotool licence RADIO < licence.txt`. Licence and presets live under
   `RADIO_STEREOTOOL_DIR` (default `/var/lib/radio-server/stereotool`), on the data volume: they survive updates.
4. **Activation**: the server starts Stereo Tool within 2 s, **calibrates its latency** (about 4 to 5 s, aligned raw in the meantime), then switches
   to PROCESSED (TRAITÉ). Defaults of `stereotool enable`: `--port 8091 --delay 2000 --low-latency 0` (do not pass `-l`, see below).
5. **Check**: `radio-server stereotool status RADIO` ("Etat (serveur) : TRAITÉ — Traité par Stereo Tool (latence calibrée … ms, marge
   … ms)"); log "latence calibree … ms", OnAir line "| traitement TRAITÉ"; the first 20 error lines from Stereo Tool
   are in the log.
6. **Outputs**: each one takes the **processed** signal (default) or the **raw** one (`encoder add … --source traite|brut`, or from the web administration).

**Calibrated latency**: at every start of Stereo Tool (activation, preset, licence, restart), the server gives it 2.4 s of measurement signal
(silence, 60 Hz → 8 kHz sweep at −14 dBFS, silence) **in place of** the air sound, finds this sweep in its output and
deduces its latency to the sample. This signal never goes to the outputs (aligned raw meanwhile) and the latency no longer changes
during the air; measurement on music is only a diagnostic in the log. Stereo Tool is restarted seamlessly to recalibrate if
its input clips, if its output overflows, or if the sample count drifts. Sweep not found twice (a preset with a noise
gate?): incident "Latence de Stereo Tool non calibrée" (Stereo Tool latency not calibrated). `-l` (low latency) is not passed: Stereo Tool in a pipe only takes
3 to 5 % of one core and the 2 s delay covers its latency.

**Settings made in the web interface**: they live in the process and are **lost** at the next restart of Stereo Tool (new
preset, licence, failure). Carry them over into a preset: **Télécharger** ("Download") the active preset from the web administration (or `stereotool sts RADIO --export
<file>`), edit it, send it back.

**Processed sound too loud**: "Niveau de sortie" (Output level) in the Stereo Tool page of the administration, or `radio-server stereotool reduce RADIO 3`.
The "processed" outputs go down by 0 to 24 dB, immediately and with a short fade, and the setting survives restarts. It also applies to the raw sound that replaces
Stereo Tool (start, failure, bypass): neither a click on bypass nor a failure sends a louder signal to the air. The "raw" outputs keep the bus untouched.

**If in doubt on the air**: BYPASS (from the web administration or `radio-server stereotool bypass RADIO on`): aligned raw sound, Stereo Tool
keeps running; `radio-server stereotool disable RADIO` stops it.

## D-7 — Server

- [ ] Installation, station, accounts and library done (sections above); `radio-server stats RADIO` with nothing missing.
- [ ] Backup organised and **restore tested once**: daily MariaDB dump (`mariadb-dump --single-transaction radio`) and copy
  of the data volume off the machine or the cluster. Nothing is provided for this: use the operations' backup tool.
- [ ] Monitoring: health `GET /api/health` (no authentication: `Ok`, `Degraded` or down, detail per check), incidents
  (silence, stream cut, logger stopped, generation failed) and disk space of the data volume reported to the alerting tool.

## D-5 — Scheduling and imaging

- [ ] Scheduling, breaks, filler and fallback set (section "Scheduling"); 24 h generated without error.
- [ ] Encoders, metadata, logger checked (section "Broadcast").
- [ ] Stereo Tool, if used: PROCESSED, preset and licence saved, BYPASS tried then removed; fallback test: stop the
  `stereo_tool_cmd` process (`docker compose exec radio-server bash -c 'kill -9 $(pidof stereo_tool_cmd)'`) → RAW FALLBACK then PROCESSED with no cut in the stream,
  "traitement" incident visible in the studio app.

## D-2 — Dry-run air

- [ ] Server started (`run RADIO`): the log shows "automation demarree", "API a l'ecoute" and, on Compose, "API chiffree a
  l'ecoute … empreinte SHA-256", with no repeated warning.
- [ ] Health: `curl -sk https://localhost:8443/api/health` (Compose) or `curl -s https://radio.example.org/api/health` (Kubernetes) →
  `"status":"Ok"`; probes `/healthz/live` and `/healthz/ready` at 200 on `RADIO_PROBE_PORT` (8081 in the image).
- [ ] Certificate fingerprint noted for the studios (Compose: `radio-server tls fingerprint`).
- [ ] Silence test: cut the source (empty playlist) → escalation in the log, SILENCE alert in the studio app, then fallback recovery.
- [ ] Output watchdogs (addition to ADR-0013): a connected stream that sends nothing for 5 s is restarted ("Encodeur … :
  BLOQUÉ : aucun octet envoyé depuis 6 s ; relance n° 1", incident "Flux « … » coupé" then "rétabli"); a source closed by Icecast
  is reconnected at once; an air-check recording frozen for 10 s restarts the logger. Diagnostics without a real Icecast:
  `radio-server encoder listen --port 8001 --strict` (a mini Icecast as strict as the real one).
- [ ] Hard-stop test: Compose, `sudo kill -9 "$(docker inspect -f '{{.State.Pid}}' "$(docker compose ps -q radio-server)")"` →
  Docker restarts the container (Compose restart policy); Kubernetes, `kubectl -n radio delete pod <server pod>
  --grace-period=0 --force` → new pod. The air resumes at the current time.
- [ ] Resuming the current track (addition to ADR-0008): in mid-track, restart cleanly (`docker compose restart radio-server` or
  `kubectl -n radio rollout restart deploy/radio-server`) → the same track restarts at its position; log "Reprise après redémarrage : « … »
  à 2:13 (arrêt de 6 s)", a single pass in the as-run (note "repris après redémarrage"). Within 3 s of its end, or if a fixed time
  fell during the stop, what follows starts instead. A stable identity (`RADIO_INSTANCE_ID`) avoids waiting for the lease to expire.
  With the fallback stream (Kubernetes), restart in the last seconds of a track: the returning server picks up where the following content is
  ("Reprise d'antenne sur « … » à +00:0x (passé pendant l'arrêt : « … »)"), not at the start of the next track.
- [ ] Database cut test: stop MariaDB for two minutes (Compose: `docker compose stop mariadb` then `start`; Kubernetes: database at 0
  replicas then 1) → the air goes on, `BASE PERDUE` (DATABASE LOST) in the studio app, writes replayed on return without intervention.
- [ ] 24 h of dry-run air on a test stream, spot-check listening, `radio-server report summary RADIO <d> <d+1>` consistent.

## D-1 — Studio apps

On the server side, you need:

- [ ] the address the studio apps will use (`https://radio.example.org`, or `https://<server>:8443` on Compose) and, on Compose,
  the certificate fingerprint to compare once on each studio app;
- [ ] the studio accounts created, with their stations;
- [ ] the studio app version served by the server: `/admin/postes` (installation and updates through `/updates/`);
- [ ] if the library is mounted on a network drive letter in the studio, the path mapping set in each studio app.

On each studio app ([Install the studio app](../antenne/installation-poste.md), [Settings](../antenne/parametres.md)):

- [ ] studio app installed, named, signed in with the studio's account, certificate fingerprint compared if it is self-signed;
- [ ] audio outputs set (air in local studio mode, headphone preview, cart wall) and tried with **Tester** ("Test"); sound card at 48 kHz;
- [ ] headphone preview, a cart, a voice track and, in local studio mode, the take then the air return tried;
- [ ] server cut for one minute in local studio mode: the studio app keeps playing and reconnects by itself;
- [ ] computer sleep and automatic system updates disabled during air hours.

## D-Day — Cut-over

- [ ] Cut-over time chosen on a top of the hour; old system ready to take over.
- [ ] Playlist loaded two hours ahead (`radio-server program load RADIO`), first item and first event checked.
- [ ] Processor or transmitter input switched to the new stream; off-air listening to the real stream.
- [ ] 30 minutes of observation: offset under 30 s, no incident, encoders connected, logger writing
  (`ls -la /var/lib/radio-server/logger/RADIO/$(date +%F)` in the container).
- [ ] Message to the people on the air: accounts, studio app shortcuts; in AUTO, the transport (PLAY NEXT, FADE, STOP, ON) is locked: switch to
  ASSIST or LIVE to act.

## D+1 and after

- [ ] As-run report of the first day exported (`radio-server report export RADIO <from> <to> --format csv`), compared with the running order.
- [ ] Incident log reread; each incident has a cause or a ticket.
- [ ] Retention checked beyond the configured duration: logger purge effective, disk space stable.
- [ ] Air-check recordings on S3, if used: beyond the local retention, files deleted from the disk and still playable; beyond the retention, objects deleted from the bucket; the `secrets.key` key (or `RADIO_SECRETS_KEY`) is backed up apart from the database.
- [ ] Endurance: server memory stable over several days (`run --gc-minutes`, `tools/endurance.sh`).

## Rollback

1. Switch the input of the processor or transmitter back to the old system (a manual operation, under a minute).
2. Stop the server (`docker compose stop radio-server`, or `kubectl -n radio scale deploy/radio-server --replicas=0`); database and data
   volume stay in place.
3. Note the time and export the log (`docker compose logs --since 2h radio-server > incident.log`, or
   `kubectl -n radio logs deploy/radio-server -c radio-server --since=2h > incident.log`) before any fix.
