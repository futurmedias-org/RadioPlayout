//! Coquille du poste : rail, bandeau, palette, dialogues, messages, et les ecrans qu'elle montre.

mod antenna_switcher_view_model;
pub mod command_palette_view_model;
mod detached_screen_view_model;
mod dialog_host_view_model;
mod navigation_item;
mod root_view_model;
pub mod screen_keys;
mod screen_view_model;
mod shell_options;
mod shell_view_model;
pub mod shortcut_map;
mod station_indicator;
mod status_band_view_model;
mod toasts;

pub use antenna_switcher_view_model::{AntennaSwitchOptions, AntennaSwitcherViewModel, ReadStations, SignOut, StationChip, SwitchTo};
pub use command_palette_view_model::{CommandPaletteViewModel, PaletteCommand};
pub use detached_screen_view_model::DetachedScreenViewModel;
pub use dialog_host_view_model::{DialogHostViewModel, DialogRequestViewModel};
pub use navigation_item::NavigationItem;
pub use root_view_model::{OpenDemo, OpenLive, Page, RootViewModel};
pub use screen_view_model::{ComingSoonScreenViewModel, Screen, ScreenRef, ScreenViewModel};
pub use shell_options::{ScreenModules, ScreenSite, ShellOptions};
pub use shell_view_model::{ShellViewModel, severity_of};
pub use shortcut_map::ShortcutBinding;
pub use station_indicator::StationIndicator;
pub use status_band_view_model::{StatusBandViewModel, StatusChip};
pub use toasts::{Severity, ToastService, ToastShow, ToastViewModel};
