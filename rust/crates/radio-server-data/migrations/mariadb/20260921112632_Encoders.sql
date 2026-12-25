START TRANSACTION;

CREATE TABLE `EncoderProfiles` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `Name` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `IsEnabled` tinyint(1) NOT NULL,
    `ServerKind` int NOT NULL,
    `Host` varchar(255) CHARACTER SET utf8mb4 NOT NULL,
    `Port` int NOT NULL,
    `Mount` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `User` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `Password` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `Codec` int NOT NULL,
    `BitrateKbps` int NOT NULL,
    `SampleRate` int NOT NULL,
    `Channels` int NOT NULL,
    `StreamName` varchar(128) CHARACTER SET utf8mb4 NULL,
    `Description` varchar(256) CHARACTER SET utf8mb4 NULL,
    `Genre` varchar(64) CHARACTER SET utf8mb4 NULL,
    `Url` varchar(256) CHARACTER SET utf8mb4 NULL,
    `IsPublic` tinyint(1) NOT NULL,
    `MetadataMode` int NOT NULL,
    `MetadataDelaySeconds` int NOT NULL,
    `ProcessorCommand` varchar(1024) CHARACTER SET utf8mb4 NULL,
    `ExtraFfmpegArgs` varchar(512) CHARACTER SET utf8mb4 NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_EncoderProfiles` PRIMARY KEY (`Id`)
) CHARACTER SET=utf8mb4;

CREATE TABLE `NowPlayingSettings` (
    `StationId` int NOT NULL AUTO_INCREMENT,
    `TitleFormat` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `DefaultDisplay` varchar(128) CHARACTER SET utf8mb4 NULL,
    `Kinds` varchar(128) CHARACTER SET utf8mb4 NOT NULL,
    `ResetOnOtherKinds` tinyint(1) NOT NULL,
    `TextFile` varchar(512) CHARACTER SET utf8mb4 NULL,
    `JsonFile` varchar(512) CHARACTER SET utf8mb4 NULL,
    `XmlFile` varchar(512) CHARACTER SET utf8mb4 NULL,
    `WebhookUrl` varchar(512) CHARACTER SET utf8mb4 NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_NowPlayingSettings` PRIMARY KEY (`StationId`)
) CHARACTER SET=utf8mb4;

CREATE UNIQUE INDEX `IX_EncoderProfiles_StationId_Name` ON `EncoderProfiles` (`StationId`, `Name`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260921112632_Encoders', '8.0.33');

COMMIT;

