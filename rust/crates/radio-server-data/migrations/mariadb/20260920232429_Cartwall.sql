START TRANSACTION;

CREATE TABLE `CartwallLayouts` (
    `StationId` int NOT NULL AUTO_INCREMENT,
    `Json` longtext CHARACTER SET utf8mb4 NOT NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    `UpdatedBy` varchar(128) CHARACTER SET utf8mb4 NULL,
    CONSTRAINT `PK_CartwallLayouts` PRIMARY KEY (`StationId`)
) CHARACTER SET=utf8mb4;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260920232429_Cartwall', '8.0.33');

COMMIT;

