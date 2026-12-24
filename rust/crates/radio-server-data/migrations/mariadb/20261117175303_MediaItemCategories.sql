START TRANSACTION;

CREATE TABLE `MediaItemCategories` (
    `MediaItemId` bigint NOT NULL,
    `CategoryId` int NOT NULL,
    `AddedAt` datetime(6) NOT NULL,
    CONSTRAINT `PK_MediaItemCategories` PRIMARY KEY (`MediaItemId`, `CategoryId`),
    CONSTRAINT `FK_MediaItemCategories_Categories_CategoryId` FOREIGN KEY (`CategoryId`) REFERENCES `Categories` (`Id`) ON DELETE CASCADE,
    CONSTRAINT `FK_MediaItemCategories_MediaItems_MediaItemId` FOREIGN KEY (`MediaItemId`) REFERENCES `MediaItems` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE INDEX `IX_MediaItemCategories_CategoryId` ON `MediaItemCategories` (`CategoryId`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261117175303_MediaItemCategories', '8.0.33');

COMMIT;

