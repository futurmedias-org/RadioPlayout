# Composants tiers

[English](THIRD-PARTY-NOTICES.md) · **Français**

Radio Playout, lui-même sous [AGPL-3.0](LICENSE), s'appuie sur les composants ci-dessous. Chacun reste sous sa propre licence ; ce fichier
les recense, il ne les remplace pas. Les textes de licence complets sont livrés avec chaque paquet (NuGet, Debian) ou sur le site de son projet.

Versions de `src/**/*.csproj` et de `deploy/docker/Dockerfile`. À tenir à jour à chaque changement de dépendance
(`dotnet list <projet> package --include-transitive`).

## Paquets .NET livrés avec le serveur

Copiés comme assemblages séparés dans la publication (`dotnet publish`) et dans l'image.

| Paquet | Version | Licence | Projet |
|---|---|---|---|
| .NET 8 et ASP.NET Core 8 (runtime de l'image `mcr.microsoft.com/dotnet/aspnet:8.0`) | 8.0 | MIT | https://github.com/dotnet |
| Microsoft.EntityFrameworkCore, .Relational, .Sqlite, .Sqlite.Core, .Abstractions, .Analyzers | 8.0.33 | MIT | https://github.com/dotnet/efcore |
| Microsoft.Data.Sqlite.Core | 8.0.33 | MIT | https://github.com/dotnet/efcore |
| Microsoft.Extensions.* (Caching, Configuration, DependencyInjection, DependencyModel, Logging, Options, Primitives) | 8.0.x | MIT | https://github.com/dotnet/runtime |
| System.IO.Ports (et ses paquets `runtime.*.runtime.native.System.IO.Ports`) | 8.0.0 | MIT | https://github.com/dotnet/runtime |
| System.Memory | 4.5.3 | MIT | https://github.com/dotnet/runtime |
| **AWSSDK.S3**, AWSSDK.Core (client du stockage S3 des piges, ADR-0057) | 4.0.104.10, 4.0.102.18 | Apache-2.0 | https://github.com/aws/aws-sdk-net |
| Pomelo.EntityFrameworkCore.MySql | 8.0.3 | MIT | https://github.com/PomeloFoundation/Pomelo.EntityFrameworkCore.MySql |
| QRCoder (QR code de l'enrôlement, ADR-0056) | 1.8.1 | MIT | https://github.com/Shane32/QRCoder |
| MySqlConnector | 2.6.2 | MIT | https://github.com/mysql-net/MySqlConnector |
| SQLitePCLRaw.core, .bundle_e_sqlite3, .provider.e_sqlite3, .lib.e_sqlite3 | 2.1.13 | Apache-2.0 (bibliothèque native SQLite : domaine public) | https://github.com/ericsink/SQLitePCL.raw |
| Serilog | 4.1.0 | Apache-2.0 | https://github.com/serilog/serilog |
| Serilog.Extensions.Logging | 8.0.0 | Apache-2.0 | https://github.com/serilog/serilog-extensions-logging |
| Serilog.Sinks.Console | 6.0.0 | Apache-2.0 | https://github.com/serilog/serilog-sinks-console |
| Serilog.Sinks.File | 6.0.0 | Apache-2.0 | https://github.com/serilog/serilog-sinks-file |
| TagLibSharp | 2.3.0 | **LGPL-2.1** | https://github.com/mono/taglib-sharp |

TagLibSharp (lecture des tags audio) est sous LGPL-2.1 : il est livré tel quel comme assemblage séparé (`TagLibSharp.dll`), chargé
dynamiquement, et peut être remplacé par une version compatible sans recompiler le serveur. Ses sources sont publiées par le projet.

## Paquets .NET livrés avec le poste

| Paquet | Version | Licence | Projet |
|---|---|---|---|
| .NET 8 (runtime, publication auto-contenue ou Native AOT) | 8.0 | MIT | https://github.com/dotnet |
| Avalonia, .Desktop, .Themes.Fluent et leurs paquets de plateforme | 11.3.22 | MIT | https://github.com/AvaloniaUI/Avalonia |
| Avalonia.Controls.DataGrid | 11.3.13 | MIT | https://github.com/AvaloniaUI/Avalonia.Controls.DataGrid |
| Avalonia.Angle.Windows.Natives (ANGLE) | 2.1.25547 | BSD-3-Clause | https://github.com/AvaloniaUI/angle |
| MicroCom.Runtime | 0.11.0 | MIT | https://github.com/kekekeks/MicroCom |
| SkiaSharp, HarfBuzzSharp et leurs bibliothèques natives | 2.88.9, 8.3.1.1 | MIT (Skia : BSD-3-Clause ; HarfBuzz : MIT) | https://github.com/mono/SkiaSharp |
| Tmds.DBus.Protocol | 0.21.3 | MIT | https://github.com/tmds/Tmds.DBus |
| CommunityToolkit.Mvvm | 8.3.2 | MIT | https://github.com/CommunityToolkit/dotnet |
| Microsoft.Extensions.DependencyInjection, .Logging.Abstractions, System.IO.Ports, System.IO.Pipelines | 8.0.x | MIT | https://github.com/dotnet/runtime |
| NAudio (ASIO et décodeur de secours sous Windows) | 2.2.1 | MIT | https://github.com/naudio/NAudio |
| Velopack (installateur et mise à jour) | 1.2.158 | MIT | https://github.com/velopack/velopack |

## Code natif du poste

| Composant | Licence | Livraison |
|---|---|---|
| **miniaudio** (David Reid) | Domaine public ou MIT-0, au choix | Compilé dans `radioaudio` (`native/radioaudio`), texte joint : [LICENSE-miniaudio.txt](native/radioaudio/LICENSE-miniaudio.txt). |

## Version Rust

Les bibliothèques Rust livrées avec le serveur et le poste ont leur propre liste : [rust/THIRD-PARTY-NOTICES.fr.md](rust/THIRD-PARTY-NOTICES.fr.md).

Code repris d'autres projets et porté en Rust :

| Origine | Licence | Emploi |
|---|---|---|
| Avalonia 11.3.22 (AvaloniaUI OÜ) | MIT | Thème Fluent, copié sans changement, et algorithmes de mise en page, de style et de dessin portés en Rust dans `radio-ui` : [licence.md](rust/crates/radio-ui/theme/fluent/licence.md). |
| NAudio (Mark Heath) | MIT | Lecture WAV / AIFF, conversions et ASIO de `radio-client-audio`, portés en Rust : [LICENSE-NAudio.txt](rust/crates/radio-client-audio/LICENSE-NAudio.txt). |
| WDL Resampler (Cockos) | zlib | Rééchantillonneur, porté depuis la version C# de NAudio ; avis en tête du fichier. |

## Paquets .NET des tests (non livrés)

| Paquet | Version | Licence |
|---|---|---|
| xunit, xunit.runner.visualstudio | 2.9.2, 2.8.2 | Apache-2.0 |
| Xunit.SkippableFact | 1.4.13 | MS-PL |
| FluentAssertions | 6.12.1 | Apache-2.0 |
| Microsoft.NET.Test.Sdk | 17.11.1 | MIT |
| Avalonia.Headless.XUnit | 11.3.22 | MIT |
| Testcontainers.MariaDb | 4.16.0 | MIT |
| Microsoft.EntityFrameworkCore.Design, outil dotnet-ef | 8.0.33 | MIT |

## Programmes externes

| Composant | Licence | Livraison |
|---|---|---|
| **FFmpeg** (`ffmpeg`, décodage, analyse, encodeurs, logger d'antenne) | LGPL-2.1-or-later ; le paquet `ffmpeg` de Debian est compilé avec `--enable-gpl`, ce binaire relève alors de la GPL-2.0-or-later (`ffmpeg -version` affiche la configuration) | **Programme séparé**, lancé en sous-processus (ADR-0003), jamais lié au programme. Dans l'image : paquet Debian bookworm, sources disponibles par les paquets source Debian. Hors image : celui du système (`RADIO_FFMPEG`). Dans les paquets du poste : construction LGPL ([BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds) sous Windows, `tools/ffmpeg/build-macos.sh` sous macOS), texte de licence joint. |
| **Stereo Tool** (`stereo_tool_cmd`, Thimeo) | **Propriétaire** | **Jamais livré** : binaire et licence fournis par l'exploitant (argument de construction `STEREOTOOL_CMD_URL`, `Dockerfile.stereotool` ou volume du chart). Une image qui le contient ne se publie que dans un registre privé. La licence se dépose depuis un poste et reste sur le volume de données. |
| **MariaDB** 10.11 (image officielle `mariadb`) | GPL-2.0 | Service séparé (Compose, chart Helm) ou base existante ; le serveur s'y connecte par le réseau avec MySqlConnector (MIT), aucun composant MariaDB n'est lié au serveur. |
| **Icecast** 2.4 (image `libretime/icecast`, facultative) | GPL-2.0 | Conteneur séparé, pour un point de montage de contrôle ; jamais requis. |
| Image de base `mcr.microsoft.com/dotnet/aspnet:8.0-bookworm-slim`, paquets Debian (`tzdata`, `util-linux`, `coreutils`…) | Licences de chaque paquet Debian (`/usr/share/doc/*/copyright` dans l'image) | Couches de l'image. |

## Polices, images, sons

Le poste embarque ces polices et icônes (`src/Client/Radio.Client.Desktop/Design/Fonts` et `Design/Icons`, licences jointes). L'administration
web (`/admin`, ADR-0044) embarque les mêmes, comme ressources de `Radio.Server.Api` ; le serveur les sert lui-même (aucun CDN).

| Composant | Version | Licence | Livraison |
|---|---|---|---|
| **Inter** (Regular, SemiBold), The Inter Project Authors | 4.1 | SIL Open Font License 1.1 | `src/Server/Radio.Server.Api/Admin/Assets/Inter-*.ttf`, licence jointe `OFL-Inter.txt`, servies sous `/admin/assets/`. |
| **JetBrains Mono** (Regular, SemiBold), The JetBrains Mono Project Authors | 2.304 | SIL Open Font License 1.1 | `JetBrainsMono-*.ttf`, licence jointe `OFL-JetBrainsMono.txt`, même dossier. |
| **Lucide** (31 tracés d'icônes : jauge, antenne, utilisateur, réglages, étincelles, liste musicale, téléchargement, soleil, lune…), Lucide Contributors | celle du poste | ISC | Tracés SVG recopiés dans `src/Server/Radio.Server.Api/Admin/Ui.cs`, rendus en SVG intégré ; licence jointe `Admin/Assets/LICENSE-Lucide.txt`, servie sous `/admin/assets/`. |

Aucune image ni aucun son tiers. Les fichiers audio de test sont générés par les tests (FFmpeg).
