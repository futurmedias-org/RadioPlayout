# Development

**English** · [Français](developpement.fr.md)

Build Radio Playout, run it on your machine, test it and follow the repository conventions. To find out where things are, read the
[architecture](architecture.md) first.

## Prerequisites

- **.NET 8 SDK**. If it is installed outside the usual folders (`~/.dotnet`, for example), also export `DOTNET_ROOT`: the Stereo Tool tests launch a .NET executable.
- **FFmpeg** in the `PATH`, or its path in `RADIO_FFMPEG`.
- **Docker**, only for the MariaDB tests and the server image.
- No C compiler: the binaries of the native audio library are in the repository ([rebuilding them](../native/radioaudio/README.md)).

The server can be developed on Linux, Windows or macOS. The client also builds and tests on Linux, but it is meant for Windows and macOS.

## Build

```bash
dotnet build RadioPlayout.sln
```

A warning is an error (`Directory.Build.props`).

## Run the client

```bash
dotnet run --project src/Client/Radio.Client.Desktop -- --demo     # demo, no server
dotnet run --project src/Client/Radio.Client.Desktop               # sign-in screen
```

| Option or variable | Effect |
|---|---|
| `--settings-dir <folder>` or `RADIO_SETTINGS_DIR` | stores the settings somewhere other than the profile |
| `RADIO_DEMO_MEDIA` | folder of sounds for the demo; otherwise, synthesized sounds |
| `RADIO_REDUCED_MOTION=1` | no animation |

In the demo, the air is simulated; the headphone preview and the cart wall play real sound.

## Run the server with SQLite

The quickest way, with no database to install. SQLite is for development and tests; in production, it is MariaDB.

```bash
export RADIO_DB_PROVIDER=sqlite RADIO_DB="Data Source=radio-dev.db" RADIO_Logging__Directory=off
alias rs='dotnet run --project src/Server/Radio.Server.Host --'

rs migrate
rs station add RADIO "Ma radio"
rs user add admin --password "a long password" --super
rs run RADIO
```

The administration is at `https://localhost:8443/admin` (self-signed certificate) and the API at the same address. To add music to it, see
[Server-side library](guide/administration/mediatheque-serveur.md). `rs` with no argument lists all the commands.

A SQLite database is created from the model, without migrations: after a schema change, delete the file and start again.

## Run the server with MariaDB

With Docker Compose, database and server together:

```bash
cd deploy/docker
cp .env.example .env        # then fill in the passwords and MEDIA_DIR
docker compose up -d --build
```

Or the server from the sources, on your own MariaDB 10.11 (from 11.6.2 on, with `innodb_snapshot_isolation=OFF`):

```bash
export RADIO_DB="Server=localhost;Port=3306;Database=radio;User=radio;Password=radio"
```

## Test

```bash
dotnet test RadioPlayout.sln
dotnet test tests/Radio.Server.Tests --filter "FullyQualifiedName~AirLock"
```

| Project | What it covers |
|---|---|
| `Radio.Tests` | audio engine, automation, encoders |
| `Radio.Server.Tests` | database, scheduling, API, administration |
| `Radio.Integration.Tests` | server and client together: taking the air, outages |
| `Radio.Client.Tests` | the client's ViewModels |
| `Radio.Client.Desktop.Tests` | the client's screens, rendered without a display |
| `Radio.Client.NativeAudio.Tests` | native audio, without a sound card |

`Radio.FakeStereoTool` is not a suite: it is a fake Stereo Tool that the tests launch.

| Variable | Effect |
|---|---|
| `RADIO_FFMPEG` | path of FFmpeg |
| `RADIO_TEST_MARIADB` | connection string of a **disposable** MariaDB for the tests that need one |
| `RADIO_NATIVE_AUDIO_HARDWARE=1` | also tries the real sound card |
| `RADIO_LIVE_SERVER` | client tests against a separately launched server ([how to](ux/poste-avalonia.md#checking-against-a-real-server)) |

Without `RADIO_TEST_MARIADB`, the MariaDB tests start a `mariadb:10.11` container. Without Docker, they are skipped
([ADR-0007](adr/0007-mariadb-tests-portable-ou-conteneur.md)).

A few tests measure durations and can fail on a very busy machine. Rerun them on their own before looking for a defect.

## Before opening a pull request

```bash
dotnet format whitespace RadioPlayout.sln
dotnet build RadioPlayout.sln -c Release
dotnet test tests/<the affected project> -c Release
helm lint --strict deploy/helm/radio-server     # if the chart changed
```

The CI (`.github/workflows/ci.yml`) redoes all of this with a real MariaDB, and runs only what the change affects (`tools/ci-scope.sh`):

| Change | What runs |
|---|---|
| Documentation | links, secrets, scripts, chart |
| Client | in addition: Linux and Windows build, client tests |
| Server, deployment | in addition: Linux build, engine and server tests, Docker image started with Compose |
| Shared code, solution, CI | everything |

Only one check is required to merge, "CI", which waits for all the others. macOS is checked after the merge (`macos.yml`), because GitHub often runs short of macOS machines;
for a change to the native audio or the macOS packages, a maintainer runs it by hand on the branch.

The client tests are split into four parts, two per job. When one becomes noticeably longer than the others, redo the durations from the `.trx` files of the run (`tests-client-*` artifacts):

```bash
sh tools/ci-test-parts.sh durations *.trx > tests/Radio.Client.Desktop.Tests/ci-durees.txt
```

## Add a migration

1. Change the entities and `RadioDbContext` in `src/Server/Radio.Server.Data`.
2. Create the migration, with a name that says the change:

   ```bash
   dotnet tool restore
   dotnet ef migrations add AddExample --project src/Server/Radio.Server.Data --output-dir Migrations/MariaDb
   ```

3. Review the generated file, then run the MariaDB tests. `Schema_matches_the_model_after_migration` fails if the model and the migrations differ.

A published migration is never edited: add another one.

## Change the API

An addition that older clients can ignore raises the minor version of the contract (`ContractVersion`, in `Radio.Contracts`). The exchanged types are in
`Radio.Contracts` and are added to `ClientApiJson` on the client side. Describe the change in [api.md](api.md).

## Conventions

- **Code comments**: in French, without accents. They say why, not what the line does.
- **Documentation, pull request titles, commits, CI**: in English; every documentation page has a French version, `page.fr.md`.
- **Displayed texts** (interface, errors, log): in French, with all accents, using the words of the [vocabulary](ux/vocabulaire.md).
- **Names** of classes, methods and tests: in English.
- **Audio thread**: no allocation, no lock, no I/O ([rules](../src/Shared/Radio.Audio/ARCHITECTURE.md)).
- **Version**: a single one, in `Directory.Build.props`, for the server, the client, the image and the chart. A `vX.Y.Z` tag overrides it.
- **A decision that commits the future**: write an [ADR](adr/README.md).
- **Client screen**: follow the [interface principles](ux/PRINCIPES.md) and the [code layout](ux/poste-avalonia.md).
