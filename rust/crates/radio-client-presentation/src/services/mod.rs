//! Services des ecrans : ce qui relie les ViewModels a la session, a l'antenne et au poste.

mod air_controllers;
mod app_update_service;
mod cartwall_remote;
pub mod category_order;
pub mod category_rules;
pub mod client_version;
mod console_service;
pub mod demo_cue_store;
pub mod demo_log_store;
pub mod demo_media_cue_store;
pub mod demo_media_store;
pub mod demo_voice_over_session;
pub mod demo_voice_track_session;
pub mod dialog_service;
mod live_station_binder;
mod pfl_player;
pub mod presentation_json;
mod skin_manager;
pub mod station_hosting_text;
pub mod station_sync;
mod ui_clock;
pub mod update_policy;
pub mod wording;

pub use air_controllers::{AirController, EntryFactory, LocalAirController, Refusal, RemoteAirController, SessionAirController};
pub use app_update_service::{AppUpdateService, FeedUrl, UpdateCandidate, UpdateChannel};
pub use cartwall_remote::CartwallRemote;
pub use console_service::{ConsoleActions, ConsoleEvent, ConsoleLinkFactory, ConsoleService, MainViewModelConsoleActions, ServerTrigger};
pub use dialog_service::{ConfirmRequest, ConfirmSeverity, DialogService, StubDialogService, answered};
pub use live_station_binder::{BinderOptions, LiveStationBinder, sync as sync_lines};
pub use pfl_player::{AuditionPflPlayer, CueReader, FileResolver, PflPlayer};
pub use skin_manager::{SingleSkinManager, SkinManager};
pub use station_sync::{Domains, StationSync};
pub use ui_clock::{ManualUiClock, SessionUiClock, Tick, UiClock, local_now};
pub use update_policy::{UpdateAction, UpdateSituation, UpdateStage};
