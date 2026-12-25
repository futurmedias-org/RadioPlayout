START TRANSACTION;

ALTER TABLE `LogHours` ADD `ScreensMs` int NOT NULL DEFAULT 0;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260929232109_HourScreens', '8.0.33');

COMMIT;

