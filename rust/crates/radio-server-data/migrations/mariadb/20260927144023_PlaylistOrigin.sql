START TRANSACTION;

ALTER TABLE `PlaylistEntries` ADD `LogHourUtc` datetime(6) NULL;

ALTER TABLE `PlaylistEntries` ADD `Origin` int NOT NULL DEFAULT 0;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260927144023_PlaylistOrigin', '8.0.33');

COMMIT;

