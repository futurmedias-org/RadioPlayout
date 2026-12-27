# Security

**English** · [Français](SECURITY.fr.md)

## Reporting a vulnerability

Do not open a public issue. Use GitHub's [private reporting](https://github.com/futurmedias-org/RadioPlayout/security/advisories/new) (the *Security* tab, then
*Report a vulnerability*) and include:

- the affected version, of the server or the studio app;
- what the vulnerability allows, and with what starting permission;
- the steps to reproduce it.

*Please report vulnerabilities privately through the link above, in French or English.*

The maintainers reply in the report, prepare the fix in private, then publish an advisory with the fixed version. Your name is credited there if you wish.

## Supported versions

Only the latest published version receives security fixes.

## What protects an installation

- The API and the administration are open only to the studios: local network, VPN or ingress with TLS. See [TLS](docs/guide/administration/tls.md).
- Two-factor authentication is on by default and each account receives only [the permissions it needs](docs/guide/administration/comptes-droits.md).
- The metrics and Stereo Tool interface ports have no password: they are never published as they are.
