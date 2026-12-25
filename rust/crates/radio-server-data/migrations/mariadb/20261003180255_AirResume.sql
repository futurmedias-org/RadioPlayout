START TRANSACTION;

ALTER TABLE `PlaylistEntries` ADD `AirAnchorUtc` datetime(6) NULL;

ALTER TABLE `PlaylistEntries` ADD `AirStoppedAtUtc` datetime(6) NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261003180255_AirResume', '8.0.33');

COMMIT;

