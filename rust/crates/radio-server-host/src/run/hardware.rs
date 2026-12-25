//! Materiel de la machine (ADR-0038) : boitiers GPIO serie et console DHD RM2200D, rattaches a la station unique.

use std::path::Path;
use std::sync::Arc;

use radio_automation::actions::ActionEngine;
use radio_automation::remote::{ConsoleLink, ConsoleMapping, ConsoleMatcher, DhdRm2200dDevice, RemoteControlDevice, SerialGpioDevice};
use radio_contracts::{DateTime, IncidentDto, TriggerKind};
use radio_server_api::hosting::StationHost;
use tokio::runtime::Handle;

use super::hosted::Hosted;
use crate::error::{HostError, Result};
use crate::options::Options;

#[derive(Default)]
pub struct Hardware(Vec<Arc<dyn RemoteControlDevice>>);

impl Hardware {
    pub fn start(options: &Options, hosted: &Hosted) -> Result<Self> {
        let mut hardware = Hardware::default();
        let Some(host) = hosted.single() else {
            if options.has("gpio") || options.has("console") {
                tracing::warn!(
                    "--gpio et --console ignores en mode plusieurs stations : le materiel d'un studio se rattache a une station (run <code>)"
                );
            }
            return Ok(hardware);
        };
        // Lue d'abord : un fichier introuvable refuse le demarrage avant d'ouvrir un port.
        let console = options.get("console").map(|spec| console(spec, options, host)).transpose()?;
        for spec in options.get("gpio").unwrap_or_default().split(';').filter(|spec| !spec.is_empty()) {
            let device = Arc::new(SerialGpioDevice::from_spec(spec));
            let trigger = Trigger::new(host);
            device.triggered().subscribe(move |key| {
                tracing::info!("GPIO {key}");
                trigger.fire(key);
            });
            report_faults(device.as_ref(), "gpio", host);
            device.start();
            hardware.0.push(device);
        }
        if let Some(console) = console {
            RemoteControlDevice::start(console.as_ref());
            tracing::info!(
                "Console DHD RM2200D : {}:{} ({:?}), sens unique",
                console.host(),
                console.port(),
                console.framing()
            );
            hardware.0.push(console);
        }
        Ok(hardware)
    }

    /// L'arret d'un appareil attend son fil : hors des fils du runtime.
    pub async fn stop(self) {
        let stop = move || self.0.iter().for_each(|device| device.stop());
        _ = tokio::task::spawn_blocking(stop).await;
    }
}

/// Trames TCP a sens unique : declencheurs « dhd:… », et avec les regles apprises sur un poste (`--console-mapping`) « dhd:<regle>:up|down ».
fn console(spec: &str, options: &Options, host: &Arc<StationHost>) -> Result<Arc<DhdRm2200dDevice>> {
    let device = Arc::new(DhdRm2200dDevice::from_spec(spec)?);
    if let Some(path) = options.get("console-mapping") {
        if !Path::new(path).is_file() {
            return Err(HostError::argument(format!("Fichier de regles de console introuvable : {path}")));
        }
        let triggers: Vec<_> = ConsoleMapping::load(Some(Path::new(path))).triggers().collect();
        tracing::info!("Console : {} declencheur(s) appris charges depuis {path}", triggers.len());
        let matcher = ConsoleMatcher::new(triggers, device.framing());
        let (name, trigger) = (RemoteControlDevice::name(device.as_ref()).to_owned(), Trigger::new(host));
        device.frame_received().subscribe(move |frame| {
            for edge in matcher.feed_frame(frame) {
                let key = format!("{name}:{}:{}", edge.key, edge.edge());
                tracing::info!("Console {key}");
                trigger.fire(&key);
            }
        });
    }
    let trigger = Trigger::new(host);
    device.triggered().subscribe(move |key| trigger.fire(key));
    report_faults(device.as_ref(), "console", host);
    Ok(device)
}

fn report_faults(device: &dyn RemoteControlDevice, kind: &'static str, host: &Arc<StationHost>) {
    let (name, service) = (device.name().to_owned(), Arc::downgrade(host.service()));
    device.fault().subscribe(move |message| {
        let Some(service) = service.upgrade() else { return };
        service.raise_incident(IncidentDto {
            at_utc: DateTime::utc_now(),
            kind: kind.to_owned(),
            message: format!("{name} : {message}"),
            entry_id: None,
            source: "server".to_owned(),
        });
    });
}

/// Les appareils parlent depuis leur propre fil : l'action se lance dans le runtime, sans l'attendre.
struct Trigger {
    actions: Option<Arc<ActionEngine>>,
    runtime: Handle,
}

impl Trigger {
    fn new(host: &StationHost) -> Self {
        Trigger {
            actions: host.runtime().actions.clone(),
            runtime: Handle::current(),
        }
    }

    fn fire(&self, key: &str) {
        let Some(actions) = self.actions.clone() else { return };
        let key = key.to_owned();
        self.runtime.spawn(async move { actions.trigger(TriggerKind::Gpio, &key).await });
    }
}
