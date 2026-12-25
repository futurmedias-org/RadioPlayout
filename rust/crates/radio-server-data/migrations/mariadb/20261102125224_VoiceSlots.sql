START TRANSACTION;

ALTER TABLE `LogEntries` ADD `VoiceSlotMs` int NULL;

ALTER TABLE `LogEntries` ADD `VoiceSlotPrevEntryId` bigint NULL;

ALTER TABLE `LogEntries` ADD `VoiceSlotPrevFadeOutMs` int NULL;

ALTER TABLE `LogEntries` ADD `VoiceSlotPrevIntroEndMs` int NULL;

ALTER TABLE `LogEntries` ADD `VoiceSlotPrevSegueMs` int NULL;

ALTER TABLE `ClockSlots` ADD `DurationMs` int NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261102125224_VoiceSlots', '8.0.33');

COMMIT;

