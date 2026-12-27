# ADR-0039 — Encrypted API: self-signed HTTPS on the server, trust on first use on the studio app

**English** · [Français](0039-tls-api.fr.md)

**Date**: 2026-09-25 · **Status**: Accepted (update of 2026-10-30: `.deb` package removed, ADR-0043; under Kubernetes, TLS terminated
at the Ingress with a public certificate, ADR-0042) · **Origin**: the on-air server's API (REST, WebSocket, Velopack update feed) travelled in
plain HTTP on 8080; passwords, tokens and packages went through in clear on the studios' LAN and on the bare IP of the test server (public address without a name).

## Context
- The studios are on LANs with no DNS name or internal certificate authority; the test server is a bare public IP. A "Let's Encrypt" certificate
  assumes a name resolved from the Internet (or a DNS challenge): impossible for `192.168.x.y`, heavy for a local radio.
- ADR-0016 left TLS to a reverse proxy "as soon as the port leaves the LAN"; ADR-0037 (studio app installer, now in the studio app installer) noted that the update feed did not authenticate its
  manifest. Nobody put a proxy in place, and there will not be one on a studio mini-PC.
- Existing studio apps (client ≤ 0.2.6) have `http://server:8080` in `client.json`; a switch must neither break a studio on the air nor require
  going back to each workstation.
- The client is on .NET 8: `HttpClientHandler.ServerCertificateCustomValidationCallback`, `ClientWebSocket.Options.RemoteCertificateValidationCallback`
  and, for Velopack 1.2.158, `SimpleWebSource(url, IFileDownloader)` make it possible to plug in a single certificate policy everywhere.

## Decision
- **Server: two Kestrel listeners** (`ApiServer.StartAsync`). HTTPS on `RADIO_API_TLS_PORT` (8443, address `RADIO_API_BIND`) and plain HTTP on
  `RADIO_API_PORT` (8080) whose exposure is driven by **`RADIO_API_HTTP=public|local|off`**. The same routes (REST, `/ws/`, `/updates/`) are
  served by both. **Default in the code: `public`** (an updated server keeps serving its old studio apps); **default in the shipped conffile
  `deploy/deb/radio-server.env`: `local`** (127.0.0.1: health, watchdog, local `curl`), with the comment telling to switch to `public` while
  migrating old studio apps. Equivalent CLI options `--api-tls`, `--api-tls-port`, `--api-http`. HTTP `off` + TLS `off` is refused at startup (nothing to listen on).
- **Self-signed certificate generated at first start** (`RADIO_API_TLS=auto`, default; `ServerCertificates`): ECDSA P-256, ten years, CN = host name,
  SAN = host name + all unicast IP addresses of the machine at generation time (IPv4 and IPv6 excluding link-local) + `localhost` + `127.0.0.1` +
  `::1`; files `server.crt` / `server.key` (PEM, PKCS#8, 0600, folder 0700) in `RADIO_TLS_DIR` (default `<data root>/tls`, i.e.
  `/var/lib/radio-server/tls` on the `.deb`, created by the `postinst`; the systemd unit already has `ReadWritePaths=/var/lib/radio-server`, it does not change).
  Regenerated only if missing: the fingerprint is stable. Supplied certificate: `RADIO_API_TLS=/path/cert.pem` + `RADIO_API_TLS_KEY`, or `.pfx` +
  `RADIO_API_TLS_PFX_PASSWORD`. Any certificate read from a PEM is **reimported as PKCS#12** (`new X509Certificate2(cert.Export(Pkcs12))`): under Windows
  (tests, dev), SChannel refuses an ephemeral key. `ApiOptions.Tls` is `off` by default for the object (tests, embedded hosts); `radio-server run` starts on `auto`.
- **SHA-256 fingerprint** (`AB:CD:…`) written to the log at startup, displayed by **`radio-server tls fingerprint`** (generates the certificate if missing);
  **`radio-server tls renew`** replaces the certificate, displays the new fingerprint and warns that studio apps will have to forget the old one.
- **`GET /api/health`** (public, no contract) also carries `tls: { port, fingerprintSha256, selfSigned }` (`null` when TLS is `off`): this is what
  lets a studio app on http switch by itself. Typed response `ServerHealthDto` (same JSON as before, one more field).
- **Studio app: one certificate policy** (`ServerCertificatePolicy`, `Radio.Client.Core`, without an interface) shared by `ApiClient` (HTTP handler with a validation
  callback), the WebSocket (`HttpStationLink.CreateSocket`, callback on `wss://`; `ApiClient.WebSocketUri` already gave `wss` for https) and Velopack
  (`PinnedFileDownloader : IFileDownloader` behind `SimpleWebSource`). **TOFU** rule (trust on first use, like SSH): valid chain (public
  authority) → accepted without pinning; otherwise fingerprint equal to the one pinned for `host:port` → accepted; otherwise no known fingerprint → **accepted and saved**
  ("Nouveau serveur : empreinte … enregistrée"); otherwise **refusal**: "Le certificat du serveur a changé (empreinte SHA-256 reçue …, attendue …). Si le serveur a été
  réinstallé ou son certificat renouvelé, oubliez l'empreinte dans Paramètres › Serveur." The refusal comes out of `HttpClient` as a `CertificateRejectedException`
  (subclass of `HttpRequestException`) with this message, not the generic .NET text. Fingerprints live in `client.json`
  (`ClientConfig.TrustedServers`: host, port, fingerprint, date of first contact; validated, JSON round trip).
- **Automatic http → https switch** (`ConnectViewModel.OpenAsync`): address saved as `http://` → the studio app reads `/api/health`; if `tls.port` is there,
  it retries on `https://host:port` while **requiring that the fingerprint presented be the one announced** (`ServerCertificatePolicy.Expect`, otherwise a written refusal),
  saves the new address in `ClientConfig.ServerUrl` (the derived update feed follows it) and writes "Connexion chiffrée activée (`https://<server>:8443`)";
  https port unreachable → stays on http and displays "Connexion NON chiffrée : le serveur annonce TLS sur le port 8443 mais il est injoignable (pare-feu ?)".
  Old server (no `tls` block) or unreachable: nothing changes, what follows states the real error.
- **Written on screen** (rule "never a colour alone"): connection screen, badge **"Chiffré" / "Non chiffré"** under the address with the detail (date of
  first contact); air status band, chip **SERVEUR OK · CHIFFRÉ / NON CHIFFRÉ**; Paramètres › SERVEUR, line "Certificat du serveur : empreinte
  SHA-256 …, auto-signé, enregistré le …" and button **"Oublier l'empreinte"** (acts immediately, without ENREGISTRER: this is what unblocks a studio app facing
  a reinstalled server). The text "Flux utilisé : …" shows the https address once switched.
- **Velopack**: `UpdateManager(new SimpleWebSource(feedUrl, new PinnedFileDownloader(handler)))` — version 1.2.158 does accept an `IFileDownloader`
  (`DownloadFile`, `DownloadBytes`, `DownloadString`); no package change. Manifest and packages therefore follow the same trust as the API.

## Rejected
- **TLS reverse proxy (nginx / Caddy) in front of 8080**: a second service to install and maintain on each server, and still no certificate for a LAN
  IP; solves nothing on the studio app side (it would have to accept an unrecognised certificate anyway).
- **Let's Encrypt / ACME**: requires a public DNS name (or a DNS challenge with an account at the registrar); out of reach for a studio on `192.168.1.0/24`.
- **Internal authority (the radio's CA) to be installed in the Windows store of each workstation**: one administrator action per workstation and a CA to protect; TOFU
  gives the same security in practice (first contact happens on the LAN, the fingerprint can be checked against the server) without this housekeeping.
  The policy still accepts a valid chain: an internal or public CA remains possible later without changing the client.
- **Accepting any certificate** (`DangerousAcceptAnyServerCertificateValidator`): encrypts but does not authenticate; a studio app would never see a
  spoofed server. Rejected.
- **Cutting plain HTTP all at once**: would break studio apps ≤ 0.2.6 at server restart; hence `public` by default in the code and the transition period.

## Consequences
- **First contact remains an act of trust**: the `/api/health` announcement over http can be forged on the path. The fingerprint is therefore written in the
  server log and displayed by `tls fingerprint`: the person in charge compares it with that of Paramètres › Serveur at least once per studio app. A studio app
  configured directly on `https://` does not have this window.
- **Server renewal or reinstallation**: all studio apps refuse until "Oublier l'empreinte" (explicit message). `tls renew` reminds of it.
- **IP address added after generation**: it is not in the SAN; no impact for TOFU (pinning is by fingerprint), impact only for
  a client that would require a valid chain. `tls renew` regenerates with the current addresses.
- **Client publication** (`tools/release-client.ps1`): `vpk download http` does not read a self-signed https feed or a closed HTTP; the script then takes the
  packages published by `scp` (same access as the repository) to build the delta. The `Setup.exe` installation link over https causes a certificate
  warning in the browser: give the fingerprint, or serve `Setup.exe` over http during the transition.
- **Docker**: port 8443 is published in addition to 8080; the certificate lives in the `radio-data` volume. The internal healthcheck stays on http (`RADIO_API_HTTP=public`
  by default in Compose; `local` is also enough since it runs inside the container).
- **Firewall**: open 8443/tcp to the studios' LAN; 8080 is only used locally once the studio apps are migrated.
- Client 0.2.7; server version unchanged (the `.deb` deployment is continuous on the test server).

## Addendum of 2026-10-01 — Connection screen and Paramètres › Serveur (2026-10 rework, batch E)
- The link state stays written under the address ("Chiffré" / "Non chiffré" and the detail); **connection errors are written under
  the field they concern**: certificate refusal, unreachable server and incompatible version under the server address, rejected credentials
  under the password. The certificate refusal keeps word for word the sentence of `ServerCertificatePolicy` ("… oubliez l'empreinte
  dans Paramètres › Serveur"): the Paramètres section therefore keeps the name "Serveur". The incompatible version no longer cites a
  contract number: "Ce poste (version …) n'est pas compatible avec ce serveur. Mettez à jour le poste : Paramètres › Serveur › Vérifier
  maintenant."
- Paramètres › Serveur: the fingerprint line and "Oublier l'empreinte" (which acts immediately, without Enregistrer) are unchanged; the address
  field has its label in sentence case and the example below. A studio app on http that switches to https still writes it ("Connexion chiffrée
  activée (…)") under the connection screen's action.
