START TRANSACTION;

CREATE TABLE `AirLocks` (
    `StationId` int NOT NULL AUTO_INCREMENT,
    `HolderKind` int NOT NULL,
    `HolderId` varchar(128) CHARACTER SET utf8mb4 NULL,
    `HolderName` varchar(128) CHARACTER SET utf8mb4 NULL,
    `Token` char(36) COLLATE ascii_general_ci NOT NULL,
    `AcquiredAtUtc` datetime(6) NULL,
    `LeaseUntilUtc` datetime(6) NULL,
    `Forced` tinyint(1) NOT NULL,
    `RowVersion` bigint NOT NULL,
    CONSTRAINT `PK_AirLocks` PRIMARY KEY (`StationId`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `AsRun` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `MediaItemId` bigint NULL,
    `PlaylistEntryId` bigint NULL,
    `Kind` int NOT NULL,
    `Title` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `Artist` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `StartedAtUtc` datetime(6) NOT NULL,
    `EndedAtUtc` datetime(6) NULL,
    `PlayedMs` int NOT NULL,
    `Source` varchar(16) CHARACTER SET utf8mb4 NOT NULL,
    `HolderName` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `ClientKey` varchar(160) CHARACTER SET utf8mb4 NOT NULL,
    `Note` varchar(256) CHARACTER SET utf8mb4 NULL,
    `ReceivedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_AsRun` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `Incidents` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `AtUtc` datetime(6) NOT NULL,
    `Kind` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    `Message` varchar(1024) CHARACTER SET utf8mb4 NOT NULL,
    `EntryId` bigint NULL,
    `Source` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    CONSTRAINT `PK_Incidents` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `PlaylistEntries` (
    `Id` bigint NOT NULL,
    `StationId` int NOT NULL,
    `Sequence` int NOT NULL,
    `MediaItemId` bigint NULL,
    `Kind` int NOT NULL,
    `Title` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `Artist` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `FilePath` varchar(1024) CHARACTER SET utf8mb4 NOT NULL,
    `DurationMs` int NOT NULL,
    `CueInMs` int NOT NULL,
    `CueOutMs` int NULL,
    `SegueMs` int NULL,
    `IntroEndMs` int NULL,
    `OutroStartMs` int NULL,
    `FadeOutMs` int NOT NULL,
    `GainDb` float NOT NULL,
    `Timing` int NOT NULL,
    `FixedTimeUtc` datetime(6) NULL,
    `Status` int NOT NULL,
    `ScheduledAtUtc` datetime(6) NULL,
    `StartedAtUtc` datetime(6) NULL,
    `EndedAtUtc` datetime(6) NULL,
    `Note` varchar(256) CHARACTER SET utf8mb4 NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_PlaylistEntries` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE UNIQUE INDEX `IX_AsRun_StationId_ClientKey` ON `AsRun` (`StationId`, `ClientKey`);

CREATE INDEX `IX_AsRun_StationId_StartedAtUtc` ON `AsRun` (`StationId`, `StartedAtUtc`);

CREATE INDEX `IX_Incidents_StationId_AtUtc` ON `Incidents` (`StationId`, `AtUtc`);

CREATE INDEX `IX_PlaylistEntries_StationId_Sequence` ON `PlaylistEntries` (`StationId`, `Sequence`);

CREATE INDEX `IX_PlaylistEntries_StationId_Status` ON `PlaylistEntries` (`StationId`, `Status`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260920222350_Playout', '8.0.33');

COMMIT;

