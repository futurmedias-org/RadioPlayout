START TRANSACTION;

ALTER TABLE `MediaItems` ADD `WaveformMsPerColumn` int NOT NULL DEFAULT 0;

ALTER TABLE `MediaItems` ADD `WaveformPeaks` longblob NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260920230031_Waveform', '8.0.33');

COMMIT;

