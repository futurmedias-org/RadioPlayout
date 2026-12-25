//! Flux de secours (ADR-0051) : le processus « radio-server secours », et ce que le serveur d'antenne en sait.
//!
//! - [`SecoursService`] : un [`SecoursStation`] par station couverte, sur une base en lecture seule ; [`SecoursHealthEndpoint`] : ses sondes.
//! - [`SecoursWatch`] : cote serveur, le secours d'une station peut-il prendre le relais ?

mod icecast_status;
mod secours_coverage;
mod secours_model;
mod secours_playlist;
mod secours_reader;
mod secours_runtime;
mod secours_service;
mod secours_station;

pub use icecast_status::{IcecastStatusMonitor, IcecastStatusSample, SourceMonitor};
pub use secours_coverage::{SecoursCoverage, SecoursReadiness, SecoursWatch, source_on};
pub use secours_model::{
    LineStarted, SecoursFactory, SecoursLive, SecoursLogHour, SecoursOptions, SecoursOutput, SecoursPlan, SecoursPlayout,
    SecoursStationInfo, SwitchablePcmSource,
};
#[cfg(feature = "testing")]
pub use secours_playlist::SecoursPlaylist;
pub use secours_reader::SecoursReader;
pub use secours_runtime::{StreamSecoursFactory, StreamSecoursOutput, StreamSecoursPlayout};
pub use secours_service::{SecoursHealthEndpoint, SecoursService};
pub use secours_station::{Refresh, SecoursState, SecoursStation, secours_profile, select_primary};
