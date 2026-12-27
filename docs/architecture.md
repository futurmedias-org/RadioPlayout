# Architecture

**English** · [Français](architecture.fr.md)

Radio Playout has two programs: a Linux **server** that holds the air 24 hours a day, and a **studio app** (Windows, macOS) that controls it, or plays the air itself from a
studio. Both contain the same audio engine and the same automation engine: when the air passes from one to the other, the rules do not change.

## Overview

```mermaid
flowchart LR
  subgraph Poste["Studio app (Avalonia)"]
    UI["Screens and ViewModels"]
    PE["Shared engine"]
    CS["Sound card"]
    UI --> PE --> CS
  end
  subgraph Serveur["radio-server"]
    API["HTTP API, WebSocket, /admin"]
    SE["Shared engine"]
    PG["Scheduling"]
    ENC["Encoders, air checks"]
    API --> SE
    PG --> SE --> ENC
  end
  DB[("MariaDB")]
  ICE["Icecast / Shoutcast"]
  UI <-->|"REST, WebSocket"| API
  API --> DB
  PG --> DB
  SE --> DB
  ENC -->|FFmpeg| ICE
```

## The projects

| Project | Role | Depends on |
|---|---|---|
| **`src/Shared`** | | |
| `Radio.Audio` | audio engine: players, mix buses, fades, FFmpeg decoding, taps | nothing |
| `Radio.Contracts` | types exchanged between server and studio app, permission catalog | nothing |
| `Radio.Automation` | playlist, segues, fixed times, modes, cart wall, actions | `Audio`, `Contracts` |
| **`src/Server`** | | |
| `Radio.Server.Data` | EF Core entities and migrations, library scan | `Audio`, `Contracts` |
| `Radio.Server.Encoders` | encoders, Icecast and Shoutcast output, Stereo Tool, air-check recordings | `Audio`, `Contracts` |
| `Radio.Server.Core` | a station's air, lock, scheduling, alerts, mAirList migration | `Automation`, `Data`, `Encoders` |
| `Radio.Server.Api` | API, WebSocket, web administration, station hosting | `Core` |
| `Radio.Server.Host` | the `radio-server` executable: `run` and all the commands | `Data`, `Core`, `Api` |
| **`src/Client`** | | |
| `Radio.Client.Core` | API client, session, settings, file cache, local studio mode | `Automation` |
| `Radio.Client.NativeAudio` | WASAPI and Core Audio through miniaudio (`native/radioaudio`) | `Audio` |
| `Radio.Client.Audio` | ASIO and fallback decoder on Windows (NAudio) | `Audio` |
| `Radio.Client.Presentation` | ViewModels, with no UI framework | `Audio`, `Client.Core` |
| `Radio.Client.Desktop` | Avalonia application | `Presentation`, `NativeAudio`, `Client.Audio` |

The studio app and the server never reference each other: they share only `src/Shared`.

## The audio engine

`AudioEngine` opens one output per `IAudioBackend` and runs buses (`MixBus`) fed by players. Three contexts are never mixed:

- **control** (interface, API, automation) sends commands;
- **one decoder per player** reads the file with FFmpeg and fills a buffer;
- the **audio thread** mixes: no allocation, no lock, no I/O.

The details and the rules to follow are in [`Radio.Audio/ARCHITECTURE.md`](../src/Shared/Radio.Audio/ARCHITECTURE.md). Above it, `AutomationEngine` decides what goes out and
when.

The server has no sound card: its output is a software clock (`NullAudioBackend`) that renders the bus in real time
([ADR-0005](adr/0005-sortie-logicielle-horloge-serveur.md)).

## The sound path on the server

```mermaid
flowchart LR
  F["Files"] -->|FFmpeg| P["Players"] --> B["Air bus"]
  B -->|tap| R["Signal router"]
  R -->|raw| E["FFmpeg encoders"]
  R --> ST["Stereo Tool (optional)"] -->|processed| E
  E --> I["Icecast / Shoutcast"]
  B -->|tap| L["Air checks, one file per hour"]
  B -->|tap| S["Levels, silence detection"]
```

A tap (`BusTap`) copies the sound from the bus without ever delaying it: a blocked encoder or a slow disk loses its own blocks, and the air carries on. Each output chooses
the raw or the processed signal. The [fallback stream](kubernetes.md#fallback-stream) (`radio-server secours`) runs in a separate process and covers a server restart.

## Who holds the air

A station has only one holder at a time, recorded in the database with a lease (`AirLockService`):

- by default, the **server** plays, and the studio apps control it remotely;
- a studio app in **local studio mode** takes the lock and plays on its sound card; the server goes on standby and follows;
- if the studio app stops renewing its lease (5 seconds by default), the server takes the air back;
- taking the air from **another studio** requires a forced take, reserved to a permission and recorded in the log.

On the studio app side, `RemoteAirController` and `LocalAirController` are the two ways of running the same command. See
[ADR-0008](adr/0008-automation-partagee-et-verrou-antenne.md).

## The studio app and the server

- **REST** under `/api` to read, change and command. The `X-Radio-Contract` header carries the contract version.
- **WebSocket** `/ws/stations/{code}` for the air state and the changes made by the other studio apps.
- The server checks every permission; the studio app only greys out what would be refused ([ADR-0059](adr/0059-droits-par-compte.md)).
- The **web administration** (`/admin`, Razor pages) is served by the same process and is not part of the contract.

The details are in [API](api.md).

## Scheduling

The weekly grid assigns a clock to each hour of the week. `LogGenerator` draws a day's LOG from it, with the rotation rules; `LogLoader` loads the upcoming hours into the
air's playlist. See [The automation engine](guide/reference/automation.md) and [ADR-0011](adr/0011-programmation-musicale.md).

## Several stations

One process holds one station (`run RADIO`) or all of them (`run --all`). Each station has its own `StationHost`: separate engine, encoders and air-check recordings
([ADR-0049](adr/0049-hebergement-multi-stations.md)).
