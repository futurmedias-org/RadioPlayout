//! ViewModels partages : l'antenne, ses decks, sa playlist, le cartoucheur, la connexion.

mod audition_meter_view_model;
mod cart_cell_view_model;
mod cartwall_view_model;
mod connect_view_model;
pub mod cue_time;
mod deck_view_model;
pub mod design_data;
mod encoder_status_view_model;
mod enums;
mod kind_chip;
mod listen_volume_view_model;
mod load_hour_choice;
mod main_view_model;
mod media_insert_target;
mod playlist_insert_target;
mod playlist_item_view_model;
mod server_admin_link;
mod station_item;
pub mod time_text;
pub mod transport_lock;
pub mod voice_overlay_text;

pub use audition_meter_view_model::AuditionMeterViewModel;
pub use cart_cell_view_model::{CartCellViewModel, CartPageViewModel};
pub use cartwall_view_model::{CartMedia, CartwallPaneViewModel, CartwallViewModel, MediaResolver, MediaSearcher, Notify};
pub use connect_view_model::{
    ApiFactory, ConnectErrorPlace, ConnectFailure, ConnectModeOption, ConnectOptions, ConnectStep, ConnectViewModel, ConnectionResult,
};
pub use deck_view_model::{DeckActions, DeckViewModel};
pub use encoder_status_view_model::EncoderStatusViewModel;
pub use enums::{DeckState, DeckVisualState, ItemStatus, ItemTiming, ItemType, PlayoutMode, labels};
pub use kind_chip::KindChip;
pub use listen_volume_view_model::{ListenVolumeViewModel, ListenVolumesViewModel};
pub use load_hour_choice::{LoadHourChoice, LoadHourSpec, load_hour_choices};
pub use main_view_model::{
    CueLoader, LogHoursSource, MainViewModel, MediaDropHandler, ReloadHourSource, deck_cues, hour_end_summary, is_top,
};
pub use media_insert_target::MediaInsertTarget;
pub use playlist_insert_target::{PlaylistInsertTarget, item_type, playlist_item};
pub use playlist_item_view_model::{PlaylistItemFacts, PlaylistItemViewModel};
pub use server_admin_link::{Launch, ServerAdminLink};
pub use station_item::{StationItem, Stations};
