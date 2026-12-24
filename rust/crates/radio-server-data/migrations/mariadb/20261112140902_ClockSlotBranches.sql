START TRANSACTION;

CREATE TABLE `ClockSlotBranches` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `ClockSlotId` int NOT NULL,
    `Position` int NOT NULL,
    `Label` varchar(64) CHARACTER SET utf8mb4 NULL,
    `DaysMask` int NOT NULL,
    `FromMinute` int NOT NULL,
    `ToMinute` int NOT NULL,
    `Kind` int NULL,
    `MediaItemId` bigint NULL,
    `Source_CategoryId` int NULL,
    `Source_VirtualFolderId` int NULL,
    `Source_YearFrom` int NULL,
    `Source_YearTo` int NULL,
    `Source_EnergyMin` int NULL,
    `Source_EnergyMax` int NULL,
    `Source_Genre` varchar(64) CHARACTER SET utf8mb4 NULL,
    `Source_Mood` varchar(32) CHARACTER SET utf8mb4 NULL,
    CONSTRAINT `PK_ClockSlotBranches` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_ClockSlotBranches_ClockSlots_ClockSlotId` FOREIGN KEY (`ClockSlotId`) REFERENCES `ClockSlots` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE INDEX `IX_ClockSlotBranches_ClockSlotId_Position` ON `ClockSlotBranches` (`ClockSlotId`, `Position`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261112140902_ClockSlotBranches', '8.0.33');

COMMIT;

