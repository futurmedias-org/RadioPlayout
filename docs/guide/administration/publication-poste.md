# Publish a studio app version

**English** · [Français](publication-poste.fr.md)

Each on-air server offers its studio apps the version that goes with it. The studio apps download it from the server, silently, and apply it when they exit.

## Follow the project's releases

Every release published on GitHub carries these packages. For the server to pick them up by itself:

```bash
RADIO_UPDATES_SOURCE=https://github.com/futurmedias-org/RadioPlayout/releases/latest/download
```

The rest of this page is for people who build their own packages, to sign or modify them.

## Build the packages

The scripts in `tools/` publish the studio app and then package it with [Velopack](https://velopack.io):

```bash
sh tools/ffmpeg/fetch-windows.sh   # LGPL FFmpeg for Windows
sh tools/package-windows.sh        # Windows x64 publish, from Linux or macOS
sh tools/package-macos.sh          # macOS Apple Silicon application, on a Mac
sh tools/pack-installer.sh windows <published folder> <output folder>
```

The header of each script gives its arguments and variables. The result: an installer, a full package, the channel manifests (`win` or `osx`) and
`poste.<channel>.json`, which carries the version, the studio app's API contract and the SHA-256 sum of each file. The version must never go down: it is what the
automatic update compares.

## Server side

- **Source**: `RADIO_UPDATES_SOURCE` (chart: `updates.source.url`) names the web folder where these files are published. The server reads it shortly after start,
  then at a regular interval.
- **A version only passes if it goes with this server**: same major of the API contract, minor no newer than its own. A studio app therefore never arrives before its
  server, and updating a server brings the studio app that was waiting for it.
- **Postes** (Studio apps) page of the web administration: version served per system, installer link, source state, **Vérifier maintenant** ("Check now"). **Télécharger le poste**
  ("Download the studio app"): the installer, for any signed-in account.
- **Without a source**: `RADIO_UPDATES_ROOT` (default `/var/lib/radio-server/updates`, on the data volume) is filled by hand. It is served as is under
  `/updates/`, without a token.
- **Check**: `curl -kI https://<server>/updates/releases.win.json` answers 200.

Any failure stops at the log and the Postes page: the feed stays as it is, the air is never touched.

## What the studio app sees

A check at launch, at sign-in, then every 6 hours; silent download; **Redémarrer pour mettre à jour** ("Restart to update") on the sign-in screen, or
applied on exit; **never a restart during the air**. A server that refuses a studio app that is too old makes the update mandatory. See
[Install the studio app](../antenne/installation-poste.md).

## Signing

- **macOS**: `tools/pack-installer.sh` signs and notarises the application when the Developer ID identities are supplied through variables. Otherwise the signature is
  ad hoc, and Gatekeeper blocks the first launch (Réglages Système › Confidentialité et sécurité › **Ouvrir quand même**: System Settings › Privacy & Security › "Open Anyway").
- **Windows**: without a code-signing certificate, SmartScreen warns once at the first `Setup.exe`. Later updates ask nothing more.

Decisions: [ADR-0037](../../adr/0037-installateur-windows-velopack.md), [ADR-0039](../../adr/0039-tls-api.md),
[ADR-0055](../../adr/0055-le-serveur-reprend-les-versions-du-poste.md).
