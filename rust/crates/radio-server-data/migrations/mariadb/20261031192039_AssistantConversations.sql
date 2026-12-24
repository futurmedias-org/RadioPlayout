START TRANSACTION;

CREATE TABLE `AssistantConversations` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `StationId` int NOT NULL,
    `CreatedBy` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `Title` varchar(200) CHARACTER SET utf8mb4 NOT NULL,
    `Model` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `SystemPrompt` longtext CHARACTER SET utf8mb4 NOT NULL,
    `ToolsJson` longtext CHARACTER SET utf8mb4 NOT NULL,
    `DirectMode` tinyint(1) NOT NULL,
    `State` int NOT NULL,
    `Error` varchar(2048) CHARACTER SET utf8mb4 NULL,
    `CreatedAtUtc` datetime(6) NOT NULL,
    `UpdatedAtUtc` datetime(6) NOT NULL,
    `StagedContentJson` longtext CHARACTER SET utf8mb4 NULL,
    `ThinkingStrippedBefore` int NOT NULL,
    `Turns` int NOT NULL,
    `InputTokens` bigint NOT NULL,
    `OutputTokens` bigint NOT NULL,
    `CacheReadInputTokens` bigint NOT NULL,
    `CacheCreationInputTokens` bigint NOT NULL,
    CONSTRAINT `PK_AssistantConversations` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_AssistantConversations_Stations_StationId` FOREIGN KEY (`StationId`) REFERENCES `Stations` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `AssistantActions` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `ConversationId` bigint NOT NULL,
    `Number` int NOT NULL,
    `Turn` int NOT NULL,
    `ToolUseId` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `Tool` varchar(64) CHARACTER SET utf8mb4 NOT NULL,
    `Operation` varchar(32) CHARACTER SET utf8mb4 NOT NULL,
    `Kind` int NOT NULL,
    `MinimumRole` int NOT NULL,
    `Transactional` tinyint(1) NOT NULL,
    `Status` int NOT NULL,
    `Summary` varchar(1024) CHARACTER SET utf8mb4 NOT NULL,
    `DetailsJson` longtext CHARACTER SET utf8mb4 NOT NULL,
    `InputJson` longtext CHARACTER SET utf8mb4 NOT NULL,
    `CreatedAtUtc` datetime(6) NOT NULL,
    `DoneAtUtc` datetime(6) NULL,
    `DoneBy` varchar(64) CHARACTER SET utf8mb4 NULL,
    `Result` varchar(2048) CHARACTER SET utf8mb4 NULL,
    `Error` varchar(2048) CHARACTER SET utf8mb4 NULL,
    CONSTRAINT `PK_AssistantActions` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_AssistantActions_AssistantConversations_ConversationId` FOREIGN KEY (`ConversationId`) REFERENCES `AssistantConversations` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `AssistantMessages` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `ConversationId` bigint NOT NULL,
    `Sequence` int NOT NULL,
    `Turn` int NOT NULL,
    `Role` varchar(16) CHARACTER SET utf8mb4 NOT NULL,
    `ContentJson` longtext CHARACTER SET utf8mb4 NOT NULL,
    `CreatedAtUtc` datetime(6) NOT NULL,
    CONSTRAINT `PK_AssistantMessages` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_AssistantMessages_AssistantConversations_ConversationId` FOREIGN KEY (`ConversationId`) REFERENCES `AssistantConversations` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE TABLE `AssistantTurns` (
    `Id` bigint NOT NULL AUTO_INCREMENT,
    `ConversationId` bigint NOT NULL,
    `Number` int NOT NULL,
    `StartedAtUtc` datetime(6) NOT NULL,
    `FinishedAtUtc` datetime(6) NULL,
    `UserText` varchar(4000) CHARACTER SET utf8mb4 NOT NULL,
    `ModelCalls` int NOT NULL,
    `ToolCalls` int NOT NULL,
    `InputTokens` bigint NOT NULL,
    `OutputTokens` bigint NOT NULL,
    `CacheReadInputTokens` bigint NOT NULL,
    `CacheCreationInputTokens` bigint NOT NULL,
    `ServedBy` varchar(64) CHARACTER SET utf8mb4 NULL,
    `StopReason` varchar(32) CHARACTER SET utf8mb4 NULL,
    `Error` varchar(2048) CHARACTER SET utf8mb4 NULL,
    `Notice` varchar(1024) CHARACTER SET utf8mb4 NULL,
    `ThinkingRecovered` tinyint(1) NOT NULL,
    CONSTRAINT `PK_AssistantTurns` PRIMARY KEY (`Id`),
    CONSTRAINT `FK_AssistantTurns_AssistantConversations_ConversationId` FOREIGN KEY (`ConversationId`) REFERENCES `AssistantConversations` (`Id`) ON DELETE CASCADE
) CHARACTER SET=utf8mb4;

CREATE UNIQUE INDEX `IX_AssistantActions_ConversationId_Number` ON `AssistantActions` (`ConversationId`, `Number`);

CREATE INDEX `IX_AssistantActions_ConversationId_Status` ON `AssistantActions` (`ConversationId`, `Status`);

CREATE INDEX `IX_AssistantConversations_StationId_UpdatedAtUtc` ON `AssistantConversations` (`StationId`, `UpdatedAtUtc`);

CREATE UNIQUE INDEX `IX_AssistantMessages_ConversationId_Sequence` ON `AssistantMessages` (`ConversationId`, `Sequence`);

CREATE UNIQUE INDEX `IX_AssistantTurns_ConversationId_Number` ON `AssistantTurns` (`ConversationId`, `Number`);

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261031192039_AssistantConversations', '8.0.33');

COMMIT;

