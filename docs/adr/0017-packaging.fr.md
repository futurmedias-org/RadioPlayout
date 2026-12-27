# ADR-0017 — Packaging : .deb auto-contenu, image Docker, installateur Windows

[English](0017-packaging.md) · **Français**

**Statut** : accepté (2026-09-21) ; **remplacé en partie le 2026-10-30** (ADR-0043). Le paquet `.deb` (`deploy/deb`,
`tools/deb-check.sh`) et l'unité systemd (`deploy/radio-server.service`) sont retirés du dépôt : le serveur s'installe avec l'image
Docker, par Docker Compose (une machine, petites stations) ou par le chart Helm (Kubernetes, méthode de production). L'installateur Windows
du poste relève de l'ADR-0037. Restent valables ici : configuration par variables `RADIO_*` (référence :
`docs/configuration.md`), image construite depuis les sources, utilisateur non root, Compose avec MariaDB 10.11, version unique dans
`Directory.Build.props`. Le serveur sert toujours le flux de mise à jour du poste sous `/updates/` (`RADIO_UPDATES_ROOT`, voir `docs/api.md`).

**Décisions** :
- **Serveur : paquet `.deb` construit à partir d'une publication .NET auto-contenue** (`dotnet publish -r linux-x64 --self-contained`,
  ~106 Mo, `deploy/deb/build-deb.sh`). Debian 12 ne fournit pas .NET 8 dans ses dépôts : embarquer le runtime évite d'ajouter le
  dépôt Microsoft sur une machine d'antenne et fige la version testée. Seules dépendances distribution : `ffmpeg`, ICU, OpenSSL,
  `tzdata`. Arborescence FHS : binaires `/opt/radio-server`, enveloppe `/usr/bin/radio-server` (charge `/etc/radio-server/radio-server.env`
  et bascule sur l'utilisateur `radio` quand elle est lancée en root, pour ne jamais laisser de fichiers root dans les journaux),
  données `/var/lib/radio-server` (voice tracks, logger, conservées au `purge` pour l'obligation légale), journaux `/var/log/radio-server`.
- **Configuration par variables d'environnement** (`RADIO_*`, déjà lues par le serveur) dans un seul fichier conffile plutôt qu'un
  `appsettings.json` livré : même mécanisme pour systemd, Docker et la CLI, pas de fusion JSON à expliquer. La station tenue à l'antenne
  est `RADIO_STATION` ; l'unité systemd n'a plus rien de spécifique à une radio.
- **Unité systemd durcie** (`Type=notify`, `WatchdogSec=60`, `Restart=always`, `ProtectSystem=full`, `ReadWritePaths` limités,
  `LimitRTPRIO` / `MEMLOCK` pour le thread audio) : le paquet l'active mais **ne la démarre pas** au premier `dpkg -i` (la base et la
  station n'existent pas encore) ; il affiche les cinq commandes suivantes.
- **Docker : image construite depuis les sources** (multi-étages, publication dépendante du framework sur `aspnet:8.0-bookworm-slim`
  + `ffmpeg` Debian, utilisateur non root, `HEALTHCHECK` sur `/api/health` via `/dev/tcp` car l'image n'a ni curl ni wget) et
  **Compose avec MariaDB 10.11** (`healthcheck` MariaDB, `depends_on: service_healthy`, médiathèque montée en lecture seule,
  `stop_signal: SIGINT` pour le fondu de sortie). Pas de watchdog systemd en conteneur : `restart: always` + healthcheck jouent ce rôle.
- **Client Windows : Inno Setup 6**, publication auto-contenue win-x64 (aucun runtime à installer sur les postes), FFmpeg LGPL copié
  à côté du client avec sa licence quand il est présent, raccourcis « Radio Playout » et « démonstration », tâche optionnelle de démarrage
  de session (kiosque). L'installateur ne touche jamais à `%LocalAppData%\RadioPlayout`. Un zip portable est
  toujours produit, même sans Inno Setup.
- **Version unique** : `Directory.Build.props` (`<Version>`) est lu par les deux scripts de construction ; révision Debian `-1` par défaut
  (`DEB_REVISION`).
- **Checklist de mise en antenne** (`docs/guide/administration/mise-en-antenne.md`) livrée dans le paquet et dans l'installateur : chaque ligne a sa commande de vérification.

**Alternatives écartées** : publication dépendante du framework pour le `.deb` (dépôt Microsoft obligatoire, dérive de version au
`apt upgrade`) ; `PublishSingleFile` / trimming (démarrage plus lent par extraction, risque sur la réflexion EF Core et Serilog) ;
MSIX pour le client (signature et Store inutiles pour des postes de studio gérés à la main) ; image Docker « tout-en-un » avec MariaDB
(sauvegarde et mise à jour de la base indissociables de l'application).
