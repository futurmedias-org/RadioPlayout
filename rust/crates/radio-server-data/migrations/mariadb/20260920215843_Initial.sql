CREATE TABLE IF NOT EXISTS `__EFMigrationsHistory` (
    `MigrationId` varchar(150) CHARACTER SET utf8mb4 NOT NULL,
    `ProductVersion` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    CONSTRAINT `PK___EFMigrationsHistory` PRIMARY KEY (`MigrationId`)
) CHARACTER SET=utf8mb4;

START TRANSACTION;

ALTER DATABASE CHARACTER SET utf8mb4;

CREATE TABLE `ScanRuns` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `ScanRootId` int NULL,
    `StartedAt` datetime(6) NOT NULL,
    `FinishedAt` datetime(6) NULL,
    `FilesSeen` int NOT NULL,
    `Added` int NOT NULL,
    `Updated` int NOT NULL,
    `Missing` int NOT NULL,
    `Duplicates` int NOT NULL,
    `Errors` int NOT NULL,
    `Notes` varchar(2048) CHARACTER SET utf8mb4 NULL,
    CONSTRAINT `PK_ScanRuns` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `Stations` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `Code` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    `Name` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `TimeZone` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `CreatedAt` datetime(6) NOT NULL,
    `IsEnabled` tinyint(1) NOT NULL,
    CONSTRAINT `PK_Stations` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `Categories` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `ParentId` int NULL,
    `Code` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    `Name` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `Kind` int NOT NULL,
    `Color` varchar(16) CHARACTER SET utf8mb4 NULL,
    `SortOrder` int NOT NULL,
    CONSTRAINT `PK_Categories` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_Categories_Categories_ParentId` FOREIGN KEY (`ParentId`) REFERENCES `Categories` (`Id`) ON DELETE RESTRICT,
    CONSTRAINT `FK_Categories_Stations_StationId` FOREIGN KEY (`StationId`) REFERENCES `Stations` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `ScanRoots` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `Path` varchar(1024) CHARACTER SET utf8mb4 NOT NULL,
    `Recursive` tinyint(1) NOT NULL,
    `IsEnabled` tinyint(1) NOT NULL,
    `Watch` tinyint(1) NOT NULL,
    `DefaultCategoryId` int NULL,
    `DefaultKind` int NOT NULL,
    `LastScanAt` datetime(6) NULL,
    CONSTRAINT `PK_ScanRoots` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_ScanRoots_Stations_StationId` FOREIGN KEY (`StationId`) REFERENCES `Stations` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `VirtualFolders` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `ParentId` int NULL,
    `Name` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `Path` varchar(512) CHARACTER SET utf8mb4 NOT NULL,
    `SortOrder` int NOT NULL,
    CONSTRAINT `PK_VirtualFolders` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_VirtualFolders_Stations_StationId` FOREIGN KEY (`StationId`) REFERENCES `Stations` (`Id`) ON DELETE CASCADE,
    CONSTRAINT `FK_VirtualFolders_VirtualFolders_ParentId` FOREIGN KEY (`ParentId`) REFERENCES `VirtualFolders` (`Id`) ON DELETE RESTRICT
) CHARACTER SET=utf8mb4;

CREATE TABLE `MediaItems` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `CategoryId` int NULL,
    `Kind` int NOT NULL,
    `FilePath` varchar(1024) CHARACTER SET utf8mb4 NOT NULL,
    `FilePathHash` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `FileSize` bigint NOT NULL,
    `FileModifiedAt` datetime(6) NOT NULL,
    `ContentHash` varchar(64) CHARACTER SET utf8mb4 NULL,
    `DuplicateOfId` bigint NULL,
    `IsMissing` tinyint(1) NOT NULL,
    `IsEnabled` tinyint(1) NOT NULL,
    `Title` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `Artist` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `Album` varchar(256) CHARACTER SET utf8mb4 NULL,
    `AlbumArtist` varchar(256) CHARACTER SET utf8mb4 NULL,
    `Year` int NULL,
    `Genre` varchar(64) CHARACTER SET utf8mb4 NULL,
    `Label` varchar(128) CHARACTER SET utf8mb4 NULL,
    `Publisher` varchar(128) CHARACTER SET utf8mb4 NULL,
    `Isrc` varchar(16) CHARACTER SET utf8mb4 NULL,
    `Language` varchar(8) CHARACTER SET utf8mb4 NULL,
    `Bpm` int NULL,
    `MusicalKey` varchar(8) CHARACTER SET utf8mb4 NULL,
    `Mood` varchar(32) CHARACTER SET utf8mb4 NULL,
    `Energy` int NULL,
    `Comment` varchar(1024) CHARACTER SET utf8mb4 NULL,
    `SearchText` varchar(768) CHARACTER SET utf8mb4 NOT NULL,
    `DurationMs` int NOT NULL,
    `SampleRate` int NULL,
    `Channels` int NULL,
    `BitrateKbps` int NULL,
    `Codec` varchar(32) CHARACTER SET utf8mb4 NULL,
    `LoudnessLufs` double NULL,
    `LoudnessRangeLu` double NULL,
    `TruePeakDbtp` double NULL,
    `ReplayGainDb` double NULL,
    `AnalyzedAt` datetime(6) NULL,
    `AutoCueInMs` int NULL,
    `AutoCueOutMs` int NULL,
    `AutoSegueMs` int NULL,
    `AutoOutroStartMs` int NULL,
    `AutoFadeInMs` int NULL,
    `CueInMs` int NULL,
    `CueOutMs` int NULL,
    `IntroEndMs` int NULL,
    `OutroStartMs` int NULL,
    `SegueMs` int NULL,
    `FadeInMs` int NULL,
    `FadeOutMs` int NULL,
    `GainOverrideDb` double NULL,
    `AddedAt` datetime(6) NOT NULL,
    `UpdatedAt` datetime(6) NOT NULL,
    `LastPlayedAt` datetime(6) NULL,
    `PlayCount` int NOT NULL,
    `StartDate` datetime(6) NULL,
    `EndDate` datetime(6) NULL,
    CONSTRAINT `PK_MediaItems` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_MediaItems_Categories_CategoryId` FOREIGN KEY (`CategoryId`) REFERENCES `Categories` (`Id`) ON DELETE SET NULL,
    CONSTRAINT `FK_MediaItems_Stations_StationId` FOREIGN KEY (`StationId`) REFERENCES `Stations` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `VirtualFolderItems` (
    `VirtualFolderId` int NOT NULL,
    `MediaItemId` bigint NOT NULL,
    `AddedAt` datetime(6) NOT NULL,
    `SortOrder` int NOT NULL,
    CONSTRAINT `PK_VirtualFolderItems` PRIMARY KEY (`VirtualFolderId`, `MediaItemId`),
    CONSTRAINT `FK_VirtualFolderItems_MediaItems_MediaItemId` FOREIGN KEY (`MediaItemId`) REFERENCES `MediaItems` (`Id`) ON DELETE CASCADE,
    CONSTRAINT `FK_VirtualFolderItems_VirtualFolders_VirtualFolderId` FOREIGN KEY (`VirtualFolderId`) REFERENCES `VirtualFolders` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE INDEX `IX_Categories_ParentId` ON `Categories` (`ParentId`);

CREATE UNIQUE INDEX `IX_Categories_StationId_Code` ON `Categories` (`StationId`, `Code`);

CREATE INDEX `IX_MediaItems_CategoryId` ON `MediaItems` (`CategoryId`);

CREATE INDEX `IX_MediaItems_DuplicateOfId` ON `MediaItems` (`DuplicateOfId`);

CREATE INDEX `IX_MediaItems_StationId_AddedAt` ON `MediaItems` (`StationId`, `AddedAt`);

CREATE INDEX `IX_MediaItems_StationId_Artist` ON `MediaItems` (`StationId`, `Artist`);

CREATE INDEX `IX_MediaItems_StationId_ContentHash` ON `MediaItems` (`StationId`, `ContentHash`);

CREATE UNIQUE INDEX `IX_MediaItems_StationId_FilePathHash` ON `MediaItems` (`StationId`, `FilePathHash`);

CREATE INDEX `IX_MediaItems_StationId_IsMissing_IsEnabled` ON `MediaItems` (`StationId`, `IsMissing`, `IsEnabled`);

CREATE INDEX `IX_MediaItems_StationId_Kind_CategoryId` ON `MediaItems` (`StationId`, `Kind`, `CategoryId`);

CREATE INDEX `IX_MediaItems_StationId_LastPlayedAt` ON `MediaItems` (`StationId`, `LastPlayedAt`);

CREATE INDEX `IX_MediaItems_StationId_Title` ON `MediaItems` (`StationId`, `Title`);

CREATE INDEX `IX_ScanRoots_StationId` ON `ScanRoots` (`StationId`);

CREATE INDEX `IX_ScanRuns_StationId_StartedAt` ON `ScanRuns` (`StationId`, `StartedAt`);

CREATE UNIQUE INDEX `IX_Stations_Code` ON `Stations` (`Code`);

CREATE INDEX `IX_VirtualFolderItems_MediaItemId` ON `VirtualFolderItems` (`MediaItemId`);

CREATE INDEX `IX_VirtualFolders_ParentId` ON `VirtualFolders` (`ParentId`);

CREATE UNIQUE INDEX `IX_VirtualFolders_StationId_Path` ON `VirtualFolders` (`StationId`, `Path`);

ALTER TABLE `MediaItems` ADD FULLTEXT INDEX `FT_MediaItems_SearchText` (`SearchText`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260920215843_Initial', '8.0.33');

COMMIT;

