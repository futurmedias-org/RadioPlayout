START TRANSACTION;

ALTER TABLE `EncoderProfiles` ADD `SignalSource` int NOT NULL DEFAULT 0;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261003181631_EncoderSignalSource', '8.0.33');

COMMIT;

