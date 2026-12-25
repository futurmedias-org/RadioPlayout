START TRANSACTION;

CREATE TABLE `AircheckArchive` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationCode` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    `LocalDate` date NOT NULL,
    `Hour` int NOT NULL,
    `SizeBytes` bigint NOT NULL,
    `ETag` varchar(128) CHARACTER SET utf8mb4 NULL,
    `Sha256` varchar(64) CHARACTER SET utf8mb4 NULL,
    `SourceLastWriteUtc` datetime(6) NULL,
    `VerifiedAtUtc` datetime(6) NULL,
    `LocalDeletedAtUtc` datetime(6) NULL,
    `MissingSinceUtc` datetime(6) NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_AircheckArchive` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE UNIQUE INDEX `IX_AircheckArchive_StationCode_LocalDate_Hour` ON `AircheckArchive` (`StationCode`, `LocalDate`, `Hour`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261106173052_AircheckArchive', '8.0.33');

COMMIT;

