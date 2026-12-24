START TRANSACTION;

CREATE TABLE `AcquisitionItems` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `Artist` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `Title` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `Year` int NULL,
    `Reason` varchar(1024) CHARACTER SET utf8mb4 NULL,
    `CategoryId` int NULL,
    `CategoryCode` varchar(32) CHARACTER SET utf8mb4 NULL,
    `Status` int NOT NULL,
    `MatchKey` varchar(255) CHARACTER SET utf8mb4 NOT NULL,
    `Source` varchar(32) CHARACTER SET utf8mb4 NULL,
    `AddedBy` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `AddedAtUtc` datetime(6) NOT NULL,
    `StatusChangedAtUtc` datetime(6) NULL,
    `MediaItemId` bigint NULL,
    CONSTRAINT `PK_AcquisitionItems` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_AcquisitionItems_Stations_StationId` FOREIGN KEY (`StationId`) REFERENCES `Stations` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `AssistantPlans` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `AppliedBy` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `AppliedAtUtc` datetime(6) NOT NULL,
    `Model` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `Summary` varchar(2048) CHARACTER SET utf8mb4 NULL,
    `BriefJson` longtext CHARACTER SET utf8mb4 NOT NULL,
    `PlanJson` longtext CHARACTER SET utf8mb4 NOT NULL,
    CONSTRAINT `PK_AssistantPlans` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_AssistantPlans_Stations_StationId` FOREIGN KEY (`StationId`) REFERENCES `Stations` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE INDEX `IX_AcquisitionItems_StationId_MatchKey` ON `AcquisitionItems` (`StationId`, `MatchKey`);

CREATE INDEX `IX_AcquisitionItems_StationId_Status` ON `AcquisitionItems` (`StationId`, `Status`);

CREATE INDEX `IX_AssistantPlans_StationId_AppliedAtUtc` ON `AssistantPlans` (`StationId`, `AppliedAtUtc`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261031163638_Assistant', '8.0.33');

COMMIT;

