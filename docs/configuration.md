# Server configuration

**English** · [Français](configuration.fr.md)

The server is configured **through `RADIO_*` environment variables**, read at the start of every `radio-server` command (there is no
configuration file). Command-line options, where they exist (`--api-port`, `--logger-root`…), override the variable for that run.
Operating settings (air-check retention, automatic generation, fillers, Stereo Tool, broadcast outputs, accounts, stations…) are
**in the database**: you change them from the web administration (`https://<host>/admin`, [guide](administration-web.md)), from a studio app
or from the command line (`station set`, `stereotool …`), without a restart.

This list comes from the code (`src/Server/Radio.Server.Host/Program.cs` and the libraries it calls): any variable missing here is
not read by the server.

## `RADIO_*` variables

"Default": the value when the variable is absent, outside the image. "Image": the value set by the Docker image
(`deploy/docker/Dockerfile`), reused by Docker Compose and by the Helm chart. `<binary>` means the folder of the executable.

### Database

| Variable | Default | Image | Role | Commands |
|---|---|---|---|---|
| `RADIO_DB` | MariaDB: `Server=localhost;Port=3306;Database=radio;User=radio;Password=radio`; SQLite: `Data Source=radio.db` | — | Connection string (MySqlConnector for MariaDB, Microsoft.Data.Sqlite for SQLite). Add `CharSet=utf8mb4` for MariaDB. Also read by `dotnet ef` (the design-time factory for migrations). | all |
| `RADIO_DB_PROVIDER` | `mariadb` | `mariadb` | `mariadb` (or `mysql`) in production, `sqlite` for development and trials. | all |
| `RADIO_DB_WAIT` | `0` | — | Seconds to wait for the database when `migrate` and `run` start (retrying every 1 to 10 s), instead of failing at once: useful when the database starts after the server (Compose, Kubernetes). Ignored with SQLite. | `migrate`, `run` |

### On air

| Variable | Default | Image | Role | Commands |
|---|---|---|---|---|
| `RADIO_STATION` | — | — | Code of the station that `run` handles when the command does not give one (`radio-server run`): single-station mode. | `run` |
| `RADIO_STATIONS` | — | — | Several stations in the process (ADR-0049): `*` (or `all`) = every active station in the database, `A,B` = these codes. When not empty, it overrides `RADIO_STATION` (order: `run CODE`, `run --all`, `RADIO_STATIONS`, `RADIO_STATION`). A station that is created or activated starts live; a deactivated one stops. `--gpio` and `--console` are then ignored. | `run` |
| `RADIO_MAX_STATIONS` | `10` | — | Limit of the multi-station mode (`--max-stations`): beyond it, an active station stays "waiting" with the reason, and starts as soon as a place is free. | `run` |
| `RADIO_INSTANCE_ID` | machine name | — | Identity of the server in the on-air lock (ADR-0008). Set it in a container (the host name changes with every pod): a restarted server recognises its own lease and takes the air back without waiting for it to expire. Two active servers must never share the same value. | `run` |
| `RADIO_ADMIN_PASSWORD` | — | — | Password of the `admin` account, the super administrator, created at first start, **only if the database has no account yet**; never written to the log. When absent, a random password is drawn and written once to the log (`Aucun compte : administrateur « admin » cree avec le mot de passe …`). No effect afterwards (`user set admin --password …`). | `run` |
| `RADIO_ALERTS` | `on` | — | `off`: no Discord alert for this process (`run --no-alerts`), for example for a trial on a copy of the database. Webhooks are set in the web administration (ADR-0053). | `run` |
| `RADIO_AIRCHECK_S3` | `on` | — | `off`: no S3 upload or purge of air-check recordings for this process (`run --no-aircheck-s3`); essential for a trial on a copy of the database, which would otherwise upload to the production bucket and purge it. Storage is set in the web administration (ADR-0057). | `run` |
| `RADIO_SECRETS_KEY` | `secrets.key` file drawn at random in `RADIO_TLS_DIR` when first needed (permissions 600) | — | Encryption key for the secrets kept in the database (ADR-0057): the secret key of the air-check S3 storage and the phones linked to accounts ([ADR-0056](adr/0056-double-authentification.md)). Text of at least 32 characters. Without a usable key, such a secret is not saved, and never written in clear. Set it if `RADIO_TLS_DIR` is not persistent, and share it between all `run` processes of one database (not the fallback stream, which does not need it). If it changes or is lost, the S3 secret key must be entered again, and no phone code is accepted any more: each account goes through a backup code, or resets (account page, `radio-server user totp-reset`) and links its phone again. Back it up apart from the database. | `run` |
| `RADIO_FFMPEG` | search: folder of the binary, `<binary>/ffmpeg/`, `tools/ffmpeg/<rid>/` of a parent repository, then `PATH` | `/usr/bin/ffmpeg` | Path of `ffmpeg` (decoding, analysis, encoders, on-air logger, streams, upcoming hooks). `run` stops if it is not found. Also read by the tests. | `run`, `scan`, `analyze`, `encoder test` |

### REST API + WebSocket

| Variable | Default | Image | Role | Commands |
|---|---|---|---|---|
| `RADIO_API_PORT` | `8080` | `8080` | Plain HTTP port of the API (`--api-port`). | `run` |
| `RADIO_API_BIND` | `0.0.0.0` | `0.0.0.0` | Listening address of the API and of the probe port (`--api-bind`). | `run` |
| `RADIO_API_HTTP` | `public` | — | Exposure of plain HTTP (`--api-http`): `public` (listening address; behind an ingress or a proxy), `local` (127.0.0.1 only), `off`. `off` together with `RADIO_API_TLS=off` is refused (nothing to listen on). | `run` |
| `RADIO_API_TLS` | `auto` | — | The server's own HTTPS (ADR-0039, `--api-tls`): `auto` (self-signed certificate generated at first start in `RADIO_TLS_DIR`, fingerprint pinned by the studio apps), `off` (TLS ended by an ingress or a proxy), or the path of a `.pem` certificate (with `RADIO_API_TLS_KEY`) or `.pfx` certificate (with `RADIO_API_TLS_PFX_PASSWORD`). | `run` |
| `RADIO_API_TLS_PORT` | `8443` | — | HTTPS port (`--api-tls-port`). | `run` |
| `RADIO_API_TLS_KEY` | — | — | PEM private key of the certificate given by `RADIO_API_TLS`. | `run` |
| `RADIO_API_TLS_PFX_PASSWORD` | — | — | Password of the `.pfx` certificate given by `RADIO_API_TLS`. | `run` |
| `RADIO_API_SECRET` | generated (48 random bytes) and kept in the database at first start | — | Secret that signs the studio app tokens. Setting it lets you restore or move a database without disconnecting the studio apps. Changing it closes the studio app sessions and the connections where a code is being entered; linked phones do not depend on it (`RADIO_SECRETS_KEY`). | `run` |
| `RADIO_TOTP` | `on` | — (chart: `api.totp.enabled`, true by default) | Phone code for password logins, in the studio app and in the web administration ([ADR-0056](adr/0056-double-authentification.md)). `off`: the whole server goes back to password only, enrolments kept; this is the **emergency exit** (unusable phones, wrong server clock, lost `RADIO_SECRETS_KEY`). Any other value: startup stops. Open sessions never depend on it. | `run` |
| `RADIO_TOTP_REVERIFY` | `2h` | — (chart: `api.totp.reverify`) | Phone code **asked again on an open studio app session**, at this interval (contract 1.23, [ADR-0056](adr/0056-double-authentification.md), addendum of 2026-11-07): `2h`, `90m`, `1d`… (from 5 minutes to 7 days), or `off` (the code is only given at login, as before). Never the password. Once the deadline passes, the session is neither cut nor expired: it keeps only its reads (on air, library, scheduling, voice, cart wall, broadcast, processing), the air it holds in local studio mode continues through its lease, and every action answers 403 `totp_session_required` until the code is given. No effect if `RADIO_TOTP=off`. Unreadable value: startup stops. | `run` |
| `RADIO_SESSION_REMEMBER` | `30d` | — (chart: `api.session.remember`) | Duration of a "**Rester connecté**" ("Stay signed in") session of a studio app with no resume (contract 1.23): each start of the studio app pushes it back; beyond it, the password is asked again. From 1 h to 366 days (`12h`, `30d`…). `off`: "Rester connecté" is refused on this server, no renewal token is given, and those already given are no longer valid. Unreadable value: startup stops. | `run` |
| `RADIO_PROBE_PORT` | `0` (none) | `8081` | Probe port: plain HTTP that serves only `/healthz/live` (503 only if health is down: frozen audio clock) and `/healthz/ready` (503 during shutdown); any other path answers 404. The same paths are still served on the API port. | `run` |
| `RADIO_METRICS_PORT` | `0` (none) | `0` | Prometheus export port (ADR-0052): plain HTTP, no authentication, on `RADIO_API_BIND`, serving only `GET /metrics`; any other path answers 404, and `/metrics` exists on no other port. No secret, path, identifier or title in the output. An unusable port is reported in the log and does not prevent the API from starting. | `run` |
| `RADIO_TRUSTED_PROXIES` | — (headers ignored) | — | Proxies whose `X-Forwarded-For` / `X-Forwarded-Proto` headers are trusted, separated by commas: addresses (`10.0.0.5`) or CIDR networks (`10.42.0.0/16`), for example the pod network of the ingress controller. An unreadable entry stops startup. Essential behind a proxy that encrypts: the web administration (`/admin`) accepts only an encrypted or local request, and then sets a `Secure` cookie. | `run` |

### Web administration (`/admin`)

Served by `run` on the same ports as the API (ADR-0044, [guide](administration-web.md)), with the accounts of the database; no variable
is needed. The session and antiforgery tokens use keys kept in the database (`ServerSettings`, `dataprotection.key:…`). Login attempts
(studio app and web) are limited: 5 failures per account and per address, 20 per address, within 15 minutes, then a 15-minute block.

| Variable | Default | Image | Role | Commands |
|---|---|---|---|---|
| `RADIO_MEDIA_ROOT` | — | — (Compose: `/srv/audio`; chart: `media.mountPath`) | Mounted library: the web administration accepts a scan root only below it (a relative path is attached to it, the folder must exist). When absent, roots can only be added on the command line (`root add`). | `run` |
| `RADIO_STEREOTOOL_UI_URL` | — | — (set by the chart with `stereoToolIngress`) | https address of the Stereo Tool interface published by the administration ingress, shown by the web administration next to "Ouvrir l'interface" ("Open the interface"). | `run` |

### Declared applications (`/oidc`)

The server provides login for declared applications from the web administration session, using OpenID Connect ([ADR-0058](adr/0058-connexion-des-applications-par-la-session-d-administration.md), [guide](administration-web.md#declared-applications)). **Without `RADIO_OIDC_CLIENTS`, no route exists.** A wrong declaration is reported in the log and never prevents the server from starting: the faulty application (or the whole module, if the issuer or the domain is wrong) stays off.

| Variable | Default | Image | Role | Commands |
|---|---|---|---|---|
| `RADIO_OIDC_CLIENTS` | — | — (chart: `oidc.clients`) | Declared applications, as JSON: `[{"id":"wiki","redirectUri":"https://wiki.example.org/auth/oidc.callback","secretFile":"/run/secrets/wiki","label":"Wiki","url":"https://wiki.example.org"}]`. `id`: lowercase letters, digits, `.`, `_`, `-`. `redirectUri`: compared exactly. `secretFile`: file holding the secret, at least 16 characters, read again at each exchange (changing it needs no restart). An account opens it if it has the `applications.<id>` permission (wildcard `applications.*`, [ADR-0059](adr/0059-droits-par-compte.md)). `minRole`, an old setting, is still read and added to the permission, with a warning in the log. `label` and `url`: entry of the administration menu, absent without `url`. | `run` |
| `RADIO_OIDC_ISSUER` | — (required with applications) | — (chart: `oidc.issuer`) | Address of the server as the browser sees it, without a path: `https://radio.example.org`. Never deduced from the request. | `run` |
| `RADIO_OIDC_EMAIL_DOMAIN` | — (required with applications) | — (chart: `oidc.emailDomain`) | Domain of the synthetic email address of accounts that have none: `<identifier>@<domain>`. No mail arrives there. | `run` |
| `RADIO_OIDC_ACCESS_TOKEN_MINUTES` | `5` | — (chart: `oidc.accessTokenMinutes`) | Lifetime of the access token, from 1 to 720. An application that rechecks its token on `userinfo` loses its session when it expires, and goes back through the administration session. | `run` |
| `RADIO_OIDC_PLAIN_BACKCHANNEL` | `false` | — (chart: `oidc.plainBackchannel`) | `true`: `token` and `userinfo` accept plain HTTP from the network, for a neighbouring application in the cluster, which thus avoids the self-signed certificate. The application's secret then travels in clear over the pod network. `authorize`, which carries the session cookie, stays encrypted. | `run` |

### Data folders

To back up with the database (except the logs). In the image, all of them are under the `/var/lib/radio-server` volume.

| Variable | Default | Image | Content | Commands |
|---|---|---|---|---|
| `RADIO_VT_ROOT` | `<binary>/voicetracks` | `/var/lib/radio-server/voicetracks` | Voice tracks recorded from the studio apps (free voices, filled slots). Every day, `run` purges those older than `--vt-days` days (30) that are no longer referenced, including takes replaced or removed from a slot. | `run`, `vt …` |
| `RADIO_LOGGER_ROOT` | `<binary>/airlog` | `/var/lib/radio-server/logger` | Air-check recordings of the on-air logger (one file per hour, 30 days by default, adjustable from a studio app); `--logger-root` overrides it. With the [S3 storage of air-check recordings](administration-web.md#s3-storage-of-air-check-recordings), only local retention stays here. | `run` |
| `RADIO_UPDATES_ROOT` | `<binary>/updates` | `/var/lib/radio-server/updates` | Update feed of the studio app, Windows and macOS, served under `/updates/`. | `run` |
| `RADIO_UPDATES_SOURCE` | (none) | (none) | HTTP folder from which the server picks up the studio app versions compatible with it (ADR-0055), with no credentials in the address. Empty: the feed is filled by hand. | `run` |
| `RADIO_UPDATES_SOURCE_USER`, `RADIO_UPDATES_SOURCE_PASSWORD` | (none) | (none) | Read account for this source, if one is needed. | `run` |
| `RADIO_UPDATES_SOURCE_MINUTES` | `15` | `15` | Period of the pick-up. | `run` |
| `RADIO_TLS_DIR` | `<binary>/tls` | `/var/lib/radio-server/tls` | Self-signed certificate of the API (`server.crt`, `server.key`) in `RADIO_API_TLS=auto` mode; `--dir` overrides it for `tls`. | `run`, `tls fingerprint`, `tls renew` |
| `RADIO_STEREOTOOL_DIR` | `<binary>/stereotool` | `/var/lib/radio-server/stereotool` | Presets (last 10 kept), licence (0600 file) and state of the built-in Stereo Tool processing, one folder per station. | `run`, `stereotool …` |

### Logs

| Variable | Default | Image | Role | Commands |
|---|---|---|---|---|
| `RADIO_LOG_FORMAT` | text (`HH:mm:ss LVL message`) | — | `json`: one JSON line per event on standard output (full timestamp, structured properties), for a collector (Loki, Elasticsearch…). | all |
| `RADIO_LOG_LEVEL` | `Information` | — | Minimum level: `Verbose`, `Debug`, `Information`, `Warning`, `Error`, `Fatal`. EF Core and ASP.NET Core stay at `Warning`. | all |
| `RADIO_Logging__Directory` | `<binary>/logs` | `/var/log/radio-server` | File copy of the log, one file per day, 30 days kept; `off`: standard output only (container collected by the cluster). | all |

### Built-in Stereo Tool

| Variable | Default | Image | Role | Commands |
|---|---|---|---|---|
| `RADIO_STEREOTOOL_CMD` | — | — | Path of `stereo_tool_cmd` (binary supplied by the operator, never shipped). When not empty, it **enables** the built-in processing at startup whatever the setting in the database (`stereotool disable` reports it); otherwise the processing follows `stereotool enable` / `disable` and its `--cmd` (default `/opt/stereotool/stereo_tool_cmd`). Licence and preset are sent from a studio app or with `stereotool licence` / `stereotool sts`. **Several stations** (ADR-0049): path of the binary only; each station is enabled separately (`stereotool enable CODE`), default interface port `8091 + id − 1`. | `run`, `stereotool status` |

### Home-run Icecast (ADR-0049)

Filled in by the chart when `icecast.enabled` (and `icecast.autoEncoders`, true by default). With a known host, each hosted station
gets at startup, if it has no output yet to this Icecast or to its mount point, a "web" MP3 128 kb/s output to
`/<lowercase code>`. An output set by hand is never changed.

| Variable | Default | Image | Role | Commands |
|---|---|---|---|---|
| `RADIO_ICECAST_HOST` | — | — (chart: `<release>-icecast`) | Host of the home-run Icecast. When absent: no automatic output. | `run`, `secours` |
| `RADIO_ICECAST_PORT` | `8000` | — | Port. | `run`, `secours` |
| `RADIO_ICECAST_SOURCE_PASSWORD` | — | — (chart: Secret, key `source-password`) | Source password; when absent, the output is not created (log). Never written to the log or returned by the API. | `run` |
| `RADIO_ICECAST_SOURCE_USER` | `source` | — | Source user. | `run` |
| `RADIO_ICECAST_PUBLIC_URL` | — | — (chart: `icecast.publicUrl`, otherwise `https://<icecast.ingress.host>`) | Public address of the mount points: the `streamUrl` of stations (API, administration) = this address + the mount point. | `run` |

### Fallback stream (ADR-0051)

Read by `radio-server secours` (chart: `secours.*`). It needs only the database (read-only), `RADIO_FFMPEG` and `RADIO_ICECAST_HOST` / `RADIO_ICECAST_PORT`. `run` also reads `RADIO_SECOURS_STATIONS` (chart: set in its ConfigMap when `secours.enabled`): it warns when a station of this list no longer has an active local output (administration, alert, metric). Without it, it says nothing.

| Variable | Default | Image | Role | Commands |
|---|---|---|---|---|
| `RADIO_SECOURS_STATIONS` | `RADIO_STATIONS`, otherwise `RADIO_STATION` | — (chart: `secours.stations`) | Covered stations: `A,B`, or `*` (all active stations). Option `--stations`. | `secours` |
| `RADIO_SECOURS_GAIN_DB` | `0` | — (chart: `secours.gainDb`) | Gain of the fallback signal, −40 to 12 dB, including the −1 dBFS limiter. Option `--gain-db`. | `secours` |
| `RADIO_SECOURS_PROBE_PORT` | no probe | — (chart: `secours.probePort`) | Port of `/healthz/live` and `/healthz/ready`. Option `--probe-port`. | `secours` |

## Other variables

| Variable | Role |
|---|---|
| `TZ` | Time zone of the process (log timestamps). The on-air time zone is that of each station, in the database; `station add` without `--tz` takes `TZ` if it names a known IANA zone, otherwise `Europe/Paris`. Image: `Europe/Paris`. |
| `NOTIFY_SOCKET`, `WATCHDOG_USEC` | Set by systemd for a `Type=notify` unit with `WatchdogSec=`: `run` then signals that it is ready and feeds the watchdog as long as health is not down. Without them (container), nothing is sent. |
| `DOTNET_gcServer=1`, `DOTNET_GCHeapCount=2`, `DOTNET_GCgen0size=0x2000000` | Set by the image: server garbage collector limited to two heaps, first generation of 32 MiB (short pauses, contained memory; the binary also sets `System.GC.HeapCount=2`). |
| `DOTNET_CLI_TELEMETRY_OPTOUT=1` | Set by the image and the CI. |
| `RADIO_TEST_MARIADB` | Tests only: connection string to a disposable MariaDB database, tried before Testcontainers and portable MariaDB (ADR-0007). |

## Examples

Development on SQLite:

```bash
export RADIO_DB_PROVIDER=sqlite RADIO_DB="Data Source=radio-dev.db" RADIO_Logging__Directory=off
radio-server migrate && radio-server station add RADIO "Ma radio" && radio-server run RADIO
```

Each SQLite connection puts the database in WAL journal mode (reads no longer block writes) and waits up to `Default Timeout`
seconds (connection string, 30 by default) for a write lock held by another connection. The file must be on a local disk: on a
network share, SQLite keeps its classic journal.

Container behind an ingress that ends TLS (what the Helm chart does):

```bash
RADIO_DB="Server=mariadb;Port=3306;Database=radio;User=radio;Password=…;CharSet=utf8mb4"
RADIO_DB_WAIT=120
RADIO_STATION=RADIO
RADIO_INSTANCE_ID=radio-server
RADIO_API_TLS=off
RADIO_API_HTTP=public
RADIO_PROBE_PORT=8081
RADIO_TRUSTED_PROXIES=10.42.0.0/16
RADIO_MEDIA_ROOT=/srv/audio
RADIO_LOG_FORMAT=json
RADIO_Logging__Directory=off
```
