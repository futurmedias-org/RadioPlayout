START TRANSACTION;

ALTER TABLE `LogLists` ADD `TargetMs` int NULL;

CREATE TABLE `AdCampaigns` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `Name` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `Advertiser` varchar(128) CHARACTER SET utf8mb4 NULL,
    `MediaItemId` bigint NOT NULL,
    `StartDate` date NOT NULL,
    `EndDate` date NOT NULL,
    `Priority` int NOT NULL,
    `IsActive` tinyint(1) NOT NULL,
    `Notes` varchar(512) CHARACTER SET utf8mb4 NULL,
    `CreatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_AdCampaigns` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_AdCampaigns_MediaItems_MediaItemId` FOREIGN KEY (`MediaItemId`) REFERENCES `MediaItems` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `AdCampaignSlots` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `AdCampaignId` int NOT NULL,
    `DayOfWeek` int NOT NULL,
    `Hour` int NOT NULL,
    `LogListId` int NOT NULL,
    `Count` int NOT NULL,
    CONSTRAINT `PK_AdCampaignSlots` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_AdCampaignSlots_AdCampaigns_AdCampaignId` FOREIGN KEY (`AdCampaignId`) REFERENCES `AdCampaigns` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE INDEX `IX_AdCampaigns_MediaItemId` ON `AdCampaigns` (`MediaItemId`);

CREATE INDEX `IX_AdCampaigns_StationId_EndDate` ON `AdCampaigns` (`StationId`, `EndDate`);

CREATE UNIQUE INDEX `IX_AdCampaignSlots_AdCampaignId_LogListId_DayOfWeek_Hour` ON `AdCampaignSlots` (`AdCampaignId`, `LogListId`, `DayOfWeek`, `Hour`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260922161923_AdCampaigns', '8.0.33');

COMMIT;

