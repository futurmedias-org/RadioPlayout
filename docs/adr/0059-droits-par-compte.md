# ADR-0059 — Permissions per account: no more fixed role, rules per category and per station

**English** · [Français](0059-droits-par-compte.fr.md)

**Date**: 2026-11-06 · **Status**: Accepted · **Origin**: "For users, no host role etc. but granular IAM by category". **Contract**: 1.21 (minor). **Links**: ADR-0016 (accounts, tokens), ADR-0044 (web administration), ADR-0051 (fallback), ADR-0056 (phone code, unchanged), ADR-0058 (declared applications).

## Context
- Four cumulative roles (Observer, Host, Programmer, Admin) and a list of stations per account decided everything, in 150 routes, 26 pages, the air commands, OIDC. A radio could not say "listens to the air-check recordings but does not download them" or "drives but does not force the air".
- **Understood as permissions per category of functions** (air, library, scheduling, air-check recordings, accounts, server…), not per category of media. If the request was about the library's categories, that is another project: the rules model would host it without changing the check.
- A studio app token lives 12 h and carried the role: removing a permission was seen only at its renewal. A deleted account kept its permissions until then.
- **An on-air studio app must never be cut.** The fallback stream and an image rollback read the same database.
- Product rented to several radios: nothing specific to a station or a customer.

## Decisions

### A catalogue in code, rules per account
`src/Shared/Radio.Contracts/Permissions.cs`, shared by the server and the studio app: 62 permissions in 13 categories, drawn from the routes and pages, with labels and explanations in plain French. A code never changes. One more, dynamic category: `applications.<id>`.

A rule: pattern (exact code, `category.*` or `*`), station (none: all), deny or allow. Separate table `UserPermissions`: an older image ignores it. **Denied by default, a denial that applies always wins**, whatever its scope. A permission is per station or for the whole server; a station rule on a whole-server permission is refused, an unknown pattern too: a typo never passes for a rule that does nothing.

`AccountAccess` is the only evaluation: the server decides with it, the studio app sets its buttons with it.

**`AllowedStations` disappears as a notion**: a station exists for an account if there is at least one permission. The column stays, see below.

### Super administrator
Column `Users.IsSuperAdmin`: bypasses everything, even a denial. Only a super administrator grants it, and only they modify, reset or delete another super administrator. At least one active always remains: the count is done **under a lock**, a write to a fixed row of `ServerSettings` at the head of each account transaction (row lock on MariaDB, write lock on SQLite). Two simultaneous requests, including on two processes, go through one after the other. A database without a super administrator (only former limited administrators) reports it in the log at startup: `radio-server user set <account> --super`.

### We grant only what we hold
The guard compares the **effective permissions**, not the rows: removing a denial grants as much as adding an allowance; a wildcard is worth everything it covers; a permission for all stations requires holding it everywhere. What the account already had does not count. Removing and denying stay free. You do not change your own permissions: nobody locks themselves out by mistake. Resetting the password of an account broader than yourself is refused. Each kind of change has its permission (`comptes.creer`, `.modifier`, `.droits`, `.securite`, `.supprimer`). The command line, which already has control of the server, goes only through the last-super-administrator rule.

**Accepted departure from "no permission lost"**: a former administrator limited to one station managed all accounts and could give themselves the whole server (they erased their allowed stations). They keep `comptes.*`, but the guard now prevents it. This is the only permission removed, and that is the point.

### A single point of verification, one decision per route
- **Each route declares its decision next to its code**: `.OnStation(Perm.X)`, `.OnAnyStation`, `.OnServer`, `.SignedIn("reason")`, `.Public("reason")`, `.InHandler("reason")`, `.OwnCredential("reason")`. `AccessGate`, in the pipeline, applies it. A route without a decision: refused, and a test fails.
- **Each page and each form**: `[Need(Perm.X)]`, `[SignedInPage("reason")]`, `[PublicPage("reason")]`, checked by `PageAccessFilter`, which loads the station before the handler: the permission is judged on it.
- **Air commands**: `Perm.ForAirCommand(kind)`; a refusal is in the log. There is no command through the WebSocket: the WebSocket only receives, opened by `antenne.voir`, reviewed every 15 s.
- **OIDC**: `applications.<id>`, re-read at the exchange and at each `userinfo`.
- **Stereo Tool**: `traitement.regler` for the ticket, re-read at each request of the proxy; same for `auth-check`.
- `RoleEquivalenceTests` and `RouteDecisionTests` enumerate a real server.

**Ruled out: a central table of decisions.** It would have avoided touching 150 lines, but moved the decision away from the route. **Ruled out: ASP.NET policies** (`RequireAuthorization` and a dynamic provider): the 403 cannot say the missing permission, and the judgement on a station read from the database stays in the handler anyway.

### A removed permission applies in under a minute
`AccessService`: permissions re-read per account at most once every **30 s**, two queries on an index, never per heartbeat. A change made by this process applies right away (`UserService.Changed`); from another process or from the command line, at expiry. The WebSocket is reviewed every **15 s**. Total: 45 s at most. The administration pages re-read on every page: a human, one page at a time. Database unreachable: the last read stays valid; the air does not depend on it.

**The token no longer carries read permissions**, only the identity. `TokenAuthenticationHandler` stays without a database. `role` and `stations` are still written in it: an older image, after a rollback, requires them to recognise it. A disabled or deleted account has no permission left within the same delay (403); `/api/auth/refresh` stays refused (401), as before.

**Ruled out: cutting the session** (401). The studio app would see an expired session in it. **Ruled out: renewing the token more often**: no permission read inside it is better than fresh permissions of a few minutes.

### An on-air studio app is never cut
- The **lease renews**: `heartbeat` goes through with `antenne.studio`, or with the token of the current lease, verified in the database (`IsHeldByAsync`) for the one account that no longer has the permission. Handing the air back likewise.
- `AirHolders` notes in memory who holds the air, at the take and at each renewed heartbeat. As long as the lease lasts, **the reads on which the sound depends stay open** (`Perm.KeptWhileOnAir`: `antenne.voir`, `mediatheque.voir`, `mediatheque.ecouter`, `programmation.voir`, `cartwall.voir`, `voix.voir`, plus `antenne.studio` for the as-run and the incidents). The WebSocket stays open.
- **The commands are refused**, including taking the air back. What the sound does not depend on, also. Once the lease is handed back or lost, everything else follows.
- In local studio mode, transport gestures are local to the studio app: it is the studio app that refuses them, according to its permissions, re-read through the WebSocket message `access`.

### Migration, without loss
EF migration `Iam` (MariaDB), `InitializeSchemaAsync` (SQLite): table `UserPermissions`, columns `Users.IsSuperAdmin` (default value in the database, so that an old image can still insert), `Users.IamStamp`.

`IamAccounts.MigrateAsync`, at `migrate` and at every startup, idempotent: each account receives **exact codes**, no wildcard, so that a permission added later to the catalogue is granted to nobody by ricochet. Exception: `applications.*`, every old account already opened all the applications. A former administrator without station restriction becomes a super administrator. Audit `iam.migration` per account.

**The columns `Role` and `AllowedStations` stay, nothing is erased.** They are kept up to date: the highest old role **entirely covered**, never more than the rules (`LegacyRoles.Deduce`). No role covered: `Observer` and the station `-`, which no station recognises: an old image opens nothing. An administrator per station everywhere without the rest of the server: their stations are named, otherwise an old image would give them everything.

**`IamStamp`, the fingerprint of these two columns** when the rules were written. Absent or different: an older image has created or changed the account since, and it is right; its rules are redone. Identical: kept, a denial placed by hand included. This is what makes the round trip safe.

**Ruled out: migration in SQL**: the catalogue is in C#, and it would have to be said again. **Ruled out: a column that replaces `Role`**: no more rollback.

### Contract 1.21
Minor. `UserDto` and `UserUpsertRequest` gain `isSuperAdmin` and `rules`; `ApiErrorDto` gains `permission`, code `permission_denied`; WebSocket message `access`; `GET S/airchecks/{date}/{hour}?ecoute=true`. A studio app below 1.21 is still served: `role` and `allowedStations` filled in, deduced; a `PUT /api/users` with a role writes the rules of that role, if it has changed, and passes the guard. A 1.21 studio app facing an older server falls back to the role (`UserDto.Access`).

**Listening to and downloading an air-check recording** serve the same bytes: the permission decides the gesture offered and the log (`airchecks.listen`, `airchecks.download`), it does not prevent capturing a stream that one has the right to listen to. A studio app below 1.21, which does not say what it is doing, asks for `piges.telecharger`; a migrated account has both.

### Declared applications
`applications.<id>`, wildcard possible. `minRole` is still read so as to open nothing more at the update: its value is added to the permission, through the deduced old role, with a warning in the log. **A value without `minRole` has nothing to change**; an account created since the update receives the permission on its page, since a new account has nothing.

### No groups or profiles
That would be remaking roles. Instead, "copy the permissions of another account", at creation or afterwards. Groups remain addable: `AccountAccess` takes a list of rules, it will suffice to add those of the group.

### Web administration
Form without JavaScript, CSP unchanged: a "all stations" block then a block of exceptions per station; per category, a quick choice (none, all, custom) that unfolds the detail (allow, deny, inherit), through `:has()`. A rule in the database matches one box: what is re-read is what applies. A greyed-out box is not sent: the absent field keeps the previous state. Summary in French (`AccessSummary`) on the account page and in **Mon compte** ("My account"). A refusal says which permission is missing.

**Ruled out: "all stations / only" at the top of the form**, more natural to read, but which duplicates the rules and forces recomposing them on reading; the summary does this work.

### Command line and chart
`user add|set`: `--allow`, `--deny` (they add up, `antenne.*,piges.voir@RADIO`), `--clear`, `--super`, `--no-super`; `user show`. **`--role` and `--stations` stay accepted**: old scripts use them, they write the rules of that old role; `--role admin` without a station sets the flag. An account created with none of this has no permission, whereas it used to be an observer. The chart's `admin` account is a super administrator.

### The studio app
Each role test becomes a permission (`StationSession.Can`), air selector included. A button without permission hides or disables with its reason; a permission removed during a session arrives through the `access` message and sets what decides at the instant of the gesture (air buttons, entry to the administration, sending a file).

**No more accounts screen in the studio app**: the studio app has none and points to the web administration. Redoing it at the same level would have duplicated the permissions grid, its exceptions and its guard for a screen opened rarely, next to a web page that does it better.

**Accepted limits**: the Scheduling tabs are composed at the opening of the session; a removed permission is seen at the gesture (server refusal and its reason), and the tabs at the next session. A Scheduling tab that one can read without modifying carries a banner that says so; its buttons are not greyed out one by one, the server refuses and the studio app shows the reason.

## What was exercised
On 2026-11-06, builds with `-warnaserror`, portable MariaDB 10.11 on the loopback and SQLite, without Docker:
- `RoleEquivalenceTests` compares, with the frozen table extracted by program from the earlier code, all the routes for eight shapes of old account, on the decisions then over HTTP on a real server: no permission gained, none lost.
- `RouteDecisionTests` enumerates the routes and pages of a real server.
- `LastSuperAdminTests` and `IamMariaDbTests`: simultaneous gestures on SQLite and on MariaDB, migration and return of a simulated old image.
- `SessionWithdrawalTests`: a studio app on the air with a real station, permissions removed and account disabled.
- Command line on a throwaway SQLite database: `user add`, `set`, `show`, `--allow`, `--deny`, `--clear`, `--super`, `--no-super`, `--role`, badly written permission and station, last super administrator.
- Screenshots of the administration at 1280 px, light and dark, 500 and 390 px; of the studio app headless. `helm template` of the chart, without a cluster.

## What was not exercised
- **No real update** of a production database, nor deployment, nor rollback of a real image. The insertion by an old image is simulated by SQL without the new columns; the token and the cookie are re-read by their format, not by an old image.
- A real studio app on the air with real sound: the lease and the reads are played over HTTP, the studio app screen headless.
- A real application behind `applications.<id>`: the OIDC tests, with a fake client.
- A real ingress for `auth-check`.
