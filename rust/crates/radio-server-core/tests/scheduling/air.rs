//! Rejeu de l'antenne (`AirSimulation`).
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use radio_audio::{
    AudioDecoder, AudioDecoderFactory, AudioEngine, AudioEngineOptions, AudioError, AudioFormat, MixBus, NullAudioBackend, Player,
    PlayerState, TimeSpan,
};
use radio_automation::{
    AutomationEngine, AutomationIncident, AutomationOptions, DateTimeSpans as _, EntryEvent, EntryEventKind, EntryOrigin, EntryRef,
    ManualClock, Playlist, PlaylistEntry, PlayoutMode,
};
use radio_contracts::{CuePointsDto, DateTime, ItemKind};
use radio_server_core::scheduling::log_generator::PlannedEntry;

use super::data::paris;

/// Rejeu deterministe de l'antenne : le vrai moteur d'automation, les vrais players et le vrai bus, sur une horloge manuelle calee sur l'audio rendu. Aucun thread de
/// cadence : a chaque pas (20 ms, la periode du moteur), l'horloge avance d'un bloc, le moteur fait un tour, le bus rend le bloc et ses evenements sont republies. Une
/// heure d'antenne se rejoue en quelques secondes. Fichiers synthetiques « sim:<ms> » (ou « sim:<ms>/<nom> » quand la base veut des chemins distincts) : un signal
/// constant de la duree donnee.
pub struct AirSimulation {
    pub clock: Arc<ManualClock>,
    pub playlist: Arc<Playlist>,
    pub engine: Arc<AutomationEngine>,
    audio: Arc<AudioEngine>,
    bus: Arc<MixBus>,
    t0: DateTime,
    frames: i64,
    block: Vec<f32>,
    events: Arc<Mutex<Vec<EntryEvent>>>,
    incidents: Arc<Mutex<Vec<AutomationIncident>>>,
    /// Debut (instant du pas) de chaque bloc rendu entierement muet apres le premier son : un trou a l'antenne. Les fichiers synthetiques sont un signal constant non
    /// nul, un bloc muet veut donc dire qu'aucun player ne jouait.
    pub silent_blocks: Vec<DateTime>,
    heard: bool,
}

const FORMAT: AudioFormat = AudioFormat::new(8000, 1);
const BLOCK_FRAMES: usize = 160; // 20 ms

impl AirSimulation {
    /// Sur une playlist vide.
    pub fn new(start_utc: DateTime) -> Self {
        Self::on(Arc::new(Playlist::new()), start_utc)
    }

    /// Sur la playlist d'un magasin.
    pub fn on(playlist: Arc<Playlist>, start_utc: DateTime) -> Self {
        let clock = Arc::new(ManualClock::new(start_utc));
        let options = AudioEngineOptions {
            player_ring_seconds: 60,
            manual_event_pump: true,
            ..Default::default()
        };
        let audio = Arc::new(AudioEngine::new(FORMAT, Arc::new(NullAudioBackend::new()), Arc::new(SimDecoders), options).unwrap());
        let bus = audio.create_bus("sim").unwrap();
        let options = AutomationOptions {
            player_count: 3,
            check_files_exist: false,
            time_zone: paris(),
            ..Default::default()
        };
        let engine = AutomationEngine::new(audio.clone(), bus.clone(), playlist.clone(), clock.clone(), options);
        let engine = Arc::new(engine);
        engine.set_mode(PlayoutMode::Auto);
        let events = Arc::new(Mutex::new(Vec::<EntryEvent>::new()));
        let incidents = Arc::new(Mutex::new(Vec::<AutomationIncident>::new()));
        let into = events.clone();
        engine
            .entry_event()
            .subscribe(move |e: &EntryEvent| into.lock().unwrap().push(e.clone()));
        let into = incidents.clone();
        engine
            .incident()
            .subscribe(move |i: &AutomationIncident| into.lock().unwrap().push(i.clone()));
        engine.start_stepped().unwrap();
        AirSimulation {
            clock,
            playlist,
            engine,
            audio,
            bus,
            t0: start_utc,
            frames: 0,
            block: vec![0.0; BLOCK_FRAMES],
            events,
            incidents,
            silent_blocks: Vec::new(),
            heard: false,
        }
    }

    pub fn now(&self) -> DateTime {
        use radio_automation::Clock as _;
        self.clock.utc_now()
    }

    pub fn events(&self) -> Vec<EntryEvent> {
        self.events.lock().unwrap().clone()
    }

    /// Lignes parties, dans l'ordre de leur depart.
    pub fn started(&self) -> Vec<i64> {
        let events = self.events.lock().unwrap();
        let started = events.iter().filter(|e| e.kind == EntryEventKind::Started);
        started.map(|e| e.entry.id).collect()
    }

    pub fn incidents(&self) -> Vec<AutomationIncident> {
        self.incidents.lock().unwrap().clone()
    }

    pub fn list(&self) -> Vec<PlaylistEntry> {
        self.playlist.snapshot()
    }

    /// Fait tourner l'antenne jusqu'a l'instant donne (exclu).
    pub fn run_until(&mut self, utc: DateTime) {
        self.run_with(utc, |_| {});
    }

    /// `before_step` : appele avant chaque tour du moteur, horloge deja a l'instant du pas.
    pub fn run_with(&mut self, utc: DateTime, mut before_step: impl FnMut(&AirSimulation)) {
        while self.step(utc, &mut before_step) {}
    }

    /// Un pas ; faux quand l'instant demande est atteint.
    pub fn step(&mut self, until: DateTime, before_step: &mut impl FnMut(&AirSimulation)) -> bool {
        let now = self.t0.plus(TimeSpan::from_ticks(
            self.frames * TimeSpan::TICKS_PER_SECOND / i64::from(FORMAT.sample_rate),
        ));
        if now >= until {
            return false;
        }
        self.clock.set(now);
        before_step(self);
        self.engine.step();
        // Le bouche-trou demande arrive toujours au pas qui suit sa demande, quel que soit l'ordonnancement des threads.
        assert!(
            self.engine.wait_gap_filler(Duration::from_secs(10)),
            "bouche-trou demande sans reponse"
        );
        self.wait_decoders();
        self.bus.render(&mut self.block, BLOCK_FRAMES);
        if self.block.iter().any(|s| *s != 0.0) {
            self.heard = true;
        } else if self.heard {
            self.silent_blocks.push(now);
        }
        self.frames += BLOCK_FRAMES as i64;
        self.audio.pump_events().unwrap();
        true
    }

    /// Le decodeur de chaque player tourne sur son thread : avant de rendre un bloc, on attend qu'un chargement soit pret et que chaque player qui joue (ou peut partir
    /// sur un segue) ait de quoi remplir le bloc. Le rendu ne voit jamais de sous-alimentation.
    fn wait_decoders(&self) {
        for player in self.audio.players() {
            let limit = Instant::now() + Duration::from_secs(10);
            while !fed(&player) {
                assert!(
                    Instant::now() < limit,
                    "player {} : decodeur bloque ({:?})",
                    player.id(),
                    player.state()
                );
                std::thread::yield_now();
            }
        }
    }

    pub fn start_of(&self, entry_id: i64) -> Option<DateTime> {
        let events = self.events.lock().unwrap();
        let started = events
            .iter()
            .find(|e| e.kind == EntryEventKind::Started && e.entry.id == entry_id)?;
        started.entry.started_at_utc
    }
}

fn fed(p: &Player) -> bool {
    let (buffered, total) = (p.buffered_frames(), p.total_frames());
    match p.state() {
        PlayerState::Loading => false,
        PlayerState::Ready => buffered >= BLOCK_FRAMES || (total >= 0 && buffered as i64 >= total),
        PlayerState::Playing => buffered >= BLOCK_FRAMES || (total >= 0 && p.position_frames() + buffered as i64 >= total),
        _ => true,
    }
}

impl Drop for AirSimulation {
    fn drop(&mut self) {
        self.engine.stop();
        self.audio.dispose();
    }
}

/// Decodeur synthetique : « sim:<ms> » = signal constant de ms millisecondes.
struct SimDecoders;

impl AudioDecoderFactory for SimDecoders {
    fn supports(&self, _path: &str) -> bool {
        true
    }

    fn open(&self, path: &str, target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        let ms = path.strip_prefix("sim:").and_then(|p| p.split('/').next()?.parse::<i64>().ok());
        let ms = ms.ok_or_else(|| AudioError::InvalidArgument(format!("fichier introuvable : {path}")))?;
        let total = (ms as f64 * f64::from(target.sample_rate) / 1000.0).round_ties_even() as i64;
        Ok(Box::new(Constant {
            format: target,
            total,
            pos: 0,
        }))
    }
}

struct Constant {
    format: AudioFormat,
    total: i64,
    pos: i64,
}

impl AudioDecoder for Constant {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn total_duration(&self) -> Option<TimeSpan> {
        Some(self.format.duration_from_frames(self.total))
    }

    fn seek(&mut self, position: TimeSpan) -> Result<(), AudioError> {
        self.pos = self.total.min(self.format.frames_from_duration(position));
        Ok(())
    }

    fn read(&mut self, interleaved: &mut [f32], frames: usize) -> Result<usize, AudioError> {
        let n = frames.min((self.total - self.pos).max(0) as usize);
        interleaved[..n * self.format.channels].fill(0.25);
        self.pos += n as i64;
        Ok(n)
    }
}

/// Ligne synthetique, sans segue ni fondu.
pub fn line(title: &str, kind: ItemKind, ms: i32) -> PlaylistEntry {
    PlaylistEntry {
        kind,
        title: title.into(),
        artist: "sim".into(),
        file_path: format!("sim:{ms}"),
        duration_ms: ms,
        cues: CuePointsDto {
            cue_out_ms: Some(ms),
            fade_out_ms: Some(0),
            ..Default::default()
        },
        fade_out_ms: 0,
        origin: EntryOrigin::Log,
        ..Default::default()
    }
}

/// La meme ligne : le suivant part a `segue_ms`, elle s'eteint en `fade_ms`.
pub fn segue(mut line: PlaylistEntry, segue_ms: i32, fade_ms: i32) -> PlaylistEntry {
    line.cues.segue_ms = Some(segue_ms);
    line.cues.fade_out_ms = Some(fade_ms);
    line.fade_out_ms = fade_ms;
    line
}

/// Mesure de l'antenne autour d'un top : trou (rien a enchainer avant lui) ou debordement (ce qui restait a jouer de l'heure d'avant, ecrans compris).
#[derive(Default)]
pub struct TopWatch {
    idle_since: Option<DateTime>,
    /// Fin reelle de l'heure precedente moins le top (ms).
    pub end_offset: HashMap<DateTime, i64>,
}

impl TopWatch {
    pub fn observe(&mut self, s: &AirSimulation, tops: &[DateTime]) {
        let now = s.now();
        let remaining = s.engine.current_remaining();
        if s.engine.current().is_some() && remaining != TimeSpan::ZERO {
            self.idle_since = None;
        } else {
            self.idle_since.get_or_insert(now);
        }
        if !tops.contains(&now) {
            return;
        }
        let offset = self.idle_since.map(|since| (since - now).num_milliseconds()).unwrap_or_else(|| {
            let before_top = |e: &&EntryRef| e.is_pending() && e.log_hour_utc() != Some(now);
            let waiting: TimeSpan = s
                .playlist
                .with(|list| list.iter().filter(before_top).map(EntryRef::air_length).sum());
            (remaining + waiting).total_milliseconds() as i64
        });
        self.end_offset.insert(now, offset);
    }
}

/// Pire ecart (ms) entre le depart d'une ligne a l'antenne et son heure planifiee, et son titre ; une ligne jamais partie est infiniment en retard.
pub fn worst_drift<'a>(sim: &AirSimulation, lines: impl IntoIterator<Item = (&'a EntryRef, &'a PlannedEntry)>) -> (i64, String) {
    let drift = |line: &EntryRef, planned: &PlannedEntry| {
        let start = sim.start_of(line.id());
        start.map_or(i64::MAX, |s| (s - planned.scheduled_at_utc).num_milliseconds().abs())
    };
    let drifts = lines.into_iter().map(|(line, planned)| (drift(line, planned), line.title()));
    drifts.max_by_key(|(ms, _)| *ms).unwrap()
}

/// Le depart d'une ligne a l'antenne, a `within_ms` pres.
#[track_caller]
pub fn assert_starts(sim: &AirSimulation, entry_id: i64, at: DateTime, within_ms: i64) {
    let start = sim.start_of(entry_id);
    let drift = start.map(|s| (s - at).num_milliseconds().abs());
    assert!(drift.is_some_and(|d| d <= within_ms), "depart prevu a {at}, reel {start:?}");
}
