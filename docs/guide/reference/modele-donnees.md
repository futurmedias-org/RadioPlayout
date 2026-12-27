# The data model

**English** · [Français](modele-donnees.fr.md)

All the truth is in a MariaDB 10.11 database on the server side, described by EF Core 8 (`Radio.Server.Data`). Several stations share the
database; most tables carry the station. SQLite is used for tests and development.

## Tables by domain

| Domain | Tables | Notes |
|---|---|---|
| **Stations and settings** | `Stations`, `ServerSettings` | hot key / value settings: fillers, fallback, automatic generation, air-check recordings, token secret, generation lock |
| **Library** | `MediaItems`, `MediaItemCategories`, `Categories`, `VirtualFolders`, `VirtualFolderItems`, `ScanRoots`, `ScanRuns` | an item belongs to a station; automatic and manual markers, waveform, 168 h mask, rights |
| **On air** | `AirLocks`, `PlaylistEntries`, `AsRun`, `Incidents` | lease lock, persisted live playlist, airing history (listeners included) |
| **Scheduling** | `Clocks`, `ClockSlots`, `ClockSlotBranches`, `MusicTemplates`, `MusicTemplateSlots`, `GridAssignments`, `GridExceptions`, `RotationRules`, `CategoryRules`, `LogLists`, `LogHours`, `LogEntries` | clocks, sequences, weekly grid, rules, separate lists, generated hours and their lines |
| **Advertising** | `AdCampaigns`, `AdCampaignSlots` | campaigns and day × hour × break reservations |
| **Actions** | `Events`, `TriggerBindings`, `ActionLists` | events, trigger → actions bindings, named lists |
| **Broadcast** | `EncoderProfiles`, `NowPlayingSettings` | encoder profiles, now-playing export |
| **Cart wall** | `CartwallLayouts` | JSON layout versioned per station |
| **Accounts** | `Users`, `UserPermissions`, `UserTotp`, `UserRecoveryCodes`, `ApiSessions`, `Audit` | accounts, permissions, linked phone, kept sessions; audit log |
| **Synchronisation** | `SyncVersions` | version of each domain per station, pushed to the studio apps |
| **Operations** | `AlertWebhooks`, `AircheckArchive` | Discord alerts, air-check recordings sent to S3 |

## The choices that matter

- **One item per station**: the same file for two airs gives two items (independent markers, categories and history). De-duplication by
  content fingerprint (size + first 256 KB + last 256 KB, SHA-256) is done within the station.
- **Markers in the database, in two sets**: `Auto*` (analysis) and manual (which take priority); the effective one is computed. The file's tags never
  carry a marker.
- **Uniqueness by path hash** (`FilePathHash`, SHA-256 of the normalised path): a 1,024-character path cannot be indexed in
  utf8mb4.
- **Search**: normalised `SearchText` column (lower case, no accents) with a MariaDB FULLTEXT index; `LIKE` fallback on SQLite.
- **Waveform** in `MediaItems.WaveformPeaks`: one byte per 20 ms, 15 KB for 5 minutes.
- **Separate lists**: the main list has identifier 0 and is not stored; clocks, slots, exceptions and hours carry
  `LogListId`.
- **Log hours**: frozen copy of the fields (like the playlist), state (0 planned, 1 loaded, 2 merged into the main hour), version,
  last editor, studio app, date, share of the breaks (`ScreensMs`), conflict report. A line that is overdue at a cold start moves to the
  "skipped" state without being loaded.
- **Playlist and log lines**: origin, original log hour, owning break, voice-over and ducking (contract 1.6).
- **168 h mask**: `MediaItems.WeekMask`, 168 characters `0`/`1`, index `day × 24 + hour` (day 0 = Sunday), which takes priority over the old hours × days
  masks.

## Migrations

The EF Core migrations are in `src/Server/Radio.Server.Data/Migrations/MariaDb`. `radio-server migrate` applies them (idempotent); Compose and the chart do it
before every start. A test (`Schema_matches_the_model_after_migration`) fails if the model changes without a migration. To add one, see
[Development](../../developpement.md#add-a-migration).

Decisions: [ADR-0006](../../adr/0006-schema-mediatheque-multi-stations.md), [ADR-0007](../../adr/0007-mariadb-tests-portable-ou-conteneur.md),
[ADR-0011](../../adr/0011-programmation-musicale.md).
