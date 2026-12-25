//! Voice tracking du studio : écoute, prise et réécoute sur un vrai moteur dont les blocs sont rendus à la main. Le C# n'a pas de test direct de cette classe : les règles vérifiées ici sont
//! celles de ses commentaires.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use radio_audio::recording::NullAudioInputBackend;
use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{AudioEngine, AudioEngineOptions, AudioFormat, MixBus, NullAudioBackend, TimeSpan};
use radio_automation::PlaylistEntry;
use radio_automation::voice_tracking::VoiceTrackAudio;
use radio_client_core::StudioVoiceTrackAudio;
use radio_client_core::voice_track_audio::VoiceTrackAudioOptions;
use radio_client_core::voice_track_studio::{VoiceOverReplay, VoiceTrackLiveWave, VoiceTrackReplay, VoiceTrackReplayRequest};
use radio_client_core::wav_peak_reader;
use radio_contracts::{CuePointsDto, VoiceOverlayDto};

use super::scratch::Scratch;
use super::until;

const RATE: u32 = 8000;
const BLOCK: usize = 80;

fn engine(places: usize) -> (Arc<AudioEngine>, Arc<MixBus>) {
    let options = AudioEngineOptions {
        max_players_per_bus: places,
        player_ring_seconds: 2,
        ..AudioEngineOptions::default()
    };
    let decoders = Arc::new(SyntheticDecoderFactory::new());
    let engine = AudioEngine::new(AudioFormat::new(RATE, 2), Arc::new(NullAudioBackend::new()), decoders, options).unwrap();
    let bus = engine.create_bus("PFL").unwrap();
    (Arc::new(engine), bus)
}

/// Micro : un son continu à 0,25.
fn microphone() -> NullAudioInputBackend {
    NullAudioInputBackend::with_generator(|samples, frames| {
        samples.fill(0.25);
        frames
    })
}

fn studio(engine: &Arc<AudioEngine>, bus: &Arc<MixBus>) -> (StudioVoiceTrackAudio, Arc<AtomicUsize>) {
    let listens = Arc::new(AtomicUsize::new(0));
    let count = listens.clone();
    let options = VoiceTrackAudioOptions {
        before_listen: Some(Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        })),
        ..VoiceTrackAudioOptions::default()
    };
    (
        StudioVoiceTrackAudio::new(engine.clone(), bus.clone(), &microphone(), options).unwrap(),
        listens,
    )
}

/// Titre d'une seconde (8000 frames), son continu à `level`.
fn title(id: i64, level: &str, cues: CuePointsDto) -> PlaylistEntry {
    PlaylistEntry {
        id,
        file_path: format!("const:{level}:8000"),
        duration_ms: 1000,
        cues,
        ..PlaylistEntry::default()
    }
}

/// Rend 10 ms ; le niveau de la première frame.
fn block(bus: &MixBus) -> f32 {
    let mut samples = [0f32; BLOCK * 2];
    bus.render(&mut samples, BLOCK);
    std::thread::sleep(Duration::from_millis(1));
    samples[0]
}

/// Rend jusqu'à la condition, et garde les niveaux distincts entendus, dans l'ordre.
#[track_caller]
fn hear(bus: &MixBus, done: impl Fn() -> bool) -> Vec<f32> {
    let mut heard: Vec<f32> = Vec::new();
    for _ in 0..3_000 {
        if done() {
            return heard;
        }
        let level = (block(bus) * 100.0).round() / 100.0;
        if heard.last() != Some(&level) {
            heard.push(level);
        }
    }
    panic!("la condition n'est jamais venue ; entendu : {heard:?}");
}

#[test]
fn the_end_of_the_previous_and_the_start_of_the_next_are_heard_at_their_file_positions() {
    let (engine, bus) = engine(8);
    let (audio, listens) = studio(&engine, &bus);
    assert_eq!(
        (audio.recorder().is_recording(), VoiceTrackAudio::previous_position_ms(&audio)),
        (false, None)
    );
    let previous = title(1, "0.4", CuePointsDto::default());
    audio.play_previous(&previous, 700).unwrap();
    let position = VoiceTrackAudio::previous_position_ms(&audio).unwrap();
    assert!(position >= 700, "dès la demande : {position}");
    hear(&bus, || VoiceTrackAudio::previous_position_ms(&audio).is_some_and(|p| p > 800));

    let next = title(
        2,
        "0.2",
        CuePointsDto {
            cue_in_ms: 100,
            ..CuePointsDto::default()
        },
    );
    audio.play_next(&next).unwrap();
    hear(&bus, || VoiceTrackAudio::next_position_ms(&audio).is_some_and(|p| p > 150));
    assert_eq!(listens.load(Ordering::SeqCst), 2, "le bus repasse à 100 % avant chaque écoute");
    audio.stop_all(TimeSpan::ZERO);
    hear(&bus, || {
        VoiceTrackAudio::previous_position_ms(&audio).is_none() && VoiceTrackAudio::next_position_ms(&audio).is_none()
    });
}

#[tokio::test]
async fn a_take_is_written_to_a_readable_wav() {
    let tmp = Scratch::new();
    let (engine, bus) = engine(8);
    let (audio, _) = studio(&engine, &bus);
    let path = tmp.at("prise.wav");
    audio.recorder().start(&path).unwrap();
    until(|| audio.recorder().elapsed() > TimeSpan::from_millis(300)).await;
    assert!(audio.recorder().is_recording());
    assert!(audio.take_peak() > 0.0 && audio.recorder().input_peak_dbfs() > -30.0);
    let result = audio.recorder().stop().unwrap();
    assert!(audio.recorder().stop().is_err(), "rien n'est en cours");
    assert_eq!(result.file_path, path.to_string_lossy());
    assert!(result.duration_ms >= 300);
    let wave = wav_peak_reader::try_read(&path, 20).unwrap();
    assert!((wave.duration_ms - result.duration_ms).abs() <= 20);
}

/// Le résultat comme il passera à l'antenne : A jusqu'à son enchaînement, la voix, puis B au segue de la voix.
#[test]
fn the_replay_chains_the_three_files_on_their_segues() {
    let (engine, bus) = engine(8);
    let (audio, _) = studio(&engine, &bus);
    let segue = |ms| CuePointsDto {
        segue_ms: Some(ms),
        cue_out_ms: Some(ms),
        ..CuePointsDto::default()
    };
    let mut request = VoiceTrackReplayRequest::new(
        Some(title(1, "0.4", segue(600))),
        None,
        title(2, "0.3", segue(300)),
        Some(title(3, "0.2", CuePointsDto::default())),
    );
    request.lead_in_ms = 200;
    request.stop_after_next_ms = 250;
    audio.play_result(&request).unwrap();
    assert!(VoiceTrackReplay::is_replaying(&audio));
    let heard = hear(&bus, || VoiceTrackReplay::next_position_ms(&audio).is_some_and(|p| p > 100));
    let order: Vec<f32> = heard.into_iter().filter(|l| [0.4, 0.3, 0.2].contains(l)).collect();
    assert_eq!(order, [0.4, 0.3, 0.2]);
    // B s'arrête seul à la limite demandée, quand on lit sa position.
    hear(&bus, || {
        VoiceTrackReplay::next_position_ms(&audio).is_none() && !VoiceTrackReplay::is_replaying(&audio)
    });
    VoiceTrackReplay::stop_replay(&audio);
}

/// Une voix posée pendant un titre : le titre baisse, la voix part à sa place, le titre remonte.
#[test]
fn the_overlay_replay_ducks_the_host_under_the_voice() {
    let (engine, bus) = engine(8);
    let (audio, _) = studio(&engine, &bus);
    let host = title(1, "0.4", CuePointsDto::default());
    let overlay = VoiceOverlayDto {
        file_path: "const:0.1:8000".to_owned(),
        duration_ms: 1000,
        cue_out_ms: 200,
        offset_ms: 500,
        duck_db: -20.0,
        duck_down_ms: 20,
        duck_up_ms: 20,
        ..VoiceOverlayDto::default()
    };
    audio.play_overlay(&host, &overlay, 100).unwrap();
    hear(&bus, || audio.voice_replay_position_ms().is_some());
    assert!(
        audio.host_replay_position_ms().is_some_and(|p| p >= 480),
        "l'hôte part 100 ms avant la voix"
    );
    // 0,4 à −20 dB plus la voix à 0,1.
    let heard = hear(&bus, || audio.voice_replay_position_ms().is_none());
    assert!(heard.iter().any(|l| (l - 0.14).abs() < 0.011), "{heard:?}");
    let after = hear(&bus, || audio.host_replay_position_ms().is_some_and(|p| p > 850));
    assert_eq!(after.last(), Some(&0.4), "l'hôte est remonté");
    VoiceOverReplay::stop_replay(&audio);
}

/// Défaut du C# corrigé : bus plein à l'ouverture, le micro restait ouvert et le premier player pris jusqu'à la fermeture du poste.
#[test]
fn a_full_bus_refuses_the_studio_and_keeps_neither_the_mic_nor_the_player() {
    let (engine, bus) = engine(1);
    let refused = StudioVoiceTrackAudio::new(engine.clone(), bus.clone(), &microphone(), VoiceTrackAudioOptions::default());
    assert!(refused.is_err());
    assert!(engine.create_player(&bus).is_ok(), "la place est libre");
}

#[test]
fn closing_the_studio_gives_its_players_back() {
    let (engine, bus) = engine(3);
    for _ in 0..3 {
        let (audio, _) = studio(&engine, &bus);
        audio
            .play_result(&VoiceTrackReplayRequest::new(
                None,
                None,
                title(1, "0.3", CuePointsDto::default()),
                None,
            ))
            .unwrap();
    }
}
