//! ViewModels partages : l'antenne, ses decks, sa playlist, le cartoucheur, la connexion.

pub mod aircheck_view_model;
mod audition_meter_view_model;
mod campaign_editor_view_model;
mod cart_cell_view_model;
mod cartwall_view_model;
mod category_tree_picker_view_model;
mod clock_branch_view_model;
mod clock_editor_view_model;
pub mod clock_planner;
mod conflict_row_view_model;
mod connect_view_model;
pub mod console_settings_view_model;
mod contract_values;
pub mod cue_editor_view_model;
pub mod cue_time;
mod deck_view_model;
pub mod design_data;
mod encoder_status_view_model;
mod enums;
mod generate_view_model;
mod grid_editor_view_model;
mod kind_chip;
mod list_sync;
mod listen_volume_view_model;
mod load_hour_choice;
mod log_editor_view_model;
mod main_view_model;
pub mod media_browser_view_model;
pub mod media_detail_view_model;
mod media_import_queue;
mod media_insert_target;
mod media_item_picker;
pub mod mix_editor_view_model;
mod playlist_insert_target;
mod playlist_item_view_model;
mod programming_items;
mod rules_editor_view_model;
pub mod sequence_editor_view_model;
mod server_admin_link;
pub mod settings_view_model;
mod station_item;
pub mod time_text;
pub mod transport_lock;
pub mod voice_over_view_model;
pub mod voice_overlay_text;
pub mod voice_track_view_model;

pub use aircheck_view_model::{
    AircheckBitrateChoice, AircheckDayViewModel, AircheckDownloadItem, AircheckDownloadState, AircheckHourViewModel, AircheckOptions,
    AircheckViewModel,
};
pub use audition_meter_view_model::AuditionMeterViewModel;
pub use campaign_editor_view_model::{
    CampaignCellViewModel, CampaignColumnViewModel, CampaignEditorViewModel, CampaignRowViewModel, SpotChoice, period_text,
};
pub use cart_cell_view_model::{CartCellViewModel, CartPageViewModel};
pub use cartwall_view_model::{CartMedia, CartwallPaneViewModel, CartwallViewModel, MediaResolver, MediaSearcher, Notify};
pub use category_tree_picker_view_model::{CategoryTreePickerViewModel, CategoryTreeRow, type_label};
pub use clock_branch_view_model::{BranchDay, ClockBranchViewModel, PreviewDayChoice, PreviewHourChoice, parse_time};
pub use clock_editor_view_model::{
    ClockEditorViewModel, ClockRowViewModel, ClockSlotChoices, ClockSlotViewModel, SlotEdit, SlotTools, lost_condition_cases,
};
pub use conflict_row_view_model::{ConflictHelpRowViewModel, ConflictRow, ConflictTone};
pub use connect_view_model::{
    ApiFactory, ConnectErrorPlace, ConnectFailure, ConnectModeOption, ConnectOptions, ConnectStep, ConnectViewModel, ConnectionResult,
};
pub use console_settings_view_model::{ConsoleRuleViewModel, ConsoleSettingsOptions, ConsoleSettingsViewModel};
pub use contract_values::{CategoryItem, DayValue, KindValue};
pub use cue_editor_view_model::{CueEditorViewModel, CueSource, CueTransportState, FadeChoice, MarkerRowViewModel};
pub use deck_view_model::{DeckActions, DeckViewModel};
pub use encoder_status_view_model::EncoderStatusViewModel;
pub use enums::{DeckState, DeckVisualState, ItemStatus, ItemTiming, ItemType, PlayoutMode, labels};
pub use generate_view_model::{
    GenerateAction, GenerateConflictGroupViewModel, GenerateConflictRowViewModel, GeneratePreviewGroupViewModel,
    GeneratePreviewRowViewModel, GenerateViewModel, HourChoice,
};
pub use grid_editor_view_model::{
    ClockLegendItem, DISPLAY_DAYS, GridCellViewModel, GridEditorViewModel, GridExceptionRowViewModel, GridRowViewModel, RotationChoice,
    day_name, day_short, hour_label, is_light_on,
};
pub use kind_chip::KindChip;
pub use listen_volume_view_model::{ListenVolumeViewModel, ListenVolumesViewModel};
pub use load_hour_choice::{LoadHourChoice, LoadHourSpec, load_hour_choices};
pub(crate) use log_editor_view_model::loading::{local_hour_utc, shift};
pub use log_editor_view_model::{
    Entry, Hour, LogConflictViewModel, LogEditorViewModel, LogEntryViewModel, LogHourViewModel, LogListItem, LogMediaInsertOutcome,
    LogMediaPlace, LogVoicePlacement, LogVoiceTrackOpener, LogVoiceTrackRequest, ScreenConflicts, VoiceTrackReply,
};
pub(crate) use main_view_model::kind_of;
pub use main_view_model::{
    CueLoader, LogHoursSource, MainViewModel, MediaDropHandler, ReloadHourSource, deck_cues, hour_end_summary, is_top,
};
pub use media_browser_view_model::{
    MediaBrowserOptions, MediaBrowserViewModel, MediaMoveTarget, MediaNodeViewModel, MediaRowViewModel, MediaSelection, QuickFilter,
};
pub use media_detail_view_model::{MediaDetailSection, MediaDetailViewModel};
pub use media_import_queue::{LengthOf, MediaImportItem, MediaImportQueue, MediaImportState};
pub use media_insert_target::MediaInsertTarget;
pub use media_item_picker::{MediaItemPicker, MediaItemSearcher, air_length, item_title};
pub use mix_editor_view_model::{LineCuesSender, MixEditorViewModel};
pub use playlist_insert_target::{PlaylistInsertTarget, item_type, playlist_item};
pub use playlist_item_view_model::{PlaylistItemFacts, PlaylistItemViewModel};
pub use programming_items::{ClockItem, MediaItemRow, SequenceChoice, SequenceItem};
pub use rules_editor_view_model::{CategoryRuleRowViewModel, RulesEditorViewModel, RulesPreset};
pub use sequence_editor_view_model::{SequenceBlockViewModel, SequenceEditorViewModel, SequenceSlotViewModel};
pub use server_admin_link::{Launch, ServerAdminLink};
pub use station_item::{StationItem, Stations};
pub use voice_over_view_model::{VoiceOverPlace, VoiceOverTimelineModel, VoiceOverViewModel};
pub use voice_track_view_model::{VoiceLevelHistory, VoiceTrackPlace, VoiceTrackTimelineModel, VoiceTrackViewModel};
