//! Porte de `ApiServerTests.cs` : l'API devant une vraie station (service d'antenne, horloge logicielle, automation arretee) et une base SQLite. Comptes et
//! contrat : `accounts.rs`, `server.rs` et les scenarios.

#[path = "../common/mod.rs"]
mod common;

mod free_hour;
mod live_edits;
mod loaded_hours;
mod media;
mod playlist;
mod station_link;
mod voice_tracks;

use std::path::{Path, PathBuf};

use common::station::{Bench, Setup};
use common::wire::Answer;
use common::{Http, audit};
use radio_automation::{Playlist, PlaylistEntry, PlayoutMode};
use radio_contracts::{AirCommandResultDto, CuePointsDto, ItemKind, json as contract};
use radio_server_api::hosting::{StationLog, StationRuntime};
use radio_server_core::scheduling::{LogLoader, SchedulingService};
use radio_server_data::{AuditRow, MediaItem, hash_path};
use serde_json::{Value, json};

const S: &str = "/api/stations/RADIO";

/// La station a l'antenne, un titre lisible et cinq autres.
struct World {
    bench: Bench,
    media_id: i64,
    /// Un seul chargeur pour la station, comme en production : son verrou serialise chargement et regeneration.
    loader: LogLoader,
}

impl World {
    async fn new() -> Self {
        Self::with(|_, _| {}).await
    }

    async fn with(change: impl FnOnce(&mut StationRuntime, &LogLoader)) -> Self {
        let setup = Setup::new().await;
        let db = setup.database.db.clone();
        let bytes: Vec<u8> = (0..100_000).map(|i| (i % 251) as u8).collect();
        let path = setup.database.dir.write("titre.bin", bytes).display().to_string();
        let station_id = setup.station_id;
        let mut title = MediaItem {
            station_id,
            title: "Titre".into(),
            artist: "Artiste".into(),
            file_path_hash: hash_path(&path),
            file_path: path,
            duration_ms: 180_000,
            search_text: "artiste titre".into(),
            auto_cue_out_ms: Some(180_000),
            ..Default::default()
        };
        db.context().add(&mut title).await.unwrap();
        let song = |i| MediaItem {
            station_id,
            title: format!("Chanson {i}"),
            artist: "Groupe".into(),
            file_path: format!("/m/{i}.flac"),
            file_path_hash: format!("h{i}"),
            duration_ms: 200_000,
            search_text: format!("groupe chanson {i}"),
            ..Default::default()
        };
        let mut songs: Vec<MediaItem> = (0..5).map(song).collect();
        db.context().add_range(&mut songs).await.unwrap();
        let loader = LogLoader::new(db.clone()).with_scheduling(SchedulingService::new(db));
        let bench = setup.start_with(|runtime| change(runtime, &loader)).await;
        bench.host.service().engine().stop();
        World {
            bench,
            media_id: title.id,
            loader,
        }
    }

    /// Avec le chargement des heures, sans chargement automatique.
    async fn with_log() -> Self {
        Self::with(|r, loader| r.log = Some(StationLog::new(loader.clone(), r.service.clone(), r.service.time_zone()))).await
    }

    fn dir(&self) -> &Path {
        self.bench.database.dir.path()
    }

    fn playlist(&self) -> &Playlist {
        self.bench.host.service().store().playlist()
    }

    fn titles(&self) -> Vec<String> {
        self.playlist().snapshot().into_iter().map(|e| e.title).collect()
    }

    async fn login(&self, name: &str) -> Http {
        self.bench.login(name).await
    }

    async fn audit(&self, action: &str) -> Vec<AuditRow> {
        audit(&self.bench.database.db, action).await
    }

    async fn stop(self) {
        self.bench.stop().await;
    }
}

/// Une commande d'antenne, telle que l'envoie la telecommande.
async fn send_command(http: &Http, command: Value) -> Answer {
    http.post(&format!("{S}/air/commands"), command).await
}

async fn command(http: &Http, body: Value) -> AirCommandResultDto {
    send_command(http, body).await.dto()
}

#[track_caller]
fn accepted(result: &AirCommandResultDto) {
    assert!(result.accepted, "{:?}", result.message);
}

fn message(result: &AirCommandResultDto) -> &str {
    result.message.as_deref().unwrap_or_default()
}

/// La ligne d'audit cherchee : auteur, reussite, details.
#[track_caller]
fn assert_audited(rows: &[AuditRow], user: &str, success: bool, details: impl Fn(&str) -> bool) {
    let found = |a: &AuditRow| a.user == user && a.success == success && details(a.details.as_deref().unwrap_or_default());
    let shown: Vec<_> = rows.iter().map(|a| (&a.user, a.success, &a.details)).collect();
    assert!(rows.iter().any(found), "{shown:#?}");
}

/// Ligne de trois minutes, dont le fichier n'est jamais lu.
fn line(title: &str, kind: ItemKind, screen: Option<&str>) -> PlaylistEntry {
    PlaylistEntry {
        title: title.into(),
        artist: "Artiste".into(),
        kind,
        file_path: format!("/m/{title}.flac"),
        duration_ms: 180_000,
        cues: CuePointsDto {
            cue_out_ms: Some(180_000),
            ..Default::default()
        },
        screen: screen.map(Into::into),
        ..Default::default()
    }
}

fn song(title: &str) -> PlaylistEntry {
    line(title, ItemKind::Music, None)
}

fn spot(title: &str) -> PlaylistEntry {
    line(title, ItemKind::Ad, Some("Écran pub H15"))
}

const MODES: [PlayoutMode; 2] = [PlayoutMode::Assist, PlayoutMode::Live];

/// Un WAV stereo de `seconds` secondes a 440 Hz.
fn wav(path: PathBuf, seconds: usize, amplitude: f64) -> PathBuf {
    let rate = 48_000usize;
    let size = (rate * seconds * 4) as u32;
    let mut bytes = Vec::with_capacity(44 + size as usize);
    bytes.extend(b"RIFF");
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    for value in [1u16, 2] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend((rate as u32).to_le_bytes());
    bytes.extend((rate as u32 * 4).to_le_bytes());
    for value in [4u16, 16] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    for n in 0..rate * seconds {
        let sample = (std::f64::consts::TAU * 440.0 * n as f64 / rate as f64).sin() * amplitude * 32767.0;
        let sample = (sample as i16).to_le_bytes();
        bytes.extend(sample);
        bytes.extend(sample);
    }
    std::fs::write(&path, bytes).unwrap();
    path
}

/// L'envoi d'une voix comme le poste : `meta` puis `file`.
async fn upload_voice(http: &Http, meta: Value, wav: &Path) -> Answer {
    const LIMIT: &str = "limite-du-poste";
    let head = format!(
        "--{LIMIT}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Disposition: form-data; name=meta\r\n\r\n{meta}\r\n\
         --{LIMIT}\r\nContent-Type: audio/wav\r\nContent-Disposition: form-data; name=file; filename=prise.wav\r\n\r\n"
    );
    let body = [
        head.as_bytes(),
        &std::fs::read(wav).unwrap(),
        format!("\r\n--{LIMIT}--\r\n").as_bytes(),
    ]
    .concat();
    let kind = format!("multipart/form-data; boundary=\"{LIMIT}\"");
    http.send("POST", &format!("{S}/voicetracks"), &kind, body).await
}

/// Une prise de deux secondes, enchainee a 1,5 s.
fn take(title: &str) -> Value {
    json!({
        "stationId": 0, "fileName": "prise.wav", "durationMs": 2000, "recordedBy": "", "recordedAtUtc": now(), "title": title,
        "cues": { "cueInMs": 0, "cueOutMs": 2000, "segueMs": 1500, "fadeInMs": 0, "gainDb": 0.0 },
    })
}

fn now() -> String {
    contract::to_string(&radio_contracts::DateTime::utc_now())
        .unwrap()
        .trim_matches('"')
        .to_owned()
}
