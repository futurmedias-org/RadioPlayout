<div align="center">

<img src="docs/images/banniere.png" alt="Radio Playout" width="100%">

### L'automation radio libre, du studio à l'antenne

Un serveur tient l'antenne 24 h sur 24.<br>Des postes, sous Windows et macOS, la pilotent ou la jouent en direct.

[![CI](https://img.shields.io/github/actions/workflow/status/futurmedias-org/RadioPlayout/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/futurmedias-org/RadioPlayout/actions/workflows/ci.yml)
[![Licence : AGPL v3](https://img.shields.io/badge/licence-AGPL--3.0-22c3e6?style=flat-square)](LICENSE)
[![.NET 8](https://img.shields.io/badge/.NET-8-512bd4?style=flat-square)](global.json)
[![Contributions bienvenues](https://img.shields.io/badge/contributions-bienvenues-2ea043?style=flat-square)](CONTRIBUTING.fr.md)

**Français** · [English](README.md)

[Essayer](#essayer-en-deux-minutes) · [Installer](#installer-un-serveur) · [Documentation](docs/README.fr.md) · [Contribuer](#contribuer) · [Versions](https://github.com/futurmedias-org/RadioPlayout/releases)

</div>

<br>

<img src="docs/images/antenne.png" alt="L'écran Antenne du poste : playlist, titre à l'antenne et titre suivant avec leurs formes d'onde">

## Trois façons de tenir l'antenne

On change de mode à chaud, sans coupure.

| Mode | Qui lance le titre suivant | Pour |
|---|---|---|
| **AUTO** | l'automation, au point de mix | la nuit, le week-end, toute tranche sans animateur |
| **ASSIST** | l'animateur, sur une playlist préparée | une émission animée |
| **LIVE** | l'animateur, dans l'ordre qu'il veut | un direct, une interview |

## Fonctionnalités

| | |
|---|---|
| **Antenne** | Heures fixes à la seconde, écrans publicitaires, reprise du titre à sa position après un redémarrage |
| **Programmation** | Horloges, grille de la semaine, règles de rotation, campagnes avec preuve de passage, génération automatique des jours à venir |
| **Studio** | Playlist, cartoucheur, pré-écoute au casque, éditeurs de cue et d'enchaînement, voice tracking, micro, console DHD |
| **Médiathèque** | Scan des dossiers, analyse de la sonie et des points de cue, recherche instantanée, ajout de fichiers depuis les postes |
| **Diffusion** | Icecast et SHOUTcast en MP3, AAC, Opus ou FLAC, métadonnées, piges, relevés SACEM, SABAM et SUISA |
| **Exploitation** | Plusieurs stations par serveur, administration web, droits par compte, double authentification, Prometheus, alertes Discord |

Vous venez de mAirList ? [L'import est prévu](docs/migration-mairlist.fr.md).

## En images

<table>
<tr>
<td width="50%"><img src="docs/images/programmation.png" alt="Programmation : le déroulé d'une journée, heure par heure"><p align="center"><b>Programmation</b></p></td>
<td width="50%"><img src="docs/images/mediatheque.png" alt="Médiathèque : dossiers, titres et fiche"><p align="center"><b>Médiathèque</b></p></td>
</tr>
<tr>
<td><img src="docs/images/cue.png" alt="Éditeur de cue : forme d'onde et marqueurs"><p align="center"><b>Éditeur de cue</b></p></td>
<td><img src="docs/images/cartoucheur.png" alt="Cartoucheur : cases de sons à lancer"><p align="center"><b>Cartoucheur</b></p></td>
</tr>
</table>

## Essayer en deux minutes

Le mode démonstration ouvre le poste sans serveur. Il faut le [SDK .NET 8](https://dotnet.microsoft.com/download/dotnet/8.0) et
[FFmpeg](https://ffmpeg.org/download.html).

```bash
git clone https://github.com/futurmedias-org/RadioPlayout.git
cd RadioPlayout
dotnet run --project src/Client/Radio.Client.Desktop -- --demo
```

L'antenne est simulée ; la pré-écoute et le cartoucheur jouent de vrais sons.

## Installer un serveur

Sur une machine avec Docker, depuis le dépôt cloné :

```bash
cd deploy/docker
cp .env.example .env          # mots de passe, nom de la station, dossier audio
docker compose up -d --build
```

Ouvrez `https://<machine>:8443/admin` et connectez-vous avec le compte `admin`. Le certificat est auto-signé : l'avertissement du navigateur est attendu.

Ensuite :

1. [Remplir la médiathèque](docs/guide/administration/mediatheque-serveur.fr.md)
2. [Installer les postes](docs/guide/antenne/installation-poste.fr.md)
3. [Mettre à l'antenne](docs/guide/administration/mise-en-antenne.fr.md), avec la liste de contrôle complète

Voir aussi l'[installation détaillée](docs/guide/administration/installation-serveur.fr.md) et le [déploiement sur Kubernetes](docs/kubernetes.fr.md) avec le chart Helm.

## Comment c'est fait

```mermaid
flowchart LR
  P["Postes<br>Windows, macOS"] <-->|"API, WebSocket"| S["Serveur d'antenne<br>Linux, conteneur"]
  W["Navigateur"] -->|"/admin"| S
  S --> D[("MariaDB")]
  S -->|FFmpeg| I["Icecast, SHOUTcast"] --> A["Auditeurs"]
```

Le serveur et le poste sont en C# et partagent le même moteur audio : l'antenne passe de l'un à l'autre sans changer de règles. L'[architecture](docs/architecture.fr.md)
détaille le tout.

<details>
<summary><b>Organisation du dépôt</b></summary>
<br>

| Dossier | Contenu |
|---|---|
| [`src/Shared`](src/Shared) | moteur audio, automation, contrat de l'API |
| [`src/Server`](src/Server) | serveur : programmation, diffusion, API, administration web |
| [`src/Client`](src/Client) | poste : application Avalonia |
| [`native`](native/radioaudio) | sortie audio native (miniaudio) |
| [`tests`](tests) | suites de tests |
| [`deploy`](deploy) | image Docker, Compose, chart Helm, tableau de bord Grafana |
| [`docs`](docs/README.fr.md) | guide, référence, décisions d'architecture |

</details>

## À savoir avant de se lancer

> [!IMPORTANT]
> Le projet est en version 0.x : une version mineure peut encore demander une adaptation.

- L'interface est en français. La documentation est en anglais, avec une version française de chaque page.
- Le poste existe pour Windows x64 et macOS Apple Silicon. Ses installateurs ne sont pas signés : le système avertit au premier lancement.
- Une seule instance du serveur tient une station : une mise à jour coupe l'antenne quelques secondes.
- Stereo Tool, s'il est utilisé, est un logiciel propriétaire à acquérir à part.

## Contribuer

Corrections, idées et retours d'antenne sont bienvenus.

- **Proposer un changement** : le [guide de contribution](CONTRIBUTING.fr.md)
- **Poser une question** : [où demander de l'aide](SUPPORT.fr.md)
- **Signaler une faille** : [en privé](SECURITY.fr.md), jamais dans un ticket public

## Licence

[GNU AGPL v3.0](LICENSE) ou ultérieure. Vous pouvez utiliser, modifier et redistribuer Radio Playout ; si vous en proposez une version modifiée à d'autres, même par le
réseau, vous devez en publier les sources. Les composants tiers gardent [leur licence](THIRD-PARTY-NOTICES.fr.md).
