START TRANSACTION;

ALTER TABLE `MediaItems` ADD `DaypartDaysMask` int NOT NULL DEFAULT 0;

ALTER TABLE `MediaItems` ADD `DaypartHoursMask` int NOT NULL DEFAULT 0;

CREATE TABLE `CategoryRules` (
    `CategoryId` int NOT NULL,
    `TitleSeparationMin` int NULL,
    `ArtistSeparationMin` int NULL,
    `MaxPerHour` int NULL,
    CONSTRAINT `PK_CategoryRules` PRIMARY KEY (`CategoryId`),
    CONSTRAINT `FK_CategoryRules_Categories_CategoryId` FOREIGN KEY (`CategoryId`) REFERENCES `Categories` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `Clocks` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `Code` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    `Name` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `Color` varchar(16) CHARACTER SET utf8mb4 NULL,
    `Notes` varchar(1024) CHARACTER SET utf8mb4 NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_Clocks` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `LogHours` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `HourStartUtc` datetime(6) NOT NULL,
    `ClockId` int NULL,
    `ClockName` varchar(128) CHARACTER SET utf8mb4 NULL,
    `GeneratedAtUtc` datetime(6) NOT NULL,
    `PlannedMs` int NOT NULL,
    `DeltaMs` int NOT NULL,
    `State` int NOT NULL,
    `ConflictsJson` longtext CHARACTER SET utf8mb4 NOT NULL,
    CONSTRAINT `PK_LogHours` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `MusicTemplates` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `Code` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    `Name` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `Notes` varchar(1024) CHARACTER SET utf8mb4 NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_MusicTemplates` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `RotationRules` (
    `StationId` int NOT NULL AUTO_INCREMENT,
    `ArtistSeparationMin` int NOT NULL,
    `TitleSeparationMin` int NOT NULL,
    `AlbumSeparationMin` int NOT NULL,
    `NoConsecutiveSlow` tinyint(1) NOT NULL,
    `SlowEnergyMax` int NOT NULL,
    `RandomWindowPercent` int NOT NULL,
    `HourToleranceSec` int NOT NULL,
    CONSTRAINT `PK_RotationRules` PRIMARY KEY (`StationId`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `ClockSlots` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `ClockId` int NOT NULL,
    `Position` int NOT NULL,
    `Kind` int NOT NULL,
    `Label` varchar(64) CHARACTER SET utf8mb4 NULL,
    `OffsetMs` int NOT NULL,
    `Timing` int NOT NULL,
    `MediaItemId` bigint NULL,
    `MusicTemplateId` int NULL,
    `Source_CategoryId` int NULL,
    `Source_VirtualFolderId` int NULL,
    `Source_YearFrom` int NULL,
    `Source_YearTo` int NULL,
    `Source_EnergyMin` int NULL,
    `Source_EnergyMax` int NULL,
    `Source_Genre` varchar(64) CHARACTER SET utf8mb4 NULL,
    `Source_Mood` varchar(32) CHARACTER SET utf8mb4 NULL,
    `FillUntilMs` int NULL,
    `MaxItems` int NULL,
    CONSTRAINT `PK_ClockSlots` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_ClockSlots_Clocks_ClockId` FOREIGN KEY (`ClockId`) REFERENCES `Clocks` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `GridAssignments` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `DayOfWeek` int NOT NULL,
    `Hour` int NOT NULL,
    `ClockId` int NOT NULL,
    CONSTRAINT `PK_GridAssignments` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_GridAssignments_Clocks_ClockId` FOREIGN KEY (`ClockId`) REFERENCES `Clocks` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `GridExceptions` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `Date` date NOT NULL,
    `Hour` int NULL,
    `ClockId` int NOT NULL,
    `Note` varchar(256) CHARACTER SET utf8mb4 NULL,
    CONSTRAINT `PK_GridExceptions` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_GridExceptions_Clocks_ClockId` FOREIGN KEY (`ClockId`) REFERENCES `Clocks` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `LogEntries` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `LogHourId` bigint NOT NULL,
    `Position` int NOT NULL,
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
    `ScheduledAtUtc` datetime(6) NOT NULL,
    `AirLengthMs` int NOT NULL,
    `ClockSlotId` int NULL,
    `SourceLabel` varchar(64) CHARACTER SET utf8mb4 NULL,
    `Note` varchar(256) CHARACTER SET utf8mb4 NULL,
    `PlaylistEntryId` bigint NULL,
    `State` int NOT NULL,
    CONSTRAINT `PK_LogEntries` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_LogEntries_LogHours_LogHourId` FOREIGN KEY (`LogHourId`) REFERENCES `LogHours` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `MusicTemplateSlots` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `MusicTemplateId` int NOT NULL,
    `Position` int NOT NULL,
    `Label` varchar(64) CHARACTER SET utf8mb4 NULL,
    `Source_CategoryId` int NULL,
    `Source_VirtualFolderId` int NULL,
    `Source_YearFrom` int NULL,
    `Source_YearTo` int NULL,
    `Source_EnergyMin` int NULL,
    `Source_EnergyMax` int NULL,
    `Source_Genre` varchar(64) CHARACTER SET utf8mb4 NULL,
    `Source_Mood` varchar(32) CHARACTER SET utf8mb4 NULL,
    CONSTRAINT `PK_MusicTemplateSlots` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_MusicTemplateSlots_MusicTemplates_MusicTemplateId` FOREIGN KEY (`MusicTemplateId`) REFERENCES `MusicTemplates` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE UNIQUE INDEX `IX_Clocks_StationId_Code` ON `Clocks` (`StationId`, `Code`);

CREATE INDEX `IX_ClockSlots_ClockId_Position` ON `ClockSlots` (`ClockId`, `Position`);

CREATE INDEX `IX_GridAssignments_ClockId` ON `GridAssignments` (`ClockId`);

CREATE UNIQUE INDEX `IX_GridAssignments_StationId_DayOfWeek_Hour` ON `GridAssignments` (`StationId`, `DayOfWeek`, `Hour`);

CREATE INDEX `IX_GridExceptions_ClockId` ON `GridExceptions` (`ClockId`);

CREATE INDEX `IX_GridExceptions_StationId_Date` ON `GridExceptions` (`StationId`, `Date`);

CREATE INDEX `IX_LogEntries_LogHourId_Position` ON `LogEntries` (`LogHourId`, `Position`);

CREATE INDEX `IX_LogEntries_MediaItemId` ON `LogEntries` (`MediaItemId`);

CREATE INDEX `IX_LogEntries_StationId_ScheduledAtUtc` ON `LogEntries` (`StationId`, `ScheduledAtUtc`);

CREATE UNIQUE INDEX `IX_LogHours_StationId_HourStartUtc` ON `LogHours` (`StationId`, `HourStartUtc`);

CREATE UNIQUE INDEX `IX_MusicTemplates_StationId_Code` ON `MusicTemplates` (`StationId`, `Code`);

CREATE INDEX `IX_MusicTemplateSlots_MusicTemplateId_Position` ON `MusicTemplateSlots` (`MusicTemplateId`, `Position`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260921101743_Scheduling', '8.0.33');

COMMIT;

