//! Stations et prises des tests de voice tracks (`VoiceSlotTestData`).

use std::path::PathBuf;
use std::sync::Arc;

use chrono::TimeDelta;
use radio_contracts::{
    ClockDto, ClockSlotDto, ClockSlotKind, CuePointsDto, DateTime, GridAssignmentDto, ItemKind, LogEntryDto, LogHourDto, PickSourceDto,
    RegisterVoiceTrackRequest, VoiceTrackDto, VoiceTrackPlacementDto,
};
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::scheduling_service::GenerationOptions;
use radio_server_core::voice_tracking::VoiceTrackService;
use radio_server_core::{DurableWriter, DurableWriterOptions, PlaylistStore};
use radio_server_data::{Category, LogHourRow, MediaItem, RadioDb, RadioDbContext, Station, hash_path, params};

use crate::common::{TempDir, TestDatabase};

pub const OPENING_LABEL: &str = "VT d'ouverture";
pub const OPENING_MS: i32 = 15_000;

/// Station « RADIO » a Paris, sa base et son dossier de voice tracks.
pub struct Voices {
    base: TestDatabase,
    pub dir: TempDir,
    pub station_id: i32,
    pub music_id: i32,
    pub jingle_id: i64,
}

impl Voices {
    /// 120 titres de musique et un jingle de 8 s sans marqueurs.
    pub async fn new() -> Self {
        let base = TestDatabase::new().await;
        let mut db = base.db.context();
        let mut station = Station {
            code: "RADIO".into(),
            name: "Ma radio".into(),
            time_zone: "Europe/Paris".into(),
            ..Default::default()
        };
        db.add(&mut station).await.unwrap();
        let station_id = station.id;
        let music_id = add_category(&mut db, station_id, "MUS", "Musique", ItemKind::Music).await;
        let jingles = add_category(&mut db, station_id, "JIN", "Jingles", ItemKind::Jingle).await;
        let mut items: Vec<MediaItem> = (0..120)
            .map(|i| {
                let ms = (180 + (i * 7) % 61) * 1000;
                MediaItem {
                    category_id: Some(music_id),
                    artist: format!("Artiste {:03}", i % 40),
                    album: Some(format!("Album {}", i / 12)),
                    auto_cue_out_ms: Some(ms),
                    auto_segue_ms: Some(ms - 4000),
                    intro_end_ms: Some(12_000),
                    outro_start_ms: Some(ms - 9000),
                    ..media(
                        station_id,
                        ItemKind::Music,
                        &format!("/m/{i:06}.flac"),
                        &format!("Titre {i:04}"),
                        ms,
                    )
                }
            })
            .collect();
        items.push(MediaItem {
            category_id: Some(jingles),
            auto_cue_out_ms: Some(8_000),
            ..media(station_id, ItemKind::Jingle, "/m/jingle.wav", "Jingle station", 8_000)
        });
        db.add_range(&mut items).await.unwrap();
        drop(db);
        Voices {
            base,
            dir: TempDir::new("vt"),
            station_id,
            music_id,
            jingle_id: items[120].id,
        }
    }

    /// Avec une horloge « VT » posee sur toute la grille : top fixe, jingle, emplacement « VT d'ouverture » (15 s), remplissage jusqu'a :30, repere souple a :30,
    /// emplacement sans libelle (20 s par defaut), remplissage jusqu'a la fin de l'heure.
    pub async fn with_slots() -> Self {
        let voices = Self::new().await;
        let music = PickSourceDto {
            category_id: Some(voices.music_id),
            ..Default::default()
        };
        let slot = |kind| ClockSlotDto {
            kind,
            ..Default::default()
        };
        let fill = |fill_until_ms| ClockSlotDto {
            label: Some("Musique".into()),
            source: music.clone(),
            fill_until_ms,
            ..slot(ClockSlotKind::Fill)
        };
        let marker = |offset_ms, timing| ClockSlotDto {
            offset_ms,
            timing,
            ..slot(ClockSlotKind::Marker)
        };
        let slots = [
            marker(0, 1),
            ClockSlotDto {
                label: Some("Jingle".into()),
                media_item_id: Some(voices.jingle_id),
                ..slot(ClockSlotKind::Item)
            },
            ClockSlotDto {
                label: Some(OPENING_LABEL.into()),
                duration_ms: Some(OPENING_MS),
                ..slot(ClockSlotKind::VoiceTrack)
            },
            fill(Some(30 * 60_000)),
            marker(30 * 60_000, 2),
            slot(ClockSlotKind::VoiceTrack),
            fill(None),
        ];
        let clock = ClockDto {
            station_id: voices.station_id,
            code: "VT".into(),
            name: "Horloge avec voix".into(),
            slots: (0..).zip(slots).map(|(position, s)| ClockSlotDto { position, ..s }).collect(),
            ..Default::default()
        };
        let scheduling = voices.scheduling();
        let clock_id = scheduling.save_clock(&clock, None).await.unwrap().id;
        let cells: Vec<GridAssignmentDto> = (0..7 * 24)
            .map(|cell| GridAssignmentDto {
                day_of_week: cell / 24,
                hour: cell % 24,
                clock_id,
                ..Default::default()
            })
            .collect();
        scheduling.set_grid(voices.station_id, &cells).await.unwrap();
        voices
    }

    pub fn db(&self) -> &RadioDb {
        &self.base.db
    }

    pub fn context(&self) -> RadioDbContext {
        self.base.db.context()
    }

    pub fn scheduling(&self) -> SchedulingService {
        SchedulingService::new(self.base.db.clone())
    }

    pub fn service(&self) -> VoiceTrackService {
        VoiceTrackService::new(self.base.db.clone(), self.dir.path())
    }

    pub fn service_at(&self, now: DateTime) -> VoiceTrackService {
        self.service().with_clock(Arc::new(move || now))
    }

    /// Une playlist d'antenne relue de la base, et l'ecriture qui la sert.
    pub async fn playlist(&self) -> (Arc<PlaylistStore>, Arc<DurableWriter>) {
        let writer = Arc::new(DurableWriter::new(self.base.db.clone(), DurableWriterOptions::default()));
        let store = Arc::new(PlaylistStore::new(self.station_id, self.db(), writer.clone()));
        store.load().await.unwrap();
        (store, writer)
    }

    /// Genere `hours` heures et rend la premiere.
    pub async fn generate(&self, from: DateTime, hours: i32, seed: i32) -> LogHourDto {
        let options = GenerationOptions {
            seed: Some(seed),
            ..Default::default()
        };
        let to = from + TimeDelta::hours(hours.into());
        let report = self.scheduling().generate(self.station_id, from, to, &options).await.unwrap();
        assert_eq!(report.hours_generated, hours);
        self.hour(from).await
    }

    pub async fn hour(&self, at: DateTime) -> LogHourDto {
        self.scheduling().hour(self.station_id, at, 0).await.unwrap().unwrap()
    }

    /// Change une heure du log en base, sans passer par les services.
    pub async fn update_hour(&self, at: DateTime, set: &str) {
        let mut db = self.context();
        assert_eq!(update_hour(&mut db, at, set).await, 1);
    }

    /// Prise de `ms` rognee (150 / 250 ms), le suivant part 1,5 s avant la fin.
    pub fn take(&self, ms: i32, recorded_at: DateTime) -> RegisterVoiceTrackRequest {
        RegisterVoiceTrackRequest {
            station_id: self.station_id,
            file_name: "prise.wav".into(),
            duration_ms: ms,
            cues: cues(150, ms - 250, Some(ms - 1500), Some(0)),
            recorded_by: "Julie".into(),
            recorded_at_utc: recorded_at,
            title: "VT test".into(),
            ..Default::default()
        }
    }

    /// Enregistre une prise, sans la poser.
    pub async fn register(&self, take: &RegisterVoiceTrackRequest) -> VoiceTrackDto {
        let bytes = wav(take.duration_ms);
        self.service().register(take, bytes.as_slice(), false).await.unwrap()
    }

    /// Enregistre une prise et la pose en un appel, par « julie » ; rend aussi l'heure retouchee.
    pub async fn place(&self, service: &VoiceTrackService, take: &RegisterVoiceTrackRequest) -> (VoiceTrackPlacementDto, LogHourDto) {
        let bytes = wav(take.duration_ms);
        let placed = service.register_and_insert(take, bytes.as_slice(), false, Some("julie"), Some("10.0.0.5"));
        let placed = placed.await.unwrap();
        let hour = placed.hour.clone().unwrap();
        (placed, hour)
    }

    /// Fichiers du dossier des voice tracks, a tous les niveaux.
    pub fn files(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut folders = vec![self.dir.path().to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() { folders.push(path) } else { found.push(path) }
            }
        }
        found
    }
}

pub async fn update_hour(db: &mut RadioDbContext, at: DateTime, set: &str) -> u64 {
    let hour = db.query::<LogHourRow>().filter("`HourStartUtc` = ?", params![at]);
    hour.update(set, params![]).await.unwrap()
}

pub async fn add_category(db: &mut RadioDbContext, station_id: i32, code: &str, name: &str, kind: ItemKind) -> i32 {
    let mut category = Category {
        station_id,
        code: code.into(),
        name: name.into(),
        kind,
        ..Default::default()
    };
    db.add(&mut category).await.unwrap();
    category.id
}

pub fn media(station_id: i32, kind: ItemKind, path: &str, title: &str, duration_ms: i32) -> MediaItem {
    MediaItem {
        station_id,
        kind,
        file_path: path.into(),
        file_path_hash: hash_path(path),
        title: title.into(),
        duration_ms,
        search_text: "x".into(),
        ..Default::default()
    }
}

pub fn cues(cue_in_ms: i32, cue_out_ms: i32, segue_ms: Option<i32>, fade_out_ms: Option<i32>) -> CuePointsDto {
    CuePointsDto {
        cue_in_ms,
        cue_out_ms: Some(cue_out_ms),
        segue_ms,
        fade_out_ms,
        ..Default::default()
    }
}

/// WAV PCM 16 bits mono 48 kHz de silence, de la duree demandee.
pub fn wav(ms: i32) -> Vec<u8> {
    wav_of(ms, 48_000, 1)
}

pub fn wav_of(ms: i32, rate: i32, channels: i16) -> Vec<u8> {
    let frame = i32::from(channels) * 2;
    let size = ms * rate / 1000 * frame;
    let mut bytes = Vec::with_capacity(44 + size as usize);
    bytes.extend(b"RIFF");
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16i32.to_le_bytes());
    bytes.extend([1, channels].map(i16::to_le_bytes).concat());
    bytes.extend([rate, rate * frame].map(i32::to_le_bytes).concat());
    bytes.extend([frame as i16, 16].map(i16::to_le_bytes).concat());
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    bytes.resize(44 + size as usize, 0);
    bytes
}

/// Le seul element de la suite.
#[track_caller]
pub fn only<T>(items: impl IntoIterator<Item = T>) -> T {
    let mut items = items.into_iter();
    let first = items.next().expect("aucun element");
    assert!(items.next().is_none(), "plusieurs elements");
    first
}

#[track_caller]
pub fn line(hour: &LogHourDto, id: i64) -> &LogEntryDto {
    only(hour.entries.iter().filter(|e| e.id == id))
}

pub fn departures(hour: &LogHourDto) -> Vec<DateTime> {
    hour.entries.iter().map(|e| e.scheduled_at_utc).collect()
}
