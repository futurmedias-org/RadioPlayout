//! Une antenne rouverte dans le meme processus (changement de station ou de mode du poste) : un bus n'a que quelques places de players et ils y restent attaches. Sans reemploi, la
//! troisieme ou quatrieme reouverture levait « nombre maximal de players atteint ».

use std::sync::Arc;

use radio_audio::{AudioDecoder, AudioDecoderFactory, AudioEngine, AudioEngineOptions, AudioError, AudioFormat, NullAudioBackend};
use radio_automation::*;

use crate::common::{FMT, null_output, options};

struct NoDecoders;

impl AudioDecoderFactory for NoDecoders {
    fn supports(&self, _path: &str) -> bool {
        false
    }

    fn open(&self, path: &str, _target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        Err(AudioError::FileNotFound {
            message: path.to_owned(),
            path: path.to_owned(),
        })
    }
}

fn audio() -> Arc<AudioEngine> {
    let backend = Arc::new(NullAudioBackend::new());
    Arc::new(AudioEngine::new(FMT, backend, Arc::new(NoDecoders), AudioEngineOptions::default()).unwrap())
}

#[test]
fn a_released_player_serves_again_instead_of_taking_a_new_place() {
    let audio = audio();
    let bus = audio.create_bus("AIR").unwrap();
    let first = audio.create_player(&bus).unwrap();

    audio.release_player(&first, &bus).unwrap();
    audio.release_player(&first, &bus).unwrap(); // deux fois : une seule place libre

    assert!(Arc::ptr_eq(&audio.create_player(&bus).unwrap(), &first));
    assert!(!Arc::ptr_eq(&audio.create_player(&bus).unwrap(), &first), "il n'est plus libre");
    assert_eq!(bus.players().len(), 2);
}

#[test]
fn free_players_stay_on_their_own_bus() {
    let audio = audio();
    let air = audio.create_bus("AIR").unwrap();
    let pfl = audio.create_bus("PFL").unwrap();
    let on_air = audio.create_player(&air).unwrap();
    audio.release_player(&on_air, &air).unwrap();

    let other = audio.create_player(&pfl).unwrap();
    assert!(
        !Arc::ptr_eq(&other, &on_air),
        "un player d'antenne ne passe jamais sur la pre-ecoute"
    );
}

#[test]
fn reopening_an_automation_many_times_never_fills_the_bus() {
    let audio = audio();
    let bus = audio.create_bus("AIR").unwrap();
    audio.open_output(&bus, &null_output(20)).unwrap();

    for _ in 0..20 {
        let playlist = Arc::new(Playlist::new());
        let engine = AutomationEngine::new(audio.clone(), bus.clone(), playlist, Arc::new(SystemClock), options(3));
        engine.start().unwrap();
    }

    assert_eq!(bus.players().len(), 3, "vingt ouvertures, toujours les trois memes places");
    audio.dispose();
}
