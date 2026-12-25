START TRANSACTION;

ALTER TABLE `AsRun` ADD `Author` varchar(256) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `AsRun` ADD `Composer` varchar(256) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `AsRun` ADD `Isrc` varchar(16) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `AsRun` ADD `ItemDurationMs` int NULL;

ALTER TABLE `AsRun` ADD `Label` varchar(128) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `AsRun` ADD `Publisher` varchar(128) CHARACTER SET utf8mb4 NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261107185554_AsRunRightsSnapshot', '8.0.33');

COMMIT;

