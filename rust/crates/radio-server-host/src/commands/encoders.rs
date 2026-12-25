//! `encoder` et `nowplaying` : sorties de diffusion et titres en cours.

use std::sync::Arc;
use std::time::Duration;

use radio_audio::AudioFormat;
use radio_contracts::text::eq_ignore_case;
use radio_contracts::{EncoderProfileDto, EncoderState, ItemKind, MetadataMode, StreamServerKind};
use radio_server_core::encoders::{EncoderProfileService, signal_label};
use radio_server_data::Station;
use radio_server_encoders::diagnostics::MiniIcecastServer;
use radio_server_encoders::{FfmpegStreamEncoder, StreamEncoder, StreamEncoderOptions, TonePcmSource};

use super::format::parts;
use super::{Cli, unknown};
use crate::error::{HostError, Result};
use crate::signals::stop_requested;

const LISTEN_PERIOD: Duration = Duration::from_secs(5);

/// Mini serveur Icecast de diagnostic : verifie un encodeur (le notre ou un autre) sans Icecast installe. `--strict` : comme un vrai Icecast, source muette
/// deconnectee au bout de `--source-timeout` secondes et titres refuses pour un montage sans source.
pub async fn listen(cli: &Cli<'_>) -> Result<u8> {
    let options = cli.options;
    let password = options.get("password").unwrap_or("hackme");
    let port = u16::try_from(options.int("port", 8000)).map_err(|_| HostError::argument("--port attend un port de 0 a 65535"))?;
    let server = MiniIcecastServer::new(port, options.get("user").unwrap_or("source"), password);
    server.set_refuse_busy_mount(true);
    if options.has("strict") {
        let seconds = u64::try_from(options.int("source-timeout", 10)).unwrap_or(0);
        server.set_source_timeout(Some(Duration::from_secs(seconds).into()));
        server.set_reject_metadata_without_source(true);
    }
    server.on_log(|line| tracing::info!("mini-icecast : {line}"));
    server.start()?;
    tracing::info!(
        "Mini Icecast a l'ecoute sur 127.0.0.1:{} (source / {password}). Ctrl+C pour arreter.",
        server.port()
    );
    let stop = stop_requested(0);
    let mut last = 0;
    while !stop.is_cancelled() {
        _ = tokio::time::timeout(LISTEN_PERIOD, stop.cancelled()).await;
        let total = server.bytes_received();
        if total != last {
            let (rate, sources) = (
                (total - last) as f64 / LISTEN_PERIOD.as_millis() as f64,
                server.source_connections(),
            );
            let song = server.metadata().pop().unwrap_or_else(|| "—".to_owned());
            tracing::info!("  {total} octets recus ({rate:.1} ko/s), {sources} connexion(s) source, dernier titre : {song}");
            last = total;
        }
    }
    Ok(0)
}

/// Titre en cours : fichiers et webhook. Sans option, l'affiche.
pub async fn now_playing(cli: &Cli<'_>, station: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let service = EncoderProfileService::new(cli.db()?);
    let options = cli.options;
    let mut np = service.get_now_playing(station.id, &station.code).await?;
    if !options.is_empty() {
        np.title_format = options.owned("format").unwrap_or(np.title_format);
        np.text_file = options.owned("text").or(np.text_file);
        np.json_file = options.owned("json").or(np.json_file);
        np.xml_file = options.owned("xml").or(np.xml_file);
        np.webhook_url = options.owned("webhook").or(np.webhook_url);
        np.reset_on_other_kinds |= options.has("reset");
        if let Some(kinds) = options.get("kinds") {
            let kind = |text| ItemKind::parse(text).ok_or_else(|| HostError::argument(format!("Requested value '{text}' was not found.")));
            np.kinds = parts(kinds).map(kind).collect::<Result<_>>()?;
        }
        service.save_now_playing(station.id, &np).await?;
    }
    let kinds: Vec<_> = np.kinds.iter().map(ToString::to_string).collect();
    let others = if np.reset_on_other_kinds {
        "titre par defaut"
    } else {
        "titre precedent conserve"
    };
    say!("Format « {} », types {}, autres types : {others}", np.title_format, kinds.join(","));
    let or_none = |file: &Option<String>| file.clone().unwrap_or_else(|| "—".to_owned());
    let (text, json, xml) = (or_none(&np.text_file), or_none(&np.json_file), or_none(&np.xml_file));
    say!("Texte {text} | JSON {json} | XML {xml} | webhook {}", or_none(&np.webhook_url));
    Ok(0)
}

pub async fn run(cli: &Cli<'_>, command: &str, station: &str, args: &[&str]) -> Result<u8> {
    let station = cli.station(station).await?;
    let service = EncoderProfileService::new(cli.db()?);
    match (command, args) {
        ("list", _) => list(&service, &station).await?,
        ("add", [name, ..]) => add(cli, &service, &station, name).await?,
        ("remove", [name, ..]) => {
            let deleted = service.delete(station.id, name).await?;
            tracing::info!("Encodeur {name} {}", if deleted { "supprime" } else { "inconnu" });
        }
        // Relais (ADR-0051) : le processus de secours recopie un montage local vers cette sortie ; le serveur ne l'encode plus.
        ("relay", [name, mount, ..]) => match service.set_relay(station.id, name, Some(mount)).await? {
            None => tracing::info!("Sortie {name} : relais retire, le serveur la reprend sous 60 s"),
            Some(mount) => tracing::info!(
                "Sortie {name} : relayee depuis {mount} par le processus de secours (radio-server secours) ; le serveur l'arrete sous 60 s"
            ),
        },
        ("enable" | "disable", [name, ..]) => {
            let enable = command == "enable";
            let state = match service.set_enabled(station.id, name, enable).await? {
                false => "inconnu",
                true if enable => "active",
                true => "desactive",
            };
            tracing::info!("Encodeur {name} {state}");
        }
        ("test", [name, ..]) => return test(cli, &service, &station, name).await,
        _ => return Ok(unknown()),
    }
    Ok(0)
}

async fn list(service: &EncoderProfileService, station: &Station) -> Result<()> {
    let profiles = service.get(station.id).await?;
    let relays = service.get_relays(station.id).await?;
    if profiles.is_empty() {
        say!("Aucun encodeur.");
    }
    for p in profiles {
        let off = if p.is_enabled { " " } else { "x" };
        let (format, rate) = (FfmpegStreamEncoder::describe(p.codec, p.bitrate_kbps), p.sample_rate);
        let channels = if p.channels == 1 { "mono" } else { "stereo" };
        let delay = if p.metadata_mode == MetadataMode::Delayed {
            format!(" {} s", p.metadata_delay_seconds)
        } else {
            String::new()
        };
        let titles = p
            .metadata_mount
            .as_ref()
            .map(|mount| format!("  titres -> {mount}"))
            .unwrap_or_default();
        let processor = p
            .processor_command
            .as_ref()
            .map(|command| format!("  processeur : {command}"))
            .unwrap_or_default();
        let relay = relays
            .get(&p.id)
            .map(|mount| format!("  relais depuis {mount}"))
            .unwrap_or_default();
        let output = format!(
            "{:>3} {off} {:<16} {:<10} {}:{}{}",
            p.id,
            p.name,
            p.server_kind,
            p.host,
            p.port,
            mount(&p)
        );
        let metadata = format!("metadonnees {}{delay}{titles}", p.metadata_mode);
        say!(
            "{output}  {format} {rate} Hz {channels}  {metadata}{processor}  signal {}{relay}",
            signal_label(p.signal_source)
        );
    }
    Ok(())
}

/// Shoutcast n'a pas de montage.
fn mount(profile: &EncoderProfileDto) -> &str {
    if profile.server_kind == StreamServerKind::Icecast2 {
        &profile.mount
    } else {
        ""
    }
}

/// Un encodeur du meme nom garde ce que les options ne donnent pas.
async fn add(cli: &Cli<'_>, service: &EncoderProfileService, station: &Station, name: &str) -> Result<()> {
    let existing = find(service, station, name).await?;
    let profile = EncoderProfileService::from_options(station.id, &station.name, name, cli.options.as_map(), existing.as_ref())?;
    let p = service.save(&profile).await?;
    let format = FfmpegStreamEncoder::describe(p.codec, p.bitrate_kbps);
    let titles = p
        .metadata_mount
        .as_ref()
        .map(|mount| format!(", titres -> {mount}"))
        .unwrap_or_default();
    let output = format!("{} {}:{}{}", p.server_kind, p.host, p.port, mount(&p));
    tracing::info!("Encodeur {} enregistre (id {}) : {output} {format}{titles}", p.name, p.id);
    tracing::info!(
        "Signal : {} (pris en compte par le serveur en marche sous 60 s)",
        signal_label(p.signal_source)
    );
    Ok(())
}

async fn find(service: &EncoderProfileService, station: &Station, name: &str) -> Result<Option<EncoderProfileDto>> {
    Ok(service
        .get(station.id)
        .await?
        .into_iter()
        .find(|profile| eq_ignore_case(&profile.name, name)))
}

/// Un sinus de 1 kHz pendant `--seconds` secondes : valide les identifiants, le montage, le codec, les titres.
async fn test(cli: &Cli<'_>, service: &EncoderProfileService, station: &Station, name: &str) -> Result<u8> {
    let Some(ffmpeg) = cli.settings.ffmpeg.as_deref() else {
        tracing::error!("ffmpeg introuvable (RADIO_FFMPEG)");
        return Ok(1);
    };
    let profile = find(service, station, name).await?;
    let profile = profile.ok_or_else(|| HostError::argument(format!("Encodeur inconnu : {name}")))?;
    let invalid = || {
        HostError::argument(format!(
            "Encodeur {name} : {} Hz, {} voie(s)",
            profile.sample_rate, profile.channels
        ))
    };
    let rate = u32::try_from(profile.sample_rate).map_err(|_| invalid())?;
    let channels = usize::try_from(profile.channels).map_err(|_| invalid())?;
    let tone = Arc::new(TonePcmSource::new(AudioFormat::new(rate, channels)));
    let encoder = StreamEncoder::new(profile, ffmpeg, tone, StreamEncoderOptions::default());
    encoder.on_status_changed(|s| {
        tracing::info!("  {:<10} {} {}", s.state, s.target, s.last_error.as_deref().unwrap_or_default());
    });
    encoder.start()?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    encoder.set_metadata(&format!("Test {} - sinus 1 kHz", station.code));
    for _ in 0..cli.options.int("seconds", 20) {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let s = encoder.status();
        let song = s.last_metadata.as_deref().unwrap_or("—");
        tracing::info!(
            "  {:<10} {} octets envoyes, {} reconnexion(s), titre {song}",
            s.state,
            s.bytes_sent,
            s.reconnects
        );
    }
    let last = encoder.status();
    let error = last
        .last_error
        .map(|error| format!(", derniere erreur : {error}"))
        .unwrap_or_default();
    tracing::info!("Test termine : {}, {} octets{error}", last.state, last.bytes_sent);
    encoder.dispose().await;
    Ok(u8::from(last.state != EncoderState::Streaming))
}
