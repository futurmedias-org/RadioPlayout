# ADR-0056 — Two-factor authentication: a phone code on password logins, never on an open session

**English** · [Français](0056-double-authentification.fr.md)

**Date**: 2026-11-06 · **Status**: Accepted · **Origin**: "Add TOTP at the first login with the instructions". **Contract**: 1.20 (minor). **Links**: ADR-0016 (accounts, tokens,
renewal), ADR-0044 (web administration, attempt limiting), ADR-0051 (read-only fallback), ADR-0055 (a studio app version waits for its server), ADR-0057 (`ServerSecretBox`).

## Context
- The studio app and the web administration share the same accounts, protected by a password alone (PBKDF2, shared limiting, ADR-0044). These accounts drive an air.
- **An on-air studio app must never be cut.** Its session token lives 12 h, renews itself (`/api/auth/refresh`) and is resumed at startup. None of this must depend on a
  phone, neither on an outage day, nor at 3 a.m.
- How the repository protects its secrets: the token secret, the data protection keys and the webhook addresses are in clear in the database ("the database is the vault", `DbXmlRepository`). ADR-0057, written
  at the same time, introduced `ServerSecretBox`, with a key outside the database: this is the model followed here.
- Product rented to several radios: nothing specific to a station or a deployment.

## Decisions

### Only password logins are concerned
A good password no longer gives a session: it gives the next step. Existing tokens, resumption, renewal, WebSocket, open web session: none of these routes looks at the second
factor. A reset cuts nothing either. A studio app whose session has expired reconnects through the password then the code; the studio app screen knows how to do this on the client of the open air
(`ConnectViewModel.ForReconnect`), the local studio then keeps playing. In the new studio app, a banner offers **Se reconnecter** ("Reconnect") as soon as the server refuses the token, and this screen opens beside the air,
without closing the session or cutting the audio.

### Two steps, with a short token that opens nothing
`POST /api/auth/login` answers **403** with `code` `totp_required` or `totp_enrollment_required` and a second-step token (`challenge`). The web administration puts the same token in a cookie
`radio_2fa` (HttpOnly, SameSite=Strict, path `/admin/login`) and redirects to `/admin/login/code` or `/admin/login/enrolement`. No `radio_admin` cookie, no bearer token before the code. The return path
(`rd`) goes through these pages: a declared application (ADR-0058, `/oidc/authorize`) gets nothing before the code, and its return then succeeds.

The token: two segments signed HMAC-SHA-256 with a separately derived key (HKDF). It therefore cannot pass for a bearer token (three segments, another key), nor the other way round. It carries the account,
the step, the fingerprint of the password (changing it makes it void), a nonce and its end: **5 min** to enter a code, **20 min** for an enrolment (installing an app takes time).

**No reset of failures at the right password.** The limiter (`LoginThrottle`) forgets the failures only once the code is accepted: otherwise, whoever knows the password would try codes without
limit by logging in again every four tries. `LastLoginUtc` and the `login` audit line also arrive only at the end.

### RFC 6238, with anti-replay in the database
SHA-1, 30 s step, 6 digits: this is what all apps understand (Google Authenticator ignores the rest), and HMAC-SHA-1 remains safe here. Tolerance of one step on each side. Constant-time
comparison, all steps compared. Last accepted step in the database (`UserTotp.LastStep`), updated by an `UPDATE … WHERE LastStep < step`: of two simultaneous requests, including on two processes, only
one goes through. The code that confirms the enrolment consumes its step. A replay counts as a failure in the limiter, but it is said on screen ("ce code vient déjà de servir", i.e. "this code has just been used"): two logins within
the same 30 s happen to honest people.

### Secret encrypted at rest: `ServerSecretBox`, key outside the database
`UserTotp.SecretProtected` goes through `ServerSecretBox` (ADR-0057): AES-256-GCM, format `v1.nonce.tag.cipher`, the account in the purpose of the encryption (a row copied to another account cannot be decrypted). The key is
`RADIO_SECRETS_KEY`, otherwise the file `secrets.key` drawn at random in `RADIO_TLS_DIR`. The secret is returned only during an unconfirmed enrolment, never afterwards.

**Ruled out: a key derived from `RADIO_API_SECRET`**, the first version of this ADR. This secret is kept in the database by default: a copy of the database would have given both the encrypted secret and the means to decrypt it.

What this encryption really protects: a copy of the database alone does not give the phone secrets. The database **and** the volume (or the variable) does: that is why the key is backed up separately. It does not close another
door, which existed before it: without `RADIO_API_SECRET`, whoever reads the database can forge a bearer token and an administration cookie for the running server, without going through the code. A deployment that wants to close
that one too sets `RADIO_API_SECRET` (chart: `api.secret.existingSecret`). The short second-step token stays signed with a key derived from this secret: it lives only a few minutes and is not kept.

**If the key is lost or changes** (volume lost, database restored elsewhere, `RADIO_SECRETS_KEY` replaced): the secrets can no longer be decrypted, no account can validate its code any more. The server **refuses** (409
`totp_unreadable`, audit line, warning in the log): never an entry without verification, never an automatic re-enrolment, which would hand control to whoever knows the password. The backup codes still work
(they do not depend on the key). To repair: `radio-server user totp-reset <account>`, which does not need the key, or the account page from an administrator who got in with a backup code; each account then links
its phone again, under the new key. During the operation, `RADIO_TOTP=off` lets people in with the password alone.

**With no usable key at all** (read-only folder, `RADIO_SECRETS_KEY` too short): `ServerSecretBox` refuses to write, nothing goes out in clear. Nobody can link a phone (503 `totp_key_unavailable`, message on
screen) nor validate a code, only the backup codes work; the log says so as an error from startup. Open sessions and the air do not suffer from it. Way out: fix the key, or `RADIO_TOTP=off`.

**Several `run` processes on the same database** (several chart releases): they must share the key (`RADIO_SECRETS_KEY`, chart: `secretsKey.existingSecret`, the same Secret everywhere). Each with its own `secrets.key`,
a phone linked by one would be refused by the other. Same on a non-persistent volume, where the file is lost at every restart: the chart notes say so. **The fallback stream does not need it**: it reads
neither these tables nor the key, and the chart does not give it to it.

### Enrolment is effective only at the first code, and the owner keeps control
A row without `ConfirmedAtUtc` has no effect: the account still does not get in. The same token returns the same secret (reloading the page keeps the QR code), a new password login draws
another one and makes the old token void (nonce `EnrollNonce`). Someone who knew the password and had started an enrolment before the owner therefore does not know the secret that the owner will
confirm. **Ruled out**: reusing the pending secret to avoid a duplicate line in the app; it is exactly this attack. The screen says to delete the old line.

**Still possible**: a password thief who enrols first takes over the account. This is inherent to an enrolment at first login. The audit shows it (`totp.enroll`, address), the
owner finds themselves locked out and reports it, the administrator resets.

### Backup codes
Ten codes of 16 characters (80 bits, Crockford base32, tolerant input: lower case, no dashes, O for 0, I or L for 1), shown only once, SHA-256 fingerprints tied to the account, single use
by an `UPDATE … WHERE UsedAtUtc IS NULL`. **Ruled out**: PBKDF2 as for passwords. At 80 bits, an exhaustive search is out of reach; ten PBKDF2 at each try would weigh on an on-air
server for nothing. **Mon compte** ("My account") shows what is left and generates new ones, on presentation of a fresh code. Replaying the page that displays them does not display them again: they are in no cookie.

### Loss of the phone
In order: a backup code; an administrator, **Comptes** ("Accounts") page (checkbox, audit `totp.reset`); `radio-server user totp-reset <account>` for the last administrator locked out (on the
server, audit `totp.reset`). The account re-enrols at its next login. **Ruled out**: an API entry point for the reset, nobody would use it today; the **Paramètres** › **Comptes** screen
of the studio app does not offer it, it is done in the web administration.

### Way out: `RADIO_TOTP=off`
The whole server goes back to the password alone, enrolments kept; `on` finds them as they were. The chart exposes it as `api.totp.enabled` (true by default). Unknown value: startup stops, a
typo must neither open nor close a server silently. On the `ApiOptions` object, the default is off, like TLS (tests, embedded hosts); `radio-server run` turns it on.

### Contract 1.20 and old studio apps
Additions: `ApiErrorDto.Challenge`, `LoginResponse.RecoveryCodesLeft`, `ApiErrorCodes` (`totp_required`, `totp_enrollment_required`, `totp_invalid`, `totp_replayed`, `totp_challenge_expired`,
`totp_unreadable`, `totp_key_unavailable`), `POST /api/auth/totp/verify`, `/enroll`, `/enroll/confirm`.

A studio app that announces less than 1.20, after the **right** password only, receives **426**: all studio apps already read this status as "update yourself" (login screen, reconnection), and an
installed studio app then downloads the version of its server (ADR-0037). **Ruled out**: a readable 403, which would have left the operator facing "login refused" without triggering anything. Token and
renewal of this studio app continue unchanged. Deployment order: the server first; the 1.20 studio app waits for it by itself (ADR-0055).

### Separate tables, simple migration
`UserTotp` and `UserRecoveryCodes`, deleted in cascade with the account. `UserRow` never carries the secret: it stays read everywhere (tokens, pages) without transporting it. The fallback (ADR-0051) reads neither these
tables nor `Users`; a process of an earlier version on the same database, during an update, ignores these tables. Migration `UserTotp` on MariaDB, `CREATE TABLE IF NOT EXISTS` on an existing SQLite
database.

### The same words everywhere
The texts are in `Radio.Contracts.TotpGuide`, shared by the studio app and the web administration: short sentences, the word "TOTP" does not appear on screen. QR code rendered on the server side (QRCoder, MIT): the
studio app receives the matrix and draws it (no extra dependency on a Native AOT studio app); the web puts it as SVG through attributes (CSP without inline style), black on white whatever the theme, with the
four modules of margin of the standard.

## Consequences
- **At the next password login**, each existing account links its phone. Open sessions see nothing of it.
- A script that logs in by password must get past the code, or keep a token and renew it. No exempted service account: `RADIO_TOTP` applies to the whole server.
- Limiting per address + account pair, like the password (no blocking of an account with all addresses combined, ADR-0044). A distributed attack, with the password, keeps 5 tries per address and
  per quarter hour, at three chances in a million per try.
- A very offset phone clock fails: the screen says to set the time to automatic. A very offset server clock would make everybody fail: `RADIO_TOTP=off`, and NTP.

## What was exercised
The algorithm against the vectors of RFC 6238, 4226 and 4648. Complete flows on a real Kestrel: API (`TotpApiTests`) and administration with cookies and anti-forgery tokens (`TotpAdminWebTests`), migration and
simultaneous requests on a real MariaDB (`TotpMariaDbTests`), encryption key lost, changed or absent, 1.19 studio app, existing sessions (real `ApiClient`: resumption, renewal), return of a declared application through
the two steps (`OidcTotpTests`). Studio app headless; the real login screen of the studio app against a real `radio-server` on SQLite (`LiveServerSecondFactorTests`, same repository).

**Not exercised**: a real phone scanning the QR code (matrix checked, not the scan), Kubernetes (`helm template` only), a real rolling update with an old studio app in production.

## Addendum of 2026-11-07 — "Rester connecté" ("Stay logged in"), "Se déconnecter" ("Log out"), code asked again every 2 hours (contract 1.23)

Operator's request: "A 'Rester connecté' option on the software, and therefore a button to log out. TOTP every 2 hours". On the studio app side: addendum of 2026-11-07 of ADR-0016.

### One session per login, named in the token
The bearer token stays stateless (HS256, 12 h, sliding renewal); it now carries `sid`, the identifier of an `ApiSessions` row opened at every successful login: last phone code accepted, fingerprint of the renewal token, fingerprint of the password at opening, end. The state of a session is re-read from the database at most once per 30 s and per session (like permissions, ADR-0059), immediately in this process after a code or a logout. Database unreachable: the last known state, otherwise the session lives; the air never depends on the database. An unknown `sid` (database restored, row cleaned) is worth a token without a session. Sessions that are ended, expired or abandoned leave the database after 14 days. The web administration keeps its cookie session, unchanged.

### "Rester connecté": a renewal token, never the password
`remember: true` at login returns `renewalToken` (`rs1.<session>.<secret>`, 256 bits), this one time only; the server keeps only its SHA-256 fingerprint. At the next startup, `POST /api/auth/resume` reopens the **same** session, without a password, and pushes its deadline back by a full duration (`RADIO_SESSION_REMEMBER`, 30 days without resumption by default). Refusal (`401 session_ended`, audited with the reason): token unknown or expired, session ended, account deleted or disabled, **password changed** since opening, no more phone linked, "Rester connecté" turned off (`RADIO_SESSION_REMEMBER=off`: no token is drawn, existing ones are no longer valid).
- **The code is not bypassed**: a resumption whose code is due answers `403 totp_session_required` and reopens only with it. A stolen renewal token therefore gives nothing beyond the session's deadline.
- **Ruled out**: rotating the token at every resumption. A studio app that stops between the response and the writing of its file would lose its session; reuse detection does not stop a thief who acts while the studio app is off. The token ends with "Se déconnecter", a changed password, a disabled account.
- **Ruled out**: limiting tries of unknown tokens. 256 bits cannot be guessed, and a studio app presenting an expired token is not an attack: it must not block the other studio apps of its address.

### "Se déconnecter" ends the session on the server
`POST /api/auth/logout` (public: the bearer token, or the renewal token when the bearer has expired) ends the session: no more permissions for its tokens (the WebSocket is closed at its next review), no more renewal (`401 session_ended`), no more resumption. Always `204`. **The server continues the air**: the studio app that holds it in local studio mode hands it back first (`control/release`, after confirmation on the studio app). A false renewal token ends nothing.

### The code every 2 hours, never cutting the air
`RADIO_TOTP_REVERIFY` (`2h` for `radio-server run`, from 5 min to 7 days, `off`; off by default on `ApiOptions`, like `Totp`): the code is counted from the last code accepted for the session, never the password. Every login response states the deadline (`secondFactorDueUtc`) and the interval (`secondFactorMinutes`), so that the studio app asks for it at the due time. Past the deadline, the session is **to be confirmed**:
- **neither cut nor expired**: `/api/auth/refresh` still answers 200, the WebSocket stays open;
- it **looks**: its permissions are reduced to the reads of the former observer (`Perm.KeptWhileCodeDue`: air, library and listening, scheduling, voices, cart wall, broadcast, processing), station by station, refusals included, never more than the account (`AccountAccess.Within`); the WebSocket tells the studio app through its "access" message, its buttons follow;
- it **keeps the air it holds**: the lease is renewed, the next title is downloaded, what was played is noted, through the mechanism of ADR-0059 (`Perm.KeptWhileOnAir`, lease holder); taking the air waits for the code;
- every other gesture answers `403 totp_session_required`, with the permission at stake: the permission is not removed, it comes back with the code (`POST /api/auth/totp/session`, 6 digits or backup code, same limiting and same anti-replay as at login). A really missing permission stays `permission_denied`.

**Ruled out: refusing `/api/auth/refresh` with the short second-step token** (first idea). The bearer token would have lived up to 12 h after the deadline with all its permissions, then been dead: a studio app in local studio mode with nobody in front at 3 a.m. would have lost its heartbeat, and the server would have taken the air back. Reducing permissions closes the gestures as of the deadline and leaves the air out of it. **Also ruled out**: cutting the bearer token at the deadline (same effect on the heartbeat); a screen lock of the studio app alone (nothing would prevent another client from playing the gestures); asking for the password again.
- **Token from a previous server** (without `sid`, studio app open during the update): its deadline starts from its issue; at renewal, it receives a session with the same deadline. An open studio app does not gain 2 new hours by crossing the update.
- **Session opened without a code** (`RADIO_TOTP=off` at that time), then the requirement turned back on: the deadline starts from the opening of the session.
- **No more phone linked** (reset by an administrator): the code cannot come; `409 totp_enrollment_required`, the studio app goes back through the password, which leads to linking the new phone.
- **Studio app below 1.23**: nothing changes at login; past the deadline, it reads `403` and the plain text ("Le serveur attend le code de votre téléphone…", i.e. "The server is waiting for the code from your phone…"), keeps its air and its display, and gets its gestures back by reconnecting (password and code). Hence the deployment order: the server and the 1.23 studio app together, or `RADIO_TOTP_REVERIFY=off` while the studio apps update (ADR-0055).

### Addendum of 2026-11-08: return of the permissions and trace of the refusals

A studio app that did not ask for the code again after an air change stayed "without any action" (fixed on the studio app side), and the server kept no trace of it. Two additions:
- **The WebSocket restates the permissions at opening**: the `access` message goes out at the first pass of the permission review (ADR-0059), then at each change. A socket reopened between the deadline of the code and its entry (sleep, cut) never said again that the permissions were back: the buttons stayed grey after the code. A studio app that receives it without a change only re-reads its buttons.
- **"Code required" refusals go to the log**: when the barrier refuses a gesture because the session is waiting for the code (`403 totp_session_required`), a `session.code_due` line (failure, account, permission at stake, station, method and path) is written, **at most one per session every 5 minutes**: a blocked studio app that insists does not fill the log. The resumption at startup that asks for the code (`POST /api/auth/resume`) does not go there: it is the normal path. The log never makes the refusal fail.
- **Ruled out**: logging every refusal (a studio app that retries in a loop would fill the table), or only counting the refusals in a metric (we want to know who, when and on which gesture).

### What was exercised
Real API on Kestrel and SQLite (`SessionApiTests`): stay logged in and resumption without a password (fingerprint alone in the database, forged tokens refused), code due at resumption (refusal, wrong code, anti-replay), session to be confirmed that reads, renews and changes nothing until the code (refusal readable by a 1.22 studio app), no more phone linked, requirement turned off, token from a previous server, logout by the bearer token and by the renewal token, password changed, account disabled, "Rester connecté" turned off, expiry of the renewal token; **a studio app in local studio mode whose code is due** (real FFmpeg): lease renewed, file, state, as-run, commands and taking the air refused, code returned without a password. Rules outside the server (`SessionRulesTests`): reading of durations, permissions kept station by station. Chart rendered by `helm template` (values and schema). **Not exercised**: a real phone, several real processes on MariaDB, a real update with 1.22 studio apps open.
