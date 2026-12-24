CREATE TABLE "ActionLists" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_ActionLists" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "Name" TEXT NOT NULL,
    "Xml" TEXT NOT NULL,
    "UpdatedAtUtc" TEXT NOT NULL
);


CREATE TABLE "AircheckArchive" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_AircheckArchive" PRIMARY KEY AUTOINCREMENT,
    "StationCode" TEXT NOT NULL,
    "LocalDate" TEXT NOT NULL,
    "Hour" INTEGER NOT NULL,
    "SizeBytes" INTEGER NOT NULL,
    "ETag" TEXT NULL,
    "Sha256" TEXT NULL,
    "SourceLastWriteUtc" TEXT NULL,
    "VerifiedAtUtc" TEXT NULL,
    "LocalDeletedAtUtc" TEXT NULL,
    "MissingSinceUtc" TEXT NULL,
    "UpdatedAtUtc" TEXT NOT NULL
);


CREATE TABLE "AirLocks" (
    "StationId" INTEGER NOT NULL CONSTRAINT "PK_AirLocks" PRIMARY KEY AUTOINCREMENT,
    "HolderKind" INTEGER NOT NULL,
    "HolderId" TEXT NULL,
    "HolderName" TEXT NULL,
    "Token" TEXT NOT NULL,
    "AcquiredAtUtc" TEXT NULL,
    "LeaseUntilUtc" TEXT NULL,
    "Forced" INTEGER NOT NULL,
    "RowVersion" INTEGER NOT NULL
);


CREATE TABLE "AlertWebhooks" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_AlertWebhooks" PRIMARY KEY AUTOINCREMENT,
    "Name" TEXT NOT NULL,
    "Url" TEXT NOT NULL,
    "IsEnabled" INTEGER NOT NULL,
    "Stations" TEXT NOT NULL,
    "Events" TEXT NOT NULL,
    "MinSeverity" INTEGER NOT NULL,
    "GroupSeconds" INTEGER NOT NULL,
    "CreatedAtUtc" TEXT NOT NULL,
    "UpdatedAtUtc" TEXT NOT NULL
);


CREATE TABLE "AsRun" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_AsRun" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "MediaItemId" INTEGER NULL,
    "PlaylistEntryId" INTEGER NULL,
    "Kind" INTEGER NOT NULL,
    "Title" TEXT NOT NULL,
    "Artist" TEXT NOT NULL,
    "StartedAtUtc" TEXT NOT NULL,
    "EndedAtUtc" TEXT NULL,
    "PlayedMs" INTEGER NOT NULL,
    "Source" TEXT NOT NULL,
    "HolderName" TEXT NOT NULL,
    "ClientKey" TEXT NOT NULL,
    "Note" TEXT NULL,
    "ReceivedAtUtc" TEXT NOT NULL,
    "ListenersStart" INTEGER NULL,
    "ListenersEnd" INTEGER NULL,
    "Author" TEXT NULL,
    "Composer" TEXT NULL,
    "Publisher" TEXT NULL,
    "Label" TEXT NULL,
    "Isrc" TEXT NULL,
    "ItemDurationMs" INTEGER NULL
);


CREATE TABLE "Audit" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_Audit" PRIMARY KEY AUTOINCREMENT,
    "AtUtc" TEXT NOT NULL,
    "User" TEXT NOT NULL,
    "Action" TEXT NOT NULL,
    "StationId" INTEGER NULL,
    "Details" TEXT NULL,
    "RemoteAddress" TEXT NULL,
    "Success" INTEGER NOT NULL
);


CREATE TABLE "CartwallLayouts" (
    "StationId" INTEGER NOT NULL CONSTRAINT "PK_CartwallLayouts" PRIMARY KEY AUTOINCREMENT,
    "Json" TEXT NOT NULL,
    "UpdatedAtUtc" TEXT NOT NULL,
    "UpdatedBy" TEXT NULL
);


CREATE TABLE "Clocks" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_Clocks" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "Code" TEXT NOT NULL,
    "Name" TEXT NOT NULL,
    "Color" TEXT NULL,
    "LogListId" INTEGER NOT NULL,
    "Notes" TEXT NULL,
    "UpdatedAtUtc" TEXT NOT NULL
);


CREATE TABLE "EncoderProfiles" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_EncoderProfiles" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "Name" TEXT NOT NULL,
    "IsEnabled" INTEGER NOT NULL,
    "ServerKind" INTEGER NOT NULL,
    "Host" TEXT NOT NULL,
    "Port" INTEGER NOT NULL,
    "Mount" TEXT NOT NULL,
    "User" TEXT NOT NULL,
    "Password" TEXT NOT NULL,
    "Codec" INTEGER NOT NULL,
    "BitrateKbps" INTEGER NOT NULL,
    "SampleRate" INTEGER NOT NULL,
    "Channels" INTEGER NOT NULL,
    "StreamName" TEXT NULL,
    "Description" TEXT NULL,
    "Genre" TEXT NULL,
    "Url" TEXT NULL,
    "IsPublic" INTEGER NOT NULL,
    "MetadataMode" INTEGER NOT NULL,
    "MetadataDelaySeconds" INTEGER NOT NULL,
    "ProcessorCommand" TEXT NULL,
    "ExtraFfmpegArgs" TEXT NULL,
    "MetadataMount" TEXT NULL,
    "SignalSource" INTEGER NOT NULL,
    "RelayFromMount" TEXT NULL,
    "UpdatedAtUtc" TEXT NOT NULL
);


CREATE TABLE "Events" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_Events" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "Name" TEXT NOT NULL,
    "IsEnabled" INTEGER NOT NULL,
    "ScheduleKind" INTEGER NOT NULL,
    "OnceLocal" TEXT NULL,
    "DaysMask" INTEGER NOT NULL,
    "HoursMask" INTEGER NOT NULL,
    "Minutes" TEXT NOT NULL,
    "Second" INTEGER NOT NULL,
    "FromDate" TEXT NULL,
    "ToDate" TEXT NULL,
    "LeadSeconds" INTEGER NOT NULL,
    "ActionsXml" TEXT NOT NULL,
    "LastFiredUtc" TEXT NULL,
    "UpdatedAtUtc" TEXT NOT NULL,
    "UpdatedBy" TEXT NULL
);


CREATE TABLE "Incidents" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_Incidents" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "AtUtc" TEXT NOT NULL,
    "Kind" TEXT NOT NULL,
    "Message" TEXT NOT NULL,
    "EntryId" INTEGER NULL,
    "Source" TEXT NOT NULL
);


CREATE TABLE "LogHours" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_LogHours" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "HourStartUtc" TEXT NOT NULL,
    "ClockId" INTEGER NULL,
    "ClockName" TEXT NULL,
    "GeneratedAtUtc" TEXT NOT NULL,
    "PlannedMs" INTEGER NOT NULL,
    "DeltaMs" INTEGER NOT NULL,
    "ScreensMs" INTEGER NOT NULL,
    "State" INTEGER NOT NULL,
    "ConflictsJson" TEXT NOT NULL,
    "LogListId" INTEGER NOT NULL,
    "IsManuallyEdited" INTEGER NOT NULL,
    "MusicTemplateId" INTEGER NULL,
    "MusicTemplateName" TEXT NULL,
    "Version" INTEGER NOT NULL,
    "EditedBy" TEXT NULL,
    "EditedFrom" TEXT NULL,
    "EditedAtUtc" TEXT NULL,
    "IsFree" INTEGER NOT NULL DEFAULT 0,
    "LoadedVersion" INTEGER NULL,
    "DroppedEntryIds" TEXT NULL
);


CREATE TABLE "LogLists" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_LogLists" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "Code" TEXT NOT NULL,
    "Name" TEXT NOT NULL,
    "InsertOffsetMin" INTEGER NULL,
    "SortOrder" INTEGER NOT NULL,
    "TargetMs" INTEGER NULL
);


CREATE TABLE "MusicTemplates" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_MusicTemplates" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "Code" TEXT NOT NULL,
    "Name" TEXT NOT NULL,
    "Notes" TEXT NULL,
    "UpdatedAtUtc" TEXT NOT NULL
);


CREATE TABLE "NowPlayingSettings" (
    "StationId" INTEGER NOT NULL CONSTRAINT "PK_NowPlayingSettings" PRIMARY KEY AUTOINCREMENT,
    "TitleFormat" TEXT NOT NULL,
    "DefaultDisplay" TEXT NULL,
    "Kinds" TEXT NOT NULL,
    "ResetOnOtherKinds" INTEGER NOT NULL,
    "TextFile" TEXT NULL,
    "JsonFile" TEXT NULL,
    "XmlFile" TEXT NULL,
    "WebhookUrl" TEXT NULL,
    "UpdatedAtUtc" TEXT NOT NULL
);


CREATE TABLE "PlaylistEntries" (
    "Id" INTEGER NOT NULL,
    "StationId" INTEGER NOT NULL,
    "Sequence" INTEGER NOT NULL,
    "MediaItemId" INTEGER NULL,
    "Kind" INTEGER NOT NULL,
    "Title" TEXT NOT NULL,
    "Artist" TEXT NOT NULL,
    "FilePath" TEXT NOT NULL,
    "DurationMs" INTEGER NOT NULL,
    "CueInMs" INTEGER NOT NULL,
    "CueOutMs" INTEGER NULL,
    "SegueMs" INTEGER NULL,
    "IntroEndMs" INTEGER NULL,
    "OutroStartMs" INTEGER NULL,
    "FadeOutMs" INTEGER NOT NULL,
    "GainDb" REAL NOT NULL,
    "Timing" INTEGER NOT NULL,
    "FixedTimeUtc" TEXT NULL,
    "Status" INTEGER NOT NULL,
    "ScheduledAtUtc" TEXT NULL,
    "StartedAtUtc" TEXT NULL,
    "EndedAtUtc" TEXT NULL,
    "Note" TEXT NULL,
    "Origin" INTEGER NOT NULL,
    "LogHourUtc" TEXT NULL,
    "Screen" TEXT NULL,
    "AirAnchorUtc" TEXT NULL,
    "AirStoppedAtUtc" TEXT NULL,
    "UpdatedAtUtc" TEXT NOT NULL,
    "OverlayMediaItemId" INTEGER NULL,
    "OverlayFilePath" TEXT NULL,
    "OverlayTitle" TEXT NULL,
    "OverlayDurationMs" INTEGER NOT NULL,
    "OverlayCueInMs" INTEGER NOT NULL,
    "OverlayCueOutMs" INTEGER NOT NULL,
    "OverlayOffsetMs" INTEGER NOT NULL,
    "OverlayDuckDb" REAL NOT NULL,
    "OverlayDuckDownMs" INTEGER NOT NULL,
    "OverlayDuckUpMs" INTEGER NOT NULL,
    "OverlayGainDb" REAL NOT NULL,
    "DuckDb" REAL NULL,
    "DuckDownMs" INTEGER NULL,
    "DuckUpMs" INTEGER NULL,
    CONSTRAINT "PK_PlaylistEntries" PRIMARY KEY ("StationId", "Id")
);


CREATE TABLE "RotationRules" (
    "StationId" INTEGER NOT NULL CONSTRAINT "PK_RotationRules" PRIMARY KEY AUTOINCREMENT,
    "ArtistSeparationMin" INTEGER NOT NULL,
    "TitleSeparationMin" INTEGER NOT NULL,
    "AlbumSeparationMin" INTEGER NOT NULL,
    "NoConsecutiveSlow" INTEGER NOT NULL,
    "SlowEnergyMax" INTEGER NOT NULL,
    "RandomWindowPercent" INTEGER NOT NULL,
    "HourToleranceSec" INTEGER NOT NULL,
    "TrackSeparationMin" INTEGER NOT NULL,
    "MaxPenalty" INTEGER NOT NULL,
    "TrackPenalty" INTEGER NOT NULL,
    "TitlePenalty" INTEGER NOT NULL,
    "ArtistPenalty" INTEGER NOT NULL,
    "AlbumPenalty" INTEGER NOT NULL,
    "EnergyPenalty" INTEGER NOT NULL
);


CREATE TABLE "ScanRuns" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_ScanRuns" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "ScanRootId" INTEGER NULL,
    "StartedAt" TEXT NOT NULL,
    "FinishedAt" TEXT NULL,
    "FilesSeen" INTEGER NOT NULL,
    "Added" INTEGER NOT NULL,
    "Updated" INTEGER NOT NULL,
    "Missing" INTEGER NOT NULL,
    "Duplicates" INTEGER NOT NULL,
    "Errors" INTEGER NOT NULL,
    "Notes" TEXT NULL
);


CREATE TABLE "ServerSettings" (
    "Key" TEXT NOT NULL CONSTRAINT "PK_ServerSettings" PRIMARY KEY,
    "Value" TEXT NOT NULL,
    "UpdatedAtUtc" TEXT NOT NULL
);


CREATE TABLE "Stations" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_Stations" PRIMARY KEY AUTOINCREMENT,
    "Code" TEXT NOT NULL,
    "Name" TEXT NOT NULL,
    "TimeZone" TEXT NOT NULL,
    "CreatedAt" TEXT NOT NULL,
    "IsEnabled" INTEGER NOT NULL
);


CREATE TABLE "SyncVersions" (
    "StationId" INTEGER NOT NULL,
    "Domain" TEXT NOT NULL,
    "Version" INTEGER NOT NULL,
    "UpdatedAtUtc" TEXT NOT NULL,
    CONSTRAINT "PK_SyncVersions" PRIMARY KEY ("StationId", "Domain")
);


CREATE TABLE "TriggerBindings" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_TriggerBindings" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "Kind" INTEGER NOT NULL,
    "Key" TEXT NOT NULL,
    "Name" TEXT NULL,
    "IsEnabled" INTEGER NOT NULL,
    "ActionsXml" TEXT NOT NULL,
    "UpdatedAtUtc" TEXT NOT NULL
);


CREATE TABLE "Users" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_Users" PRIMARY KEY AUTOINCREMENT,
    "Username" TEXT NOT NULL,
    "DisplayName" TEXT NOT NULL,
    "PasswordHash" TEXT NOT NULL,
    "Role" INTEGER NOT NULL,
    "IsEnabled" INTEGER NOT NULL,
    "AllowedStations" TEXT NOT NULL,
    "CreatedAtUtc" TEXT NOT NULL,
    "LastLoginUtc" TEXT NULL,
    "IsSuperAdmin" INTEGER NOT NULL DEFAULT 0,
    "IamStamp" TEXT NULL
);


CREATE TABLE "ClockSlots" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_ClockSlots" PRIMARY KEY AUTOINCREMENT,
    "ClockId" INTEGER NOT NULL,
    "Position" INTEGER NOT NULL,
    "Kind" INTEGER NOT NULL,
    "Label" TEXT NULL,
    "OffsetMs" INTEGER NOT NULL,
    "Timing" INTEGER NOT NULL,
    "MediaItemId" INTEGER NULL,
    "MusicTemplateId" INTEGER NULL,
    "Source_CategoryId" INTEGER NULL,
    "Source_VirtualFolderId" INTEGER NULL,
    "Source_YearFrom" INTEGER NULL,
    "Source_YearTo" INTEGER NULL,
    "Source_EnergyMin" INTEGER NULL,
    "Source_EnergyMax" INTEGER NULL,
    "Source_Genre" TEXT NULL,
    "Source_Mood" TEXT NULL,
    "FillUntilMs" INTEGER NULL,
    "MaxItems" INTEGER NULL,
    "Block" INTEGER NOT NULL,
    "LogListId" INTEGER NULL,
    "DurationMs" INTEGER NULL,
    CONSTRAINT "FK_ClockSlots_Clocks_ClockId" FOREIGN KEY ("ClockId") REFERENCES "Clocks" ("Id") ON DELETE CASCADE
);


CREATE TABLE "GridAssignments" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_GridAssignments" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "DayOfWeek" INTEGER NOT NULL,
    "Hour" INTEGER NOT NULL,
    "ClockId" INTEGER NOT NULL,
    "Rotation" TEXT NOT NULL,
    "LogListId" INTEGER NOT NULL,
    "MusicTemplateId" INTEGER NULL,
    CONSTRAINT "FK_GridAssignments_Clocks_ClockId" FOREIGN KEY ("ClockId") REFERENCES "Clocks" ("Id") ON DELETE CASCADE
);


CREATE TABLE "GridExceptions" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_GridExceptions" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "Date" TEXT NOT NULL,
    "Hour" INTEGER NULL,
    "ClockId" INTEGER NOT NULL,
    "Note" TEXT NULL,
    "LogListId" INTEGER NOT NULL,
    "MusicTemplateId" INTEGER NULL,
    CONSTRAINT "FK_GridExceptions_Clocks_ClockId" FOREIGN KEY ("ClockId") REFERENCES "Clocks" ("Id") ON DELETE CASCADE
);


CREATE TABLE "LogEntries" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_LogEntries" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "LogHourId" INTEGER NOT NULL,
    "Position" INTEGER NOT NULL,
    "MediaItemId" INTEGER NULL,
    "Kind" INTEGER NOT NULL,
    "Title" TEXT NOT NULL,
    "Artist" TEXT NOT NULL,
    "FilePath" TEXT NOT NULL,
    "DurationMs" INTEGER NOT NULL,
    "CueInMs" INTEGER NOT NULL,
    "CueOutMs" INTEGER NULL,
    "SegueMs" INTEGER NULL,
    "IntroEndMs" INTEGER NULL,
    "OutroStartMs" INTEGER NULL,
    "FadeOutMs" INTEGER NOT NULL,
    "GainDb" REAL NOT NULL,
    "Timing" INTEGER NOT NULL,
    "FixedTimeUtc" TEXT NULL,
    "ScheduledAtUtc" TEXT NOT NULL,
    "AirLengthMs" INTEGER NOT NULL,
    "ClockSlotId" INTEGER NULL,
    "SourceLabel" TEXT NULL,
    "Note" TEXT NULL,
    "PlaylistEntryId" INTEGER NULL,
    "State" INTEGER NOT NULL,
    "ScreenListId" INTEGER NULL,
    "ScreenName" TEXT NULL,
    "OverlayMediaItemId" INTEGER NULL,
    "OverlayFilePath" TEXT NULL,
    "OverlayTitle" TEXT NULL,
    "OverlayDurationMs" INTEGER NOT NULL,
    "OverlayCueInMs" INTEGER NOT NULL,
    "OverlayCueOutMs" INTEGER NOT NULL,
    "OverlayOffsetMs" INTEGER NOT NULL,
    "OverlayDuckDb" REAL NOT NULL,
    "OverlayDuckDownMs" INTEGER NOT NULL,
    "OverlayDuckUpMs" INTEGER NOT NULL,
    "OverlayGainDb" REAL NOT NULL,
    "DuckDb" REAL NULL,
    "DuckDownMs" INTEGER NULL,
    "DuckUpMs" INTEGER NULL,
    "VoiceSlotMs" INTEGER NULL,
    "VoiceSlotPrevEntryId" INTEGER NULL,
    "VoiceSlotPrevSegueMs" INTEGER NULL,
    "VoiceSlotPrevFadeOutMs" INTEGER NULL,
    "VoiceSlotPrevIntroEndMs" INTEGER NULL,
    CONSTRAINT "FK_LogEntries_LogHours_LogHourId" FOREIGN KEY ("LogHourId") REFERENCES "LogHours" ("Id") ON DELETE CASCADE
);


CREATE TABLE "MusicTemplateSlots" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_MusicTemplateSlots" PRIMARY KEY AUTOINCREMENT,
    "MusicTemplateId" INTEGER NOT NULL,
    "Position" INTEGER NOT NULL,
    "Label" TEXT NULL,
    "Source_CategoryId" INTEGER NULL,
    "Source_VirtualFolderId" INTEGER NULL,
    "Source_YearFrom" INTEGER NULL,
    "Source_YearTo" INTEGER NULL,
    "Source_EnergyMin" INTEGER NULL,
    "Source_EnergyMax" INTEGER NULL,
    "Source_Genre" TEXT NULL,
    "Source_Mood" TEXT NULL,
    "Block" INTEGER NOT NULL,
    CONSTRAINT "FK_MusicTemplateSlots_MusicTemplates_MusicTemplateId" FOREIGN KEY ("MusicTemplateId") REFERENCES "MusicTemplates" ("Id") ON DELETE CASCADE
);


CREATE TABLE "Categories" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_Categories" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "ParentId" INTEGER NULL,
    "Code" TEXT NOT NULL,
    "Name" TEXT NOT NULL,
    "Kind" INTEGER NOT NULL,
    "Color" TEXT NULL,
    "SortOrder" INTEGER NOT NULL,
    CONSTRAINT "FK_Categories_Categories_ParentId" FOREIGN KEY ("ParentId") REFERENCES "Categories" ("Id") ON DELETE RESTRICT,
    CONSTRAINT "FK_Categories_Stations_StationId" FOREIGN KEY ("StationId") REFERENCES "Stations" ("Id") ON DELETE CASCADE
);


CREATE TABLE "ScanRoots" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_ScanRoots" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "Path" TEXT NOT NULL,
    "Recursive" INTEGER NOT NULL,
    "IsEnabled" INTEGER NOT NULL,
    "Watch" INTEGER NOT NULL,
    "DefaultCategoryId" INTEGER NULL,
    "DefaultKind" INTEGER NOT NULL,
    "LastScanAt" TEXT NULL,
    CONSTRAINT "FK_ScanRoots_Stations_StationId" FOREIGN KEY ("StationId") REFERENCES "Stations" ("Id") ON DELETE CASCADE
);


CREATE TABLE "VirtualFolders" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_VirtualFolders" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "ParentId" INTEGER NULL,
    "Name" TEXT NOT NULL,
    "Path" TEXT NOT NULL,
    "SortOrder" INTEGER NOT NULL,
    CONSTRAINT "FK_VirtualFolders_Stations_StationId" FOREIGN KEY ("StationId") REFERENCES "Stations" ("Id") ON DELETE CASCADE,
    CONSTRAINT "FK_VirtualFolders_VirtualFolders_ParentId" FOREIGN KEY ("ParentId") REFERENCES "VirtualFolders" ("Id") ON DELETE RESTRICT
);


CREATE TABLE "ApiSessions" (
    "Id" TEXT NOT NULL CONSTRAINT "PK_ApiSessions" PRIMARY KEY,
    "UserId" INTEGER NOT NULL,
    "ClientName" TEXT NULL,
    "CreatedAtUtc" TEXT NOT NULL,
    "LastSeenUtc" TEXT NOT NULL,
    "SecondFactorAtUtc" TEXT NULL,
    "RenewalHash" TEXT NULL,
    "RenewalExpiresUtc" TEXT NULL,
    "PasswordStamp" TEXT NOT NULL,
    "EndedAtUtc" TEXT NULL,
    CONSTRAINT "FK_ApiSessions_Users_UserId" FOREIGN KEY ("UserId") REFERENCES "Users" ("Id") ON DELETE CASCADE
);


CREATE TABLE "UserPermissions" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_UserPermissions" PRIMARY KEY AUTOINCREMENT,
    "UserId" INTEGER NOT NULL,
    "Pattern" TEXT NOT NULL,
    "Station" TEXT NOT NULL,
    "Deny" INTEGER NOT NULL,
    CONSTRAINT "FK_UserPermissions_Users_UserId" FOREIGN KEY ("UserId") REFERENCES "Users" ("Id") ON DELETE CASCADE
);


CREATE TABLE "UserRecoveryCodes" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_UserRecoveryCodes" PRIMARY KEY AUTOINCREMENT,
    "UserId" INTEGER NOT NULL,
    "CodeHash" TEXT NOT NULL,
    "UsedAtUtc" TEXT NULL,
    CONSTRAINT "FK_UserRecoveryCodes_Users_UserId" FOREIGN KEY ("UserId") REFERENCES "Users" ("Id") ON DELETE CASCADE
);


CREATE TABLE "UserTotp" (
    "UserId" INTEGER NOT NULL CONSTRAINT "PK_UserTotp" PRIMARY KEY,
    "SecretProtected" TEXT NOT NULL,
    "ConfirmedAtUtc" TEXT NULL,
    "LastStep" INTEGER NOT NULL,
    "EnrollNonce" TEXT NULL,
    "CreatedAtUtc" TEXT NOT NULL,
    CONSTRAINT "FK_UserTotp_Users_UserId" FOREIGN KEY ("UserId") REFERENCES "Users" ("Id") ON DELETE CASCADE
);


CREATE TABLE "ClockSlotBranches" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_ClockSlotBranches" PRIMARY KEY AUTOINCREMENT,
    "ClockSlotId" INTEGER NOT NULL,
    "Position" INTEGER NOT NULL,
    "Label" TEXT NULL,
    "DaysMask" INTEGER NOT NULL,
    "FromMinute" INTEGER NOT NULL,
    "ToMinute" INTEGER NOT NULL,
    "Kind" INTEGER NULL,
    "MediaItemId" INTEGER NULL,
    "Source_CategoryId" INTEGER NULL,
    "Source_VirtualFolderId" INTEGER NULL,
    "Source_YearFrom" INTEGER NULL,
    "Source_YearTo" INTEGER NULL,
    "Source_EnergyMin" INTEGER NULL,
    "Source_EnergyMax" INTEGER NULL,
    "Source_Genre" TEXT NULL,
    "Source_Mood" TEXT NULL,
    CONSTRAINT "FK_ClockSlotBranches_ClockSlots_ClockSlotId" FOREIGN KEY ("ClockSlotId") REFERENCES "ClockSlots" ("Id") ON DELETE CASCADE
);


CREATE TABLE "CategoryRules" (
    "CategoryId" INTEGER NOT NULL CONSTRAINT "PK_CategoryRules" PRIMARY KEY,
    "TitleSeparationMin" INTEGER NULL,
    "ArtistSeparationMin" INTEGER NULL,
    "MaxPerHour" INTEGER NULL,
    "TrackSeparationMin" INTEGER NULL,
    "AlbumSeparationMin" INTEGER NULL,
    "MaxPenalty" INTEGER NULL,
    CONSTRAINT "FK_CategoryRules_Categories_CategoryId" FOREIGN KEY ("CategoryId") REFERENCES "Categories" ("Id") ON DELETE CASCADE
);


CREATE TABLE "MediaItems" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_MediaItems" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "CategoryId" INTEGER NULL,
    "Kind" INTEGER NOT NULL,
    "FilePath" TEXT NOT NULL,
    "FilePathHash" TEXT NOT NULL,
    "FileSize" INTEGER NOT NULL,
    "FileModifiedAt" TEXT NOT NULL,
    "ContentHash" TEXT NULL,
    "DuplicateOfId" INTEGER NULL,
    "IsMissing" INTEGER NOT NULL,
    "IsEnabled" INTEGER NOT NULL,
    "Title" TEXT NOT NULL,
    "Artist" TEXT NOT NULL,
    "Album" TEXT NULL,
    "AlbumArtist" TEXT NULL,
    "Year" INTEGER NULL,
    "Genre" TEXT NULL,
    "Label" TEXT NULL,
    "Publisher" TEXT NULL,
    "Author" TEXT NULL,
    "Composer" TEXT NULL,
    "Isrc" TEXT NULL,
    "Language" TEXT NULL,
    "Bpm" INTEGER NULL,
    "MusicalKey" TEXT NULL,
    "Mood" TEXT NULL,
    "Energy" INTEGER NULL,
    "Comment" TEXT NULL,
    "SearchText" TEXT NOT NULL,
    "DurationMs" INTEGER NOT NULL,
    "SampleRate" INTEGER NULL,
    "Channels" INTEGER NULL,
    "BitrateKbps" INTEGER NULL,
    "Codec" TEXT NULL,
    "LoudnessLufs" REAL NULL,
    "LoudnessRangeLu" REAL NULL,
    "TruePeakDbtp" REAL NULL,
    "ReplayGainDb" REAL NULL,
    "AnalyzedAt" TEXT NULL,
    "WaveformPeaks" BLOB NULL,
    "WaveformMsPerColumn" INTEGER NOT NULL,
    "AutoCueInMs" INTEGER NULL,
    "AutoCueOutMs" INTEGER NULL,
    "AutoSegueMs" INTEGER NULL,
    "AutoOutroStartMs" INTEGER NULL,
    "AutoFadeInMs" INTEGER NULL,
    "CueInMs" INTEGER NULL,
    "CueOutMs" INTEGER NULL,
    "IntroEndMs" INTEGER NULL,
    "OutroStartMs" INTEGER NULL,
    "SegueMs" INTEGER NULL,
    "FadeInMs" INTEGER NULL,
    "FadeOutMs" INTEGER NULL,
    "GainOverrideDb" REAL NULL,
    "Intro2Ms" INTEGER NULL,
    "Intro3Ms" INTEGER NULL,
    "HookInMs" INTEGER NULL,
    "HookFadeMs" INTEGER NULL,
    "HookOutMs" INTEGER NULL,
    "LoopInMs" INTEGER NULL,
    "LoopOutMs" INTEGER NULL,
    "AnchorMs" INTEGER NULL,
    "NoIntro" INTEGER NOT NULL DEFAULT 0,
    "NoOutro" INTEGER NOT NULL DEFAULT 0,
    "NoSegue" INTEGER NOT NULL DEFAULT 0,
    "AutoHookInMs" INTEGER NULL,
    "AutoHookOutMs" INTEGER NULL,
    "AddedAt" TEXT NOT NULL,
    "UpdatedAt" TEXT NOT NULL,
    "LastPlayedAt" TEXT NULL,
    "PlayCount" INTEGER NOT NULL,
    "StartDate" TEXT NULL,
    "EndDate" TEXT NULL,
    "DaypartHoursMask" INTEGER NOT NULL,
    "DaypartDaysMask" INTEGER NOT NULL,
    "WeekMask" TEXT NULL,
    CONSTRAINT "FK_MediaItems_Categories_CategoryId" FOREIGN KEY ("CategoryId") REFERENCES "Categories" ("Id") ON DELETE SET NULL,
    CONSTRAINT "FK_MediaItems_Stations_StationId" FOREIGN KEY ("StationId") REFERENCES "Stations" ("Id") ON DELETE CASCADE
);


CREATE TABLE "AdCampaigns" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_AdCampaigns" PRIMARY KEY AUTOINCREMENT,
    "StationId" INTEGER NOT NULL,
    "Name" TEXT NOT NULL,
    "Advertiser" TEXT NULL,
    "MediaItemId" INTEGER NOT NULL,
    "StartDate" TEXT NOT NULL,
    "EndDate" TEXT NOT NULL,
    "Priority" INTEGER NOT NULL,
    "IsActive" INTEGER NOT NULL,
    "Notes" TEXT NULL,
    "CreatedAtUtc" TEXT NOT NULL,
    CONSTRAINT "FK_AdCampaigns_MediaItems_MediaItemId" FOREIGN KEY ("MediaItemId") REFERENCES "MediaItems" ("Id") ON DELETE CASCADE
);


CREATE TABLE "MediaItemCategories" (
    "MediaItemId" INTEGER NOT NULL,
    "CategoryId" INTEGER NOT NULL,
    "AddedAt" TEXT NOT NULL,
    CONSTRAINT "PK_MediaItemCategories" PRIMARY KEY ("MediaItemId", "CategoryId"),
    CONSTRAINT "FK_MediaItemCategories_Categories_CategoryId" FOREIGN KEY ("CategoryId") REFERENCES "Categories" ("Id") ON DELETE CASCADE,
    CONSTRAINT "FK_MediaItemCategories_MediaItems_MediaItemId" FOREIGN KEY ("MediaItemId") REFERENCES "MediaItems" ("Id") ON DELETE CASCADE
);


CREATE TABLE "VirtualFolderItems" (
    "VirtualFolderId" INTEGER NOT NULL,
    "MediaItemId" INTEGER NOT NULL,
    "AddedAt" TEXT NOT NULL,
    "SortOrder" INTEGER NOT NULL,
    CONSTRAINT "PK_VirtualFolderItems" PRIMARY KEY ("VirtualFolderId", "MediaItemId"),
    CONSTRAINT "FK_VirtualFolderItems_MediaItems_MediaItemId" FOREIGN KEY ("MediaItemId") REFERENCES "MediaItems" ("Id") ON DELETE CASCADE,
    CONSTRAINT "FK_VirtualFolderItems_VirtualFolders_VirtualFolderId" FOREIGN KEY ("VirtualFolderId") REFERENCES "VirtualFolders" ("Id") ON DELETE CASCADE
);


CREATE TABLE "AdCampaignSlots" (
    "Id" INTEGER NOT NULL CONSTRAINT "PK_AdCampaignSlots" PRIMARY KEY AUTOINCREMENT,
    "AdCampaignId" INTEGER NOT NULL,
    "DayOfWeek" INTEGER NOT NULL,
    "Hour" INTEGER NOT NULL,
    "LogListId" INTEGER NOT NULL,
    "Count" INTEGER NOT NULL,
    CONSTRAINT "FK_AdCampaignSlots_AdCampaigns_AdCampaignId" FOREIGN KEY ("AdCampaignId") REFERENCES "AdCampaigns" ("Id") ON DELETE CASCADE
);


CREATE UNIQUE INDEX "IX_ActionLists_StationId_Name" ON "ActionLists" ("StationId", "Name");


CREATE INDEX "IX_AdCampaigns_MediaItemId" ON "AdCampaigns" ("MediaItemId");


CREATE INDEX "IX_AdCampaigns_StationId_EndDate" ON "AdCampaigns" ("StationId", "EndDate");


CREATE UNIQUE INDEX "IX_AdCampaignSlots_AdCampaignId_LogListId_DayOfWeek_Hour" ON "AdCampaignSlots" ("AdCampaignId", "LogListId", "DayOfWeek", "Hour");


CREATE UNIQUE INDEX "IX_AircheckArchive_StationCode_LocalDate_Hour" ON "AircheckArchive" ("StationCode", "LocalDate", "Hour");


CREATE INDEX "IX_ApiSessions_UserId" ON "ApiSessions" ("UserId");


CREATE UNIQUE INDEX "IX_AsRun_StationId_ClientKey" ON "AsRun" ("StationId", "ClientKey");


CREATE INDEX "IX_AsRun_StationId_StartedAtUtc" ON "AsRun" ("StationId", "StartedAtUtc");


CREATE INDEX "IX_Audit_AtUtc" ON "Audit" ("AtUtc");


CREATE INDEX "IX_Audit_User_AtUtc" ON "Audit" ("User", "AtUtc");


CREATE INDEX "IX_Categories_ParentId" ON "Categories" ("ParentId");


CREATE UNIQUE INDEX "IX_Categories_StationId_Code" ON "Categories" ("StationId", "Code");


CREATE UNIQUE INDEX "IX_Clocks_StationId_Code" ON "Clocks" ("StationId", "Code");


CREATE INDEX "IX_ClockSlotBranches_ClockSlotId_Position" ON "ClockSlotBranches" ("ClockSlotId", "Position");


CREATE INDEX "IX_ClockSlots_ClockId_Position" ON "ClockSlots" ("ClockId", "Position");


CREATE UNIQUE INDEX "IX_EncoderProfiles_StationId_Name" ON "EncoderProfiles" ("StationId", "Name");


CREATE UNIQUE INDEX "IX_Events_StationId_Name" ON "Events" ("StationId", "Name");


CREATE INDEX "IX_GridAssignments_ClockId" ON "GridAssignments" ("ClockId");


CREATE UNIQUE INDEX "IX_GridAssignments_StationId_LogListId_DayOfWeek_Hour_Rotation" ON "GridAssignments" ("StationId", "LogListId", "DayOfWeek", "Hour", "Rotation");


CREATE INDEX "IX_GridExceptions_ClockId" ON "GridExceptions" ("ClockId");


CREATE INDEX "IX_GridExceptions_StationId_Date" ON "GridExceptions" ("StationId", "Date");


CREATE INDEX "IX_Incidents_StationId_AtUtc" ON "Incidents" ("StationId", "AtUtc");


CREATE INDEX "IX_LogEntries_LogHourId_Position" ON "LogEntries" ("LogHourId", "Position");


CREATE INDEX "IX_LogEntries_MediaItemId" ON "LogEntries" ("MediaItemId");


CREATE INDEX "IX_LogEntries_StationId_ScheduledAtUtc" ON "LogEntries" ("StationId", "ScheduledAtUtc");


CREATE UNIQUE INDEX "IX_LogHours_StationId_LogListId_HourStartUtc" ON "LogHours" ("StationId", "LogListId", "HourStartUtc");


CREATE UNIQUE INDEX "IX_LogLists_StationId_Code" ON "LogLists" ("StationId", "Code");


CREATE INDEX "IX_MediaItemCategories_CategoryId" ON "MediaItemCategories" ("CategoryId");


CREATE INDEX "IX_MediaItems_CategoryId" ON "MediaItems" ("CategoryId");


CREATE INDEX "IX_MediaItems_DuplicateOfId" ON "MediaItems" ("DuplicateOfId");


CREATE INDEX "IX_MediaItems_StationId_AddedAt" ON "MediaItems" ("StationId", "AddedAt");


CREATE INDEX "IX_MediaItems_StationId_Artist" ON "MediaItems" ("StationId", "Artist");


CREATE INDEX "IX_MediaItems_StationId_ContentHash" ON "MediaItems" ("StationId", "ContentHash");


CREATE UNIQUE INDEX "IX_MediaItems_StationId_FilePathHash" ON "MediaItems" ("StationId", "FilePathHash");


CREATE INDEX "IX_MediaItems_StationId_IsMissing_IsEnabled" ON "MediaItems" ("StationId", "IsMissing", "IsEnabled");


CREATE INDEX "IX_MediaItems_StationId_Kind_CategoryId" ON "MediaItems" ("StationId", "Kind", "CategoryId");


CREATE INDEX "IX_MediaItems_StationId_LastPlayedAt" ON "MediaItems" ("StationId", "LastPlayedAt");


CREATE INDEX "IX_MediaItems_StationId_Title" ON "MediaItems" ("StationId", "Title");


CREATE UNIQUE INDEX "IX_MusicTemplates_StationId_Code" ON "MusicTemplates" ("StationId", "Code");


CREATE INDEX "IX_MusicTemplateSlots_MusicTemplateId_Position" ON "MusicTemplateSlots" ("MusicTemplateId", "Position");


CREATE INDEX "IX_PlaylistEntries_StationId_Sequence" ON "PlaylistEntries" ("StationId", "Sequence");


CREATE INDEX "IX_PlaylistEntries_StationId_Status" ON "PlaylistEntries" ("StationId", "Status");


CREATE INDEX "IX_ScanRoots_StationId" ON "ScanRoots" ("StationId");


CREATE INDEX "IX_ScanRuns_StationId_StartedAt" ON "ScanRuns" ("StationId", "StartedAt");


CREATE UNIQUE INDEX "IX_Stations_Code" ON "Stations" ("Code");


CREATE INDEX "IX_TriggerBindings_StationId_Kind" ON "TriggerBindings" ("StationId", "Kind");


CREATE UNIQUE INDEX "IX_UserPermissions_UserId_Pattern_Station" ON "UserPermissions" ("UserId", "Pattern", "Station");


CREATE INDEX "IX_UserRecoveryCodes_UserId" ON "UserRecoveryCodes" ("UserId");


CREATE UNIQUE INDEX "IX_Users_Username" ON "Users" ("Username");


CREATE INDEX "IX_VirtualFolderItems_MediaItemId" ON "VirtualFolderItems" ("MediaItemId");


CREATE INDEX "IX_VirtualFolders_ParentId" ON "VirtualFolders" ("ParentId");


CREATE UNIQUE INDEX "IX_VirtualFolders_StationId_Path" ON "VirtualFolders" ("StationId", "Path");


