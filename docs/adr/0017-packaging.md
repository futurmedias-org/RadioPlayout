# ADR-0017 — Packaging: self-contained .deb, Docker image, Windows installer

**English** · [Français](0017-packaging.fr.md)

**Status**: accepted (2026-09-21); **partly superseded on 2026-10-30** (ADR-0043). The `.deb` package (`deploy/deb`, `tools/deb-check.sh`) and the
systemd unit (`deploy/radio-server.service`) are removed from the repository: the server is installed with the Docker image, through Docker Compose
(one machine, small stations) or the Helm chart (Kubernetes, the production method). The studio app's Windows installer falls under ADR-0037. Still
valid here: configuration through `RADIO_*` variables (reference: `docs/configuration.md`), image built from the sources, non-root user, Compose with
MariaDB 10.11, a single version in `Directory.Build.props`. The server still serves the studio app's update feed under `/updates/`
(`RADIO_UPDATES_ROOT`, see `docs/api.md`).

**Decisions**:
- **Server: a `.deb` package built from a self-contained .NET publication** (`dotnet publish -r linux-x64 --self-contained`, ~106 MB,
  `deploy/deb/build-deb.sh`). Debian 12 does not ship .NET 8 in its repositories: bundling the runtime avoids adding the Microsoft repository on an
  on-air machine and freezes the tested version. The only distribution dependencies: `ffmpeg`, ICU, OpenSSL, `tzdata`. FHS layout: binaries in
  `/opt/radio-server`, wrapper `/usr/bin/radio-server` (loads `/etc/radio-server/radio-server.env` and switches to the `radio` user when started as
  root, so as never to leave root-owned files in the logs), data in `/var/lib/radio-server` (voice tracks, logger, kept on `purge` for the legal
  obligation), logs in `/var/log/radio-server`.
- **Configuration through environment variables** (`RADIO_*`, already read by the server) in a single conffile rather than a shipped `appsettings.json`:
  same mechanism for systemd, Docker and the CLI, no JSON merge to explain. The station held on the air is `RADIO_STATION`; the systemd unit has
  nothing specific to one radio any more.
- **Hardened systemd unit** (`Type=notify`, `WatchdogSec=60`, `Restart=always`, `ProtectSystem=full`, limited `ReadWritePaths`, `LimitRTPRIO` /
  `MEMLOCK` for the audio thread): the package enables it but **does not start it** on the first `dpkg -i` (the database and the station do not exist
  yet); it prints the next five commands.
- **Docker: image built from the sources** (multi-stage, framework-dependent publication on `aspnet:8.0-bookworm-slim` + Debian `ffmpeg`, non-root
  user, `HEALTHCHECK` on `/api/health` through `/dev/tcp` because the image has neither curl nor wget) and **Compose with MariaDB 10.11** (MariaDB
  `healthcheck`, `depends_on: service_healthy`, library mounted read-only, `stop_signal: SIGINT` for the exit fade). No systemd watchdog in a
  container: `restart: always` + healthcheck play that role.
- **Windows client: Inno Setup 6**, self-contained win-x64 publication (no runtime to install on the workstations), LGPL FFmpeg copied next to the
  client with its licence when present, "Radio Playout" and "démonstration" ("demo") shortcuts, an optional session-startup task (kiosk). The
  installer never touches `%LocalAppData%\RadioPlayout`. A portable zip is always produced, even without Inno Setup.
- **Single version**: `Directory.Build.props` (`<Version>`) is read by both build scripts; Debian revision `-1` by default (`DEB_REVISION`).
- **Go-live checklist** (`docs/guide/administration/mise-en-antenne.md`) shipped in the package and in the installer: each line has its verification
  command.

**Alternatives rejected**: a framework-dependent publication for the `.deb` (Microsoft repository mandatory, version drift on `apt upgrade`);
`PublishSingleFile` / trimming (slower startup because of extraction, risk on EF Core and Serilog reflection); MSIX for the client (signing and the
Store are useless for hand-managed studio workstations); an "all-in-one" Docker image with MariaDB (the database backup and update would be inseparable
from the application).
