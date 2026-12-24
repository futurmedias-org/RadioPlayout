START TRANSACTION;

CREATE TABLE `ActionLists` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `Name` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `Xml` longtext CHARACTER SET utf8mb4 NOT NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_ActionLists` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `Events` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `Name` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `IsEnabled` tinyint(1) NOT NULL,
    `ScheduleKind` int NOT NULL,
    `OnceLocal` datetime(6) NULL,
    `DaysMask` int NOT NULL,
    `HoursMask` int NOT NULL,
    `Minutes` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `Second` int NOT NULL,
    `FromDate` date NULL,
    `ToDate` date NULL,
    `LeadSeconds` int NOT NULL,
    `ActionsXml` longtext CHARACTER SET utf8mb4 NOT NULL,
    `LastFiredUtc` datetime(6) NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    `UpdatedBy` varchar(128) CHARACTER SET utf8mb4 NULL,
    CONSTRAINT `PK_Events` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `TriggerBindings` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `Kind` int NOT NULL,
    `Key` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `Name` varchar(128) CHARACTER SET utf8mb4 NULL,
    `IsEnabled` tinyint(1) NOT NULL,
    `ActionsXml` longtext CHARACTER SET utf8mb4 NOT NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_TriggerBindings` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE UNIQUE INDEX `IX_ActionLists_StationId_Name` ON `ActionLists` (`StationId`, `Name`);

CREATE UNIQUE INDEX `IX_Events_StationId_Name` ON `Events` (`StationId`, `Name`);

CREATE INDEX `IX_TriggerBindings_StationId_Kind` ON `TriggerBindings` (`StationId`, `Kind`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260921110158_Events', '8.0.33');

COMMIT;

