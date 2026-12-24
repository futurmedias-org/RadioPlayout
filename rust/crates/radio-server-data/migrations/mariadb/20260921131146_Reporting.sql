START TRANSACTION;

ALTER TABLE `MediaItems` ADD `Author` varchar(256) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `MediaItems` ADD `Composer` varchar(256) CHARACTER SET utf8mb4 NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260921131146_Reporting', '8.0.33');

COMMIT;

