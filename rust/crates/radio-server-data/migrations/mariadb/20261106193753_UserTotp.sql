START TRANSACTION;

CREATE TABLE `UserRecoveryCodes` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `UserId` int NOT NULL,
    `CodeHash` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `UsedAtUtc` datetime(6) NULL,
    CONSTRAINT `PK_UserRecoveryCodes` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_UserRecoveryCodes_Users_UserId` FOREIGN KEY (`UserId`) REFERENCES `Users` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `UserTotp` (
    `UserId` int NOT NULL,
    `SecretProtected` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `ConfirmedAtUtc` datetime(6) NULL,
    `LastStep` bigint NOT NULL,
    `EnrollNonce` varchar(32) CHARACTER SET utf8mb4 NULL,
    `CreatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_UserTotp` PRIMARY KEY (`UserId`),
    CONSTRAINT `FK_UserTotp_Users_UserId` FOREIGN KEY (`UserId`) REFERENCES `Users` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE INDEX `IX_UserRecoveryCodes_UserId` ON `UserRecoveryCodes` (`UserId`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261106193753_UserTotp', '8.0.33');

COMMIT;

