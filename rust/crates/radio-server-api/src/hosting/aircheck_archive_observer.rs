//! Porte de `Hosting/AircheckArchiveObserver.cs`.

use std::sync::Arc;

use radio_contracts::{DateTime, IncidentDto};
use radio_server_core::airchecks::{AircheckArchiveService, ArchiveStation};
use radio_server_encoders::BoxFuture;

use super::{StationRuntime, StationRuntimeObserver};

/// Relie chaque station de ce processus au stockage S3 des piges (ADR-0057), a cote d'elle. Une station sans logger (--no-logger) garde ses piges lisibles, mais n'envoie
/// ni n'efface rien. Seul « radio-server run » cree cet observateur.
pub struct AircheckArchiveObserver {
    archive: Arc<AircheckArchiveService>,
}

impl AircheckArchiveObserver {
    pub fn new(archive: Arc<AircheckArchiveService>) -> Self {
        AircheckArchiveObserver { archive }
    }
}

impl StationRuntimeObserver for AircheckArchiveObserver {
    fn on_started(&self, runtime: Arc<StationRuntime>) -> BoxFuture<'_, ()> {
        if let Some(catalog) = &runtime.airchecks {
            let code = runtime.station_code().to_owned();
            let service = Arc::clone(&runtime.service);
            self.archive.attach(ArchiveStation {
                code: code.clone(),
                catalog: Arc::clone(catalog),
                retention_days: runtime
                    .audio_logger
                    .clone()
                    .map(|logger| Arc::new(move || logger.retention_days()) as _),
                incident: Some(Arc::new(move |message| {
                    service.raise_incident(IncidentDto {
                        at_utc: DateTime::utc_now(),
                        kind: "logger".to_owned(),
                        message: message.to_owned(),
                        entry_id: None,
                        source: "server".to_owned(),
                    });
                })),
            });
            let archive = Arc::clone(&self.archive);
            catalog.set_remote_hours(Some(Arc::new(move || archive.visible_hours(&code))));
        }
        Box::pin(std::future::ready(()))
    }

    fn on_stopping(&self, runtime: Arc<StationRuntime>) -> BoxFuture<'_, ()> {
        self.archive.detach(runtime.station_code());
        if let Some(catalog) = &runtime.airchecks {
            catalog.set_remote_hours(None);
        }
        Box::pin(std::future::ready(()))
    }
}
