//! Types échangés entre le serveur et le poste. Porté de `src/Shared/Radio.Contracts`, un module par fichier.
//!
//! Le JSON est celui du C#, octet pour octet : voir [`json`]. Les dates suivent [`time`]. Les classes statiques du C# sont des modules du même nom
//! (`ClockConditions.Covers` → [`clock_conditions::covers`]) ; tout est rendu accessible à la racine.

pub mod air_safety;
pub mod airchecks;
pub mod api;
pub mod cues;
pub mod encoders;
pub mod error;
mod escapes;
pub mod events;
pub mod json;
pub mod log_bulk_removal;
pub mod media;
pub mod permissions;
pub mod playout;
pub mod scheduling;
pub mod stereo_tool;
pub mod sync;
pub mod text;
pub mod theme_guard;
pub mod theme_manifest;
pub mod time;
pub mod totp;
pub mod voice_tracking;

pub use air_safety::{
    AsRunExportFormat, AsRunReportLineDto, AudioLoggerStatusDto, HealthCheckDto, HealthReportDto, HealthStatus, ReportSummaryDto,
    SilenceStateDto, TopArtistDto, TopTitleDto,
};
pub use airchecks::{AircheckDayDto, AircheckHourDto, AircheckSettingsDto, AircheckSettingsUpdateDto, aircheck_conventions};
pub use api::{
    AccessChangedDto, AirCommandDto, AirCommandResultDto, ApiErrorDto, AuditEntryDto, HealthTlsDto, HostingDto, LoginRequest,
    LoginResponse, LogoutRequest, ServerHealthDto, ServerInfoDto, SessionResumeRequest, StationCreateRequest, StationHostingDto,
    StationSummaryDto, StationUpdateRequest, UserDto, UserRole, UserUpsertRequest, WsMessageDto, api_error_codes, session_contract,
    station_hosting_states,
};
pub use cues::{HookDto, ManualCuesDto, MediaCueDto, WaveformDto, cue_none_rules, cue_rules};
pub use encoders::{
    EncoderProfileDto, EncoderSignalSource, EncoderState, EncoderStatusDto, MetadataMode, NowPlayingDto, StreamCodec, StreamServerKind,
};
pub use error::ArgumentError;
pub use events::{
    ActionListDto, ActionRunReportDto, EventDto, EventScheduleDto, InsertPosition, ScheduleKind, TriggerBindingDto, TriggerKind,
};
pub use log_bulk_removal::{LogEntriesRemovalDto, LogEntriesRemovalRequest, LogEntryRemovalLineDto};
pub use media::{
    AudioAnalysisDto, CategoryDto, CuePointsDto, ItemKind, MediaCategoryMembershipRequest, MediaCategoryMembershipResultDto,
    MediaCategoryRefusalDto, MediaDeleteRefusalDto, MediaDeleteRequest, MediaDeleteResultDto, MediaDeletedDto, MediaDetailDto,
    MediaFileOutcome, MediaHistoryDto, MediaHistoryEntryDto, MediaItemDto, MediaMoveRequest, MediaMoveResultDto, MediaMoveUndoDto,
    MediaMoveUndoGroupDto, MediaPageDto, MediaQueryDto, MediaSearchRequest, MediaTreeDto, MediaTreeNodeDto, MediaUpdateRequest,
    MediaUploadRequest, MediaUploadResultDto, ScanRunDto, ScanState, StationDto, VirtualFolderCreateRequest, VirtualFolderDto,
    VirtualFolderMoveRequest, VirtualFolderMoveResultDto, contract_version, media_category_rules, media_delete_rules, media_move_rules,
    virtual_folder_move_rules, week_masks,
};
pub use permissions::{
    AccessSummaryLine, AccountAccess, PermissionCategory, PermissionInfo, PermissionRuleDto, PermissionScope, access_summary, legacy_roles,
    perm, permission_catalog,
};
pub use playout::{
    AirLockDto, AsRunDto, HeartbeatRequest, HeartbeatResponse, IncidentDto, LevelsDto, LockHolderKind, LockResult, PlaylistEntryDto,
    StationStateDto,
};
pub use scheduling::{
    AdCampaignDto, AdCampaignPlayDto, AdCampaignReportDto, AdCampaignSlotDto, CategoryRuleDto, ClockDto, ClockSlotBranchDto, ClockSlotDto,
    ClockSlotKind, ConflictSeverity, FreeHourRequest, GenerationJobDto, GenerationJobState, GenerationListReportDto, GenerationPreviewDto,
    GenerationPreviewHourDto, GenerationReportDto, GenerationRequestDto, GenerationStep, GridAssignmentDto, GridExceptionDto,
    JudgedCondition, LoadedHourLineDto, LoadedHourRegenerationDto, LoadedHourRegenerationRequest, LoadedHourReloadDto,
    LoadedHourReloadRequest, LogEntryDto, LogHourDto, LogListDto, MusicTemplateDto, MusicTemplateSlotDto, PickSourceDto, RotationRulesDto,
    ScheduleConflictDto, ScheduleConflictHelp, ScheduleConflictKind, ScreenMovePreviewDto, ScreenMoveRequest, ScreenMoveTiming,
    clock_conditions, free_hour_on_air_rules, free_hour_rules, grid_rotation, loaded_hour_regeneration, loaded_hour_reload,
    schedule_conflict_text, screen_blocks, screen_group_text, screen_in_hour_rules, sequence_deletion, tracked_generation,
};
pub use stereo_tool::{
    BroadcastOutputDto, BroadcastOutputUpsertDto, OutputTestOutcome, OutputTestResultDto, ProcessingState, StereoToolBypassRequest,
    StereoToolLicenceRequest, StereoToolStatusDto, StereoToolStsDto, StereoToolStsUploadResultDto, StereoToolUiTicketDto,
};
pub use sync::{CategoryCreateRequest, SyncVersionsDto, sync_domains};
pub use theme_guard::{ThemeColor, ThemeGuardResult};
pub use theme_manifest::{ThemeContrastRule, ThemeDerivation, ThemeProposalDto, ThemeProposalRequest, ThemeToken, ThemeTokenKind};
pub use time::{DateTime, DateTimeKind, TimeZone};
pub use totp::{
    TotpEnrollConfirmRequest, TotpEnrollConfirmResponse, TotpEnrollRequest, TotpEnrollmentDto, TotpSessionRequest, TotpVerifyRequest,
    totp_guide,
};
pub use voice_tracking::{
    RegisterVoiceTrackRequest, VoiceDuckDto, VoiceOverlayDto, VoiceSlotFillRequest, VoiceTrackContextDto, VoiceTrackDto,
    VoiceTrackPlacementDto, VoiceTrackScheduleDayDto, VoiceTrackScheduleDto, VoiceTrackScheduleHourDto, VoiceTrackScheduleItemDto,
    VoiceTrackScheduleKind, VoiceTrackScheduleState, voice_overlay_rules, voice_slot_rules, voice_track_conventions,
};

/// Pour les macros [`record!`] et [`wire_enum!`].
#[doc(hidden)]
pub mod __private {
    pub use serde;
}
