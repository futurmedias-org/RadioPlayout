START TRANSACTION;

ALTER TABLE `RotationRules` ADD `AlbumPenalty` int NOT NULL DEFAULT 0;

ALTER TABLE `RotationRules` ADD `ArtistPenalty` int NOT NULL DEFAULT 0;

ALTER TABLE `RotationRules` ADD `EnergyPenalty` int NOT NULL DEFAULT 0;

ALTER TABLE `RotationRules` ADD `MaxPenalty` int NOT NULL DEFAULT 0;

ALTER TABLE `RotationRules` ADD `TitlePenalty` int NOT NULL DEFAULT 0;

ALTER TABLE `RotationRules` ADD `TrackPenalty` int NOT NULL DEFAULT 0;

ALTER TABLE `RotationRules` ADD `TrackSeparationMin` int NOT NULL DEFAULT 0;

ALTER TABLE `CategoryRules` ADD `AlbumSeparationMin` int NULL;

ALTER TABLE `CategoryRules` ADD `MaxPenalty` int NULL;

ALTER TABLE `CategoryRules` ADD `TrackSeparationMin` int NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260922163257_RotationPenalties', '8.0.33');

COMMIT;

