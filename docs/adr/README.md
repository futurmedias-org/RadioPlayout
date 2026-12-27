# Architecture decisions (ADR)

**English** · [Français](README.fr.md)

One decision per file: context, decision, consequences, rejected alternatives. Several ADRs (notably 0008, 0011, 0014, 0015, 0016, 0020, 0035, 0038, 0041,
0051) received dated addenda when the decision evolved in operation: read the file to the end. ADRs are a **history**: a superseded decision stays
readable, with its status, and the class or file names cited are those of its date.

- To understand today's code, start with [the architecture](../architecture.md).
- To install and operate the server, start from [the documentation index](../README.md).

The numbers missing from the table (0046, 0047, 0060) correspond to withdrawn decisions; they are not reused.

## Adding a decision

Take the number that follows the highest one in the table, create `NNNN-short-title.md` with the date, the status (proposed, accepted, superseded by…), the context, the
decision and what was rejected, then add the row to the table. A decision that evolves receives an "Addendum of YYYY-MM-DD" at the end of its file; a superseded
decision keeps its file and cites the one that replaces it.

## List

| No. | Decision | Date |
|---|---|---|
| 0001 | [Windows client / Linux server, one shared audio engine](0001-client-serveur-moteur-partage.md) | 2026-09-20 |
| 0002 | [NAudio for WASAPI/ASIO, isolated behind `IAudioBackend`](0002-naudio-derriere-iaudiobackend.md) | 2026-09-20 |
| 0003 | [Decoding through an FFmpeg subprocess](0003-decodage-ffmpeg-sous-processus.md) | 2026-09-20 |
| 0004 | [Lock-free SPSC rings, RT events republished to `Channel<T>`](0004-rings-spsc-et-pump-evenements.md) | 2026-09-20 |
| 0005 | [The software output is a production output, not a test stub](0005-sortie-logicielle-horloge-serveur.md) | 2026-09-20 |
| 0006 | [Library schema: per station, markers in the database, hashed paths](0006-schema-mediatheque-multi-stations.md) | 2026-09-20 |
| 0007 | [MariaDB integration tests: Testcontainers, otherwise portable MariaDB, otherwise skipped](0007-mariadb-tests-portable-ou-conteneur.md) | 2026-09-20 |
| 0008 | [Shared automation, leased on-air lock, takeover by the server](0008-automation-partagee-et-verrou-antenne.md) | 2026-09-21 |
| 0009 | [Cue editor: compact waveforms in the database, markers validated on the server, PFL headphone preview](0009-editeur-de-cue-formes-d-onde-en-base.md) | 2026-09-21 |
| 0010 | [Cart wall: one preloaded player per slot, layout versioned per station](0010-cartwall-players-precharges.md) | 2026-09-21 |
| 0011 | [Music scheduling: clocks, weekly grid, rotation, log per hour](0011-programmation-musicale.md) | 2026-09-21 |
| 0012 | [Timestamped events and the Actions engine](0012-evenements-et-actions.md) | 2026-09-21 |
| 0013 | [Stream encoders, DSP chain, metadata](0013-encodeurs-dsp-metadonnees.md) | 2026-09-21 |
| 0014 | [Voice tracking: an ordinary item, a session on the studio side, a service on the server side](0014-voice-tracking.md) | 2026-09-21 |
| 0015 | [On-air safety, on-air logger, health and reporting](0015-securite-antenne-logger-reporting.md) | 2026-09-21 |
| 0016 | [REST + WebSocket API, accounts, version contract, GPIO](0016-api-rest-websocket-securite.md) | 2026-09-21 |
| 0017 | [Packaging: self-contained .deb, Docker image, Windows installer](0017-packaging.md) (partly superseded by 0043: `.deb` and systemd removed) | 2026-09-21 |
| 0018 | [Studio app configuration v2: one device per bus, Settings window, remappable shortcuts](0018-configuration-poste-v2.md) | 2026-09-21 |
| 0019 | [Extended markers: intro 2/3, hook, loop, anchor (contract 1.1)](0019-marqueurs-etendus.md) | 2026-09-21 |
| 0020 | [Editable day × hour weekly grid, rotations, separate lists, Generate dialog](0020-grille-rotations-listes.md) | 2026-09-21 |
| 0021 | [Mix editor: the transition is set on the line, live if needed](0021-editeur-de-mix.md) | 2026-09-21 |
| 0022 | [UI redesign: design system, three-band air window, common skeleton](0022-refonte-ui.md) | 2026-09-21 |
| 0023 | [Two exclusive players, one sound card per player, navigation bar](0023-carte-son-par-player.md) | 2026-09-22 |
| 0024 | [Studio density: one hour of playlist on screen](0024-densite-regie.md) | 2026-09-22 |
| 0025 | [Music sequences separate from clocks](0025-sequences-musicales.md) | 2026-09-22 |
| 0026 | [Ad campaigns: day × hour × break reservations, break filling, proof of airing](0026-campagnes-publicitaires.md) | 2026-09-22 |
| 0027 | [Draw by graduated penalties and "track" separation](0027-tirage-par-penalites.md) | 2026-09-22 |
| 0028 | [Weekly 168-hour airing mask per item](0028-masque-diffusion-168h.md) | 2026-09-22 |
| 0029 | ["Upcoming hooks": hooks of the next tracks assembled on the fly](0029-extraits-a-venir.md) | 2026-09-22 |
| 0030 | ["Stream" and "Command" items in the playlist](0030-flux-et-commande.md) | 2026-09-22 |
| 0031 | [Audit of log hours and listeners in the as-run](0031-audit-heures-auditeurs.md) | 2026-09-22 |
| 0032 | [Migration of the mAirList database to the Radio schema](0032-migration-mairlist.md) | 2026-09-22 |
| 0033 | [Clock editor in the client and mAirList-style ergonomics of the weekly grid](0033-editeur-horloges-grille-ergonomie.md) | 2026-09-22 |
| 0034 | [UX pass: mAirList-style cue editor and library](0034-passe-ux-cue-mediatheque.md) | 2026-09-22 |
| 0035 | ["Real database" library: adding files from the studio app; no more trash, permanent deletion (addendum of 2026-11-07)](0035-mediatheque-ajout-depuis-le-poste.md) | 2026-09-23 |
| 0036 | ["Operator first" cue editor: one column, one transport, five buttons, the rest under "Avancé"](0036-editeur-de-cue-operateur-d-abord.md) | 2026-09-23 |
| 0037 | [Windows installer and automatic update of the studio app: Velopack, feed served by the on-air server](0037-installateur-windows-velopack.md) | 2026-09-24 |
| 0038 | [DHD RM2200D console integration: one-way listening, triggers learned by example, rules on the studio app side](0038-integration-console-dhd-rm2200d.md) | 2026-09-24 |
| 0039 | [Encrypted API: self-signed HTTPS on the server side, trust on first contact on the studio app side](0039-tls-api.md) | 2026-09-25 |
| 0040 | [External Stereo Tool chain: FLAC to an input Icecast mount, Stereo Tool pushes the public stream](0040-chaine-stereo-tool-externe.md) (superseded by 0041; files removed on 2026-10-30) | 2026-09-25 |
| 0041 | [Stereo Tool integrated into the on-air server, automatic raw fallback, broadcast outputs set from the studio app](0041-stereo-tool-integre.md) | 2026-10-03 |
| 0042 | [On-air server on Kubernetes: one pod per station, dedicated probes, TLS at the Ingress](0042-kubernetes.md) (partly superseded by 0043: Kustomize removed) | 2026-10-21 |
| 0043 | [Helm deployment, Kustomize removed](0043-deploiement-helm.md) | 2026-10-30 |
| 0044 | [Web administration served by the server under /admin](0044-administration-web.md) | 2026-10-31 |
| 0045 | [Native studio app audio through miniaudio: WASAPI and Core Audio through an in-house C library, ASIO stays with NAudio](0045-audio-natif-miniaudio.md) | 2026-10-31 |
| 0048 | [Studio app synchronisation: per-domain versions in the database, pushed through the WebSocket](0048-synchronisation-des-postes.md) | 2026-11-03 |
| 0049 | [One server hosts all the active stations of its database: hot start and stop, files per station, automatic Icecast (contract 1.15)](0049-hebergement-multi-stations.md) | 2026-11-04 |
| 0050 | [Custom studio app theme: a manifest, a palette composed on the studio app, a safeguard](0050-theme-sur-mesure.md) | 2026-11-05 |
| 0051 | [Fallback stream: Icecast fallback, a process that never writes to the database, relay of the external outputs; on return, the server resumes the sequence where the fallback left it (addendum of 2026-11-08)](0051-flux-de-secours.md) | 2026-11-05 |
| 0052 | [Prometheus export: a dedicated port, a hand-written exposition, a Grafana dashboard](0052-export-prometheus.md) | 2026-11-05 |
| 0053 | [Discord alerts through a webhook, set from the web administration](0053-alertes-discord.md) | 2026-11-05 |
| 0054 | [Frugality of the on-air server: no busy waiting, no forced GC, an empty station no longer spins in a loop](0054-sobriete-du-serveur-d-antenne.md) | 2026-11-05 |
| 0055 | [The server itself takes over the studio app's versions, if they go with it](0055-le-serveur-reprend-les-versions-du-poste.md) | 2026-11-06 |
| 0056 | [Two-factor authentication: a phone code on password logins, never on an open session](0056-double-authentification.md) | 2026-11-06 |
| 0057 | [S3 storage of air-check recordings: upload beside the air, verified copy before any deletion, listening relayed by the server](0057-stockage-s3-des-piges.md) | 2026-11-06 |
| 0058 | [Connecting applications declared through the web administration session (OpenID Connect)](0058-connexion-des-applications-par-la-session-d-administration.md) | 2026-11-06 |
| 0059 | [Per-account permissions: no more fixed role, rules per category and per station](0059-droits-par-compte.md) | 2026-11-06 |
