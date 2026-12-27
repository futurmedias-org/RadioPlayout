# ADR-0055 — The server takes over the studio app versions itself, if they go with it

**English** · [Français](0055-le-serveur-reprend-les-versions-du-poste.fr.md)

**Date**: 2026-11-06 · **Status**: Accepted · **Origin**: "move to the installer for the applications, and the server does the client update if needed". The studio app installs and updates with Velopack from the
feed of its server (ADR-0037), but nothing filled this feed: under Kubernetes it stayed empty, and manual deposit (`scp`) does not suit it.

## Context
- The server already serves `RADIO_UPDATES_ROOT` under `/updates/`, without a token, on the data volume. The studio apps need to talk only to their server.
- The studio app and the server are published at different rhythms: a studio app version may wait for a server novelty that is not yet deployed.
- The product is rented to several radios: no address specific to a deployment in the code, the chart or the documentation.
- None of this must be able to hinder the air, or a startup.

## Decisions

### The server fetches, the CI does not push
`RADIO_UPDATES_SOURCE` gives an HTTP folder where the CI publishes `poste.<channel>.json` and its files. The server reads it shortly after startup then every 15 min (`RADIO_UPDATES_SOURCE_MINUTES`), channels `win` and `osx`.
**Ruled out**: giving the CI access to each server. It would take as many secrets as radios, and a CI able to write to an on-air server. **Also ruled out**: embedding the studio app in the server image, 200 MB more in every image, and every
new studio app version would force restarting the air.

### A version goes through only if it goes with this server
`poste.<channel>.json` carries the API contract with which the studio app was built. Same major (otherwise this server would refuse the studio app), minor not newer than its own (otherwise the studio app would look for missing functions). Otherwise the version stays aside and
the administration says why. **Intended consequence: a studio app never arrives before its server, and deploying a server brings the studio app that was waiting for it**, at the next pickup. This is what decides "if needed": nobody has to match the two versions by hand.

Never a step back: a version older than the one served is ignored. A bad version is fixed by a following version, since the patch number is the CI build number.

### Nothing is visible until everything is checked
Download into `.incoming/<channel>/` (a dot folder, which the file server does not serve), size and SHA-256 checked, then put in place from the most inert to the most visible: packages, Velopack manifests, `poste.<channel>.json` last. A studio app that reads the
feed during the copy sees the old version or the new one, never a missing package. The files of the previous version stay until the next one, for a studio app that had just read the old manifest. 2 GB must be kept free in addition to the download: air-check recordings come first.

### Every failure stops at the log
Source unreachable, wrong fingerprint, full disk: a warning once per cause, the feed stays as it is, the **Postes** ("Studio apps") page shows it. An invalid address is ignored at startup, like the other monitoring settings.
The source's manifest is treated as untrusted input: a file name ends up in a path, so a whitelist of characters, no `..`, no folder, no reserved name. Credentials in the address are refused, they would end up in the log: they have their variables, which come from a Secret.

### A **Télécharger** ("Download") page, for the first studio app
`/admin/telecharger`, open to any logged-in account: installer for each system, steps, server address to enter. A presenter logs in there to install their studio app, without seeing anything else. Read-only page, no action.

### A **Postes** ("Studio apps") page, for the administrator
`/admin/postes` (administrator of the whole server): version served per system, installer link, source state, button "Vérifier maintenant" ("Check now"). The installer is only for the first installation: `/updates/` is public, so that `Setup.exe` and `Update.exe` reach it without a token (ADR-0037).

## What we did not do
- **Signing of versions by the CI**: the server trusts the source's TLS and its read account, the studio app the fingerprint of its server. Anyone who can write to the source can make all the studio apps of the servers that follow it run a program. The upload account is the only one that can
  write there; a signature (private key in the CI, public key in the server) would close this risk at the next step, at the same time as code signing.
- **Choosing by hand which version to publish**: the contract is enough for compatibility. A radio that wants to freeze its studio apps removes `RADIO_UPDATES_SOURCE`: the feed stays on the last version taken.
- **Immediate update of studio apps**: the re-read of the feed stays at launch, at connection and every six hours. Nothing is urgent: a studio app applies the update only on exit anyway.

## Consequences
- A pickup is at most 106 MB for Windows and the equivalent for macOS on the data volume, two generations kept, a few minutes of background download.
- A server without a source behaves as before: the folder is filled by hand, the **Postes** page shows it.
