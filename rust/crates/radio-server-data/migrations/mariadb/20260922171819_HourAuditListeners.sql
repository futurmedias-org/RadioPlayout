START TRANSACTION;

ALTER TABLE `LogHours` ADD `EditedAtUtc` datetime(6) NULL;

ALTER TABLE `LogHours` ADD `EditedBy` varchar(128) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `LogHours` ADD `EditedFrom` varchar(128) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `LogHours` ADD `Version` int NOT NULL DEFAULT 0;

ALTER TABLE `AsRun` ADD `ListenersEnd` int NULL;

ALTER TABLE `AsRun` ADD `ListenersStart` int NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260922171819_HourAuditListeners', '8.0.33');

COMMIT;

