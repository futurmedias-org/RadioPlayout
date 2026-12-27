# Third-party components

**English** · [Français](THIRD-PARTY-NOTICES.fr.md)

Radio Playout, itself under [AGPL-3.0](LICENSE), relies on the components below. Each one keeps its own license; this file lists them and does
not replace them. The full license texts come with each package (NuGet, Debian) or are on the project's website.

Versions from `src/**/*.csproj` and `deploy/docker/Dockerfile`. Keep this file up to date whenever a dependency changes
(`dotnet list <project> package --include-transitive`).

## .NET packages shipped with the server

Copied as separate assemblies into the published output (`dotnet publish`) and the image.

| Package | Version | License | Project |
|---|---|---|---|
| .NET 8 and ASP.NET Core 8 (runtime of the image `mcr.microsoft.com/dotnet/aspnet:8.0`) | 8.0 | MIT | https://github.com/dotnet |
| Microsoft.EntityFrameworkCore, .Relational, .Sqlite, .Sqlite.Core, .Abstractions, .Analyzers | 8.0.33 | MIT | https://github.com/dotnet/efcore |
| Microsoft.Data.Sqlite.Core | 8.0.33 | MIT | https://github.com/dotnet/efcore |
| Microsoft.Extensions.* (Caching, Configuration, DependencyInjection, DependencyModel, Logging, Options, Primitives) | 8.0.x | MIT | https://github.com/dotnet/runtime |
| System.IO.Ports (and its `runtime.*.runtime.native.System.IO.Ports` packages) | 8.0.0 | MIT | https://github.com/dotnet/runtime |
| System.Memory | 4.5.3 | MIT | https://github.com/dotnet/runtime |
| **AWSSDK.S3**, AWSSDK.Core (S3 storage client for air-check recordings, ADR-0057) | 4.0.104.10, 4.0.102.18 | Apache-2.0 | https://github.com/aws/aws-sdk-net |
| Pomelo.EntityFrameworkCore.MySql | 8.0.3 | MIT | https://github.com/PomeloFoundation/Pomelo.EntityFrameworkCore.MySql |
| QRCoder (enrollment QR code, ADR-0056) | 1.8.1 | MIT | https://github.com/Shane32/QRCoder |
| MySqlConnector | 2.6.2 | MIT | https://github.com/mysql-net/MySqlConnector |
| SQLitePCLRaw.core, .bundle_e_sqlite3, .provider.e_sqlite3, .lib.e_sqlite3 | 2.1.13 | Apache-2.0 (native SQLite library: public domain) | https://github.com/ericsink/SQLitePCL.raw |
| Serilog | 4.1.0 | Apache-2.0 | https://github.com/serilog/serilog |
| Serilog.Extensions.Logging | 8.0.0 | Apache-2.0 | https://github.com/serilog/serilog-extensions-logging |
| Serilog.Sinks.Console | 6.0.0 | Apache-2.0 | https://github.com/serilog/serilog-sinks-console |
| Serilog.Sinks.File | 6.0.0 | Apache-2.0 | https://github.com/serilog/serilog-sinks-file |
| TagLibSharp | 2.3.0 | **LGPL-2.1** | https://github.com/mono/taglib-sharp |

TagLibSharp (audio tag reading) is under LGPL-2.1: it is shipped unmodified as a separate assembly (`TagLibSharp.dll`), loaded dynamically, and
can be replaced by a compatible version without recompiling the server. Its sources are published by the project.

## .NET packages shipped with the studio app

| Package | Version | License | Project |
|---|---|---|---|
| .NET 8 (runtime, self-contained or Native AOT) | 8.0 | MIT | https://github.com/dotnet |
| Avalonia, .Desktop, .Themes.Fluent and their platform packages | 11.3.22 | MIT | https://github.com/AvaloniaUI/Avalonia |
| Avalonia.Controls.DataGrid | 11.3.13 | MIT | https://github.com/AvaloniaUI/Avalonia.Controls.DataGrid |
| Avalonia.Angle.Windows.Natives (ANGLE) | 2.1.25547 | BSD-3-Clause | https://github.com/AvaloniaUI/angle |
| MicroCom.Runtime | 0.11.0 | MIT | https://github.com/kekekeks/MicroCom |
| SkiaSharp, HarfBuzzSharp and their native libraries | 2.88.9, 8.3.1.1 | MIT (Skia: BSD-3-Clause; HarfBuzz: MIT) | https://github.com/mono/SkiaSharp |
| Tmds.DBus.Protocol | 0.21.3 | MIT | https://github.com/tmds/Tmds.DBus |
| CommunityToolkit.Mvvm | 8.3.2 | MIT | https://github.com/CommunityToolkit/dotnet |
| Microsoft.Extensions.DependencyInjection, .Logging.Abstractions, System.IO.Ports, System.IO.Pipelines | 8.0.x | MIT | https://github.com/dotnet/runtime |
| NAudio (ASIO and fallback decoder on Windows) | 2.2.1 | MIT | https://github.com/naudio/NAudio |
| Velopack (installer and updates) | 1.2.158 | MIT | https://github.com/velopack/velopack |

## Native code of the studio app

| Component | License | Delivery |
|---|---|---|
| **miniaudio** (David Reid) | Public domain or MIT-0, at your choice | Compiled into `radioaudio` (`native/radioaudio`), text included: [LICENSE-miniaudio.txt](native/radioaudio/LICENSE-miniaudio.txt). |

## Rust version

The Rust libraries shipped with the server and the studio app have their own list: [rust/THIRD-PARTY-NOTICES.md](rust/THIRD-PARTY-NOTICES.md).

Code taken from other projects and ported to Rust:

| Origin | License | Use |
|---|---|---|
| Avalonia 11.3.22 (AvaloniaUI OÜ) | MIT | Fluent theme, copied unchanged, and layout, styling and drawing algorithms ported to Rust in `radio-ui`: [licence.md](rust/crates/radio-ui/theme/fluent/licence.md). |
| NAudio (Mark Heath) | MIT | WAV / AIFF reading, conversions and ASIO of `radio-client-audio`, ported to Rust: [LICENSE-NAudio.txt](rust/crates/radio-client-audio/LICENSE-NAudio.txt). |
| WDL Resampler (Cockos) | zlib | Resampler, ported from the C# version in NAudio; notice at the top of the file. |

## .NET packages of the tests (not shipped)

| Package | Version | License |
|---|---|---|
| xunit, xunit.runner.visualstudio | 2.9.2, 2.8.2 | Apache-2.0 |
| Xunit.SkippableFact | 1.4.13 | MS-PL |
| FluentAssertions | 6.12.1 | Apache-2.0 |
| Microsoft.NET.Test.Sdk | 17.11.1 | MIT |
| Avalonia.Headless.XUnit | 11.3.22 | MIT |
| Testcontainers.MariaDb | 4.16.0 | MIT |
| Microsoft.EntityFrameworkCore.Design, dotnet-ef tool | 8.0.33 | MIT |

## External programs

| Component | License | Delivery |
|---|---|---|
| **FFmpeg** (`ffmpeg`, decoding, analysis, encoders, air-check recorder) | LGPL-2.1-or-later; the Debian `ffmpeg` package is built with `--enable-gpl`, so that binary falls under GPL-2.0-or-later (`ffmpeg -version` shows the configuration) | **Separate program**, run as a subprocess (ADR-0003), never linked to the program. In the image: Debian bookworm package, sources available through the Debian source packages. Outside the image: the system's own (`RADIO_FFMPEG`). In the studio app packages: LGPL build ([BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds) on Windows, `tools/ffmpeg/build-macos.sh` on macOS), license text included. |
| **Stereo Tool** (`stereo_tool_cmd`, Thimeo) | **Proprietary** | **Never shipped**: binary and license supplied by the operator (build argument `STEREOTOOL_CMD_URL`, `Dockerfile.stereotool` or a chart volume). An image that contains it may only be published to a private registry. The license is uploaded from a studio app and stays on the data volume. |
| **MariaDB** 10.11 (official `mariadb` image) | GPL-2.0 | Separate service (Compose, Helm chart) or an existing database; the server connects to it over the network with MySqlConnector (MIT), and no MariaDB component is linked to the server. |
| **Icecast** 2.4 (`libretime/icecast` image, optional) | GPL-2.0 | Separate container, for a monitoring mount point; never required. |
| Base image `mcr.microsoft.com/dotnet/aspnet:8.0-bookworm-slim`, Debian packages (`tzdata`, `util-linux`, `coreutils`…) | Licenses of each Debian package (`/usr/share/doc/*/copyright` in the image) | Image layers. |

## Fonts, images, sounds

The studio app embeds these fonts and icons (`src/Client/Radio.Client.Desktop/Design/Fonts` and `Design/Icons`, licenses included). The web
administration (`/admin`, ADR-0044) embeds the same ones as resources of `Radio.Server.Api`; the server serves them itself (no CDN).

| Component | Version | License | Delivery |
|---|---|---|---|
| **Inter** (Regular, SemiBold), The Inter Project Authors | 4.1 | SIL Open Font License 1.1 | `src/Server/Radio.Server.Api/Admin/Assets/Inter-*.ttf`, license included `OFL-Inter.txt`, served under `/admin/assets/`. |
| **JetBrains Mono** (Regular, SemiBold), The JetBrains Mono Project Authors | 2.304 | SIL Open Font License 1.1 | `JetBrainsMono-*.ttf`, license included `OFL-JetBrainsMono.txt`, same folder. |
| **Lucide** (31 icon paths: gauge, antenna, user, settings, sparkles, music list, download, sun, moon…), Lucide Contributors | same as the studio app | ISC | SVG paths copied into `src/Server/Radio.Server.Api/Admin/Ui.cs`, rendered as inline SVG; license included `Admin/Assets/LICENSE-Lucide.txt`, served under `/admin/assets/`. |

No third-party image or sound. The audio test files are generated by the tests (FFmpeg).
