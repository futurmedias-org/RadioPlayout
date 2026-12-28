# Changelog

**English** · [Français](CHANGELOG.fr.md)

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the [SemVer](https://semver.org/) numbers. The server, the studio app, the image and the
chart share the same number.

## [Unreleased]

### Added

- The server and the studio app rewritten in Rust, in [`rust/`](rust/README.md), alongside the C# version. Same screens, same settings, same database and same exchanges: a
  C# client talks to the Rust server, and the other way round. Not published yet: to try from the sources, after a database backup.
- The Windows and macOS (Apple silicon) installers of the Rust studio app, tried out by the CI; they update an already installed C# studio app.
- A Docker image of the Rust server (`rust/Dockerfile`), to use in place of the current image.
- A workflow, **Rust packages**, that builds these packages as a trial version (0.7.0-rc.1), without publishing them.

### Changed

- The CI checks the Rust version only; the C# version no longer changes.
- The documentation is in English, with a French version of every page (`page.fr.md`).

### Changed (Rust version only)

- The decided changes listed in [`rust/README.md`](rust/README.md#decided-changes).

### Fixed (Rust version only)

- The defects of the C# version listed in [`rust/README.md`](rust/README.md); the C# version will not fix them.

## [0.6.0] - 2026-12-24

First open-source release. The server and the studio app, developed until now in two private repositories, are brought together in this one.

### Added

- A single solution, `RadioPlayout.sln`, that builds on Linux, Windows and macOS.
- Pull request checks: build on the three systems, all test suites with a real MariaDB, chart, image, scripts, links and secrets.
- Publication on a tag: image and chart in `ghcr.io`, Windows and macOS studio app with their update feed.

### Changed

- A custom theme is composed on the studio app, from the description, without any outside service.

### Removed

- The assistant, its track suggestions and its scheduling agent. The `RemoveAssistant` migration deletes their tables: back up the database before updating if their content
  matters.
- The old Windows client, replaced by the studio app. The advanced cart wall editing (label, color, grid, pages) has no equivalent yet.

[Unreleased]: https://github.com/futurmedias-org/RadioPlayout/compare/v0.6.0...HEAD
[0.6.0]: https://github.com/futurmedias-org/RadioPlayout/releases/tag/v0.6.0
