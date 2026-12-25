START TRANSACTION;

CREATE TABLE `TrendProposals` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `Artist` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `Title` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `Album` varchar(256) CHARACTER SET utf8mb4 NULL,
    `Year` int NULL,
    `MatchKey` varchar(255) CHARACTER SET utf8mb4 NOT NULL,
    `DeezerId` bigint NULL,
    `AppleId` bigint NULL,
    `CoverUrl` varchar(512) CHARACTER SET utf8mb4 NULL,
    `RanksJson` longtext CHARACTER SET utf8mb4 NOT NULL,
    `LinksJson` longtext CHARACTER SET utf8mb4 NOT NULL,
    `Note` varchar(1024) CHARACTER SET utf8mb4 NULL,
    `Score` int NOT NULL,
    `Status` int NOT NULL,
    `FirstSeenUtc` datetime(6) NOT NULL,
    `LastSeenUtc` datetime(6) NOT NULL,
    `StatusChangedAtUtc` datetime(6) NULL,
    `StatusBy` varchar(64) CHARACTER SET utf8mb4 NULL,
    `AcquisitionId` bigint NULL,
    CONSTRAINT `PK_TrendProposals` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_TrendProposals_Stations_StationId` FOREIGN KEY (`StationId`) REFERENCES `Stations` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE UNIQUE INDEX `IX_TrendProposals_StationId_MatchKey` ON `TrendProposals` (`StationId`, `MatchKey`);

CREATE INDEX `IX_TrendProposals_StationId_Status` ON `TrendProposals` (`StationId`, `Status`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261201141225_TrendProposals', '8.0.33');

COMMIT;

