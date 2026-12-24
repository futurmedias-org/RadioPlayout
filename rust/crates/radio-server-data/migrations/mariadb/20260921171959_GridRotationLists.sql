START TRANSACTION;

ALTER TABLE `LogHours` DROP INDEX `IX_LogHours_StationId_HourStartUtc`;

ALTER TABLE `GridAssignments` DROP INDEX `IX_GridAssignments_StationId_DayOfWeek_Hour`;

ALTER TABLE `LogHours` ADD `IsManuallyEdited` tinyint(1) NOT NULL DEFAULT FALSE;

ALTER TABLE `LogHours` ADD `LogListId` int NOT NULL DEFAULT 0;

ALTER TABLE `GridExceptions` ADD `LogListId` int NOT NULL DEFAULT 0;

ALTER TABLE `GridAssignments` ADD `LogListId` int NOT NULL DEFAULT 0;

ALTER TABLE `GridAssignments` ADD `Rotation` varchar(16) CHARACTER SET utf8mb4 NOT NULL DEFAULT '';

ALTER TABLE `Clocks` ADD `LogListId` int NOT NULL DEFAULT 0;

CREATE TABLE `LogLists` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `Code` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    `Name` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `InsertOffsetMin` int NULL,
    `SortOrder` int NOT NULL,
    CONSTRAINT `PK_LogLists` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE UNIQUE INDEX `IX_LogHours_StationId_LogListId_HourStartUtc` ON `LogHours` (`StationId`, `LogListId`, `HourStartUtc`);

CREATE UNIQUE INDEX `IX_GridAssignments_StationId_LogListId_DayOfWeek_Hour_Rotation` ON `GridAssignments` (`StationId`, `LogListId`, `DayOfWeek`, `Hour`, `Rotation`);

CREATE UNIQUE INDEX `IX_LogLists_StationId_Code` ON `LogLists` (`StationId`, `Code`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260921171959_GridRotationLists', '8.0.33');

COMMIT;

