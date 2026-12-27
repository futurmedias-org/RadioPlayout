# Installing the studio app and signing in

**English** · [Français](installation-poste.fr.md)

The studio app installs from the air server, without administrator rights, then updates itself. On first contact, it records the fingerprint of the server's certificate and then refuses any
other certificate.

## Requirements

- Windows 10 or 11, 64-bit, or macOS on Apple Silicon.
- Network access to the server: port **8443/tcp** on a local network, or the HTTPS address of the Ingress.
- An account on the server, and the authenticator app on your phone (two-factor authentication, on by default).
- A sound card for the air and, preferably, a second one for headphone preview, set to 48 kHz.

## Installing

1. In a browser, open `https://<server>/admin/telecharger` and sign in with your account. The page gives the installer for each system and its steps. With a self-signed certificate, the browser
   warns you: this is expected.
2. Run the installer: no administrator rights and no .NET to install. If it is not signed, Windows (SmartScreen) or macOS (Gatekeeper) warns you on first launch; the download page says what to
   answer.
3. The studio app starts on the sign-in screen.

| Where things live on Windows | Path |
|---|---|
| Program (active version, packages, `Update.exe`) | `%LocalAppData%\RadioPlayoutPoste\` |
| Settings, cache, logs, voice recordings | `%LocalAppData%\RadioPlayout\` (never touched by installing or uninstalling) |
| Studio app error log | `%LocalAppData%\RadioPlayout\ui-errors.log` |

On macOS, the settings are in `~/.local/share/RadioPlayout`. The `--settings-dir <folder>` option or the `RADIO_SETTINGS_DIR` variable points to another folder, for example for a trial.

## Signing in

1. **Serveur** ("Server"): its address, `https://<server>:8443`. The state of the link (encrypted or not) is written above the field.
2. **Compte** ("Account"): username and password, then **Se connecter** ("Sign in", Enter). The password is never kept. **Rester connecté** ("Stay signed in") keeps the session on this studio
   app: leave it unchecked on a shared computer.
3. **Phone code**: at the first sign-in, the screen guides you step by step to link the app; after that, it only asks for the six digits.
4. **The air**, then **the mode**: *Télécommande* (remote control: the server plays, this studio app drives it) or *Studio local* (local studio: this studio app plays on its sound card).
5. **Ouvrir l'antenne RADIO** ("Open the RADIO air", Enter).

An error is written under the field it concerns and says what to do: server unreachable, certificate refused or incompatible version under the address; credentials refused under the password; no
station or local studio refused under the air.

## The server certificate (first contact)

The server presents a self-signed certificate. The studio app applies the "trust on first use" rule, as SSH does:

1. On first contact, the SHA-256 fingerprint is **recorded** for this address ("Nouveau serveur : empreinte … enregistrée", i.e. "New server: fingerprint … recorded").
2. It is shown in **Paramètres › Connexion au serveur**: "Certificat du serveur : empreinte SHA-256 …, auto-signé, enregistré le …" ("Server certificate: SHA-256 fingerprint …, self-signed,
   recorded on …"). **Compare it once** with the one the administrator gives you (`radio-server tls fingerprint`).
3. If it ever changes, the studio app **refuses** the connection and says so: "Le certificat du serveur a changé (…). Si le serveur a été réinstallé ou son certificat renouvelé, oubliez
   l'empreinte dans Paramètres › Connexion au serveur." ("The server certificate has changed (…). If the server was reinstalled or its certificate renewed, forget the fingerprint in
   Settings › Server connection.")
4. After an intended renewal: Paramètres › Connexion au serveur › **Oublier l'empreinte** ("Forget the fingerprint", takes effect at once), then sign in again.

> [!NOTE]
> A studio app still set to `http://<server>:8080` reads `/api/health`, sees that the server offers TLS and **switches by itself** to `https://<server>:8443`, requiring the announced fingerprint
> ("Connexion chiffrée activée", i.e. "Encrypted connection enabled"). If port 8443 is blocked, it stays on http and says so: "Connexion NON chiffrée : le serveur annonce TLS sur le port 8443
> mais il est injoignable (pare-feu ?)" ("Connection NOT encrypted: the server announces TLS on port 8443 but it is unreachable (firewall?)").

## Updates

- The studio app checks the `…/updates/` feed at every launch, then **every 6 hours**, and on demand (Paramètres › Mises à jour › "Vérifier maintenant", i.e. "Check now").
- A newer version is downloaded silently. On the sign-in screen: **Redémarrer pour mettre à jour** ("Restart to update") or **Plus tard** ("Later").
- **Air open: never a restart.** The version applies when the studio app is closed.
- No network, feed missing: nothing blocks, and Paramètres › Mises à jour says what failed.
- Launched outside the installer (portable archive, sources): no automatic update, and Paramètres says so.

## The session

The session renews itself as long as the studio app is running. The phone code is asked again at regular intervals, in a pane that cuts nothing. If the session expires anyway, a banner offers
**Se reconnecter** ("Sign in again"): the air stays open, and in local studio mode the studio app keeps playing. **Se déconnecter** ("Sign out"), in the title bar, ends the session and first hands
the air back to the server. See [Accounts and permissions](../administration/comptes-droits.md#the-studio-app-session).

## Demo mode

**Mode démonstration** ("Demo mode"), on the sign-in screen, or the `--demo` option at launch, opens the studio app without a server: the air is simulated, and the headphone preview and the cart wall
play demo sounds. The `RADIO_DEMO_MEDIA` variable points to a folder of audio files to use instead.

See also: [Studio app settings](parametres.md), [API TLS](../administration/tls.md),
[ADR-0037](../../adr/0037-installateur-windows-velopack.md), [ADR-0039](../../adr/0039-tls-api.md).
