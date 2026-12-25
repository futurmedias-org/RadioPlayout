//! Flux de secours (ADR-0051).

#[path = "../scheduling/air.rs"]
mod air;
#[path = "../common/mod.rs"]
mod common;
#[path = "../scheduling/data.rs"]
mod data;
#[path = "../scheduling/station.rs"]
mod station;
#[allow(dead_code)]
#[path = "../scheduling/support.rs"]
mod support;

mod doubles;
mod free_hour_secours;
mod icecast_status;
mod secours_coverage;
mod secours_end_to_end;
mod secours_maria_db;
mod secours_playout;
mod secours_read_only;
mod secours_station;
