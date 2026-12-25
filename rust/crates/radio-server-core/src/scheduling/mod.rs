//! Programmation musicale : porte du dossier `Scheduling` du coeur C#.

pub mod auto_generation_service;
pub mod catalog;
pub(crate) mod dotnet;
mod error;
pub mod gap_fill_planner;
pub mod generation_lock;
pub mod grid_resolver;
pub mod loaded_hour_reconciliation;
pub mod loaded_hour_tail;
pub mod log_generator;
pub mod log_hour_exchange;
pub mod log_loader;
pub mod rotation_selector;
pub mod scheduling_mapping;
pub mod scheduling_service;
pub mod screen_reservation;
pub mod separation_index;

pub use dotnet::{DotnetRandom, fmt};
pub use error::SchedulingError;
pub use log_loader::LogLoader;
pub use scheduling_service::SchedulingService;
