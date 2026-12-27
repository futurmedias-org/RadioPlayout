# ADR-0007 — MariaDB integration tests: Testcontainers, otherwise portable MariaDB, otherwise skipped

**English** · [Français](0007-mariadb-tests-portable-ou-conteneur.fr.md)

**Status**: accepted (2026-09-20)

**Context**: MariaDB is the reference backend and must be tested for real (migrations, FULLTEXT, constraints). The development workstation has no Docker
on the Windows side, and the WSL Docker has no DNS.

**Decision**: `MariaDbFixture` chooses in this order: `RADIO_TEST_MARIADB` (a disposable database supplied), then Testcontainers (`mariadb:10.11`, CI and
workstations with Docker), then a **portable MariaDB 10.11** in `tools/mariadb/win-x64` started on a free port with a temporary datadir (Windows
workstation), otherwise the MariaDB tests are **skipped with the reason displayed**, never silently green.

The `Schema_matches_the_model_after_migration` test compares the snapshot of the latest migration with the current model: forgetting `dotnet ef
migrations add` makes the suite fail.

SQLite is used only for fast unit tests (schema created by `EnsureCreated`, never by migration) and is not a production backend.
