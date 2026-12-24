START TRANSACTION;

ALTER TABLE `Users` ADD `IamStamp` varchar(32) CHARACTER SET utf8mb4 NULL;

ALTER TABLE `Users` ADD `IsSuperAdmin` tinyint(1) NOT NULL DEFAULT FALSE;

ALTER TABLE `AssistantActions` ADD `Permission` varchar(96) CHARACTER SET utf8mb4 NULL;

CREATE TABLE `UserPermissions` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `UserId` int NOT NULL,
    `Pattern` varchar(96) CHARACTER SET utf8mb4 NOT NULL,
    `Station` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    `Deny` tinyint(1) NOT NULL,
    CONSTRAINT `PK_UserPermissions` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_UserPermissions_Users_UserId` FOREIGN KEY (`UserId`) REFERENCES `Users` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE UNIQUE INDEX `IX_UserPermissions_UserId_Pattern_Station` ON `UserPermissions` (`UserId`, `Pattern`, `Station`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261106202458_Iam', '8.0.33');

COMMIT;

