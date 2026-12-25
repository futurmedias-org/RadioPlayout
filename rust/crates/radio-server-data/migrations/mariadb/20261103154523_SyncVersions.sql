START TRANSACTION;

CREATE TABLE `SyncVersions` (
    `StationId` int NOT NULL,
    `Domain` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    `Version` bigint NOT NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_SyncVersions` PRIMARY KEY (`StationId`, `Domain`)
) CHARACTER SET=utf8mb4;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261103154523_SyncVersions', '8.0.33');

COMMIT;

