# Encodeurs et Icecast

[English](encodeurs.md) · **Français**

Le serveur encode le bus antenne par FFmpeg et le pousse vers Icecast 2 ou SHOUTcast, en MP3, AAC, Opus ou FLAC sans perte. Les titres
partent par une connexion séparée au départ de chaque élément ; une coupure réseau ne coupe ni l'antenne ni les auditeurs déjà connectés.

## Ajouter un profil

```bash
radio-server encoder add RADIO principal --kind icecast2 --host 127.0.0.1 --port 8000 --mount /radio \
  --password … --codec mp3 --bitrate 128 --metadata delayed --delay 8
radio-server encoder test RADIO principal --seconds 20     # sinus 1 kHz : identifiants, montage, codec, titres
radio-server encoder list RADIO
```

| Option | Valeurs |
|---|---|
| `--kind` | `icecast2` (défaut), `shoutcast` (v1, et v2 en mode compatible) |
| `--codec` | `mp3`, `aac`, `opus`, `flac` (sans perte, Ogg, débit ignoré : entrée de Stereo Tool) |
| `--bitrate`, `--rate`, `--mono` | débit (kb/s), fréquence (48000), mono |
| `--metadata` | `off`, `immediate`, `delayed` (compense le tampon encodeur + lecteur, `--delay 8` s par défaut) |
| `--metadata-mount /radio` | mount public qui reçoit les titres quand l'encodeur n'alimente qu'un mount d'entrée (obligatoire en FLAC avec titres) |
| `--stream-name`, `--genre`, `--url`, `--public` | en-têtes du flux |
| `--processor "…"` | une commande de traitement en ligne (PCM stdin → stdout) devant FFmpeg |
| `--disabled` | profil créé désactivé |

Gestion : `encoder enable|disable|remove RADIO <nom>`. Les profils sont relus toutes les 60 s par le serveur.

## Comment ça tourne

- **Une prise sur le bus antenne** : le thread audio copie chaque bloc dans un anneau ; l'encodeur le lit à son rythme. En retard, un bloc
  est perdu et compté : le rendu n'attend jamais.
- **FFmpeg en sous-processus** encode au rythme réel.
- **Reconnexion** à recul exponentiel (1, 2, 4… 60 s) ; pendant une coupure, la pompe continue, la file d'octets est bornée (6 s) et purgée
  à la reconnexion pour repartir du direct. Incidents « flux coupé / rétabli ».
- **Veille chaude** (un studio tient l'antenne) : l'encodeur envoie du silence au rythme réel, le montage reste ouvert, les auditeurs
  restent connectés.
- **Titres** : connexion HTTP séparée (`/admin/metadata` chez Icecast, `/admin.cgi` chez SHOUTcast), jamais dans le flux. Seule la musique
  change le titre par défaut : un jingle ne le remplace pas.
- **Auditeurs** : le serveur sonde ses serveurs de flux toutes les 15 s et relève le compteur au début et à la fin de chaque élément dans
  l'historique de diffusion.

## Now-playing

```bash
radio-server nowplaying RADIO --format "{artist} - {title}" --kinds Music,News \
  --text /var/lib/radio-server/np.txt --json /var/lib/radio-server/np.json --webhook https://…
```

Fichiers texte / JSON / XML écrits atomiquement et webhook JSON, mêmes règles de titre que les encodeurs.

## Un Icecast à côté du serveur

Le chart fournit un Icecast (`icecast.enabled`) : un point de montage `/<code en minuscules>` par station, avec une sortie « web » MP3 128 kb/s créée d'office si la station n'en a pas ; une sortie réglée à la main n'est jamais modifiée. Docker Compose en propose un de contrôle (`--profile icecast`).
Voir [Icecast maison et flux public](../../kubernetes.fr.md#icecast-maison-et-flux-public).

Contrôle des sources : `curl -s http://<icecast>:8000/status-json.xsl | jq '.icestats.source[] | {listenurl, listeners, server_type}'`.

Le serveur relit ses sorties toutes les 60 s, et tout de suite quand on les modifie par l'API ou l'administration web.

## Diagnostic

`radio-server encoder listen --port 8000` lance un mini serveur Icecast local qui accepte une source et affiche ce qu'il reçoit (sans
diffusion) : utile pour tester un profil ou un soak sans toucher au vrai serveur.

Décisions : [ADR-0013](../../adr/0013-encodeurs-dsp-metadonnees.fr.md), [ADR-0031](../../adr/0031-audit-heures-auditeurs.fr.md) (auditeurs),
[ADR-0040](../../adr/0040-chaine-stereo-tool-externe.fr.md) (FLAC et mount public).
