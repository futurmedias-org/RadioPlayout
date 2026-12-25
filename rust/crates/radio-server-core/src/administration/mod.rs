//! Stations, categories, dossiers virtuels et racines de scan : regles communes a l'administration web, a l'API et a la ligne de commande (ADR-0044).

mod media_admin_service;
mod station_admin_service;
pub mod station_changes;
mod station_locks;

pub use media_admin_service::{CategoryInfo, MediaAdminService, ScanRootInfo, ScanRunInfo};
pub use station_admin_service::{SUGGESTED_TIME_ZONES, StationAdminService, StationInfo, StationPatch};
pub use station_locks::{lock_station_clocks, lock_station_templates};
