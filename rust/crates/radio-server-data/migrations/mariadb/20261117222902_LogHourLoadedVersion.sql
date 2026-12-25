START TRANSACTION;

ALTER TABLE `LogHours` ADD `DroppedEntryIds` longtext CHARACTER SET utf8mb4 NULL;

ALTER TABLE `LogHours` ADD `LoadedVersion` int NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261117222902_LogHourLoadedVersion', '8.0.33');

COMMIT;

