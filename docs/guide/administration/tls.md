# API TLS

**English** · [Français](tls.fr.md)

The API (REST, WebSocket, update feed) is encrypted with HTTPS on port 8443, with a self-signed certificate generated at the first
start. The studio apps record its fingerprint on first contact and then refuse any other certificate.

## Why a self-signed certificate

Studios sit on LANs with no DNS name and no certificate authority; Let's Encrypt assumes a public name, and a reverse proxy is one more
service on a studio mini-PC. Trust on first contact (as with SSH) gives the same security in practice, provided you
**compare the fingerprint once per studio app**. A valid certificate chain (internal or public authority) is still accepted without changing the
studio app.

## Server side

| Setting | Default value |
|---|---|
| `RADIO_API_TLS` | `auto`: ten-year ECDSA P-256 certificate, the machine's host name and addresses in the SAN, generated only if missing |
| `RADIO_API_TLS_PORT` | `8443` |
| `RADIO_TLS_DIR` | `/var/lib/radio-server/tls` (`server.crt`, `server.key`, `0600`, folder `0700`) |
| `RADIO_API_HTTP` | `local`: the plain HTTP on 8080 only listens on the container's loopback; `public` by default on Compose, to be restricted once the studio apps are on https |

Supplied certificate: `RADIO_API_TLS=/path/cert.pem` + `RADIO_API_TLS_KEY=/path/key.pem`, or a `.pfx` + `RADIO_API_TLS_PFX_PASSWORD`.

```bash
radio-server tls fingerprint      # SHA-256 fingerprint to give to the studios (generates the certificate if missing)
radio-server tls renew            # new certificate: the studio apps will have to forget the old fingerprint; then restart the server
curl -sk https://<server>:8443/api/health | jq .tls     # { port, fingerprintSha256, selfSigned }
```

These commands are run inside the container (see [Install the server](installation-serveur.md)). The fingerprint is also written to the log at start. On Kubernetes, TLS is usually terminated at the Ingress with a real certificate (`RADIO_API_TLS=off`): nothing to pin.

## Firewall

- **8443/tcp** open to the studio LAN and the VPN.
- **8080/tcp** closed from the outside once the studio apps are migrated (`RADIO_API_HTTP=local`).
- The port of the Stereo Tool web interface (8091), which has no password, is never exposed directly: it goes through the API's authenticated proxy.

## Studio app side

- First contact: the fingerprint is recorded for `host:port` and shown in Paramètres › Connexion au serveur (Settings › Server connection) ("… auto-signé, enregistré le …" (… self-signed, recorded on …)).
- Different fingerprint: **a written refusal**, with the steps to follow (forget the fingerprint in the Settings).
- **Oublier l'empreinte** ("Forget the fingerprint") (Paramètres › Connexion au serveur) acts immediately; reconnecting records a new fingerprint.
- The same policy applies to the API, the WebSocket and the update download.
- The sign-in screen says whether the link is encrypted or not.

## Migrating studio apps that are still on HTTP

For studio apps still set to `http://server:8080`:

1. Set `RADIO_API_HTTP=public` and restart: the old studio apps connect and receive the update through the feed over http.
2. At their next sign-in, the updated studio apps read `/api/health`, see the `tls` block and **switch by themselves** to
   `https://server:8443`, requiring the announced fingerprint ("Connexion chiffrée activée" (Encrypted connection enabled)).
3. When all the studio apps show "Chiffré" (Encrypted), set `RADIO_API_HTTP=local` again and restart.

A studio app that writes "Connexion NON chiffrée : le serveur annonce TLS sur le port 8443 mais il est injoignable (pare-feu ?)" (Connection NOT encrypted: the server announces TLS on port 8443 but it is unreachable (firewall?)) cannot reach
8443: open the firewall.

> [!WARNING]
> **First contact remains an act of trust**: the `/api/health` announcement over http could be forged on the way. Hence the
> comparison of the fingerprint with `radio-server tls fingerprint`, at least once per studio app. A studio app configured directly with `https://`
> does not have this window.

## Renewing or reinstalling

`radio-server tls renew` (or a full reinstall) changes the fingerprint: **all the studio apps will refuse** the connection until they **Oublier
l'empreinte** ("Forget the fingerprint"). Warn the studios beforehand.

Decision: [ADR-0039](../../adr/0039-tls-api.md).
