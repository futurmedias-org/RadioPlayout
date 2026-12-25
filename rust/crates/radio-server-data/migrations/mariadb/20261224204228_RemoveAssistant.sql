START TRANSACTION;

DROP TABLE `AcquisitionItems`;

DROP TABLE `AssistantActions`;

DROP TABLE `AssistantMessages`;

DROP TABLE `AssistantPlans`;

DROP TABLE `AssistantTurns`;

DROP TABLE `TrendProposals`;

DROP TABLE `AssistantConversations`;

DELETE FROM `UserPermissions` WHERE `Pattern` LIKE 'assistant.%';

DELETE FROM `ServerSettings` WHERE `Key` LIKE 'trends.%';

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20261224204228_RemoveAssistant', '8.0.33');

COMMIT;

