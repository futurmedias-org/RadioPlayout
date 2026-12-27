# ADR-0058 — Login of declared applications through the web administration session (OpenID Connect)

**English** · [Français](0058-connexion-des-applications-par-la-session-d-administration.fr.md)

**Date**: 2026-11-06 · **Status**: Accepted · **Contract**: unchanged (routes outside `/api`, no API on the studio app side)

## Context

A radio installs, next to the server, web applications that have their own accounts (a wiki such as Outline, for example). The operator wants people to get in only when logged in to the server's administration, with the same accounts, and without one more password.

Most of these applications can delegate their login to an OpenID Connect (OIDC) provider. The server already has what it takes to be one: accounts, a browser session verified at every request (`AdminAuth.ValidateAsync`, ADR-0044), attempt limiting, an audit log. Three constraints:

- **The session cookie is `SameSite=Strict`.** On a navigation coming from another site, it does not arrive: the server would wrongly believe there is no session.
- **The login page carries `form-action 'self'`.** Chromium applies this directive to the whole chain of redirects of a form: after the password, a redirect to the application would be blocked.
- **None of this must touch the air**, nor its startup.

A full provider library (IdentityServer, Duende, OpenIddict) would bring tables, migrations and far more surface than a code flow for a few applications declared by the operator. The flow takes a few hundred lines, written here and tested.

## Decisions

### A minimal provider, only if there is a declaration

Without a declaration, no route exists, no key is created, nothing is read from the database. With a declaration:

| Route | Role |
|---|---|
| `GET /oidc/authorize` | The browser. Requires the administration session, over an encrypted connection. |
| `POST /oidc/token` | The application: the code in exchange for tokens. |
| `GET` or `POST /oidc/userinfo` | The application: the identity, with the access token. |
| `GET /oidc/jwks` | The public signing key. |
| `GET /.well-known/openid-configuration` | Discovery. |

Outside `/api`: no contract header, no studio app token. No compression on `/oidc` (a token never travels in a compressed response, like `/api/auth`).

Authorization code only: no implicit flow, no password, no renewal token, no public client. The application secret is mandatory (`client_secret_basic` or `client_secret_post`). PKCE accepted if present, method `S256` only; a proof without a challenge is refused, so that PKCE cannot be removed on the way.

### The order of checks on `authorize`

1. **The application and its return address.** Address compared identically to the declared one (no case, no trailing slash, no extra parameter). Otherwise: a 400 error page on the server, **no redirect**, audit.
2. **The request.** A malformed request goes back to the application with `error` and `state` (`unsupported_response_type`, `invalid_scope`, `request_not_supported`…). `scope` must contain `openid`.
3. **The session.** The same checks as `ValidateAsync`, since it is what runs: active account, password unchanged, session under 12 h old and active within the last 2 h.
4. **The role.** Below the declared minimum role: `access_denied` to the application, audit.

`prompt=none` without a session: `login_required`, without a form. `prompt=login` and an exceeded `max_age`: `login_required`, because this provider cannot redo a login without closing the administration's one, and does not pretend to have redone it. `state` and `nonce` are returned as they are.

### `SameSite=Strict`: a relay page, not one more cookie

A navigation coming from another site arrives without a cookie, even for a logged-in account. Weakening the session cookie (`Lax`) would open all the administration pages to navigations from other sites to serve just one route. A second, laxer cookie would reopen the same door.

`authorize` without a cookie therefore returns a **relay page**: `<meta http-equiv="refresh">` to the same address, with `relais=1`, and a fallback link. This navigation starts from a page of the server: the browser sends the Strict cookie if it exists. No script, CSP unchanged.

```text
Application ──navigation──► authorize                     (no cookie, or no session)
                               │ 200, relay page
                               ▼
                            authorize?relais=1             (the cookie arrives if it exists)
                               ├─ valid session ──────────► 302 to the application, with the code
                               └─ no session ─────────────► /admin/login?rd=authorize?relais=2
                                                               │ form (and TOTP step)
                                                               ▼
                                                            authorize?relais=2
                                                               │ 200, relay page
                                                               ▼
                                                            authorize?relais=1 ──► 302 to the application
```

`relais=2` exists for the second constraint: the login form must never chain redirects all the way to the application. The relay page breaks the chain, the refresh is no longer the sending of a form.

**Nothing loops by itself**: the only way to go through the login again is a form to fill in. `relais` is a simple marker, with no security value: a third party who adds it by hand gets only the login form.

This page lets another site trigger `authorize` with the victim's session, which `SameSite=Strict` prevented. This is the normal operation of an OIDC provider: the code goes only to the declared address, and the application rejects a `state` that it did not issue. No data comes back to the site that started the navigation. The protection stays whole for everything else in the administration.

Checked in a real Chromium browser, on 2026-11-06, on a local bench with a fake client on another site (`localhost` against `127.0.0.1`): a click from the other site arrives without a cookie, the relay page sends it off again with it, the code comes back without a password. Without a session, you land on the login form. A `form-action 'self'` form that redirects directly to another site is indeed blocked (`violates the following Content Security Policy directive: "form-action 'self'"`); the same with an intermediate page goes through. Firefox and Safari were not tried: the "Continuer" ("Continue") link of the relay page remains a fallback in any browser, because a click on a same-origin link always carries the cookie.

### Code and access token: in memory, short-lived

- **Code**: random, 60 s, single use, tied to the application, to the return address and to the fingerprint of the password. A second use fails and removes the token already issued (RFC 6749, 4.1.2). A wrong application, address or PKCE proof burns the code: it has leaked.
- **Access token**: opaque (32 random bytes, no content), 5 minutes by default (`RADIO_OIDC_ACCESS_TOKEN_MINUTES`, from 1 to 720, the maximum duration of a session). No renewal token.
- In memory, kept by their SHA-256 fingerprint, 20,000 at most. A restart loses them: the application redoes the login. No table, no migration.
- `token` and `userinfo` **re-read the account at every call**: disabled, deleted, password changed or role removed, and it is over.

Intended consequence: an application that re-checks its token on `userinfo` after its expiry loses its session and must go through `authorize` again, therefore through the administration session. See "An already open session".

### `id_token`

RS256 JWT (the algorithm that every OIDC client must know), `iss`, `sub`, `aud`, `azp`, `iat`, `exp`, `auth_time`, `nonce` if given, and the claims of the granted scopes. RSA 2048 key created at the first request, kept in the database (`ServerSettings`, `oidc.signing.rsa`), published on `/oidc/jwks`. It is not encrypted, like the studio app token secret and the data protection keys: the encryption key would be in the same database (same reasons as ADR-0041 and ADR-0053). A database that is down at startup prevents nothing: it is read only at first need. No automatic rotation: deleting the row and restarting the server creates another.

`iss` comes from the configuration, never from the request's `Host` header.

### The identity

| Claim | Scope | Value |
|---|---|---|
| `sub` | `openid` | The account number, never reassigned. |
| `name` | `profile` | The display name, otherwise the login. |
| `preferred_username` | `profile` | The login. |
| `email` | `email` | `<login>@<configured domain>`. |

**The accounts of this product have no email address** (`UserRow`), yet many applications require one. The address is therefore **synthetic**: no mail arrives there, it serves only as a stable identifier. The login in lower case if it is already a correct local part (`julie`). Otherwise letters without accents, the rest as dashes, followed by `+<account number>`: `Éric` gives `eric+12`, and the `+` sign never comes from the first case, so two accounts are not confused.

`email_verified` is **never** asserted: nobody has verified this address. This is also a safety: an application that links accounts by verified address will not give an account recreated under the same login the data of the old one (different `sub`, unverified address: refusal).

### Declaration and secrets

Through configuration, never in the code: `RADIO_OIDC_CLIENTS` (JSON: identifier, return address, secret file, minimum role, label, menu address), `RADIO_OIDC_ISSUER`, `RADIO_OIDC_EMAIL_DOMAIN`. Chart: `oidc.*`, secret through `existingSecret`.

**The secret is a file re-read at every exchange**: with a mounted Secret, changing it does not require restarting the server, hence no air cut. Constant-time comparison on fingerprints, with the same work for an unknown application. A file that is unreadable, empty or shorter than 16 characters lets nobody in, and the log says so (the path, never the content).

**A wrong declaration never blocks startup**: one log line, the faulty application (or the whole module if the issuer or the domain are wrong) stays off. An unreadable role rules the application out: it never becomes "everybody".

Declaring or modifying an application changes the ConfigMap, therefore restarts the pod (a few seconds off air, like any change of the chart's configuration). The secret does not.

### Transport

`authorize` is never served in clear from the network (same headers and same page as `/admin`): it carries the session cookie. `token` and `userinfo` require an encrypted or local connection, **unless the operator accepts clear text** (`RADIO_OIDC_PLAIN_BACKCHANNEL=true`): a neighbouring application in the same cluster calls the http port of the Service, on the pod network, and does not have to trust the server's self-signed certificate (ADR-0039). Without this value, it would have to embed this certificate, and follow it if it changes. It is an explicit choice, off by default. The browser, for its part, never goes to the server in clear.

### Limiting, audit, log

- **`token`**: a separate `LoginThrottle`, 10 failures per application and per address, 30 per address, in 15 minutes, then 15 minutes of 429 without looking at the secret. No blocking for all addresses: a third party cannot close the door on the application.
- **Audit**: `oidc.connexion` (granted or refused, account, application, reason), `oidc.jeton` (exchange failures). No token, no code, no secret, no address supplied by the requester.
- **Log**: redirects are set by hand (`Results.Redirect` writes its address to the log, and this one carries the code). A test checks on the full log, Trace level, that no code, token or secret appears in it.

### Nothing touches the air

No background task, no resource shared with the air: the module runs only inside an HTTP request, like an administration page. Any exception becomes an error response and a log line. Nothing is read from the database at startup.

### An already open session

**The provider does not close a session already opened by an application**: it has no way to reach it. What happens next depends on the application. It can only refuse what the application asks it: `authorize` and `userinfo`. Each application must therefore be looked at when it is declared, and this duration told to the operator.

Example: Outline 1.12.0. Its session lasts 3 months, hard-coded, with no setting. A task re-reads `userinfo` when a page loads, from one hour after login, with the token obtained at login. With a short token, this token has expired: it loses its session at the first check, and goes through `authorize` again. In practice, its session therefore follows that of the administration, to within an hour, as long as the tab is reloaded.

## Consequences

- The routes `/oidc/*` and `/.well-known/openid-configuration` must be published if the administration goes through a dedicated ingress (`adminIngress` routes only `/admin`); the studio apps' ingress already publishes them.
- An "Applications" group in the administration menu, for the accounts that have the required role and the applications that declare an address (`url`).
- A neighbouring application that calls the http port must be opened by `networkPolicy.extraIngress`.
- A server restart invalidates the codes and tokens in progress: a login in mid-course fails, and is redone.
- With one pod per station (ADR-0042), codes and tokens are specific to the pod: `authorize` and `token` must go to the same one.

## Out of scope

- **Renewal token**, implicit flow and public client (no secret). The login goes back through the administration session, that is the point.
- **Provider-driven logout** (back-channel logout, `end_session_endpoint`). Not useful as long as the targeted applications do not support it.
- **Consent screen**: the applications are declared by the operator, not by third parties.
- **`POST` on `authorize`**, parameters `request`, `request_uri` and `claims`: refused or ignored, announced as such by discovery when it provides for it.

## Addendum of 2026-11-06: one permission per application

The minimum role is replaced by the permission `applications.<id>`, wildcard `applications.*` possible ([ADR-0059](0059-droits-par-compte.md)). `minRole` is still read so that an update opens nothing more: its value is added to the permission, through the deduced old role, with a warning in the log. No value has to change; the accounts from before the update received `applications.*`, an account created since receives the permission on its page.
