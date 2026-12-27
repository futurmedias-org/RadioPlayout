# Accounts and permissions

**English** · [Français](comptes-droits.fr.md)

Each person has their own account, and each account has its own permissions: there is no ready-made role. A permission is granted or denied per category of functions, for
all stations or station by station. Accounts are managed in the server's web administration, or on the command line for troubleshooting.

## What a permission is

- A **permission** is named after its category and the action: `antenne.voir`, `mediatheque.ecouter`, `programmation.voir`, `piges.telecharger`…
- `antenne.*` means the whole category, `*` means everything. `@RADIO` limits the rule to one station.
- **Denied by default**: a new account can do nothing. **A denial always wins** over an allowance.
- A **super administrator** has everything, everywhere. There is always at least one active.
- You can only grant what you hold yourself, and you cannot change your own permissions.

A station where an account has no permission does not appear anywhere for them. In the studio app, a button without permission is greyed out, with the reason in a tooltip, or hidden.

The list of screens and the permission that opens each one is in [Web administration](../../administration-web.md#who-sees-what); the full catalogue is in
`src/Shared/Radio.Contracts/Permissions.cs`.

## A few typical accounts

These examples are starting points. **Copier les droits d'un autre compte** ("Copy another account's permissions"), in the web administration, saves you from redoing everything.

| Person | Permissions |
|---|---|
| Watches the air without touching it | `antenne.voir`, `mediatheque.voir`, `programmation.voir` |
| Presents on one station | `antenne.*@RADIO`, `cartwall.*@RADIO`, `voix.*@RADIO`, `mediatheque.voir@RADIO`, `mediatheque.ecouter@RADIO`, `programmation.voir@RADIO` |
| Schedules the station | the same, plus `mediatheque.*@RADIO` and `programmation.*@RADIO` |
| Runs the server | super administrator |

## Managing accounts

In the web administration, the **Comptes** (Accounts) screen: create, set permissions, disable, change the password, reset the phone, delete. See
[Setting an account's permissions](../../administration-web.md#setting-an-accounts-permissions).

On the command line:

```bash
radio-server user list
radio-server user add julie --name "Julie" --password "…" --allow 'antenne.*@RADIO,mediatheque.voir@RADIO,mediatheque.ecouter@RADIO'
radio-server user show julie                     # rules, then a summary in French
radio-server user set julie --deny 'antenne.forcer@RADIO'
radio-server user disable julie
radio-server user totp-reset julie               # lost phone
radio-server user remove julie
```

`--allow` and `--deny` are added to the account's rules; `--clear` erases them first; `--super` and `--no-super` set or remove the super
administrator flag.

- **First start** with no account: `run` creates `admin` with `RADIO_ADMIN_PASSWORD`, otherwise with a randomly drawn password, written once to the log.
- Passwords are hashed (PBKDF2-SHA256), never logged, never kept by the studio app.
- **Safeguards**: you cannot delete or disable your own account, nor remove the last active super administrator.

## The phone code

A password sign-in also asks for a six-digit code, given by an authenticator app. The account links it at its first sign-in, in the studio app or in the web
administration, and receives recovery codes. `RADIO_TOTP=off` removes this step for the whole server. See
[Sign-in and session](../../administration-web.md#login-and-session).

## The studio app session

- The studio app receives a 12-hour token, which it renews by itself as long as it runs.
- **Rester connecté** ("Stay signed in"), on the sign-in screen: a restarted studio app resumes the session without a password. The stored secret is encrypted by Windows, or kept in a
  file readable only by the user on macOS. Leave it unticked on a shared workstation.
- The phone code is **asked again** regularly (every 2 hours by default): the studio app warns five minutes before and opens a panel to
  enter it. The air goes on meanwhile.
- **Se déconnecter** ("Sign out"), in the title bar, ends the session on the server. In local studio mode, the air is first handed back to the server.
- Session expired or account disabled: the studio app says so and offers **Se reconnecter** ("Sign in again"). In local studio mode, it keeps playing.
- A removed permission applies in under a minute, without closing the session. A studio app on the air is never cut.

The durations are set by variables: see [REST API + WebSocket](../../configuration.md#rest-api--websocket).

## Audit

Sign-ins, takeovers and returns of the air, accepted and refused commands, changes to accounts, markers, outputs, imports, exports, library additions and deletions,
air-check recording downloads: who, when, from where, what, with what result. The **Audit** screen of the web administration filters them.

Decisions: [ADR-0016](../../adr/0016-api-rest-websocket-securite.md), [ADR-0056](../../adr/0056-double-authentification.md),
[ADR-0059](../../adr/0059-droits-par-compte.md).
