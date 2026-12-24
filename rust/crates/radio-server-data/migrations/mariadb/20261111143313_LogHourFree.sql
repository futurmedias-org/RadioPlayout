START TRANSACTION;

ALTER TABLE `LogHours` ADD `IsFree` tinyint(1) NOT NULL DEFAULT FALSE;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261111143313_LogHourFree', '8.0.33');

COMMIT;

