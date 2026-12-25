//! Outils communs aux tests : playlist de travail, moteur en temps reel sur la sortie logicielle, rejeu sur horloge manuelle.
#![allow(dead_code, unused_macros)] // chaque binaire de test n'en prend qu'une partie

use std::ops::Deref;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{
    AudioApi, AudioDecoderFactory, AudioEngine, AudioEngineOptions, AudioFormat, AudioOutputSettings, MixBus, NullAudioBackend, Player,
    PlayerState, TimeSpan,
};
use radio_automation::*;
use radio_contracts::{CuePointsDto, DateTime, ItemKind, VoiceOverlayDto};

pub const FMT: AudioFormat = AudioFormat::STUDIO48;

/// `|actual - expected| <= tolerance`, avec les deux valeurs dans le message.
macro_rules! assert_close {
    ($actual:expr, $expected:expr, $tolerance:expr, $why:expr) => {{
        let (actual, expected, tolerance) = (f64::from($actual), f64::from($expected), f64::from($tolerance));
        assert!(
            (actual - expected).abs() <= tolerance,
            "{actual} attendu {expected} a {tolerance} pres. {}",
            $why
        );
    }};
}

#[track_caller]
pub fn assert_contains(text: Option<&str>, part: &str) {
    assert!(text.is_some_and(|t| t.contains(part)), "« {part} » attendu dans {text:?}");
}

pub fn ms(ms: i64) -> TimeSpan {
    TimeSpan::from_millis(ms)
}

pub fn secs(seconds: f64) -> TimeSpan {
    TimeSpan::from_secs_f64(seconds)
}

/// `Task.Delay` et `Thread.Sleep` des tests C#.
pub fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

#[track_caller]
pub fn wait_until(mut cond: impl FnMut() -> bool, seconds: f64, what: &str) {
    let limit = Instant::now() + Duration::from_secs_f64(seconds);
    while !cond() {
        assert!(Instant::now() < limit, "delai depasse : {what}");
        sleep_ms(5);
    }
}

pub fn cues(cue_in: i32, cue_out: impl Into<Option<i32>>, segue: impl Into<Option<i32>>) -> CuePointsDto {
    CuePointsDto {
        cue_in_ms: cue_in,
        cue_out_ms: cue_out.into(),
        segue_ms: segue.into(),
        ..Default::default()
    }
}

pub fn titles(playlist: &Playlist) -> Vec<String> {
    playlist.snapshot().into_iter().map(|e| e.title).collect()
}

pub fn ids(playlist: &Playlist) -> Vec<i64> {
    playlist.snapshot().iter().map(|e| e.id).collect()
}

/// Element synthetique des tests en temps reel : « seconds » s de signal, segue 150 ms avant la fin, fondu 100 ms.
pub fn item(title: &str, seconds: f64) -> PlaylistEntry {
    let ms = (seconds * 1000.0) as i32;
    PlaylistEntry {
        title: title.to_owned(),
        artist: "test".to_owned(),
        file_path: format!("const:0.5:{}", (f64::from(FMT.sample_rate) * seconds) as i64),
        duration_ms: ms,
        cues: cues(0, ms, (ms - 150).max(0)),
        fade_out_ms: 100,
        ..Default::default()
    }
}

pub fn at(entry: PlaylistEntry, timing: EntryTiming, fixed: DateTime) -> PlaylistEntry {
    PlaylistEntry {
        timing,
        fixed_time_utc: Some(fixed),
        ..entry
    }
}

/// Moteur audio reel sur la sortie logicielle (10 ms), decodeur synthetique, et la playlist du test.
pub struct Studio {
    pub audio: Arc<AudioEngine>,
    pub bus: Arc<MixBus>,
    pub playlist: Arc<Playlist>,
}

impl Studio {
    pub fn new() -> Self {
        Studio::with(10, Arc::new(SyntheticDecoderFactory::new()))
    }

    pub fn with(latency_ms: u32, decoders: Arc<dyn AudioDecoderFactory>) -> Self {
        let options = AudioEngineOptions {
            player_ring_seconds: 2,
            ..Default::default()
        };
        let audio = Arc::new(AudioEngine::new(FMT, Arc::new(NullAudioBackend::new()), decoders, options).unwrap());
        let bus = audio.create_bus("test").unwrap();
        audio.open_output(&bus, &null_output(latency_ms)).unwrap();
        Studio {
            audio,
            bus,
            playlist: Arc::new(Playlist::new()),
        }
    }

    pub fn add(&self, seconds: f64) -> EntryRef {
        self.playlist.append(item(&format!("item {seconds}s"), seconds))
    }

    pub fn get(&self, id: i64) -> PlaylistEntry {
        self.playlist.snapshot().into_iter().find(|e| e.id == id).expect("ligne presente")
    }

    pub fn status(&self, id: i64) -> EntryStatus {
        self.get(id).status
    }

    pub fn all_done(&self) -> bool {
        self.playlist.snapshot().iter().all(PlaylistEntry::is_done)
    }

    pub fn engine(&self, mode: PlayoutMode, options: AutomationOptions) -> Observed {
        self.engine_on(Arc::new(SystemClock), mode, options)
    }

    pub fn engine_on(&self, clock: Arc<dyn Clock>, mode: PlayoutMode, options: AutomationOptions) -> Observed {
        Observed::new(
            AutomationEngine::new(self.audio.clone(), self.bus.clone(), self.playlist.clone(), clock, options),
            mode,
        )
    }
}

impl Drop for Studio {
    fn drop(&mut self) {
        self.audio.dispose();
    }
}

pub fn null_output(latency_ms: u32) -> AudioOutputSettings {
    AudioOutputSettings::new(AudioApi::Null, None, FMT, latency_ms)
}

/// Fichiers synthetiques : leur presence sur le disque ne se verifie pas.
pub fn options(player_count: usize) -> AutomationOptions {
    AutomationOptions {
        player_count,
        check_files_exist: false,
        ..Default::default()
    }
}

/// Un moteur et ce qu'il a leve.
pub struct Observed {
    engine: AutomationEngine,
    entries: Arc<Mutex<Vec<EntryEvent>>>,
    overlays: Arc<Mutex<Vec<OverlayEvent>>>,
    incidents: Arc<Mutex<Vec<AutomationIncident>>>,
}

impl Observed {
    pub fn new(engine: AutomationEngine, mode: PlayoutMode) -> Self {
        engine.set_mode(mode);
        let observed = Observed {
            engine,
            entries: Arc::default(),
            overlays: Arc::default(),
            incidents: Arc::default(),
        };
        collect(observed.engine.entry_event(), &observed.entries);
        collect(observed.engine.overlay_event(), &observed.overlays);
        collect(observed.engine.incident(), &observed.incidents);
        observed
    }

    pub fn events(&self) -> Vec<EntryEvent> {
        self.entries.lock().unwrap().clone()
    }

    pub fn overlay_events(&self) -> Vec<OverlayEvent> {
        self.overlays.lock().unwrap().clone()
    }

    pub fn incidents(&self) -> Vec<AutomationIncident> {
        self.incidents.lock().unwrap().clone()
    }

    pub fn incident_with(&self, kind: &str, part: &str) -> Option<AutomationIncident> {
        self.incidents().into_iter().find(|i| i.kind == kind && i.message.contains(part))
    }

    /// L'evenement de ce type pour cette ligne ; panique s'il y en a plusieurs ou aucun.
    #[track_caller]
    pub fn single(&self, kind: EntryEventKind, id: i64) -> EntryEvent {
        let mut found = self.events_of(kind, id);
        assert_eq!(
            found.len(),
            1,
            "un seul evenement {kind:?} attendu pour la ligne {id} : {:?}",
            self.events()
        );
        found.remove(0)
    }

    pub fn events_of(&self, kind: EntryEventKind, id: i64) -> Vec<EntryEvent> {
        self.events().into_iter().filter(|e| e.kind == kind && e.entry.id == id).collect()
    }

    pub fn has(&self, kind: EntryEventKind, id: i64) -> bool {
        !self.events_of(kind, id).is_empty()
    }

    /// Depart reel de la ligne, tel que leve.
    pub fn start_of(&self, id: i64) -> Option<DateTime> {
        self.events_of(EntryEventKind::Started, id).first()?.entry.started_at_utc
    }

    pub fn current_id(&self) -> Option<i64> {
        self.engine.current().map(|e| e.id())
    }
}

fn collect<T: Clone + Send + 'static>(event: &Event<T>, into: &Arc<Mutex<Vec<T>>>) {
    let into = into.clone();
    event.subscribe(move |value: &T| into.lock().unwrap().push(value.clone()));
}

impl Deref for Observed {
    type Target = AutomationEngine;

    fn deref(&self) -> &AutomationEngine {
        &self.engine
    }
}

/// Horloge des tests d'heures fixes : le temps reel (celui qui cadence la sortie logicielle) decale d'un ecart reglable. On place HH:00:00 a quelques secondes de maintenant, et on
/// saute d'une heure a l'autre sans attendre ([`jump`](Self::jump)).
pub struct ShiftedClock(AtomicI64);

impl ShiftedClock {
    pub fn new(now_utc: DateTime) -> Arc<Self> {
        Arc::new(ShiftedClock(AtomicI64::new(now_utc.since(DateTime::utc_now()).ticks())))
    }

    pub fn jump(&self, delta: TimeSpan) {
        self.0.fetch_add(delta.ticks(), Ordering::SeqCst);
    }
}

impl Clock for ShiftedClock {
    fn utc_now(&self) -> DateTime {
        DateTime::utc_now().plus(TimeSpan::from_ticks(self.0.load(Ordering::SeqCst)))
    }
}

/// Rejeu deterministe de l'antenne (complement ADR-0014 du 2026-10-01) : le vrai moteur d'automation, les vrais players et le vrai bus, sur une horloge manuelle calee sur l'audio
/// rendu (8 kHz mono, pas de 20 ms). Chaque echantillon de sortie est garde : les tests lisent le niveau a un instant donne (hote seul, hote baisse + voix, suivant). Fichiers
/// synthetiques « const:valeur:frames ».
pub struct OverlaySimulation {
    pub engine: Observed,
    pub playlist: Arc<Playlist>,
    pub clock: Arc<ManualClock>,
    pub output: Vec<f32>,
    /// Faux : le rendu n'attend plus les decodeurs des voix posees (seulement ceux des lignes), comme le vrai thread audio qui n'attend personne : une voix lente a charger peut ne
    /// pas etre prete a son depart.
    pub wait_for_voices: bool,
    /// Faux : le rendu n'attend aucun decodeur (disque ou reseau bloque).
    pub wait_for_decoders: bool,
    audio: Arc<AudioEngine>,
    bus: Arc<MixBus>,
    slot_players: usize,
    frames: i64,
}

/// 14 h UTC, le 1er octobre 2026.
pub fn sim_t0() -> DateTime {
    DateTime::utc(2026, 10, 1, 14, 0, 0)
}

const BLOCK_FRAMES: usize = 160; // 20 ms

impl OverlaySimulation {
    pub const FMT: AudioFormat = AudioFormat::new(8000, 1);

    pub fn auto() -> Self {
        OverlaySimulation::new(PlayoutMode::Auto)
    }

    pub fn new(mode: PlayoutMode) -> Self {
        let options = AutomationOptions {
            hard_fade: ms(200),
            ..options(3)
        };
        OverlaySimulation::with(mode, options)
    }

    pub fn with(mode: PlayoutMode, options: AutomationOptions) -> Self {
        OverlaySimulation::on(Arc::new(Playlist::new()), sim_t0(), mode, options)
    }

    /// Sur une playlist deja la (rechargee apres un redemarrage), a partir de `start`.
    pub fn on(playlist: Arc<Playlist>, start: DateTime, mode: PlayoutMode, options: AutomationOptions) -> Self {
        OverlaySimulation::decoding(Arc::new(SyntheticDecoderFactory::new()), playlist, start, mode, options)
    }

    pub fn decoding(
        decoders: Arc<dyn AudioDecoderFactory>,
        playlist: Arc<Playlist>,
        start: DateTime,
        mode: PlayoutMode,
        options: AutomationOptions,
    ) -> Self {
        let clock = Arc::new(ManualClock::new(start));
        let audio_options = AudioEngineOptions {
            player_ring_seconds: 60,
            manual_event_pump: true,
            ..Default::default()
        };
        let audio = Arc::new(AudioEngine::new(Self::FMT, Arc::new(NullAudioBackend::new()), decoders, audio_options).unwrap());
        let bus = audio.create_bus("sim").unwrap();
        let engine = AutomationEngine::new(audio.clone(), bus.clone(), playlist.clone(), clock.clone(), options);
        let engine = Observed::new(engine, mode);
        engine.start_stepped().unwrap();
        OverlaySimulation {
            slot_players: audio.players().len(), // les players de voix sont crees plus tard, a la demande
            engine,
            playlist,
            clock,
            output: Vec::new(),
            wait_for_voices: true,
            wait_for_decoders: true,
            audio,
            bus,
            frames: 0,
        }
    }

    pub fn t0(&self) -> DateTime {
        sim_t0()
    }

    pub fn players(&self) -> Vec<Arc<Player>> {
        self.audio.players()
    }

    pub fn elapsed(&self) -> TimeSpan {
        TimeSpan::from_ticks(self.frames * TimeSpan::TICKS_PER_SECOND / i64::from(Self::FMT.sample_rate))
    }

    pub fn add(&self, entry: PlaylistEntry) -> EntryRef {
        self.playlist.append(entry)
    }

    pub fn get(&self, id: i64) -> PlaylistEntry {
        self.playlist.snapshot().into_iter().find(|e| e.id == id).expect("ligne presente")
    }

    /// Element synthetique de niveau constant : « seconds » s, sans segue ni fondu.
    pub fn item(title: &str, seconds: f64, level: f32) -> PlaylistEntry {
        Self::item_with(title, seconds, level, 0, 0)
    }

    /// Segue `segue_before_end_ms` avant la fin, fondu de segue `fade_ms`.
    pub fn item_with(title: &str, seconds: f64, level: f32, segue_before_end_ms: i32, fade_ms: i32) -> PlaylistEntry {
        let ms = (seconds * 1000.0).round_ties_even() as i32;
        let frames = (seconds * f64::from(Self::FMT.sample_rate)).round_ties_even() as i64;
        PlaylistEntry {
            title: title.to_owned(),
            artist: "test".to_owned(),
            kind: ItemKind::Music,
            file_path: format!("const:{level}:{frames}"),
            duration_ms: ms,
            cues: CuePointsDto {
                fade_out_ms: (fade_ms > 0).then_some(fade_ms),
                ..cues(0, ms, (segue_before_end_ms > 0).then_some(ms - segue_before_end_ms))
            },
            fade_out_ms: fade_ms,
            ..Default::default()
        }
    }

    /// Voix synthetique de niveau constant (0,25) posee a `offset_ms` dans l'hote, baisse de 12 dB en 200 ms.
    pub fn voice(offset_ms: i32, length_ms: i32) -> VoiceOverlayDto {
        Self::voice_at(offset_ms, length_ms, 0.25)
    }

    pub fn voice_at(offset_ms: i32, length_ms: i32, level: f32) -> VoiceOverlayDto {
        VoiceOverlayDto {
            media_item_id: None,
            file_path: format!("const:{level}:{}", i64::from(length_ms) * i64::from(Self::FMT.sample_rate) / 1000),
            title: "VT : pendant".to_owned(),
            duration_ms: length_ms,
            cue_in_ms: 0,
            cue_out_ms: length_ms,
            offset_ms,
            duck_db: -12.0,
            duck_down_ms: 200,
            duck_up_ms: 200,
            gain_db: 0.0,
        }
    }

    /// Fait tourner l'antenne pendant la duree donnee (pas de 20 ms : horloge, tour du moteur, rendu, evenements).
    pub fn run(&mut self, seconds: f64) {
        self.run_with(secs(seconds), |_| {});
    }

    pub fn run_with(&mut self, duration: TimeSpan, before_step: impl FnMut(&OverlaySimulation)) {
        let start = sim_t0();
        self.run_from(start, duration, before_step);
    }

    pub fn run_from(&mut self, start: DateTime, duration: TimeSpan, mut before_step: impl FnMut(&OverlaySimulation)) {
        let until = self.elapsed() + duration;
        let mut block = [0f32; BLOCK_FRAMES];
        while self.elapsed() < until {
            self.clock.set(start.plus(self.elapsed()));
            before_step(self);
            self.engine.step();
            if self.wait_for_decoders {
                self.wait_decoders();
            }
            self.bus.render(&mut block, BLOCK_FRAMES);
            self.output.extend_from_slice(&block);
            self.frames += BLOCK_FRAMES as i64;
            self.audio.pump_events().unwrap();
        }
    }

    fn sample(seconds: f64) -> usize {
        (seconds * f64::from(Self::FMT.sample_rate)).round_ties_even() as usize
    }

    /// Niveau de sortie a l'instant t (depuis le debut de la simulation).
    pub fn at(&self, seconds: f64) -> f32 {
        self.output[Self::sample(seconds)]
    }

    /// Sortie entre deux instants.
    pub fn between(&self, from: f64, to: f64) -> &[f32] {
        &self.output[Self::sample(from)..Self::sample(to)]
    }

    /// Premier instant (s) a partir de `from_seconds` ou la sortie s'ecarte de plus de `tolerance` de sa valeur a `from_seconds`.
    pub fn change_after(&self, from_seconds: f64, tolerance: f32) -> f64 {
        let from = Self::sample(from_seconds);
        let changed = self.output[from..].iter().position(|v| (v - self.output[from]).abs() > tolerance);
        changed.map_or(f64::NAN, |i| (from + i) as f64 / f64::from(Self::FMT.sample_rate))
    }

    /// Secondes entre le debut de la simulation et cet instant.
    pub fn offset(&self, at: DateTime) -> f64 {
        at.since(sim_t0()).total_seconds()
    }

    /// Le decodeur de chaque player tourne sur son thread : avant de rendre un bloc, chacun doit avoir de quoi le remplir.
    fn wait_decoders(&self) {
        let players = self.audio.players();
        let awaited = if self.wait_for_voices { players.len() } else { self.slot_players };
        for player in &players[..awaited] {
            let limit = Instant::now() + Duration::from_secs(10);
            while !fed(player) {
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
}

fn fed(p: &Player) -> bool {
    let buffered = p.buffered_frames();
    let total = p.total_frames();
    match p.state() {
        PlayerState::Loading => false,
        PlayerState::Ready => buffered >= BLOCK_FRAMES || (total >= 0 && buffered as i64 >= total),
        PlayerState::Playing => buffered >= BLOCK_FRAMES || (total >= 0 && p.position_frames() + buffered as i64 >= total),
        _ => true,
    }
}

impl Drop for OverlaySimulation {
    fn drop(&mut self) {
        self.engine.stop();
        self.audio.dispose();
    }
}
