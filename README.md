<div align="center">

# Radio Playout

**L'automation radio libre, du studio à l'antenne.**

Un serveur tient l'antenne 24 h sur 24. Des postes, sous Windows et macOS, la pilotent ou la jouent en direct.

[![CI](https://github.com/futurmedias-org/RadioPlayout/actions/workflows/ci.yml/badge.svg)](https://github.com/futurmedias-org/RadioPlayout/actions/workflows/ci.yml)
[![CodeQL](https://github.com/futurmedias-org/RadioPlayout/actions/workflows/codeql.yml/badge.svg)](https://github.com/futurmedias-org/RadioPlayout/actions/workflows/codeql.yml)
[![Licence : AGPL v3](https://img.shields.io/badge/licence-AGPL--3.0-blue)](LICENSE)
[![.NET 8](https://img.shields.io/badge/.NET-8-512bd4)](global.json)

[English](README.en.md) · [Documentation](docs/README.md) · [Contribuer](CONTRIBUTING.md) · [Versions](https://github.com/futurmedias-org/RadioPlayout/releases)

<img src="docs/images/antenne.png" alt="L'écran Antenne du poste : playlist, titre à l'antenne et titre suivant avec leurs formes d'onde" width="900">

</div>

## Ce qu'il fait

- **Antenne** : trois modes, AUTO, ASSIST et LIVE ; enchaînements au point de mix, heures fixes à la seconde, écrans publicitaires, reprise du titre à sa position après un
  redémarrage.
- **Programmation** : horloges, grille de la semaine, séquences, règles de rotation, campagnes avec preuve de passage, génération automatique des jours à venir.
- **Studio** : playlist, cartoucheur, pré-écoute au casque, éditeurs de points de cue et d'enchaînement, voice tracking, micro à l'antenne, console DHD.
- **Médiathèque** : scan des dossiers, analyse automatique (sonie, points d'entrée et de sortie), recherche instantanée, ajout de fichiers depuis les postes.
- **Diffusion** : Icecast et SHOUTcast en MP3, AAC, Opus ou FLAC, métadonnées, piges, relevés de droits (SACEM, SABAM, SUISA).
- **Exploitation** : plusieurs stations par serveur, administration web, droits par compte, double authentification, métriques Prometheus, alertes Discord,
  import depuis mAirList.

<table>
<tr>
<td width="50%"><img src="docs/images/programmation.png" alt="Programmation : le déroulé d'une journée, heure par heure"><br><sub>Programmation</sub></td>
<td width="50%"><img src="docs/images/mediatheque.png" alt="Médiathèque : dossiers, titres et fiche"><br><sub>Médiathèque</sub></td>
</tr>
<tr>
<td><img src="docs/images/cue.png" alt="Éditeur de cue : forme d'onde et marqueurs"><br><sub>Éditeur de cue</sub></td>
<td><img src="docs/images/cartoucheur.png" alt="Cartoucheur : cases de sons à lancer"><br><sub>Cartoucheur</sub></td>
</tr>
</table>

## Essayer le poste, sans serveur

Avec le [SDK .NET 8](https://dotnet.microsoft.com/download/dotnet/8.0) et [FFmpeg](https://ffmpeg.org/download.html) :

```bash
git clone https://github.com/futurmedias-org/RadioPlayout.git
cd RadioPlayout
dotnet run --project src/Client/Radio.Client.Desktop -- --demo
```

L'antenne est simulée ; la pré-écoute et le cartoucheur jouent de vrais sons.

## Installer un serveur

Sur une machine avec Docker :

```bash
cd deploy/docker
cp .env.example .env          # mots de passe, nom de la station, dossier audio
docker compose up -d --build
```

Ouvrir ensuite `https://<machine>:8443/admin` et se connecter avec le compte `admin`. Le certificat est auto-signé : l'avertissement du navigateur est attendu.

La suite est dans la documentation :

1. [Installer le serveur](docs/guide/administration/installation-serveur.md), ou le [déployer sur Kubernetes](docs/kubernetes.md) avec le chart Helm
2. [Remplir la médiathèque](docs/guide/administration/mediatheque-serveur.md)
3. [Installer les postes](docs/guide/antenne/installation-poste.md)
4. [Mettre à l'antenne](docs/guide/administration/mise-en-antenne.md) : la liste de contrôle complète

## Comment c'est fait

```mermaid
flowchart LR
  P["Postes<br>Windows, macOS"] <-->|"API, WebSocket"| S["Serveur d'antenne<br>Linux, conteneur"]
  W["Navigateur"] -->|"/admin"| S
  S --> D[("MariaDB")]
  S -->|FFmpeg| I["Icecast, SHOUTcast"] --> A["Auditeurs"]
```

Le serveur et le poste sont en C# et partagent le même moteur audio : l'antenne passe de l'un à l'autre sans changer de règles.

| Dossier | Contenu |
|---|---|
| [`src/Shared`](src/Shared) | moteur audio, automation, contrat de l'API |
| [`src/Server`](src/Server) | serveur : programmation, diffusion, API, administration web |
| [`src/Client`](src/Client) | poste : application Avalonia |
| [`native`](native/radioaudio) | sortie audio native (miniaudio) |
| [`tests`](tests) | suites de tests |
| [`deploy`](deploy) | image Docker, Compose, chart Helm, tableau de bord Grafana |
| [`docs`](docs/README.md) | guide, référence, décisions d'architecture |

Pour aller plus loin : [l'architecture](docs/architecture.md).

## Où en est le projet

Le projet est en version 0.x : il tient de vraies antennes, mais une version mineure peut encore demander une adaptation. À savoir avant de se lancer :

- l'interface et la documentation sont en français ;
- le poste existe pour Windows x64 et macOS Apple Silicon ;
- ses installateurs ne sont pas signés : le système avertit au premier lancement ;
- une seule instance du serveur tient une station : une mise à jour coupe l'antenne quelques secondes ;
- Stereo Tool, s'il est utilisé, est un logiciel propriétaire à acquérir à part.

## Contribuer

Les corrections, les idées et les retours d'antenne sont bienvenus. Le [guide de contribution](CONTRIBUTING.md) explique comment proposer un changement ; pour une
question, voir [où demander de l'aide](SUPPORT.md). Une faille de sécurité se signale [en privé](SECURITY.md).

## Licence

[GNU Affero General Public License v3.0](LICENSE) ou ultérieure. Vous pouvez utiliser, modifier et redistribuer Radio Playout ; si vous en proposez une version modifiée à
d'autres, même par le réseau, vous devez en publier les sources. Les composants tiers gardent leur licence : [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
