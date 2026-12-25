//! Un « processus » d'antenne : moteur audio sur la sortie logicielle, ecriture differee et service neufs sur une base, decodeur synthetique.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use radio_audio::decoding::AudioDecoderFactory;
use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{AudioApi, AudioEngine, AudioEngineOptions, AudioFormat, AudioOutputSettings, MixBus, NullAudioBackend, TimeSpan};
use radio_automation::{AutomationOptions, Clock, DateTimeSpans, PlaylistEntry};
use radio_contracts::{CuePointsDto, DateTime};
use radio_server_core::{AirLockService, DurableWriter, DurableWriterOptions, PlaylistStore, StationPlayoutOptions, StationPlayoutService};
use radio_server_data::RadioDb;

pub const FMT: AudioFormat = AudioFormat::STUDIO48;

/// Horloge reelle decalee d'un ecart reglable : l'arret du service dure ce qu'on veut sans attendre.
#[derive(Default)]
pub struct JumpClock(AtomicI64);

impl JumpClock {
    pub fn starting(at: DateTime) -> Self {
        JumpClock(AtomicI64::new(at.since(DateTime::utc_now()).ticks()))
    }

    pub fn jump(&self, by: TimeSpan) {
        self.0.fetch_add(by.ticks(), Ordering::SeqCst);
    }
}

impl Clock for JumpClock {
    fn utc_now(&self) -> DateTime {
        DateTime::utc_now().plus(TimeSpan::from_ticks(self.0.load(Ordering::SeqCst)))
    }
}

/// Moteur audio et bus d'antenne sur la sortie logicielle.
pub fn studio(decoders: Arc<dyn AudioDecoderFactory>, ring_seconds: usize, latency_ms: u32) -> (Arc<AudioEngine>, Arc<MixBus>) {
    let options = AudioEngineOptions {
        player_ring_seconds: ring_seconds,
        ..Default::default()
    };
    let audio = Arc::new(AudioEngine::new(FMT, Arc::new(NullAudioBackend::new()), decoders, options).unwrap());
    let bus = audio.create_bus("ON AIR").unwrap();
    audio
        .open_output(&bus, &AudioOutputSettings::new(AudioApi::Null, None, FMT, latency_ms))
        .unwrap();
    (audio, bus)
}

pub fn fast_writer(db: &RadioDb) -> Arc<DurableWriter> {
    let options = DurableWriterOptions {
        interval: Duration::from_millis(50),
        ..Default::default()
    };
    Arc::new(DurableWriter::new(db.clone(), options))
}

/// Fichiers synthetiques : leur presence sur le disque ne se verifie pas.
pub fn unchecked() -> AutomationOptions {
    AutomationOptions {
        check_files_exist: false,
        ..Default::default()
    }
}

pub fn server_options() -> StationPlayoutOptions {
    StationPlayoutOptions {
        server_id: "srv-test:server".into(),
        server_name: "Serveur test".into(),
        check_interval: Duration::from_millis(100),
        automation: unchecked(),
        ..Default::default()
    }
}

pub struct Process {
    pub audio: Arc<AudioEngine>,
    pub bus: Arc<MixBus>,
    pub writer: Arc<DurableWriter>,
    pub service: Arc<StationPlayoutService>,
}

impl Process {
    /// Cree, pas encore demarre.
    pub fn create(db: &RadioDb, station_id: i32, code: &str, clock: Arc<dyn Clock>, options: StationPlayoutOptions) -> Self {
        let (audio, bus) = studio(Arc::new(SyntheticDecoderFactory::new()), 2, 10);
        let writer = fast_writer(db);
        let service = StationPlayoutService::new(
            station_id,
            code,
            db,
            Arc::clone(&audio),
            Arc::clone(&bus),
            locks_on(db, &clock),
            Arc::clone(&writer),
            clock,
            options,
        );
        Process {
            audio,
            bus,
            writer,
            service,
        }
    }

    pub async fn start(db: &RadioDb, station_id: i32, code: &str, clock: Arc<dyn Clock>, options: StationPlayoutOptions) -> Self {
        let process = Process::create(db, station_id, code, clock, options);
        process.service.start().await.unwrap();
        process
    }

    pub async fn stop(self) {
        self.service.dispose().await;
        self.writer.dispose().await;
        drop(self.service);
        self.audio.dispose();
    }

    pub fn current(&self) -> Option<i64> {
        self.service.engine().current().map(|e| e.id())
    }

    pub fn entry(&self, id: i64) -> PlaylistEntry {
        let playlist = self.service.store().playlist().snapshot();
        playlist.into_iter().find(|e| e.id == id).expect("ligne presente")
    }

    pub async fn flushed(&self) {
        assert!(self.writer.flush(Duration::from_secs(10)).await, "ecritures differees");
    }
}

pub fn locks_on(db: &RadioDb, clock: &Arc<dyn Clock>) -> AirLockService {
    let clock = Arc::clone(clock);
    AirLockService::with_clock(db, Arc::new(move || clock.utc_now()))
}

/// Remplit la playlist en base comme la laisse un processus arrete ; rend les identifiants des lignes.
pub async fn seed(db: &RadioDb, station_id: i32, entries: impl IntoIterator<Item = PlaylistEntry>) -> Vec<i64> {
    let writer = fast_writer(db);
    let playlist = PlaylistStore::new(station_id, db, Arc::clone(&writer)).load().await.unwrap();
    let ids = entries.into_iter().map(|e| playlist.append(e).id()).collect();
    assert!(writer.flush(Duration::from_secs(10)).await);
    writer.dispose().await;
    ids
}

/// Signal constant de `seconds` secondes, segue 150 ms avant la fin, fondu 100 ms.
pub fn tone(title: &str, seconds: f64) -> PlaylistEntry {
    let ms = (seconds * 1000.0) as i32;
    PlaylistEntry {
        title: title.into(),
        artist: "test".into(),
        file_path: tone_path(seconds),
        duration_ms: ms,
        cues: CuePointsDto {
            cue_out_ms: Some(ms),
            segue_ms: Some(ms - 150),
            ..Default::default()
        },
        fade_out_ms: 100,
        ..Default::default()
    }
}

pub fn tone_path(seconds: f64) -> String {
    format!("const:0.3:{}", (f64::from(FMT.sample_rate) * seconds) as i64)
}

pub async fn wait_until(what: &str, seconds: f64, mut condition: impl FnMut() -> bool) {
    let limit = std::time::Instant::now() + Duration::from_secs_f64(seconds);
    while !condition() {
        assert!(std::time::Instant::now() < limit, "delai depasse : {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
