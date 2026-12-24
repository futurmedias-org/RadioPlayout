START TRANSACTION;

ALTER TABLE `MusicTemplateSlots` ADD `Block` int NOT NULL DEFAULT 0;

ALTER TABLE `LogHours` ADD `MusicTemplateId` int NULL;

ALTER TABLE `LogHours` ADD `MusicTemplateName` varchar(128) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `GridExceptions` ADD `MusicTemplateId` int NULL;

ALTER TABLE `GridAssignments` ADD `MusicTemplateId` int NULL;

ALTER TABLE `ClockSlots` ADD `Block` int NOT NULL DEFAULT 0;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260922154851_MusicSequences', '8.0.33');

COMMIT;

