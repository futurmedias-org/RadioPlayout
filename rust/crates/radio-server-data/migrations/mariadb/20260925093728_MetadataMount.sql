START TRANSACTION;

ALTER TABLE `EncoderProfiles` ADD `MetadataMount` varchar(128) CHARACTER SET utf8mb4 NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260925093728_MetadataMount', '8.0.33');

COMMIT;

