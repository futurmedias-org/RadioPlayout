# Server web administration

**English** · [Français](administration-web.fr.md)

The on-air server serves its own administration, at the API address followed by `/admin`: this is what the "Administration" entry of the
studio app opens. Same credentials as the studio app. Decision and technical details: [ADR-0044](adr/0044-administration-web.md).

## Address

| Installation | Address |
|---|---|
| Kubernetes, studio app ingress (`ingress.enabled`) | `https://radio.example.org/admin` |
| Kubernetes, administration host (`adminIngress`) | `https://admin.radio.example.org/admin` |
| Docker Compose or bare server (self-signed HTTPS of ADR-0039) | `https://<machine>:8443/admin` (accept the certificate, or compare the fingerprint: `radio-server tls fingerprint`) |
| Trial on the server machine | `http://127.0.0.1:8080/admin` |

The administration requires an **encrypted connection**: over plain HTTP from the network, it shows "Connexion chiffrée requise" ("Encrypted connection required") and the
https link. Behind an ingress or a proxy that encrypts, the proxy must be declared in `RADIO_TRUSTED_PROXIES` (the chart does it when
the NetworkPolicy is active).

## Login and session

- Username and password of the studio app. Five failures for the same account from the same address (or twenty from one address) block
  attempts for 15 minutes, for the studio app and the web alike.
- **Phone code** ([ADR-0056](adr/0056-double-authentification.md), `RADIO_TOTP`, on by default): after the password, the 6-digit code from a phone app, or a backup code.
  Same rules for the studio app. Code attempts count together with password attempts. The session opens only once the code is accepted.
- **First login** of an account, including an account that already existed: once the password is accepted, the page explains step by step how to link an app (QR code, or key to copy), asks for a
  first code, then shows ten backup codes, **only once**. No access before this first code.
- **Lost phone**: a backup code; or an account that has the "Réinitialiser l'accès" ("Reset access") permission, on the account page, "Réinitialiser le téléphone" ("Reset the phone") (audited, the account will link another one at its next login); or, if nobody
  can get in any more, on the server, `radio-server user totp-reset <account>`. No session is cut: a studio app that holds the air carries on. If the phone was stolen, change the password too.
- **Mon compte** ("My account") shows the remaining backup codes and generates new ones, on presentation of a code from the app; the old ones are then worthless.
- **Encryption key lost or changed** (`RADIO_SECRETS_KEY`, or the `secrets.key` file of `RADIO_TLS_DIR`): no code is accepted any more, and the page says so. Backup codes still work. Each account
  resets, as for a lost phone, and links its phone again. With no usable key at all, nobody can link a phone, and the log says so from startup.
- **Emergency exit**: `RADIO_TOTP=off` (chart: `api.totp.enabled: false`) puts the whole server back to password only, without losing any linked phone. The account pages then no longer show the column or the "Code par téléphone" ("Phone code") panels; everything comes back when the requirement is turned on again.
- The session lasts as long as it is used: closed after **2 h of inactivity**, and at most **12 h** after login. "Se déconnecter" ("Sign out"): the icon
  at the top right.
- Deactivating an account, deleting it or changing its password closes its web sessions; changing its permissions applies at the next page. Studio apps keep their token
  until it ends (12 h at most), but a removed permission applies to them in under a minute, without closing them; a studio app that holds the air is never cut ([ADR-0059](adr/0059-droits-par-compte.md)).

## Finding your way around

- **The keys at the top**, one per station that your account can see: lamp, code, written state (ON AIR, AU STUDIO, EN ERREUR, EN ATTENTE,
  DÉSACTIVÉE, AILLEURS…), a triangle if there is something to look at. The lit key is the station of the page. It changes the station of
  the open page; from a page for the whole server (Stations, Comptes, Alertes, Journal d'audit…), it opens its details on the dashboard. The menu
  keeps the chosen station from one screen to the next.
- **Light or dark**: the three buttons at the top right (system, always light, always dark). The choice is remembered by this browser,
  for a year, unrelated to the account. The page reloads: finish any input in progress first.
- **On a phone**: the menu opens with the button at the top left, the key of the chosen station comes first, tables
  become cards. Nothing is reserved for the desktop.

## Who sees what

There is no role: each account has its permissions, by category of functions, permission by permission, for all stations or station by station ([ADR-0059](adr/0059-droits-par-compte.md)). The menu shows only what the account can open; a station where it has no permission appears nowhere.

| Screen | Permission that opens it |
|---|---|
| Tableau de bord (Dashboard), Mon compte (change your password, new backup codes), Télécharger le poste (Download the studio app) | any signed-in account |
| Programmation: Voice tracks (read-only) | `voix.voir` |
| Médiathèque | `mediatheque.sources` (roots, scan), `mediatheque.classer` (categories) |
| Piges | `piges.regler` |
| Diffusion | `diffusion.sorties` |
| Stereo Tool | `traitement.regler` (presets, interface), `traitement.bypass`, `traitement.licence` |
| Stations | `stations.voir`; `stations.modifier`, `stations.activer` per station; `stations.creer`, `stations.supprimer` |
| Comptes | `comptes.voir`; `comptes.creer`, `comptes.modifier`, `comptes.droits`, `comptes.securite`, `comptes.supprimer` |
| Journal d'audit | `serveur.journal` |
| Alertes, Stockage S3 des piges, Postes | `serveur.alertes`, `serveur.stockage`, `serveur.postes` |

A page without the permission redirects to a page that says which permission is missing. A form asks for its own permission, even on a page that is already open. A **super administrator** account has everything, everywhere.

## Setting an account's permissions

Page **Comptes**, open an account.

- **Ce que ce compte peut faire** ("What this account can do"): the summary in French of its actual permissions, denials already applied. This is what to read again after a change.
- **Toutes les stations** ("All stations"), then one block per station for **exceptions**. In each block, each category (Antenne, Médiathèque, Programmation, Piges…) has a quick choice: **Aucun** ("None"), **Tout** ("All") or **Personnalisé** ("Custom"), which unfolds the detail permission by permission: **Autoriser** ("Allow"), **Refuser** ("Deny") or **Hériter** ("Inherit").
- **Denied by default.** A denial always wins, even over an allowance given for all stations. "Hériter" decides nothing here; on a station, it means what applies to all stations. To limit an account to one station: leave "Aucun" in "Toutes les stations", and choose in the block of that station.
- **Copier les droits d'un autre compte** ("Copy another account's permissions") replaces all the rules of this one, without the super administrator flag. Creating an account offers the same copy; without it, a new account has no permission.
- **You can only grant what you hold**: what you do not hold is greyed out, and the server refuses it anyway. Removing or denying stays possible. You cannot change your own permissions. Resetting the password of an account broader than yours is refused: it would be taking its permissions.
- **Super administrateur**: a box visible only to a super administrator, who alone can grant it, and alone can change, reset or delete another super administrator. At least one always stays active, even if two people remove it from themselves at the same time. The flag bypasses everything, even a denial: to limit an account, you must remove it.
- Each change has its line in the **Journal d'audit** (`user.upsert`): who, before, after; never a password.
- **When it applies**: in this process, at once; from another process or from the command line, in under a minute, without closing sessions. A studio app that holds the air is never cut: its commands are refused, its sound and its session continue.
- **Earlier accounts** received, at the update, exactly the permissions of their former role on their stations; a former administrator without a station restriction became a super administrator.

## Screens

- **Tableau de bord**: a sentence says whether all is well ("2 stations demandent votre attention", "2 stations need your attention"), then one line per station: state, mode,
  track on air, time left, what is wrong. Below, the details of the chosen station (key, table line, or `/admin?station=CODE`; the
  first one hosted here by default): on-air state, health (audio clock, database, outputs, air-check logger, Stereo Tool), outputs, alerts of the last
  48 hours. Server version, API contract and stations on air at the bottom of the page. Refreshed every 30 seconds.
- **Stations** (ADR-0049): for each station, its hosting state — À L'ANTENNE, DÉMARRAGE, ARRÊT EN COURS, ARRÊTÉE,
  EN ATTENTE (`RADIO_MAX_STATIONS` limit reached), EN ERREUR (startup failed) — with the reason and since when, the public address of
  its stream, the state of its encoders when it runs here and its last five incidents. Actions: create (fixed code, for example `DEMO`,
  name, time zone `Europe/Paris`; permission `stations.creer`), rename, change the time zone, activate or deactivate in one click, retry
  (station in error or waiting), delete by typing its code (permission `stations.supprimer`; its data leaves the database, its
  files stay on the disk). In multi-station mode (`run --all`, `station.mode: all`), a station that is created or activated starts on this
  server within a few seconds and a deactivated station stops cleanly; the new time zone applies at its next start. In
  single-station mode, a station created here goes on air when a server holds it (`radio-server run DEMO`, `RADIO_STATION`, or `station.code`
  of the chart). After an action that starts or stops a station, a live follow-up reloads every 3 seconds, with no form at all; the full page comes back when nothing moves any more. Outside this follow-up, the page never reloads by itself: an input in progress is not lost ("Actualiser" ("Refresh"), "Suivre en direct" ("Follow live")).
- **Comptes**: create (initial password to pass on through a safe channel), set permissions (see [Setting an account's permissions](#setting-an-accounts-permissions)), deactivate,
  reset the password or the phone, delete. The "Code par téléphone" column says where each account stands: RELIÉ (linked), EN COURS (in progress: QR code opened, first code not yet entered) or PAS ENCORE (not yet). The last active super administrator cannot lose the flag, nor be deactivated, nor deleted.
- **Alertes**: the Discord webhooks that receive failures and on-air events: see [Discord alerts](#discord-alerts) below.
- **Stockage S3 des piges**: send air-check recordings to an S3-compatible service so they stop filling the disk: see [S3 storage of air-check recordings](#s3-storage-of-air-check-recordings) below.
- **Diffusion**: the Icecast or SHOUTcast outputs of each station, for example to a stream host: host, port, mount point,
  source username and password, codec and bitrate, processed or raw signal, sending of titles. "Tester la connexion" ("Test the connection") tries for 8 seconds with
  the values of the form, without saving. A saved output restarts by itself, without touching the air. "Relayée depuis le montage
  local" ("Relayed from the local mount") (fallback stream, [ADR-0051](adr/0051-flux-de-secours.md)): the server no longer encodes it, the fallback process copies the given mount into it, without re-encoding; the format must
  be the same, and with no fallback stream running the output broadcasts nothing. On a station covered by the fallback stream, the output to `/<lowercase code>` is marked "ALIMENTE LE SECOURS" ("FEEDS THE FALLBACK"):
  deactivating, deleting or moving it requires ticking a box that states the consequence (no more fallback), and the dashboard shows "Secours inactif" ("Fallback inactive") until it is restored.
  **Titrage** ("Titling") card under the outputs: title format (`{artist}`, `{title}`, `{station}`, `{kind}`, `{duration}`, `{started}`),
  kinds of items that update the title (music only by default; a command never changes the title; "Autre" ("Other") for shows and files placed in a free hour),
  default text (empty: the station code) and behaviour on unticked items (keep the previous title or show the default
  text). "Tout titrer" ("Title everything") and "Musique seule" ("Music only") save at once. Same setting as `PUT S/nowplaying` and `radio-server nowplaying`:
  the card is visible with "Gérer les sorties" ("Manage outputs") and saving also requires "Modifier les encodeurs" ("Edit encoders"), keeps the files and the webhook, goes to the log (`nowplaying.save`) and applies from the
  next item (encoders reloaded when this server holds the station, read again within 60 s otherwise; the fallback stream reads the same setting).
  When the station is on air here, the card shows the title that the saved settings give to the current item.
- **Stereo Tool**: processing state, activation, bypass (raw sound on air, Stereo Tool keeps running), licence, upload of an
  `.sts` preset (active at once), previous presets, and **Ouvrir l'interface** ("Open the interface") of Stereo Tool in a new tab, with the same
  session.
- **Médiathèque**: categories (creation, name, kind, colour; **Supprimer** ("Delete"), with confirmation, only for an empty and
  unused category: the button is greyed out, with the reason, as long as items are filed in it, missing files included, it has
  subcategories, a clock or a sequence draws from it, or a scan root gives it as default), scan roots (folders of the mounted library, for example `musique` under `/srv/audio`), starting a
  scan and its progress, latest runs. Starting a scan opens its live follow-up (reloaded every 5 seconds, settings hidden); the settings page itself never reloads by itself: an input in progress is not lost.
- **Piges**: quality (MP3 bitrate) and retention of on-air recordings, space used and free; applied at the next round hour. Retention also applies to the bucket, if S3 storage is active; its state is recalled there.
- **Voice tracks** (group "Programmation", read-only, any account on its stations): the voices planned by the clocks ("Voice track"
  slot) over the next 7 days, in station time: how many remain to be recorded (and their planned duration), how many are
  recorded, the next one to record, the days whose scheduling is not generated yet; per day, the voices to record hour
  by hour; the list of empty slots with what surrounds them ("après" ("after") the previous track, "avant" ("before") the next) and the state of their
  hour (already loaded or started: too late). Recording is done at the studio app, which has a microphone. A slot still empty when its hour
  is loaded into the playlist is removed, never aired, and flagged in the dashboard alerts.
- **Journal d'audit**: all sensitive actions (studio apps, API, web administration), with filters by period, account, action, station
  and outcome.

## Discord alerts

[ADR-0053](adr/0053-alertes-discord.md). The server that holds the air warns a Discord channel when something is wrong. **A Discord outage never affects the air.**

1. In Discord: channel settings, **Intégrations**, **Webhooks**, **Nouveau webhook**, **Copier l'URL du webhook**.
2. In the administration: **Alertes**, **Ajouter un webhook**. Give a name, paste the address, then choose:
   - the **stations** concerned (all, including those created later, or a list);
   - the **events**;
   - the **minimum severity**: Information, Attention or Critique. Less severe events are not sent, even if ticked;
   - the **grouping delay** (300 seconds by default, from 30 to 3,600).
3. **Envoyer un test** ("Send a test") gives the result at once, without saving anything. Then **Enregistrer**: the server that holds the air takes the webhook into account immediately, or within 30 s if
   it is another process.

You can add several webhooks: for example, only critical events to a technical channel, everything else to an operations channel.

| Event | Severity | End announced |
|---|---|---|
| Silence on air (only when the server holds the air) | Critique | Sound back, with its duration |
| Station down: does not start, waits for a free place, frozen audio engine | Critique | Station back on air |
| Output disconnected | Critique | Output reconnected |
| Station stopped: deactivated, deleted, removed from the server's list | Attention | Station restarted |
| Stereo Tool out of processing: failure or bypass | Attention | Stereo Tool active again |
| Air-check recording interrupted | Attention | Air-check recording restored |
| Air-check recordings late to upload to S3: more than two hours without upload, low disk with files waiting, hours missing from the bucket | Attention | Air-check upload restored |
| Database unreachable | Attention | Database restored |
| Fallback stream without a source: the local output of a covered station is deactivated or missing | Attention | Fallback stream ready again |
| Unreadable file | Attention | — |
| Generation failed | Attention | Generation succeeded again |
| Few hours scheduled ahead (threshold of the station, `station set`) | Attention | Scheduling planned again |
| Server started | Information | — |

An event added to this list reaches the already saved webhooks automatically, as long as its box has not been unticked (the minimum severity still applies).

**No bursts.** For the same station and the same event, the first announcement goes out at once, and at most one more per grouping delay: the rest is counted and summarised in the next
message. Several outputs that fall together make a single message. An outage of a few seconds sends nothing, unless it repeats. The end goes out as soon as it is stable (30 s).

**The address is a secret**: anyone who knows it can write in the channel. It is never shown again after saving (masked form only), nor written to the log or to the audit. To
change it, paste the new one; empty field = unchanged. If it leaked, delete the webhook on the Discord side. Only Discord `https` addresses are accepted.

The **Dernier envoi** ("Last send") column says what this process sent and, if any, its last failure (for example "webhook introuvable (404)"). On a webhook that Discord refuses, the server
does not insist for 10 minutes. Messages give the station, its local time, the event and the detail, and never a file path or an internal address.

For a trial on a copy of the database: `RADIO_ALERTS=off` (or `run --no-alerts`), otherwise this copy will write to the production channels.

## S3 storage of air-check recordings

[ADR-0057](adr/0057-stockage-s3-des-piges.md). Air-check recordings go to an S3-compatible service (AWS, Scaleway, OVH, Backblaze, MinIO…) instead of filling the disk: 41 GB per station over 30 days at 128 kb/s. The studio app keeps listening and downloading through the server, which relays the stream: it never talks to the bucket. **A slow or cut service affects neither the air nor the recording.**

1. At the provider: a private bucket reserved for these recordings, and a key limited to this bucket, with the rights to read, write, list and delete. No expiry rule shorter than the retention: the server does the deleting.
2. In the administration: **Stockage S3 des piges**. Fill in, then **Tester** ("Test"): the test writes, reads back, lists and deletes a small object under `<prefix>/.radio-test/`, and says which step fails, without saving anything.
3. Tick **Envoi actif** ("Upload active"), **Enregistrer**. No restart: the server that holds the air takes it at once if it serves the page, within 30 s otherwise. The recordings already present then go too, at a limited rate.

| Field | Examples | |
|---|---|---|
| Adresse du service (Service address) | `https://s3.eu-west-3.amazonaws.com`, `https://s3.fr-par.scw.cloud`, `https://s3.gra.io.cloud.ovh.net`, `https://s3.eu-central-003.backblazeb2.com`, `http://minio.example.org:9000` | Without the bucket name. http only on a private network. The certificate must be recognised by the server. |
| Région (Region) | `eu-west-3`, `fr-par`, `gra` | That of the bucket; empty: `us-east-1`, accepted by services that have none. |
| Bucket, préfixe (Bucket, prefix) | `radio-piges`, `piges` | Objects: `<prefix>/<STATION>/<yyyy-MM-dd>/<HH>.mp3`. One prefix per server if several servers share a bucket. |
| Clé d'accès, clé secrète (Access key, secret key) | | The secret key is encrypted in the database, never shown again, nor written to the log or to the audit; empty field = unchanged. |
| Style de chemin (Path style) | | Ticked: `service/bucket/object` (MinIO, most compatible services). Unticked: `bucket.service/object` (AWS recommends this style). |
| Conservation locale après envoi (Local retention after upload) | `48` | Hours during which the file also stays on the disk, once its copy is verified. 0: as soon as it is verified. |
| Débit maximal d'envoi (Maximum upload rate) | `16` | Mb/s, for the whole process. Keep it well under your upstream bandwidth: the on-air streams go through the same link. |

**What happens.** Less than a minute after each round hour, the closed file goes out (in several parts above 64 MB). A file is deleted from the disk only once its copy is **verified** (size and fingerprint), the retention has passed, and the object has been found unchanged just before. At the slightest doubt, it stays. The file of the current hour is never touched.

**Retention.** That of the Piges screen also applies to the bucket: beyond it, the server deletes objects of the form above, never younger ones, never anything else, even under the prefix.

**A failure shows**: the **État** ("State") table of the page (files waiting, last upload, free space, last error), a logger incident and the alert `Piges en retard d'envoi sur S3` after two hours without upload, or if space drops under 5 GB with files waiting, and the `radio_aircheck_s3_*` metrics. Meanwhile, recording continues on the disk; it always stops under 2 GB free, as a last resort.

**Deactivating deletes nothing**: no more upload, no more deletion, no more remote purge, and the uploaded recordings stay listed and playable. **Removing the configuration** deletes nothing either, but what is now only in the bucket is no longer reachable from here; the page says how many hours are concerned. Changing bucket: what is still on the disk goes again to the new one, the rest reappears if you go back to the old one. The page says how many hours are missing from the inventory.

**The encryption key** comes from `RADIO_SECRETS_KEY`, otherwise from the `secrets.key` file created in `RADIO_TLS_DIR`; it is also what encrypts the phones linked to accounts. Several processes on one database must share `RADIO_SECRETS_KEY`. If it changes, the page says so: enter the secret key again. Nothing is lost meanwhile, everything waits on the disk.

For a trial on a copy of the database: `RADIO_AIRCHECK_S3=off` (or `run --no-aircheck-s3`), otherwise this copy will upload to the production bucket, and purge it.

## Secrets

Output passwords, the Stereo Tool licence, account passwords, the secret key of S3 storage, the key of a linked app and backup codes are **write-only**: never shown again.
An "inchangé" ("unchanged") field left empty keeps the saved value. The audit log notes that a password changed, never its value; of
the licence, it keeps only the last four characters. The S3 secret key and the link with each account's phone are also encrypted in the database, with a key kept outside the database (`RADIO_SECRETS_KEY` or `secrets.key`).

## Stereo Tool interface through the ingress (optional)

With the chart, `stereoToolIngress` publishes the Stereo Tool interface under `https://admin.radio.example.org/stereotool/`, protected by
ingress-nginx: each request is checked against `/api/admin/auth-check` (web administration session, `traitement.regler` permission), and without a
session the browser is sent to `/admin/login`. See [Kubernetes](kubernetes.md#web-administration-administration-host-and-stereo-tool-interface).

## Declared applications

The operator can declare web applications (a wiki, for example) that hand their login over to this server ([configuration](configuration.md#declared-applications-oidc), [Kubernetes](kubernetes.md#login-for-declared-applications-oidc), [ADR-0058](adr/0058-connexion-des-applications-par-la-session-d-administration.md)). Without a declaration, none of this exists.

- **The menu** shows the "Applications" group: the applications the account has the permission for (`applications.<id>`, wildcard `applications.*`), opened in a new tab.
- **Login succeeds only if the administration session is valid.** Signed in: you get in without typing anything (a short transition page may appear). Not signed in: the administration login page opens, then you return to the application.
- **The account** as the application sees it: its identifier, its display name and a synthetic email address, `<identifier>@<configured domain>`, because accounts have none here. No mail arrives there.
- **Missing permission**: the application receives a refusal and shows it; no account is created there.
- **The audit log** notes each login granted or refused (`oidc.connexion`) and each exchange refused (`oidc.jeton`).

**Signing out of the administration, deactivating an account or changing its password does not immediately end a session already open in an application**: the server has no way to reach it. It only refuses any new login, and any check that the application asks of it. The real duration depends on each application: look at it when declaring it. To cut off access on the spot, also suspend the account in the application.

## What stays in the studio app or on the command line

- Listening to air-check recordings, cue editor, voice tracking, on-air playlist: the studio app. Scheduling (categories, clocks, weekly grid,
  events, campaigns, logs, scheduling fields of items) is done in the studio app.
- Interface port, delay and low latency of Stereo Tool, fillers and fallback, automatic generation, password of the `admin` account
  with no web access at all: the command line (`radio-server stereotool enable --port …`, `station set`, `user set admin --password …`, `user totp-reset admin` for the phone of the last super administrator).
- Scan roots outside the mounted library, or on a server without `RADIO_MEDIA_ROOT`: `radio-server root add`.

## Studio apps

`/admin/postes` (permission `serveur.postes`, ADR-0055) shows the studio app version that this server serves for each system and the link to its installer, for the first installation: afterwards, studio apps update themselves and apply the new version when they exit, never during the air.

With a version source (`RADIO_UPDATES_SOURCE`), the page also says what the source offers. "EN ATTENTE" (waiting): this version was built for a newer server, it will arrive once this server is deployed. "Vérifier maintenant" ("Check now") starts a background pick-up without waiting for the next pass.

## Download the studio app

`/admin/telecharger` is open to any signed-in account, even without any permission: you can sign in just to install your studio app. The page gives the installer for each system, the steps, what Windows or macOS will ask, and the server address to enter next. It shows nothing else and allows no action.
