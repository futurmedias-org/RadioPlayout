# ADR-0044 — Web administration served by the server under /admin

**English** · [Français](0044-administration-web.fr.md)

**Status**: Accepted (2026-10-31). **Complements** ADR-0016 (accounts, roles, audit, contract), ADR-0041 (built-in Stereo Tool, broadcast
outputs) and ADR-0043 (Helm chart: `adminIngress` and `stereoToolIngress`, prepared as "upcoming", now work).

**Context**: Radio Playout is a generic product, rented to several radios and operated by the publisher as a managed service. The new studio app
(Avalonia) no longer has Stereo Tool or Diffusion windows, and the server settings (accounts, stations, outputs, Stereo Tool) leave it:
its "Administration du serveur…" menu opens `{API}/admin/` in the browser, which answered 404. Everything configured on the server side
therefore had to be doable from a browser, without a command line, with the same accounts as the studio app. Constraints: no
separate service (the chart deploys one pod per station), no Node or npm (the CI runner has none), little or no JavaScript, no
CDN, no secret returned to the browser, and the business logic must not be duplicated between the command line, the studio apps' API and
the web.

## Decision

### Served by radio-server, on the API listeners

The administration is a part of `Radio.Server.Api` (SDK `Microsoft.NET.Sdk.Razor`), mounted by `ApiServer` on the same `WebApplication`
as the API: same ports (plain HTTP and HTTPS of ADR-0039), same studio apps' ingress (`https://<host>/admin`), same trusted
proxies. Nothing more to deploy, and the studio app's link (`{API}/admin/`) works wherever the API answers.

### Server-rendered Razor Pages, rather than Blazor

- **Razor Pages**: one HTML form, one `OnPost…` handler per action, redirect after each submission (a refresh never replays
  an action), flash message in `TempData` (cookie). **Antiforgery applied by default** to every POST of the pages, token inserted by the
  `<form>` tag: no form can forget it.
- **Blazor in static rendering** was rejected: its SSR forms require `FormName` / `[SupplyParameterFromForm]` on each component, and
  everything it brings beyond that (enhanced navigation, interactivity, circuits) goes through `blazor.web.js` and a WebSocket that an
  administration does not need. Razor Pages does the same thing with fewer parts, and without any JavaScript.
- **Pages compiled into the assembly** (no run-time compilation), **style sheet and fonts embedded** as resources and
  served under `/admin/assets/` (no `wwwroot` or static files to copy next to the binary, nothing to change in the Docker image).
  The `ApplicationPartManager` only knows this assembly: default discovery would look for the assembly named `radio-server`.
- **No JavaScript**: refresh of the dashboard and scan tracking through `<meta http-equiv="refresh">`, confirmations through a
  checkbox, opening of the Stereo Tool interface through a `target="_blank"` form. Inter and JetBrains Mono fonts (SIL OFL 1.1, taken from the
  studio app) served by the server with their licences; Lucide icons (ISC) as inline SVG. Studio app style "Studio sombre pro": near-black
  layers, one-pixel rules, state colours always accompanied by text, 4 px grid (taken up later: see
  [Addendum: presentation](#addendum-of-2026-11-05-presentation)).

### Same accounts, cookie session

- **Accounts**: `UserService` (users table, PBKDF2). Login on `/admin/login`, `login` audit with the detail
  "administration web", audited `logout`.
- **Cookie** `radio_admin` (ASP.NET Core cookie authentication, scheme `RadioAdmin`): encrypted, `HttpOnly`, `SameSite=Strict`,
  `Secure` as soon as the request is encrypted, path `/` (the Stereo Tool ingress's external authentication must receive it), **sliding
  expiry of 2 h**, **12 h at most** even if active. On each request the account is reread: disabled, deleted or password changed
  (fingerprint of the hash in the cookie) → session closed; role or stations changed → taken into account immediately.
- **Data protection keys** (cookie, antiforgery, flash messages) **in the database**, `ServerSettings` table (`dataprotection.key:…`),
  like the secret of the studio apps' tokens: they survive restart and pod replacement (read-only root) and apply to
  any instance on the same database. Not encrypted at rest, like this secret: the database is already the server's vault.
- **Strict separation**: the default scheme stays `Bearer`. The cookie never authenticates `/api` (the pages explicitly require
  the `RadioAdmin` scheme), except `/api/admin/auth-check`, which reads it itself; a bearer token does not open the pages.
- **Transport**: all of `/admin` requires an encrypted request (direct HTTPS, or ingress declared in `RADIO_TRUSTED_PROXIES`) or one coming from
  loopback; otherwise an "Connexion chiffrée requise" page (403) with the https link when the server listens on TLS. A password never
  crosses the network in clear.
- **Headers** on all of `/admin`: CSP `default-src 'none'; style-src 'self'; font-src 'self'; img-src 'self' data:; form-action 'self';
  frame-ancestors 'none'; base-uri 'none'` (no script, no inline style, no frame), `X-Content-Type-Options: nosniff`,
  `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, `Cross-Origin-Opener-Policy`, `Cache-Control: no-store` on the pages.
  Stereo Tool's interface, which needs its scripts, is not under `/admin`: it keeps its proxy (ADR-0041).

### Login attempt limiting, for both logins

`/api/auth/login` only had a 400 ms delay per failure. `LoginThrottle`, shared by the API and the login page: beyond
**5 failures for the same address + account pair**, or **20 from the same address**, in 15 minutes, the following attempts are refused
for 15 minutes **without checking the password** (429 `trop de tentatives` + `Retry-After` for the API, message for the web, audited
refusal). No locking of an account for all addresses: a third party could otherwise shut the door on the administrator. In memory (a
restart resets it; the PBKDF2 cost and the delay remain). Behind an ingress, the address is the client's thanks to
`RADIO_TRUSTED_PROXIES`.

### Roles and station scope

Most screens set the server: they are **reserved to the administrator**, like their API equivalents (`/api/users`,
`S/outputs`, `S/stereotool/*`). Two screens follow the role the studio app already requires for the same action:

| Screen | Minimum role | Stations |
|---|---|---|
| Dashboard, My account (change one's password) | any active account | authorised stations only |
| Library (categories, roots, scan), Air-check recordings (logger settings) | music scheduler (`PUT S/airchecks/settings` already is) | authorised |
| Stations, Accounts, Audit log | administrator | station creation: administrator without station restriction |
| Diffusion, Stereo Tool | administrator | authorised |

An unauthorised station gives 403 ("Accès refusé" page), even through a forged form. As with the API, an administrator limited to
certain stations manages all the accounts and reads the whole log.

### Screens

- **Dashboard**: version, contract, station held; for the station held by this process, air state (server ON AIR, studio,
  stopped, mode, title, remaining), health (audio clock, database, outputs, logger, Stereo Tool, silence), outputs, logger, Stereo Tool; for
  all visible stations, alerts of the last 48 hours (incidents in the database).
- **Stations**: create (fixed code, name, IANA time zone), rename, change time zone (reread at restart of the server holding it),
  enable / disable (a disabled station is no longer offered to the studio apps).
- **Accounts**: list, creation (initial password typed in, never generated then displayed), role, authorised stations, activation,
  password reset (closes the account's web sessions), deletion with confirmation. `UserService` rules: never one's
  own account demoted, disabled or deleted, never the last active administrator.
- **Diffusion**: Icecast / SHOUTcast outputs per station (host, port, mount point, user, password, codec, bitrate,
  sample rate, channels, processed or raw signal, titles and delay, titles mount, directory), activation, **connection test** (8 s,
  without saving), deletion.
- **Stereo Tool**: state, activation (unless `RADIO_STEREOTOOL_CMD` imposes it), bypass, licence, upload of an `.sts` that becomes active,
  history and reactivation, download of the active preset, **opening of the relayed web interface with the same session** (the form
  asks the ADR-0041 proxy for a single-use ticket, which exchanges it for its cookie); link to the interface published by
  `stereoToolIngress` (`RADIO_STEREOTOOL_UI_URL`).
- **Library**: categories (code, name, kind, colour), scan roots **under the mounted library** (`RADIO_MEDIA_ROOT`; a
  relative path attaches to it, a `..` leaving it is refused, the folder must exist), activation, removal; **scan** of the active roots as a
  background task (one at a time per station, same `MediaScanner` as `radio-server scan`), live state and history of the runs.
- **Air-check recordings**: format (MP3, one file per hour), quality, retention, disk usage, recording state.
- **Audit log**: reading, filters by period / account / action (prefix) / station / outcome.

### A single logic

- `StationAdminService` and `MediaAdminService` (`Radio.Server.Core.Administration`): stations, categories, roots; `radio-server station
  add`, `category add`, `root add` and `scan` call them too.
- `StereoToolSettings`: keys and bounds of `stereotool enable / disable / bypass`, taken up by `StereoToolService.SetEnabledAsync`.
- `AdminOperations` (`Radio.Server.Api`): air-check recording settings, output connection test, audit texts (output, account, licence,
  preset, bypass), extracted from the API entry points that now call them.
- The rest was already shared: `UserService`, `EncoderProfileService` (outputs, `null` password = unchanged), `StereoToolService`,
  `AuditService`, `StereoToolUiProxy`.

### Write-only secrets

Output password, Stereo Tool licence, account passwords: `password` fields never prefilled ("inchangé" / "inchangée"
when a secret exists, empty field = unchanged), never redisplayed even after an input error or a test, never in the audit (the
licence leaves only its last four characters there, a password only the fact that it changes).

### External authentication of an ingress

`GET /api/admin/auth-check` (contract 1.9): 200 for a valid administrator session that has access to the held station, 401 otherwise; without a
contract header, without a body, `no-store`. The chart uses it for `stereoToolIngress` (ingress-nginx `auth-url`), with `auth-signin`
to `/admin/login?rd=…` on the same host; `rd` is accepted only towards a local path (or an address of the same host, reduced to its path).

## Consequences

- `https://<host>/admin` works from this version, through the studio apps' ingress, Docker Compose (`https://<machine>:8443/admin`) or a
  bare server. `adminIngress` (second host, with the Stereo Tool proxy routed) and `stereoToolIngress` remain optional; the chart
  refuses a `stereoToolIngress` on a host where `/admin` is not routed (the session does not pass from one host to another).
- **Contract 1.9**: addition of `/api/admin/auth-check` and the 429 of `/api/auth/login`. No studio app entry point changes; an old
  studio app shows the 429 like any login refusal.
- New variables: `RADIO_MEDIA_ROOT` (chart: `media.mountPath`; Compose: `/srv/audio`) and `RADIO_STEREOTOOL_UI_URL` (set by the
  chart with `stereoToolIngress`). Without `RADIO_MEDIA_ROOT`, roots can only be added on the command line.
- `radio-server station add` now validates the code (letters, digits, `-`, `_`, 32 characters at most) at creation;
  `category add` refuses a code already taken (instead of a database error) and a colour that is not `#RRGGBB`.
- Scans launched from the web live in the process: a restart interrupts them (the `ScanRuns` row stays, the next scan
  resumes where needed, unchanged files being recognised).
- ASP.NET Core's logging warns once, when a data protection key is created (every 90 days), that it is kept without encryption:
  this is intended (see above).
- Limits: no category deletion (rules, clocks and weekly grid reference them), no setting of Stereo Tool's port, delay or `-l` (command line: the port must stay the chart's),
  no screen for scheduling, events or the library item by item (that is the studio app), detailed air state only for the station held by the process consulted.

## Addendum of 2026-11-05: presentation

Rework of the presentation of all the pages. Same addresses, same fields, same handlers, same roles, same audit, same CSP; the
only new address is `POST /admin/theme`. The Stereo Tool proxy is not touched.

### Direction

A **preset bridge**: a permanent dark band, at the top of each page, carries one key per station, like the memories of a
tuner: lamp, code, written state, triangle if there is something to look at. The chosen key is the only one lit. Under the bridge, a front panel that
follows the theme: aluminium in light (`#E6E9ED`, panels `#F8F9FB`), graphite in dark (`#1A1D22`, panels `#22262C`), deliberately less black
than the studio app (`#0A0C0F`, user feedback: "too dark"). Same family as the studio app, not its copy: Inter, JetBrains Mono for times,
durations and codes, 4 px grid, same meaning of state colours, states written in capitals (T12); the rest in normal case, column headers
included. No shadow, radii of 4 and 6 px: panels with a title strip, like rack modules.

### Dashboard

The page first answers "is everything fine?": a sentence as the title, repeated in the tab title ("2 à regarder"). Then one row per station,
columns aligned like a running order, rather than a grid of cards: it compares at a glance and it holds with ten stations. What is fine
stays discreet, what is not can be read on the row. The detailed sheet is shown for one station only, chosen by `?station=CODE`
(`IndexModel` becomes a `StationPageModel`). The choice is held in the address because the page reloads every 30 s: a `<details>` would
close each time.

The states come from `StationSignal`: air state and health for a station held here, hosting state of ADR-0049 otherwise. Read from memory,
instead of a read of the station list per page. A station that is not running now shows its state and its reason on the dashboard.

### Theme without script

The system preference by default (`prefers-color-scheme`), or light / dark forced by this browser. The choice is held in a **cookie read by the
server** (`radio_theme`, one year, `Path=/admin`, `HttpOnly`, `SameSite=Lax`, unrelated to the account), which sets `data-theme` on the `html` tag.
Rejected: `localStorage` and a script. It would have required `script-src 'self'` in the CSP, and a blocking script at the top of the page against the flash of the
wrong theme, for three buttons. The cookie has none of these flaws, works on the login page, and only costs a reload.

`POST /admin/theme` keeps the antiforgery token, like any form, and only redirects to a path under `/admin`. The page stays open without a
session (the login offers it), but reads the session when there is one: the token of a page opened in a session is tied to the account.

The two blocks of the dark theme (system, forced) are copied, for lack of a build chain. `AdminThemeTests` checks that they stay identical, and that
each text / surface pair reaches **4.5:1** in both themes, tinted badges, selected rows and bridge keys included.

### Phone and keyboard, without script

- **Drawer** menu through the `popover` attribute under 900 px: Esc and a click outside close it, the browser handles focus. A browser that does not know
  `popover` shows it at the top of the page. Bridge keys: a ribbon that scrolls by itself, the chosen key moved to the front by CSS.
- A `.table-stack` table becomes a stack of cards under 680 px, each value preceded by its column's label (`data-label`). Tables that only
  make sense in columns (7 × 24 grid, slots of a clock) scroll within their panel. The page itself never scrolls in width.
- Skip link, keyboard focus ring, `aria-current` on the key and the menu entry, `aria-pressed` on the theme buttons,
  reduced motion respected, Windows forced contrast taken into account.

### Dangerous actions

Red reserved for ON AIR, pink for failure and danger, as in the studio app. A deletion is in its own zone, never in the save bar.
The confirmation checkbox arms the button, which turns solid; unchecked, the server refuses and says what to do. Three actions without confirmation until now
ask for one, without changing their handler: removing the Stereo Tool licence, removing a scan root, abandoning a plan.

### Fixed defect

An unchecked checkbox sends no field. `Input.IsEnabled` (output) and `RootRecursive` (scan root) were `true` by default: unchecking did
nothing. All the other checkboxes were reviewed, and the tests now submit the forms as the markup describes them (`AdminBrowser.FormFields`).

### Limits

- Changing the theme reloads the page: an input in progress is lost.
- The pages with automatic refresh keep `<meta http-equiv="refresh">` (decision above): Lighthouse flags it, rightly, for someone
  navigating the dashboard by keyboard. Replacing it would require a script.
- What is shown for the air is that of the last read, with no countdown between two refreshes; the page writes the time of this read.
- `:has()` (armed button) and `popover` require a 2024 browser; older, the button stays outlined and the menu at the top of the page.

## Addendum of 2026-11-05: an automatic reload no longer erases an input

**Finding.** The library reloaded every 5 s during a scan, the Stations page every 3 s while a station starts or stops: whatever was being typed disappeared.

**Decision: a page that carries fields never reloads by itself; live tracking is a separate view, without any field.** `?suivi` on `/admin/mediatheque` and `/admin/stations`. Launching a scan, creating, enabling or disabling a station opens this view: it reloads, shows only the progress and the buttons, and renders the full page by itself when nothing moves any more. The normal page writes that an operation is in progress and offers "Actualiser" and "Suivre". On Stations, the view waits 10 s before concluding that nothing is moving: just after the action, the manager has not yet seen the change. Conversation: the optional title field is not shown while the agent works, only the button remains. The dashboard (30 s) has no field.

**Rejected.**
- **A frame (`<iframe>`) for the state**: it would require loosening `frame-ancestors 'none'`, `X-Frame-Options: DENY` and adding `frame-src`, for a single progress line. The CSP is more valuable than this convenience.
- **No reloading at all**: we would lose the live tracking of a scan lasting several hours, which is precisely what people ask to see.
- **A script** that suspends the reload during typing: the administration has none (decision above).

## Addendum of 2026-11-06: no more role-based policies

`PolicySignedIn`, `PolicyProgrammer`, `PolicyAdmin` and `PolicyServerAdmin` disappear ([ADR-0059](0059-droits-par-compte.md)). Each page and each form declare their permission (`[Need(Perm.X)]`, `[SignedInPage]`, `[PublicPage]`), a single filter applies it, rereads the account in the database at each page, and a test fails on a page without a decision. The **Comptes** page replaces the role choice with the permissions grid. `/admin/telecharger` stays open to any signed-in account.

## Addendum of 2026-11-22: titling is set on the Diffusion page

**Finding.** A station's titling (`NowPlayingSettings`: format, kinds titled, default text, behaviour of the other kinds) could only
be set through `PUT S/nowplaying` or `radio-server nowplaying`. By default, only music is titled: a show placed in a free
hour, of kind "Autre", left the previous title on the air, without any screen showing why.

**Decision.** A "Titrage" card on `/admin/diffusion`, under the outputs: format, one checkbox per kind (except "Commande": a command
runs during the on-air item without replacing it, and `NowPlayingFormatter.Display` never titles it any more, even when the
unchecked kinds put the default text back, otherwise a fixed-time command wiped the title in the middle of a song), default text, keep or replace the title on the unchecked kinds, shortcuts "Tout titrer" and "Musique
seule" (submit buttons, the administration has no script). Seeing the card follows the page's permission (`diffusion.sorties`); saving
additionally requires `diffusion.encodeurs`, that of the API, checked in the handler so that an account that does not see the page cannot
post the form. Saving only touches these four fields: files and webhook, settable by the API and the CLI, stay as they are. It goes to the log (`nowplaying.save`) and reloads the encoders when this server holds the station; otherwise the 60 s reread is enough.
No contract change. The card stays on the outputs page, reserved to
`diffusion.sorties`: a music scheduler who only has `diffusion.encodeurs` still sets the titling through the API or the CLI. Opening the Diffusion
page to `diffusion.voir` or `diffusion.encodeurs` would expose the list of outputs (hosts, mounts): to be decided separately if the need
arises. A kind unknown in the database (written by a newer server) is ignored on reading instead of making the page fail.

**Rejected.**
- **A separate page** (`/admin/diffusion/titrage`): a setting of four fields, which applies to all of the station's outputs, reads
  better next to them.
- **Titling all kinds by default**: would change the air of existing stations without anyone having decided it.
