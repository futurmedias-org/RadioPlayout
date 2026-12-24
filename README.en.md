<div align="center">

# Radio Playout

**Open-source radio automation, from the studio to the air.**

A server keeps the station on air around the clock. Studio apps for Windows and macOS control it, or play the station live themselves.

[![CI](https://github.com/futurmedias-org/RadioPlayout/actions/workflows/ci.yml/badge.svg)](https://github.com/futurmedias-org/RadioPlayout/actions/workflows/ci.yml)
[![License: AGPL v3](https://img.shields.io/badge/license-AGPL--3.0-blue)](LICENSE)

[Français](README.md) · [Documentation (French)](docs/README.md) · [Releases](https://github.com/futurmedias-org/RadioPlayout/releases)

<img src="docs/images/antenne.png" alt="The on-air screen: playlist, current and next tracks with their waveforms" width="900">

</div>

> The user interface and the documentation are in French. Issues and pull requests in English are welcome.

## Features

- **On air**: AUTO, ASSIST and LIVE modes, mix-point segues, to-the-second fixed times, ad breaks, and tracks that resume where they were after a restart.
- **Scheduling**: clocks, weekly grid, sequences, rotation rules, ad campaigns with proof of airing, automatic generation of the days ahead.
- **Studio**: playlist, cart wall, headphone preview, cue and segue editors, voice tracking, live microphone, DHD console support.
- **Library**: folder scanning, automatic analysis (loudness, cue-in and cue-out points), instant search, uploads from the studio.
- **Streaming**: Icecast and SHOUTcast in MP3, AAC, Opus or FLAC, metadata, air-check recordings, rights reports (SACEM, SABAM, SUISA).
- **Operations**: several stations per server, web administration, per-account permissions, two-factor authentication, Prometheus metrics, Discord alerts, mAirList import.

## Try the studio app without a server

With the [.NET 8 SDK](https://dotnet.microsoft.com/download/dotnet/8.0) and [FFmpeg](https://ffmpeg.org/download.html):

```bash
git clone https://github.com/futurmedias-org/RadioPlayout.git
cd RadioPlayout
dotnet run --project src/Client/Radio.Client.Desktop -- --demo
```

## Install a server

On a machine with Docker:

```bash
cd deploy/docker
cp .env.example .env          # passwords, station name, audio folder
docker compose up -d --build
```

Then open `https://<machine>:8443/admin` and sign in as `admin`. The certificate is self-signed, so expect a browser warning. For production, there is a
[Helm chart](docs/kubernetes.md).

## How it is built

The server and the studio app are written in C# and share one audio engine. The server stores everything in MariaDB and decodes and encodes with FFmpeg. The studio app uses
Avalonia. See the [architecture](docs/architecture.md) (French, with diagrams).

## Contributing

Read the [contribution guide](CONTRIBUTING.md) (French). In short: fork, create a branch, run `dotnet format whitespace RadioPlayout.sln` and the tests, then open a pull
request. The `CI` check must pass. Report security issues [privately](SECURITY.md).

## License

[GNU Affero General Public License v3.0](LICENSE) or later. If you offer a modified version to others, even over a network, you must publish its source.
Third-party components keep their own licenses: [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
