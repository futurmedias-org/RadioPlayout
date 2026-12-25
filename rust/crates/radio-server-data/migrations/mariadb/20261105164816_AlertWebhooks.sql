START TRANSACTION;

CREATE TABLE `AlertWebhooks` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `Name` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `Url` varchar(512) CHARACTER SET utf8mb4 NOT NULL,
    `IsEnabled` tinyint(1) NOT NULL,
    `Stations` varchar(2048) CHARACTER SET utf8mb4 NOT NULL,
    `Events` varchar(2048) CHARACTER SET utf8mb4 NOT NULL,
    `MinSeverity` int NOT NULL,
    `GroupSeconds` int NOT NULL,
    `CreatedAtUtc` datetime(6) NOT NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_AlertWebhooks` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261105164816_AlertWebhooks', '8.0.33');

COMMIT;

