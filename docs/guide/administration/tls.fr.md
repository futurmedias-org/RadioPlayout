# TLS de l'API

[English](tls.md) · **Français**

L'API (REST, WebSocket, flux de mise à jour) est chiffrée en HTTPS sur le port 8443, avec un certificat auto-signé généré au premier
démarrage. Les postes enregistrent son empreinte au premier contact et refusent ensuite tout autre certificat.

## Pourquoi un certificat auto-signé

Les studios sont sur des LAN sans nom DNS ni autorité de certification ; Let's Encrypt suppose un nom public, un reverse proxy est un
service de plus sur un mini-PC de studio. La confiance au premier contact (comme SSH) donne la même sécurité en pratique, à condition de
**comparer l'empreinte une fois par poste**. Une chaîne de certificat valide (autorité interne ou publique) reste acceptée sans changer le
poste.

## Côté serveur

| Réglage | Valeur livrée |
|---|---|
| `RADIO_API_TLS` | `auto` : certificat ECDSA P-256 de dix ans, nom d'hôte et adresses de la machine dans le SAN, généré seulement s'il manque |
| `RADIO_API_TLS_PORT` | `8443` |
| `RADIO_TLS_DIR` | `/var/lib/radio-server/tls` (`server.crt`, `server.key`, `0600`, dossier `0700`) |
| `RADIO_API_HTTP` | `local` : le HTTP clair de 8080 n'écoute que sur la boucle locale du conteneur ; `public` sous Compose par défaut, à restreindre une fois les postes en https |

Certificat fourni : `RADIO_API_TLS=/chemin/cert.pem` + `RADIO_API_TLS_KEY=/chemin/key.pem`, ou un `.pfx` + `RADIO_API_TLS_PFX_PASSWORD`.

```bash
radio-server tls fingerprint      # empreinte SHA-256 à communiquer aux studios (génère le certificat s'il manque)
radio-server tls renew            # nouveau certificat : les postes devront oublier l'ancienne empreinte ; redémarrer ensuite le serveur
curl -sk https://<serveur>:8443/api/health | jq .tls     # { port, fingerprintSha256, selfSigned }
```

Ces commandes se lancent dans le conteneur (voir [Installer le serveur](installation-serveur.fr.md)). L'empreinte est aussi écrite dans le journal au démarrage. Sous Kubernetes, le TLS est d'ordinaire terminé à l'Ingress avec un vrai certificat (`RADIO_API_TLS=off`) : rien à épingler.

## Pare-feu

- **8443/tcp** ouvert vers le LAN des studios et le VPN.
- **8080/tcp** fermé de l'extérieur une fois les postes migrés (`RADIO_API_HTTP=local`).
- Le port de l'interface web de Stereo Tool (8091), sans mot de passe, n'est jamais exposé directement : elle passe par le mandataire authentifié de l'API.

## Côté poste

- Premier contact : empreinte enregistrée pour `hôte:port` et affichée dans Paramètres › Connexion au serveur (« … auto-signé, enregistré le … »).
- Empreinte différente : **refus écrit**, avec la marche à suivre (oublier l'empreinte dans les Paramètres).
- **Oublier l'empreinte** (Paramètres › Connexion au serveur) agit tout de suite ; reconnexion = nouvelle empreinte enregistrée.
- La même politique vaut pour l'API, le WebSocket et le téléchargement des mises à jour.
- L'écran de connexion dit si la liaison est chiffrée ou non.

## Migrer des postes encore en HTTP

Pour des postes encore réglés sur `http://serveur:8080` :

1. Mettre `RADIO_API_HTTP=public` et redémarrer : les anciens postes se connectent et reçoivent la mise à jour par le flux en http.
2. À leur connexion suivante, les postes à jour lisent `/api/health`, voient le bloc `tls` et **basculent seuls** en
   `https://serveur:8443`, en exigeant l'empreinte annoncée (« Connexion chiffrée activée »).
3. Quand tous les postes affichent « Chiffré », repasser `RADIO_API_HTTP=local` et redémarrer.

Un poste qui écrit « Connexion NON chiffrée : le serveur annonce TLS sur le port 8443 mais il est injoignable (pare-feu ?) » n'atteint pas
8443 : ouvrir le pare-feu.

> [!WARNING]
> **Le premier contact reste un acte de confiance** : l'annonce de `/api/health` en http pourrait être falsifiée sur le chemin. D'où la
> comparaison de l'empreinte avec `radio-server tls fingerprint`, au moins une fois par poste. Un poste configuré directement en `https://`
> n'a pas cette fenêtre.

## Renouveler ou réinstaller

`radio-server tls renew` (ou une réinstallation complète) change l'empreinte : **tous les postes refuseront** la connexion jusqu'à « Oublier
l'empreinte ». Prévenir les studios avant.

Décision : [ADR-0039](../../adr/0039-tls-api.fr.md).
