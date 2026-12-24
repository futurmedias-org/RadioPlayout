<div align="center">

<img src="docs/images/banniere.png" alt="Radio Playout" width="100%">

### Open-source radio automation, from the studio to the air

A server keeps the station on air around the clock.<br>Studio apps for Windows and macOS control it, or play the station live themselves.

[![CI](https://img.shields.io/github/actions/workflow/status/futurmedias-org/RadioPlayout/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/futurmedias-org/RadioPlayout/actions/workflows/ci.yml)
[![License: AGPL v3](https://img.shields.io/badge/license-AGPL--3.0-22c3e6?style=flat-square)](LICENSE)
[![.NET 8](https://img.shields.io/badge/.NET-8-512bd4?style=flat-square)](global.json)
[![Contributions welcome](https://img.shields.io/badge/contributions-welcome-2ea043?style=flat-square)](CONTRIBUTING.md)

[Français](README.md) · **English**

[Try it](#try-it-in-two-minutes) · [Install](#install-a-server) · [Documentation (French)](docs/README.md) · [Contribute](#contributing) · [Releases](https://github.com/futurmedias-org/RadioPlayout/releases)

</div>

<br>

<img src="docs/images/antenne.png" alt="The on-air screen: playlist, current and next tracks with their waveforms">

> [!NOTE]
> The user interface and the documentation are in French. Issues and pull requests in English are welcome.

## Three ways to run the station

Switch modes at any time, with no break in the audio.

| Mode | Who starts the next track | Best for |
|---|---|---|
| **AUTO** | the automation, at the mix point | nights, weekends, any unattended slot |
| **ASSIST** | the presenter, from a prepared playlist | a presented show |
| **LIVE** | the presenter, in any order | live broadcasts, interviews |

## Features

| | |
|---|---|
| **On air** | To-the-second fixed times, ad breaks, tracks that resume where they were after a restart |
| **Scheduling** | Clocks, weekly grid, rotation rules, ad campaigns with proof of airing, automatic generation of the days ahead |
| **Studio** | Playlist, cart wall, headphone preview, cue and segue editors, voice tracking, microphone, DHD consoles |
| **Library** | Folder scanning, loudness and cue-point analysis, instant search, uploads from the studio |
| **Streaming** | Icecast and SHOUTcast in MP3, AAC, Opus or FLAC, metadata, air-check recordings, SACEM, SABAM and SUISA reports |
| **Operations** | Several stations per server, web administration, per-account permissions, two-factor authentication, Prometheus, Discord alerts |

Coming from mAirList? [There is an importer](docs/migration-mairlist.md).

## Screenshots

<table>
<tr>
<td width="50%"><img src="docs/images/programmation.png" alt="Scheduling: a day's running order, hour by hour"><p align="center"><b>Scheduling</b></p></td>
<td width="50%"><img src="docs/images/mediatheque.png" alt="Library: folders, tracks and track details"><p align="center"><b>Library</b></p></td>
</tr>
<tr>
<td><img src="docs/images/cue.png" alt="Cue editor: waveform and markers"><p align="center"><b>Cue editor</b></p></td>
<td><img src="docs/images/cartoucheur.png" alt="Cart wall: sounds ready to fire"><p align="center"><b>Cart wall</b></p></td>
</tr>
</table>

## Try it in two minutes

Demo mode opens the studio app without a server. You need the [.NET 8 SDK](https://dotnet.microsoft.com/download/dotnet/8.0) and
[FFmpeg](https://ffmpeg.org/download.html).

```bash
git clone https://github.com/futurmedias-org/RadioPlayout.git
cd RadioPlayout
dotnet run --project src/Client/Radio.Client.Desktop -- --demo
```

The on-air output is simulated; preview and the cart wall play real audio.

## Install a server

On a machine with Docker, from the cloned repository:

```bash
cd deploy/docker
cp .env.example .env          # passwords, station name, audio folder
docker compose up -d --build
```

Open `https://<machine>:8443/admin` and sign in as `admin`. The certificate is self-signed, so expect a browser warning.

Next steps (in French):

1. [Fill the library](docs/guide/administration/mediatheque-serveur.md)
2. [Install the studio apps](docs/guide/antenne/installation-poste.md)
3. [Go on air](docs/guide/administration/mise-en-antenne.md), with the full checklist

See also the [detailed installation](docs/guide/administration/installation-serveur.md) and the [Kubernetes deployment](docs/kubernetes.md) with the Helm chart.

## How it is built

```mermaid
flowchart LR
  P["Studio apps<br>Windows, macOS"] <-->|"API, WebSocket"| S["Playout server<br>Linux, container"]
  W["Browser"] -->|"/admin"| S
  S --> D[("MariaDB")]
  S -->|FFmpeg| I["Icecast, SHOUTcast"] --> A["Listeners"]
```

The server and the studio app are written in C# and share one audio engine, so the station can move from one to the other under the same rules. The
[architecture](docs/architecture.md) page has the details.

<details>
<summary><b>Repository layout</b></summary>
<br>

| Folder | Contents |
|---|---|
| [`src/Shared`](src/Shared) | audio engine, automation, API contract |
| [`src/Server`](src/Server) | server: scheduling, streaming, API, web administration |
| [`src/Client`](src/Client) | studio app, built with Avalonia |
| [`native`](native/radioaudio) | native audio output (miniaudio) |
| [`tests`](tests) | test suites |
| [`deploy`](deploy) | Docker image, Compose, Helm chart, Grafana dashboard |
| [`docs`](docs/README.md) | guide, reference, architecture decisions |

</details>

## Before you start

> [!IMPORTANT]
> The project is at version 0.x: a minor release may still require you to adapt your setup.

- The studio app runs on Windows x64 and Apple Silicon Macs. Its installers are not signed, so the system warns on first launch.
- A station runs on a single server instance: an update takes it off air for a few seconds.
- Stereo Tool, if you use it, is proprietary software you must obtain separately.

## Contributing

Fixes, ideas and feedback from real stations are welcome.

- **Propose a change**: read the [contribution guide](CONTRIBUTING.md) (French). In short: fork, create a branch, run `dotnet format whitespace RadioPlayout.sln` and the
  tests, then open a pull request. The `CI` check must pass.
- **Ask a question**: see [where to get help](SUPPORT.md)
- **Report a vulnerability**: [privately](SECURITY.md), never in a public issue

## License

[GNU AGPL v3.0](LICENSE) or later. You may use, modify and redistribute Radio Playout; if you offer a modified version to others, even over a network, you must publish its
source. Third-party components keep [their own licenses](THIRD-PARTY-NOTICES.md).
