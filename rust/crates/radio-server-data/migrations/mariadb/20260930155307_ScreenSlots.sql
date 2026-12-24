START TRANSACTION;

ALTER TABLE `PlaylistEntries` ADD `Screen` varchar(128) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `LogEntries` ADD `ScreenListId` int NULL;

ALTER TABLE `LogEntries` ADD `ScreenName` varchar(128) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `ClockSlots` ADD `LogListId` int NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260930155307_ScreenSlots', '8.0.33');

COMMIT;

