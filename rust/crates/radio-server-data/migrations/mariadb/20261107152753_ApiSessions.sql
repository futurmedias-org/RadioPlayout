START TRANSACTION;

CREATE TABLE `ApiSessions` (
    `Id` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    `UserId` int NOT NULL,
    `ClientName` varchar(128) CHARACTER SET utf8mb4 NULL,
    `CreatedAtUtc` datetime(6) NOT NULL,
    `LastSeenUtc` datetime(6) NOT NULL,
    `SecondFactorAtUtc` datetime(6) NULL,
    `RenewalHash` varchar(64) CHARACTER SET utf8mb4 NULL,
    `RenewalExpiresUtc` datetime(6) NULL,
    `PasswordStamp` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    `EndedAtUtc` datetime(6) NULL,
    CONSTRAINT `PK_ApiSessions` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_ApiSessions_Users_UserId` FOREIGN KEY (`UserId`) REFERENCES `Users` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE INDEX `IX_ApiSessions_UserId` ON `ApiSessions` (`UserId`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261107152753_ApiSessions', '8.0.33');

COMMIT;

