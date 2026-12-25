START TRANSACTION;

CREATE TABLE `Audit` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `AtUtc` datetime(6) NOT NULL,
    `User` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `Action` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `StationId` int NULL,
    `Details` varchar(2048) CHARACTER SET utf8mb4 NULL,
    `RemoteAddress` varchar(64) CHARACTER SET utf8mb4 NULL,
    `Success` tinyint(1) NOT NULL,
    CONSTRAINT `PK_Audit` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `ServerSettings` (
    `Key` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `Value` varchar(2048) CHARACTER SET utf8mb4 NOT NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_ServerSettings` PRIMARY KEY (`Key`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `Users` (
    `Id` int NOT NULL AUTO_INCREMENT,
    `Username` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `DisplayName` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `PasswordHash` varchar(256) CHARACTER SET utf8mb4 NOT NULL,
    `Role` int NOT NULL,
    `IsEnabled` tinyint(1) NOT NULL,
    `AllowedStations` varchar(512) CHARACTER SET utf8mb4 NOT NULL,
    `CreatedAtUtc` datetime(6) NOT NULL,
    `LastLoginUtc` datetime(6) NULL,
    CONSTRAINT `PK_Users` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE INDEX `IX_Audit_AtUtc` ON `Audit` (`AtUtc`);

CREATE INDEX `IX_Audit_User_AtUtc` ON `Audit` (`User`, `AtUtc`);

CREATE UNIQUE INDEX `IX_Users_Username` ON `Users` (`Username`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260921134623_Api', '8.0.33');

COMMIT;

