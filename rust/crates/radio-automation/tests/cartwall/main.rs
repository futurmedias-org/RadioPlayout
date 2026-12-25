//! Moteur de cartwall sur horloge logicielle (10 ms) et fichiers WAV reels decodes par FFmpeg (sans ffmpeg, les tests passent sans rien verifier). Portage de `CartwallEngineTests`.
//!
//! Un binaire a part : un declenchement est mesure en millisecondes.

#[macro_use]
#[path = "../common/mod.rs"]
mod common;

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use radio_audio::backends::NullAudioBackend;
use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{AudioApi, AudioEngine, AudioEngineOptions, AudioOutputSettings, FfmpegDecoderFactory};
use radio_automation::AutomationIncident;
use radio_automation::cartwall::{CartCell, CartState, Cartwall, CartwallEngine, CartwallLayout, CartwallMode};
use radio_contracts::{CuePointsDto, ItemKind};

use common::{FMT, assert_contains, sleep_ms, wait_until};

struct Wall {
    cartwall: CartwallEngine,
    blocks: Arc<AtomicU64>,
    audio: Arc<AudioEngine>,
    dir: PathBuf,
}

impl Wall {
    /// `None` sans ffmpeg.
    fn new() -> Option<Self> {
        let Some(ffmpeg) = FfmpegDecoderFactory::locate() else {
            eprintln!("ffmpeg absent : test ignore");
            return None;
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!("radio-cart-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..6 {
            wav(&dir.join(format!("jingle{i}.wav")), 1.5, 0.3, 300.0 + 100.0 * f64::from(i));
        }
        let backend = NullAudioBackend::new();
        let blocks = Arc::new(AtomicU64::new(0));
        let seen = blocks.clone();
        backend.set_tap(Some(Arc::new(move |samples: &[f32], _frames| {
            if samples[0] != 0.0 || samples[2] != 0.0 {
                seen.fetch_add(1, Ordering::Relaxed);
            }
        })));
        let options = AudioEngineOptions {
            max_players_per_bus: 32,
            player_ring_seconds: 2,
            ..Default::default()
        };
        let decoders = Arc::new(FfmpegDecoderFactory::new(ffmpeg));
        let audio = Arc::new(AudioEngine::new(FMT, Arc::new(backend), decoders, options).unwrap());
        let bus = audio.create_bus("carts").unwrap();
        audio
            .open_output(&bus, &AudioOutputSettings::new(AudioApi::Null, None, FMT, 10))
            .unwrap();
        Some(Wall {
            cartwall: CartwallEngine::new(audio.clone(), bus),
            blocks,
            audio,
            dir,
        })
    }

    fn layout(&self, mode: CartwallMode) -> CartwallLayout {
        let mut layout = CartwallLayout::with_pages(2, 4, 3);
        layout.mode = mode;
        let cell = |index: i32, label: &str, file: &str| CartCell {
            label: label.to_owned(),
            file_path: Some(self.dir.join(file).to_string_lossy().into_owned()),
            duration_ms: 1500,
            ..CartCell::empty(index)
        };
        for i in 0..6 {
            layout.pages[0].set(CartCell {
                fade_out_ms: 100,
                ..cell(i, &format!("J{i}"), &format!("jingle{i}.wav"))
            });
        }
        layout.pages[1].set(cell(0, "P0", "jingle0.wav"));
        layout.pages[1].set(CartCell {
            duration_ms: 0,
            ..cell(1, "manquant", "nexiste-pas.wav")
        });
        layout
    }

    fn state(&self, index: i32) -> CartState {
        self.status(index, 0).state
    }

    fn state_on(&self, index: i32, wall: i32) -> CartState {
        self.status(index, wall).state
    }

    fn wait_ready(&self, cells: &[i32], seconds: f64, what: &str) {
        wait_until(|| cells.iter().all(|i| self.state(*i) == CartState::Ready), seconds, what);
    }
}

impl Deref for Wall {
    type Target = CartwallEngine;

    fn deref(&self) -> &CartwallEngine {
        &self.cartwall
    }
}

impl Drop for Wall {
    fn drop(&mut self) {
        self.audio.dispose();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn cells_are_preloaded_and_a_trigger_starts_within_50_ms() {
    let Some(cw) = Wall::new() else { return };
    cw.load(cw.layout(CartwallMode::Solo)).unwrap();
    cw.wait_ready(&[0, 1, 2, 3, 4, 5], 5.0, "6 cellules pretes");
    assert_eq!(cw.state(6), CartState::Empty);

    let mut slowest = 0f64;
    for i in 0..6 {
        cw.trigger(i, 0).unwrap();
        assert_eq!(cw.state(i), CartState::Playing, "l'etat bascule immediatement");
        let rendered = || cw.last_trigger_latency_ms() > 0.0 && cw.status(i, 0).position_ms > 0;
        wait_until(rendered, 2.0, "premiere frame rendue");
        slowest = slowest.max(cw.last_trigger_latency_ms());
        sleep_ms(120);
    }
    assert!(slowest < 50.0, "declenchement < 50 ms (bloc de 10 ms + un tick) : {slowest} ms");
    assert!(cw.blocks.load(Ordering::Relaxed) > 0, "du son est bien sorti sur le bus");
}

#[test]
fn solo_fades_the_others_and_mix_layers_them() {
    let Some(cw) = Wall::new() else { return };
    cw.load(cw.layout(CartwallMode::Solo)).unwrap();
    cw.wait_ready(&[0, 1], 5.0, "prets");
    cw.trigger(0, 0).unwrap();
    sleep_ms(100);
    cw.trigger(1, 0).unwrap();
    cw.wait_ready(&[0], 3.0, "la cellule 0 est fondue puis rechargee");
    assert_eq!(cw.state(1), CartState::Playing);

    cw.set_mode(CartwallMode::Mix);
    cw.trigger(0, 0).unwrap();
    sleep_ms(150);
    assert_eq!(cw.state(0), CartState::Playing);
    assert_eq!(cw.state(1), CartState::Playing, "en MIX les deux jouent");
    cw.stop_all(false).unwrap();
    cw.wait_ready(&[0, 1], 3.0, "tout est recharge apres STOP");
}

#[test]
fn trigger_on_a_playing_cell_stops_it_and_it_reloads_for_the_next_hit() {
    let Some(cw) = Wall::new() else { return };
    cw.load(cw.layout(CartwallMode::Solo)).unwrap();
    cw.wait_ready(&[2], 5.0, "prete");
    cw.trigger(2, 0).unwrap();
    sleep_ms(200);
    assert!(cw.status(2, 0).remaining_ms < 1400);
    cw.trigger(2, 0).unwrap(); // arret avec fondu de 100 ms
    cw.wait_ready(&[2], 3.0, "rechargee");
    cw.trigger(2, 0).unwrap();
    wait_until(|| cw.status(2, 0).position_ms > 0, 2.0, "rejoue");
    cw.wait_ready(&[2], 4.0, "fin naturelle puis rechargement");
}

#[test]
fn page_switch_reloads_cells_and_keeps_what_is_playing() {
    let Some(cw) = Wall::new() else { return };
    let incidents = Arc::new(Mutex::new(Vec::new()));
    let into = incidents.clone();
    cw.incident()
        .subscribe(move |i: &AutomationIncident| into.lock().unwrap().push(i.message.clone()));
    let layout = cw.layout(CartwallMode::Solo);
    cw.load(layout.clone()).unwrap();
    cw.wait_ready(&[3], 5.0, "prete");
    cw.trigger(3, 0).unwrap();
    sleep_ms(100);
    cw.select_page(&layout.pages[1].id, 0).unwrap();
    assert_eq!(cw.active_page().unwrap().name, "PAGE 2");
    let why = "la case 3 de la page 2 est vide : le jingle de la page 1 n'y est pas affiche";
    assert_eq!(cw.state(3), CartState::Empty, "{why}");
    cw.wait_ready(&[0], 5.0, "cellule 0 de la page 2 prete");
    assert_eq!(cw.state(1), CartState::Error, "fichier manquant");
    assert_contains(Some(&incidents.lock().unwrap().join("\n")), "manquant");
    assert_eq!(cw.state(2), CartState::Empty);
    cw.select_page(&layout.pages[0].id, 0).unwrap();
    let why = "un jingle lance ne s'arrete pas quand on change d'onglet : de retour sur sa page, il y joue encore";
    assert_eq!(cw.state(3), CartState::Playing, "{why}");
    cw.trigger(3, 0).unwrap();
    cw.wait_ready(&[3], 3.0, "la case l'arrete (fondu) puis se recharge");
}

#[test]
fn two_walls_preload_their_own_pages_play_side_by_side_and_solo_spans_both() {
    let Some(cw) = Wall::new() else { return };
    let layout = cw.layout(CartwallMode::Mix);
    cw.load(layout.clone()).unwrap();
    let [page1, page2] = [&layout.pages[0].id, &layout.pages[1].id];
    cw.select_page(page2, 1).unwrap();
    assert_eq!(cw.page_on(1).unwrap().name, "PAGE 2");
    assert_eq!(cw.active_page().unwrap().name, layout.pages[0].name, "le mur 0 garde sa page");
    let both = || cw.state(0) == CartState::Ready && cw.state_on(0, 1) == CartState::Ready;
    wait_until(both, 5.0, "les deux murs prets");
    assert_eq!(cw.state_on(1, 1), CartState::Error, "fichier manquant sur la page 2");

    cw.trigger(0, 0).unwrap();
    cw.trigger(0, 1).unwrap();
    assert_eq!(cw.state(0), CartState::Playing);
    assert_eq!(cw.state_on(0, 1), CartState::Playing, "en MIX les deux murs jouent ensemble");

    cw.set_mode(CartwallMode::Solo);
    cw.trigger(2, 0).unwrap();
    assert_eq!(cw.state(2), CartState::Playing);
    // Le mur 1 passe a la page 1 pendant que la case 2 joue sur le mur 0 : meme page, meme case, un seul son, un seul etat.
    cw.select_page(page1, 1).unwrap();
    let why = "la case qui joue se voit sur les deux murs qui montrent sa page";
    assert_eq!(cw.state_on(2, 1), CartState::Playing, "{why}");
    cw.trigger(2, 1).unwrap();
    cw.wait_ready(&[2], 3.0, "l'arreter depuis l'autre mur l'arrete");
    cw.wait_ready(&[0], 3.0, "en SOLO, ce qui jouait sur le mur 0 a ete fondu");
    cw.select_page(page2, 1).unwrap();
    let why = "et ce qui jouait sur le mur 1 aussi (fondu, puis rechargee)";
    wait_until(|| cw.state_on(0, 1) == CartState::Ready, 3.0, why);
    cw.stop_all(false).unwrap();
}

#[test]
fn layout_round_trips_through_json_and_rejects_unknown_versions() {
    let mut l = CartwallLayout::with_pages(1, 6, 4);
    l.mode = CartwallMode::Mix;
    l.pages[0].set(CartCell {
        label: "Météo".to_owned(),
        color: "#38B2AC".to_owned(),
        file_path: Some(r"C:\a\b.wav".to_owned()),
        duration_ms: 4200,
        cues: CuePointsDto {
            cue_in_ms: 100,
            cue_out_ms: Some(4100),
            gain_db: -2.0,
            ..Default::default()
        },
        fade_out_ms: 250,
        r#loop: true,
        kind: ItemKind::News,
        ..CartCell::empty(5)
    });
    let back = CartwallLayout::from_json(&l.to_json()).unwrap();
    assert_eq!(back.mode, CartwallMode::Mix);
    assert_eq!(back.pages[0].capacity(), 24);
    let c = back.pages[0].cell(5);
    assert_eq!(c.label, "Météo");
    assert_eq!(c.cues.gain_db, -2.0);
    assert!(c.r#loop);
    assert!(!back.pages[0].cell(4).has_content());
    assert_eq!(CartwallLayout::hotkey_for(0).as_deref(), Some("F1"));
    assert_eq!(CartwallLayout::hotkey_for(12).as_deref(), Some("Maj+F1"));
    assert_eq!(CartwallLayout::hotkey_for(24), None);
    assert!(CartwallLayout::from_json("{\"version\":7,\"pages\":[]}").is_err());
}

/// Correction du C# : un cart en boucle dont le fichier disparait relevait un incident toutes les 10 ms, sans fin.
#[test]
fn a_looping_cart_whose_file_disappears_stops_with_a_single_incident() {
    let Some(cw) = Wall::new() else { return };
    let incidents = Arc::new(Mutex::new(Vec::new()));
    let into = incidents.clone();
    cw.incident()
        .subscribe(move |i: &AutomationIncident| into.lock().unwrap().push(i.message.clone()));
    let mut layout = cw.layout(CartwallMode::Mix);
    let mut cell = layout.pages[0].cell(0);
    cell.r#loop = true;
    layout.pages[0].set(cell);
    cw.load(layout).unwrap();
    cw.wait_ready(&[0], 5.0, "cellule prete");
    cw.trigger(0, 0).unwrap();
    sleep_ms(300);
    std::fs::remove_file(cw.dir.join("jingle0.wav")).unwrap();
    wait_until(|| cw.state(0) == CartState::Error, 5.0, "fin du passage en cours");
    sleep_ms(300);
    let told = incidents.lock().unwrap().clone();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_contains(Some(&told[0]), "fichier manquant");
    assert_eq!(cw.state(0), CartState::Error);
}

/// Correction du C# : un cartwall ferme gardait ses players ; chaque ouverture en creait de nouveaux.
#[test]
fn a_closed_cartwall_gives_its_players_back() {
    let audio = Arc::new(
        AudioEngine::new(
            FMT,
            Arc::new(NullAudioBackend::new()),
            Arc::new(SyntheticDecoderFactory::new()),
            AudioEngineOptions {
                player_ring_seconds: 1,
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let bus = audio.create_bus("carts").unwrap();
    for _ in 0..3 {
        let cartwall = CartwallEngine::new(audio.clone(), bus.clone());
        cartwall.load(CartwallLayout::with_pages(1, 2, 2)).unwrap();
        drop(cartwall);
        assert_eq!(audio.players().len(), 4);
    }
    audio.dispose();
}

fn wav(path: &Path, seconds: f64, amplitude: f64, freq: f64) {
    let rate = 48_000u32;
    let frames = (f64::from(rate) * seconds) as u32;
    let data = frames * 4;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend(b"RIFF");
    out.extend((36 + data).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1u16, 2].into_iter().flat_map(u16::to_le_bytes));
    out.extend([rate, rate * 4].into_iter().flat_map(u32::to_le_bytes));
    out.extend([4u16, 16].into_iter().flat_map(u16::to_le_bytes));
    out.extend(b"data");
    out.extend(data.to_le_bytes());
    for n in 0..frames {
        let v = ((2.0 * std::f64::consts::PI * freq * f64::from(n) / f64::from(rate)).sin() * amplitude * 32767.0) as i16;
        out.extend([v, v].into_iter().flat_map(i16::to_le_bytes));
    }
    std::fs::write(path, out).unwrap();
}
