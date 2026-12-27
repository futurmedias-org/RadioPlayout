# ADR-0016 — REST + WebSocket API, accounts, version contract, GPIO

**English** · [Français](0016-api-rest-websocket-securite.fr.md)

**Status**: accepted (2026-09-21)

**Decisions**:
- **Minimal ASP.NET Core (Kestrel) in `Radio.Server.Api`**, framework reference only (no extra NuGet package), hosted in the on-air server's process
  (`run --api-port 8080 --api-bind 0.0.0.0`, `--no-api` to turn it off). The API reads the in-memory state of `StationPlayoutService` and writes to the
  database through the existing services: a single truth, no second process.
- **In-house signed HS256 tokens** (`TokenService`, 12 h) rather than an identity provider: a 256-bit secret generated at first start and kept in
  `ServerSettings` (`api.jwt.secret`, overridden by `RADIO_API_SECRET`), passwords in PBKDF2-SHA256 with 210,000 iterations. Four ordered roles
  **Observer < Host < Programmer < Admin**, scope per station (`AllowedStations`, empty = all). The first start with no user creates `admin` with a
  generated password, displayed only once in the log.
- **Mandatory version contract**: header `X-Radio-Contract: <major>.<minor>` on every call (`contract` parameter for the WebSocket). Absent → 400;
  different major → **426 Upgrade Required** with the server contract in the body, and the client displays "Mettez à jour le client" ("Update the
  client") rather than a degraded behaviour. The minor is only informative (compatible additions).
- **WebSocket per station** (`/ws/stations/{code}`): full state pushed at every change of signature (playlist, current item, remaining time at the
  quarter second, mode, lock, offset) and at least every 10 s, plus the `incident`, `encoder`, `silence` and `health` events. No diff: a full state of a
  few dozen KB is simple to reconcile and impossible to desynchronise.
- **Remote control with no lock**: the on-air commands (`/air/commands`: PlayNext, Fade, Stop, SetMode, MakeNext, Remove, Move, Insert) run on the
  server engine for a role ≥ Host, unless a studio holds the lock (lock re-read from the database at each command): the local studio always keeps
  control. Every command, air takeover or handover, login, change of cue, user or configuration is **audited** (`Audit`: who, when, from where, what,
  success).
- **Client**: `ConnectWindow` (server, account, password never kept, session token remembered, choice of **one** station), `LiveStationBinder`
  projects the server state onto the air window (lines reconciled by identifier, decks = current and next, counters smoothed between two states) and
  `IAirController` sends the commands (`RemoteAirController` through the API, `LocalAirController` to the local engine in local studio mode). In
  connected mode, the window no longer simulates any segue. Files: network drive letter if path mapping is configured, otherwise HTTP download
  (`/api/media/{id}/file`, ranges) into the local cache.
- **GPIO**: `IRemoteControlDevice` and `SerialGpioDevice` (USB serial boxes, tolerant text lines `GPI 3 ON`, `3:1`, `I3+`…), each edge becomes a
  `Gpio` trigger of the actions engine (key `name:pin:up|down`); reconnection if the port disappears. The REST triggers (`/triggers/{kind}/{key}`)
  cover IP consoles.

**Alternatives rejected**: gRPC or SignalR (dependencies and tooling on the client side for a need covered by REST + WS); OAuth / OpenID (a local
radio with no directory; the door stays open through `TokenAuthenticationHandler`); playlist diffs on the WebSocket (complexity and risk of
desynchronisation); API in a separate process (double state, double deployment).

**Addendum of 2026-09-24 — account management from the client**: management request ("on the client side, if admin, be able to add / delete users").
The administration entry points existed (milestone 11, command line `radio-server user …`); what was missing was the screen and two rules.
- **COMPTES ("Accounts") section of the Settings window** rather than a dedicated window: the window is already split into sections (navigation on the
  left) and accounts are an administration setting, not an on-air tool; the section is **listed only for a logged-in administrator** (other roles read
  a sentence in SERVEUR). Unlike the other sections, each action goes to the server at once and the list is re-read afterwards: the section's help
  says so, the ENREGISTRER / ANNULER buttons at the bottom remain those of the studio app. The list takes the whole height (outside the scrolling of
  the sections with fields), the form opens **inline under the list** (creation, modification, new password), the Ins / Del / F5 / Enter / Esc
  shortcuts only apply when the section is displayed (`IsActive`) and a text field that handles the key itself keeps control.
- **`IUserAdminStore` store** in `Radio.Client.Core` (`ApiUserAdminStore`: 403 → "rôle administrateur requis", 409 → "Opération refusée : …" with the
  server's sentence, 400 → "Requête refusée par le serveur : …"; `DemoUserAdminStore`: four in-memory accounts with the same rules), shared rules
  `UserAdminRules` (identifier 3–32 characters `[A-Za-z0-9._-]`, password ≥ 8, last active administrator, readable 12-character password with no
  ambiguous characters), `UserRoles` labels.
- **Server rules added** (`UserService`, 409 through `InvalidOperationException`, audited as refusals): the caller can neither **delete**, nor
  **demote**, nor **disable their own account**; the **last active administrator** can be neither demoted, nor disabled, nor deleted — the deletion
  rule existed but counted a disabled administrator as protected, fixed. The actor is passed by the entry points; the command line (with no actor)
  only keeps the last-administrator rule. The client repeats these guards before the call (immediate message, no round trip) and re-checks the
  uniqueness of the identifier against the server's list just before a creation, because the `PUT` is an upsert that would overwrite a namesake
  account.
- **Password**: never logged (the audit only notes "mot de passe modifié"), never kept by the studio app; shown **only once** after creation or reset
  (Copier / Masquer banner, i.e. "Copy / Hide", cleared at the next action or on leaving the section).
- **Rejected**: a "creation only" flag in `UserUpsertRequest` (a contract change for a case covered by the client-side check); immediate revocation of
  the tokens of a disabled account (tokens stay valid for up to 12 h: known limit, to be handled with a revocation list if the need appears); a modal
  for the form (the inline form keeps the list in view).

**Addendum of 2026-09-26 — token renewal and expired session**: observed on the test server, the 12 h token expired while the studio app was running;
the studio app never renewed it and kept sending one heartbeat per second and `GET /encoders/status`, all refused with 401 (714 refused requests in 10
minutes, server log flooded) while believing itself connected. "Session reprise" ("Resume session") also resumed a token that sometimes had only a
few minutes left to live.
- **`POST /api/auth/refresh`** (observer policy, contract **1.3**, compatible addition): a token that is still valid for a new token of full
  duration, same response as login; the account is **re-read from the database** (role and stations up to date: a promotion or a removal of a station
  applies at the next renewal, with no reconnection); account deleted or disabled → 401 "compte désactivé" (renewal therefore bounds the known limit
  "a disabled account keeps its tokens" to the lifetime of a token); an expired token does not reach the entry point (401 from the Bearer scheme). One
  `refresh` audit line per renewal: a few per day and per studio app.
- **Sliding renewal on the studio app side** (`TokenRenewer`, `Radio.Client.Core`, injectable clock): when less than a third of the lifetime or less
  than 30 min remains, whichever comes first (4 h before the end of a 12 h token), never before half of the life (short tokens: no loop); network
  failure → new attempt after 30 s, 1, 2, 4 then 5 min as long as the token is valid; 401 → expired session; 404 / 405 (server 1.2) → stop, the token
  runs to its end. Expiry comes from the server's response, or from the `exp` field of a resumed token (payload read without verifying the signature:
  it is used to plan, never to trust). A session resumed under the threshold is renewed before opening the air. Each new token is rewritten to
  `client.json`.
- **401 on a call** (`ApiClient`): a single renewal attempt (serialised between concurrent calls; a token already replaced by another call is enough),
  then a single replay; never for `/api/auth/*`, never a loop. If the renewal is refused (4xx), the **session is expired**: `SessionExpired` is raised
  only once and no authenticated call goes out any more until the next login (failure on the spot). A network failure of the renewal does not conclude
  (30 s with no new attempt).
- **Expired session on screen**: heartbeat (`ClientSession`), encoder / health polling (`LiveStationBinder`) and WebSocket reconnections
  (`HttpStationLink`, closed socket) stop; the status band writes **SESSION EXPIRÉE** in the server chip (amber, text and colour) and an amber banner
  says "Session expirée : reconnectez-vous pour reprendre la télécommande." with **"Se reconnecter"**: the login screen in reconnection mode (air
  server not editable, identifier prefilled, same account required, password only) reopens the session on the same client, and everything restarts
  (`SessionRestored`) without closing the air window. In local studio mode, the studio app keeps playing (the server will take over at the end of the
  lease, the existing behaviour on link loss) and the banner says so. General rule: a loop that receives 401 stops (expired session) or backs off (2 s
  → 60 s), never one refused request per second.
- **No separate refresh token** (pair of short access + long refresh, rotation, revocation): the token lasts 12 h and renews itself as long as the
  studio app is running, which covers a 24/7 air without ever asking for the password again; a second long-lived token kept on the studio app would be
  one more secret, more powerful, for the same result. The password is never kept: a studio app stopped for more than 12 h, or whose account has been
  disabled, asks for the password again, which is intended.
- **Rejected**: a grace period to renew a token that has just expired (proactive renewal has four hours of margin); closing the air at expiry (the
  window stays open, nothing is cut); a reconnection modal (it would hide the air).

## Addendum of 2026-11-06: no more roles

The four roles and the `AllowedStations` described here are replaced by per-account permissions ([ADR-0059](0059-droits-par-compte.md), contract
1.21). The token keeps its format and duration, but no permission is read from it any more: each request is judged on the account's permissions,
re-read at most every 30 s. `role` and `stations` are still written in it so that an older image recognises it after a rollback.

## Addenda: the session kept on the studio app

**Addendum of 2026-11-07 — "Rester connecté", "Se déconnecter", phone code asked again (contract 1.23)**: operator request ("A "Rester connecté" ("Stay
signed in") option in the software, and therefore a button to sign out. TOTP every 2 hours"). Server side: addendum of the same day of ADR-0056
(sessions, renewal token, reduction of permissions when the code is due). Here, the studio app.
- **This addendum goes back on "no separate refresh token"** (addendum of 2026-09-26): it is now requested that the studio app reopens without a
  password after a stop. The second long-lived secret therefore exists, but it is not enough alone: once the code is due, it reopens nothing without
  the phone code, and the server can end it ("Se déconnecter", password changed, account disabled, `RADIO_SESSION_REMEMBER=off`).
- **"Rester connecté" checkbox** on the login screen, unticked the first time, then reusing the last choice (`ClientConfig.StaySignedIn`, a
  preference). Ticked, the studio app keeps the renewal token (`SessionKeeper`, `SessionVault`); unticked, nothing: the next start asks for the
  password again. **The bearer token is never written in clear in `client.json` any more**: it lives in memory (`ClientConfig.SessionToken`, from
  which a change of air re-reads it). A token left in clear by an earlier studio app is read once, goes into the vault (box ticked: that studio app
  was already keeping it), and the file is rewritten without it.
- **The vault: `session.dat`, next to `client.json`** (hence redirected with it: `--settings-dir`, `RADIO_SETTINGS_DIR`, tests). Windows: **DPAPI for
  the current user** (`CryptProtectData`, direct call to crypt32, no package: the studio app is published as Native AOT), with an entropy specific to
  the studio app; a copy of the file on another studio app or for another Windows account cannot be decrypted. macOS (and Linux): **a file created
  with 0600** in the studio app's folder, like an SSH key. **Rejected: the macOS Keychain**: the studio app is ad-hoc signed (ADR-0037), every update
  changes its signature, and the Keychain would ask again each time for authorisation to read it, session password included; a protection that
  bothers at every update gets disabled. What the file protects against: another account on the workstation, a copy of the disk without the Windows
  session (DPAPI). What it does not protect against: a program already running under the operator's account, as with any browser; this is why the
  code is still asked again, and on a shared workstation the box stays unticked (the sentence under the box says so). Unreadable, corrupt file, or
  one from another server: forgotten, the password is asked, never an error.
- **At startup**: renewal token (server 1.23) → `POST /api/auth/resume`, with no password; code due → the screen shows only the code field ("Code de
  votre téléphone", "Changer de compte" to go back to the password); session ended → the vault is forgotten, the account stays prefilled. **Facing a
  server older than 1.23**: only the bearer token is kept, protected the same way, and followed at each renewal; it is resumed as before (`GET
  /api/auth/me`) as long as it lives, and the screen says that a stop of more than 12 hours will ask for the password again. A 1.23 server that
  refuses "Rester connecté": nothing is kept, the screen says so.
- **Code asked again, air open**: the due time comes from each login response (`SecondFactorDueUtc`); a gesture refused with `403
  totp_session_required` also triggers it (`ApiClient.CodeDue`). The shell re-reads it every second (`ShellViewModel.CheckCode`): when due, **the
  reconnection panel opens by itself on the code field only** (`ConnectViewModel.ForSessionCode`), with no veil, with what the studio app does in
  the meantime; an amber banner stays until the code ("Saisir le code"), "Plus tard" closes the panel; five minutes before, a banner warns. **Nothing
  stops**: neither the session (it renews), nor the heartbeat, nor the sound; the server only leaves reads and the held air, and the WebSocket
  `access` message greys out the buttons. The code (`POST /api/auth/totp/session`, never the password) restores everything. Account with no phone
  linked (reset): the panel switches to the password, which will lead to linking the new one.
- **"Se déconnecter"** in the title bar (text and icon; icon only at 1280 px) and in the palette, only when connected to a server. Same guards as
  changing air (open microphone refused, modification in progress kept or abandoned, reconnection in progress ended first; the code panel prevents
  nothing). **In remote control**: "Se déconnecter ? Le serveur continue l'antenne." **In local studio mode**: "Rendre l'antenne de RADIO et se
  déconnecter ?", a destructive gesture, safe choice "Rester à l'antenne"; once confirmed, the air is handed back to the server (`ReleaseAirAsync`,
  the server resumes at the current time without waiting for the end of the lease) **before** the session ends, like a change of air (ADR-0008):
  never an air lost without a confirmed gesture, never a lease expiring silently. Then `POST /api/auth/logout` with the bearer token and the renewal
  token, on a best-effort basis (an unreachable server does not prevent the studio app from forgetting), the vault is erased and the login screen
  returns, account prefilled, empty password. "Changer de compte" on the login screen also ends the session on the server.
- **Rejected**: a studio-app-only screen lock while waiting for the code (nothing is safer than what the server refuses, and a lock would hide the
  air); a modal for the code (same reason as the reconnection); asking for the password every 2 hours; keeping the bearer token in clear "as before"
  facing an old server.
- **Verified**: `SessionStayTests` (real studio app in headless mode against a simulated server, temporary folder; encrypted vault re-read by DPAPI,
  `client.json` with no token, resumption, code due, ended session, server 1.22, clear token from an old studio app, panel at the due time and after a
  refusal, sign-out in remote control and in local studio mode with the order handed back then session end); server side, `SessionApiTests`. **Not
  played**: a real server and a real phone together, a real macOS, several studio apps on the same account.

**Fix of 2026-11-08 — resumption at startup was never launched**: with the box ticked, the restarted studio app asked again for the password and the
code, on Windows as on macOS. The renewal token was properly kept in `session.dat`, but nothing called `ConnectViewModel.TryResumeAsync` in the
Avalonia studio app: `App.axaml.cs` only opened the demo (`--demo`), and the screen waited for the password. Only the first studio app called it. The
tests did not see it because the test bench called `TryResumeAsync` by hand.
- **Who launches the resumption**: the login screen, at its first display (`ConnectView.OnLoaded` → `ConnectViewModel.StartAsync`). The logic stays in
  the ViewModel; `StartAsync` launches it **only once per screen**: the screen that comes back after "Se déconnecter" or an air that could not open
  resumes nothing, and the reconnection as well as the code asked again from the open air are ignored by `TryResumeAsync`. With `--demo`, the demo
  opens before any display of the screen: nothing is resumed. **Rejected**: the call in `App.axaml.cs`, the only path the headless tests do not go
  through (no desktop lifetime); an omission there would become invisible again.
- **During the resumption**: the kept account is prefilled and the screen says "Reprise de la session gardée sur ce poste…" ("Resuming the session
  kept on this workstation…") (the action is greyed out while it lasts); a password typed in the meantime is erased when the session opens. Code due:
  only the code field is displayed, the cursor in it.
- **Server unreachable at startup** (studio app launched before the network or the VPN): the error is written under the server address, **the kept
  session is not forgotten** (only a refusal by the server, `401`, erases it), the password stays possible, and the next startup resumes it. No
  automatic retry.
- **Verified**: `SessionStayTests` now goes through the real launch (window opened on a folder that keeps a session, no test-bench call): resumption
  with no password then air opened (`Issue_2_…`), code due, ended session (vault erased, password), older server, token of an old studio app, server
  unreachable then back, "Se déconnecter" after a resumption (session end on the server with the renewal token, vault erased, nothing resumed at the
  next startup). Before the fix, 9 of these 16 tests fail.

**Addendum of 2026-11-08 — the code asked again survives a change of air**: observed in operation, "if you stay too long on the software, after a
while you can't do anything any more". Cause: changing air (title bar, palette, switching remote control ↔ local studio) opens the new air on a new
API client, resumed on the session's token (`ConnectViewModel.PrepareSwitchAsync`, `ApiClient.ResumeAsync`, `GET /api/auth/me`). This route only
tells the account: the new client ignored the server's contract and the code's due time. The new air therefore believed it faced a server with no
sessions: no banner five minutes before, no panel at the due time, no "Saisir le code" entry in the palette, and a `403 totp_session_required`
refusal did raise `ApiClient.CodeDue` but found no panel to open. Once past the due time (2 hours after the last code), the server only left reads,
the `access` message greyed out the buttons, and only a restart of the studio app (password and code) gave control back. The production logs (since a
redeployment of 2026-11-07 at 22:22; the server does not write refused gestures) are consistent with this, without proving it: code asked every 2
hours, never a code given again on an open session (no `session.totp` line), reconnections by password in bursts, and the faulty path indeed taken: a
change of air (WebSocket closed then reopened with no `login` or `resume`), after which all the night's gestures went through a client that ignored
the due time.
- **The new client takes up what the server said about the session** (`ApiClient.ContinueSessionOf`): same token, hence same session; contract, due
  time and code interval, code already expected all come from the client of the air being left, with no extra call to the server. The next renewal
  or the accepted code replaces them with the server's response. Another account: nothing is taken up. **Rejected**: a `POST /api/auth/refresh` at
  each change of air (one more token and one more audit line per gesture, for information the studio app already has).
- **The accepted code restores permissions at once** (`LiveStationBinder.ApplyAccess` on `ApiClient.CodeAccepted`): the response carries all the
  account's permissions. The WebSocket `access` message is only sent on a change seen by the open connection: a socket reopened between the due time
  and the code (PC sleep, network cut) never said it again, and the buttons stayed grey after the code.
- **Not fixed here, server side**: a WebSocket that reopens does not receive the permissions of the moment (the first pass of the review sets the
  fingerprint without sending anything); a permission removed or restored by the administration during an outage only reaches the studio app at the
  next change. Lead: send `access` on the first pass when the session does not have its full permissions (code due), or always, the studio app
  ignoring an unchanged fingerprint.
- **Verified**: `SessionStayTests` (real studio app in headless mode against the simulated server): after a change of air, the panel opens at the due
  time and the code restores the gestures; a gesture refused for the code opens the panel instead of leaving the studio app blocked, and the gesture
  is redone after the code; an accepted code restores permissions without the WebSocket. **Not played**: a real studio app left open for more than 2
  hours against the production server, a real sleep.
