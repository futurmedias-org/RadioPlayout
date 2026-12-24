START TRANSACTION;

ALTER TABLE `MediaItems` ADD `WeekMask` varchar(168) CHARACTER SET utf8mb4 NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260922164900_WeekMask', '8.0.33');

COMMIT;

