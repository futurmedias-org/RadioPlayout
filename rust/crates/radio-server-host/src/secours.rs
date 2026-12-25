//! Commande `secours` (ADR-0051) : flux de secours, processus a part, qui ne fait que lire la base. Un encodeur permanent vers `/<station>-secours` et les relais ;
//! quand la source de `/<station>` disparait, le titre reprend a la position du serveur.

use std::time::Duration;

use radio_audio::TimeSpan;
use radio_server_core::encoders::HouseIcecastOptions;
use radio_server_core::secours::{SecoursHealthEndpoint, SecoursOptions, SecoursService};
use radio_server_data::{RadioDb, ReadOnlyCommandGuard};

use crate::configuration::Settings;
use crate::error::{HostError, Result};
use crate::options::{Options, parse_double};
use crate::signals::stop_requested;

pub async fn run(settings: &Settings, options: &Options) -> Result<u8> {
    let config = &settings.config;
    let Some(ffmpeg) = &settings.ffmpeg else {
        tracing::error!("ffmpeg introuvable : impossible d'encoder et de decoder (RADIO_FFMPEG)");
        return Ok(1);
    };
    let candidates = [
        options.get("stations").or(config.get("SECOURS_STATIONS")),
        config.get("STATIONS"),
        config.get("STATION"),
    ];
    let Some(selection) = candidates.into_iter().flatten().find(|value| !value.trim().is_empty()) else {
        return Err(HostError::argument(
            "Stations du secours : --stations A,B (ou *), ou RADIO_SECOURS_STATIONS, RADIO_STATIONS, RADIO_STATION",
        ));
    };
    let codes = || {
        selection
            .split(',')
            .map(str::trim)
            .filter(|code| !code.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let gain = options
        .get("gain-db")
        .or(config.get("SECOURS_GAIN_DB"))
        .and_then(parse_double)
        .unwrap_or(0.0);
    if !(-40.0..=12.0).contains(&gain) {
        return Err(HostError::argument(format!("Gain du secours hors bornes : {gain} dB (-40 a 12)")));
    }
    let poll_ms = options.int("poll-ms", 500).clamp(50, 10_000);

    let mut secours = SecoursOptions::new(ffmpeg);
    secours.station_codes = (selection.trim() != "*").then(codes);
    secours.icecast = HouseIcecastOptions::from_config(|key| config.owned(key));
    secours.sample_rate = u32::try_from(options.int("rate", 48000)).unwrap_or(48000);
    secours.gain_db = gain;
    secours.poll_interval = Duration::from_millis(poll_ms.unsigned_abs().into());
    secours.return_delay = TimeSpan::from_secs(options.int("return-delay", 3).clamp(0, 300).into());
    if secours.icecast.is_none() {
        tracing::warn!(
            "RADIO_ICECAST_HOST absent : la sortie locale d'une station est celle qui vise /<code en minuscules>, quel que soit son hote"
        );
    }

    let read_only = RadioDb::read_only(settings.provider, &settings.connection_string, ReadOnlyCommandGuard::default())?;
    let service = SecoursService::new(&read_only, secours);
    service.start();
    let probe = open_probe(settings, options, &service).await;
    if let Ok(probe) = probe {
        tracing::info!(
            "Flux de secours : stations {selection}, gain {gain} dB, sondage toutes les {poll_ms} ms ({:?}, lecture seule). Ctrl+C pour arreter.",
            settings.provider
        );
        stop_requested(options.int("minutes", 0)).cancelled().await;
        tracing::info!("Flux de secours : arret demande");
        drop(probe);
        service.dispose().await;
        read_only.close().await;
        return Ok(0);
    }
    service.dispose().await;
    probe.map(|_| 0)
}

async fn open_probe(settings: &Settings, options: &Options, service: &SecoursService) -> Result<Option<SecoursHealthEndpoint>> {
    let asked = match options.get("probe-port") {
        Some(_) => options.opt_int("probe-port"),
        None => settings.config.int("SECOURS_PROBE_PORT"),
    };
    let Some(port) = asked.filter(|port| *port > 0) else {
        return Ok(None);
    };
    let port = u16::try_from(port).map_err(|_| HostError::argument(format!("Port hors bornes : probe-port {port} (0 a 65535)")))?;
    Ok(Some(SecoursHealthEndpoint::open(port, service).await?))
}
