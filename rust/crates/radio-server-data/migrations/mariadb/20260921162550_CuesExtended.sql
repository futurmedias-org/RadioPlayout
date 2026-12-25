START TRANSACTION;

ALTER TABLE `MediaItems` ADD `AnchorMs` int NULL;

ALTER TABLE `MediaItems` ADD `AutoHookInMs` int NULL;

ALTER TABLE `MediaItems` ADD `AutoHookOutMs` int NULL;

ALTER TABLE `MediaItems` ADD `HookFadeMs` int NULL;

ALTER TABLE `MediaItems` ADD `HookInMs` int NULL;

ALTER TABLE `MediaItems` ADD `HookOutMs` int NULL;

ALTER TABLE `MediaItems` ADD `Intro2Ms` int NULL;

ALTER TABLE `MediaItems` ADD `Intro3Ms` int NULL;

ALTER TABLE `MediaItems` ADD `LoopInMs` int NULL;

ALTER TABLE `MediaItems` ADD `LoopOutMs` int NULL;

INSERT INTO `__EFMigrationsHistory` (`MigrationId`, `ProductVersion`)
VALUES ('20260921162550_CuesExtended', '8.0.33');

COMMIT;

