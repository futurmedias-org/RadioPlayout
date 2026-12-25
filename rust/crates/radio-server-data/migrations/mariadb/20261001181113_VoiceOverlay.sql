START TRANSACTION;

ALTER TABLE `PlaylistEntries` ADD `DuckDb` float NULL;

ALTER TABLE `PlaylistEntries` ADD `DuckDownMs` int NULL;

ALTER TABLE `PlaylistEntries` ADD `DuckUpMs` int NULL;

ALTER TABLE `PlaylistEntries` ADD `OverlayCueInMs` int NOT NULL DEFAULT 0;

ALTER TABLE `PlaylistEntries` ADD `OverlayCueOutMs` int NOT NULL DEFAULT 0;

ALTER TABLE `PlaylistEntries` ADD `OverlayDuckDb` float NOT NULL DEFAULT 0;

ALTER TABLE `PlaylistEntries` ADD `OverlayDuckDownMs` int NOT NULL DEFAULT 0;

ALTER TABLE `PlaylistEntries` ADD `OverlayDuckUpMs` int NOT NULL DEFAULT 0;

ALTER TABLE `PlaylistEntries` ADD `OverlayDurationMs` int NOT NULL DEFAULT 0;

ALTER TABLE `PlaylistEntries` ADD `OverlayFilePath` varchar(1024) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `PlaylistEntries` ADD `OverlayGainDb` float NOT NULL DEFAULT 0;

ALTER TABLE `PlaylistEntries` ADD `OverlayMediaItemId` bigint NULL;

ALTER TABLE `PlaylistEntries` ADD `OverlayOffsetMs` int NOT NULL DEFAULT 0;

ALTER TABLE `PlaylistEntries` ADD `OverlayTitle` varchar(256) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `LogEntries` ADD `DuckDb` float NULL;

ALTER TABLE `LogEntries` ADD `DuckDownMs` int NULL;

ALTER TABLE `LogEntries` ADD `DuckUpMs` int NULL;

ALTER TABLE `LogEntries` ADD `OverlayCueInMs` int NOT NULL DEFAULT 0;

ALTER TABLE `LogEntries` ADD `OverlayCueOutMs` int NOT NULL DEFAULT 0;

ALTER TABLE `LogEntries` ADD `OverlayDuckDb` float NOT NULL DEFAULT 0;

ALTER TABLE `LogEntries` ADD `OverlayDuckDownMs` int NOT NULL DEFAULT 0;

ALTER TABLE `LogEntries` ADD `OverlayDuckUpMs` int NOT NULL DEFAULT 0;

ALTER TABLE `LogEntries` ADD `OverlayDurationMs` int NOT NULL DEFAULT 0;

ALTER TABLE `LogEntries` ADD `OverlayFilePath` varchar(1024) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `LogEntries` ADD `OverlayGainDb` float NOT NULL DEFAULT 0;

ALTER TABLE `LogEntries` ADD `OverlayMediaItemId` bigint NULL;

ALTER TABLE `LogEntries` ADD `OverlayOffsetMs` int NOT NULL DEFAULT 0;

ALTER TABLE `LogEntries` ADD `OverlayTitle` varchar(256) CHARACTER SET utf8mb4 NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261001181113_VoiceOverlay', '8.0.33');

COMMIT;

