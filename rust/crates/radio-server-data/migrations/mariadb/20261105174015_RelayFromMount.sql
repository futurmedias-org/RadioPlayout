START TRANSACTION;

ALTER TABLE `EncoderProfiles` ADD `RelayFromMount` varchar(128) CHARACTER SET utf8mb4 NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261105174015_RelayFromMount', '8.0.33');

COMMIT;

