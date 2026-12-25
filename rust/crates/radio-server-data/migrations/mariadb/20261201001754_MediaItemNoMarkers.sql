START TRANSACTION;

ALTER TABLE `MediaItems` ADD `NoIntro` tinyint(1) NOT NULL DEFAULT FALSE;

ALTER TABLE `MediaItems` ADD `NoOutro` tinyint(1) NOT NULL DEFAULT FALSE;

ALTER TABLE `MediaItems` ADD `NoSegue` tinyint(1) NOT NULL DEFAULT FALSE;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261201001754_MediaItemNoMarkers', '8.0.33');

COMMIT;

