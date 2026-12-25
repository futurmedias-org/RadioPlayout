//! Écoutes du poste et micro à l'antenne, sur un vrai moteur à sortie logicielle.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::mixing::DspChain;
use radio_audio::recording::{
    AudioCaptureCallback, AudioInput, AudioInputBackend, AudioInputDeviceInfo, AudioInputSettings, NullAudioInputBackend,
};
use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{
    AudioApi, AudioDecoder, AudioDecoderFactory, AudioEngine, AudioEngineOptions, AudioError, AudioFormat, AudioOutputSettings, MixBus,
    NullAudioBackend, Player, PlayerItem, PlayerState, TimeSpan,
};
use radio_client_core::client_config::{MicrophoneConfig, VoiceTrackingConfig};
use radio_client_core::cue_auditioner::CueAuditioner;
use radio_client_core::cue_store::CueAudition;
use radio_client_core::listen_volume::{ListenChannel, ListenVolumeStage, ListenVolumes, ListenedCueAudition, ListenedMixAudition};
use radio_client_core::live_microphone::{LiveMicrophone, StudioMicrophone};
use radio_client_core::mix_auditioner::{MixAudition, MixAuditionRequest, MixAuditioner};

use super::until;

/// 3 s de sinus à 0,3 : « tone » s'ouvre après le délai de la fabrique, « slow » en 1,5 s (partage réseau) ; « bad » ne s'ouvre pas.
struct ToneDecoders {
    delay: Duration,
}

struct Tone {
    format: AudioFormat,
    left: i64,
}

impl AudioDecoderFactory for ToneDecoders {
    fn supports(&self, _path: &str) -> bool {
        true
    }

    fn open(&self, path: &str, target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        match path {
            "bad" => return Err(AudioError::InvalidData("fichier illisible".to_owned())),
            "slow" => std::thread::sleep(Duration::from_millis(1_500)),
            _ => std::thread::sleep(self.delay),
        }
        Ok(Box::new(Tone {
            format: target,
            left: i64::from(target.sample_rate) * 3,
        }))
    }
}

impl AudioDecoder for Tone {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn total_duration(&self) -> Option<TimeSpan> {
        Some(TimeSpan::from_secs(3))
    }

    fn seek(&mut self, position: TimeSpan) -> Result<(), AudioError> {
        self.left = (i64::from(self.format.sample_rate) * 3 - self.format.frames_from_duration(position)).max(0);
        Ok(())
    }

    fn read(&mut self, interleaved: &mut [f32], frames: usize) -> Result<usize, AudioError> {
        let n = frames.min(self.left as usize);
        for (i, sample) in interleaved.iter_mut().take(n * self.format.channels).enumerate() {
            *sample = 0.3 * (i as f32 * 0.05).sin();
        }
        self.left -= n as i64;
        Ok(n)
    }
}

/// Moteur à 8 kHz et bus casque branché sur la sortie logicielle : le son avance seul.
fn pfl(delay: Duration) -> (Arc<AudioEngine>, Arc<MixBus>) {
    let format = AudioFormat::new(8000, 2);
    let options = AudioEngineOptions {
        player_ring_seconds: 2,
        ..AudioEngineOptions::default()
    };
    let audio = AudioEngine::new(format, Arc::new(NullAudioBackend::new()), Arc::new(ToneDecoders { delay }), options).unwrap();
    let audio = Arc::new(audio);
    let bus = audio.create_bus("PFL").unwrap();
    audio
        .open_output(&bus, &AudioOutputSettings::new(AudioApi::Null, None, format, 10))
        .unwrap();
    (audio, bus)
}

fn sleep(ms: u64) -> tokio::time::Sleep {
    tokio::time::sleep(Duration::from_millis(ms))
}

// ------------------------------------------------------------------ pré-écoute du cue

const SLOW: Duration = Duration::from_millis(400);

#[tokio::test]
async fn is_playing_from_play_on_even_while_the_file_is_still_opening() {
    let (audio, bus) = pfl(SLOW);
    let a = CueAuditioner::new(audio, bus);
    a.play("tone", 1_000, None, 0.0).unwrap();
    assert!(a.is_playing(), "dès la demande, même si le décodeur ouvre encore le fichier");
    assert_eq!(a.position_ms(), 1_000, "la position part du début demandé tant que rien n'est lu");
    until(|| a.position_ms() > 1_000).await;
    assert!(a.is_playing(), "le player joue maintenant");
    a.stop();
    until(|| !a.is_playing()).await;
}

#[test]
fn stop_while_the_file_is_still_opening_ends_the_playing_state() {
    let (audio, bus) = pfl(SLOW);
    let a = CueAuditioner::new(audio, bus);
    a.play("tone", 0, None, 0.0).unwrap();
    a.stop();
    assert!(!a.is_playing(), "Espace pendant l'ouverture = arrêt, pas de reprise fantôme");
}

#[tokio::test]
async fn peak_follows_the_preview_player_and_falls_to_zero_once_stopped() {
    let (audio, bus) = pfl(SLOW);
    let a = CueAuditioner::new(audio, bus);
    assert_eq!(a.peak(), (0.0, 0.0), "rien ne joue");
    a.play("tone", 0, None, 0.0).unwrap();
    assert_eq!(a.peak(), (0.0, 0.0), "le fichier s'ouvre encore");
    until(|| a.peak().0 >= 0.1).await;
    let (left, right) = a.peak();
    assert!(
        (0.1..=0.31).contains(&left) && (0.1..=0.31).contains(&right),
        "crête du signal de test : 0,3"
    );
    a.stop();
    assert_eq!(
        a.peak(),
        (0.0, 0.0),
        "le vumètre retombe dès l'arrêt, sans attendre le thread audio"
    );
}

#[test]
fn stop_and_dispose_are_idempotent() {
    let (audio, bus) = pfl(SLOW);
    let a = CueAuditioner::new(audio, bus);
    a.stop(); // aucun player encore : sans effet
    a.play("tone", 0, None, 0.0).unwrap();
    a.stop();
    a.stop();
    a.dispose();
    a.dispose();
    a.stop();
    a.play("tone", 0, None, 0.0).unwrap();
    assert!(!a.is_playing(), "poste en cours de fermeture : plus de pré-écoute");
}

// ------------------------------------------------------------------ écoute d'une transition

fn transition(previous: (&str, i32, i32), next: (&str, Option<i32>), stop_after_next_ms: i32) -> MixAuditionRequest {
    let (previous_path, previous_cue_out_ms, previous_segue_ms) = previous;
    MixAuditionRequest {
        previous_path: previous_path.to_owned(),
        previous_cue_out_ms,
        previous_segue_ms,
        next_path: next.0.to_owned(),
        next_cue_out_ms: next.1,
        stop_after_next_ms,
        ..MixAuditionRequest::default()
    }
}

/// Les deux players de l'auditionneur, dans l'ordre de création (précédent puis suivant) : le bus de test ne porte qu'eux.
fn players(bus: &MixBus) -> (Arc<Player>, Arc<Player>) {
    let [previous, next] = <[Arc<Player>; 2]>::try_from(bus.players()).unwrap_or_else(|_| panic!("deux players attendus"));
    (previous, next)
}

#[tokio::test]
async fn the_stop_after_limit_holds_without_anyone_reading_the_positions() {
    let (audio, bus) = pfl(Duration::ZERO);
    let a = MixAuditioner::new(audio, bus.clone());
    // Précédent : 0,4 s, enchaînement à 0,3 s ; suivant : 3 s de signal, arrêt 0,3 s après son départ.
    a.play_transition(&transition(("tone", 400, 300), ("tone", None), 300)).unwrap();
    let (previous, next) = players(&bus);

    // Personne ne lit is_playing ni les positions : seuls les players du bus sont observés.
    until(|| next.state() == PlayerState::Ended && next.position() > TimeSpan::ZERO).await;
    let played = next.position();
    assert!(
        played >= TimeSpan::from_millis(300),
        "le suivant est bien parti et a joué jusqu'à la limite : {played:?}"
    );
    assert!(
        played < TimeSpan::from_millis(1_200),
        "arrêt à la limite (+ un pas de surveillance), pas à la fin du fichier : {played:?}"
    );
    assert_ne!(previous.state(), PlayerState::Playing);
    assert!(!a.is_playing());
    assert_eq!(a.peak(), (0.0, 0.0), "plus rien à mesurer hors écoute");
}

#[tokio::test]
async fn the_audition_stays_playing_during_the_handover_while_the_next_track_is_still_opening() {
    let (audio, bus) = pfl(Duration::ZERO);
    let a = MixAuditioner::new(audio, bus.clone());
    // Précédent court (fin à 0,2 s, enchaînement à 0,1 s) ; le suivant met 1,5 s à s'ouvrir : entre les deux, aucun player ne joue.
    a.play_transition(&transition(("tone", 200, 100), ("slow", Some(400)), 0)).unwrap();
    let (previous, next) = players(&bus);
    until(|| previous.state() == PlayerState::Ended).await;
    assert!(
        matches!(next.state(), PlayerState::Loading | PlayerState::Ready),
        "le suivant s'ouvre encore"
    );
    assert!(
        a.is_playing(),
        "la relève fait partie de l'écoute : l'éditeur ne doit pas lâcher la surveillance"
    );
    until(|| next.state() == PlayerState::Playing).await;
    assert!(a.is_playing());
    until(|| !a.is_playing()).await; // fin naturelle du suivant (0,4 s) : l'écoute est finie
    assert_ne!(next.state(), PlayerState::Playing);
}

#[tokio::test]
async fn an_unreadable_previous_track_ends_the_audition_instead_of_leaving_the_next_one_waiting() {
    let (audio, bus) = pfl(Duration::ZERO);
    let a = MixAuditioner::new(audio, bus.clone());
    a.play_transition(&transition(("bad", 400, 300), ("tone", None), 15_000)).unwrap();
    let (previous, next) = players(&bus);
    until(|| !a.is_playing()).await;
    assert_eq!(previous.state(), PlayerState::Error);
    assert_ne!(next.state(), PlayerState::Playing);
}

#[tokio::test]
async fn stop_and_dispose_are_idempotent_and_nothing_plays_after_dispose() {
    let (audio, bus) = pfl(Duration::ZERO);
    let a = MixAuditioner::new(audio, bus.clone());
    a.stop();
    a.stop(); // rien n'a encore joué : sans effet
    let request = transition(("tone", 2_000, 1_000), ("tone", None), 15_000);
    a.play_transition(&request).unwrap();
    assert!(a.is_playing(), "dès la demande, pendant l'ouverture des fichiers");
    a.stop();
    a.stop();
    assert!(!a.is_playing());
    a.dispose();
    a.dispose();
    a.stop();
    a.play_transition(&request).unwrap();
    assert!(!a.is_playing(), "poste en cours de fermeture : plus de pré-écoute");
    sleep(200).await;
    assert!(bus.players().iter().all(|p| p.state() != PlayerState::Playing));
}

#[tokio::test]
async fn peak_reads_the_pfl_bus_while_the_transition_plays() {
    let (audio, bus) = pfl(Duration::ZERO);
    let a = MixAuditioner::new(audio, bus);
    assert_eq!(a.peak(), (0.0, 0.0));
    // Enchaînement à 2 s : le précédent joue seul pendant la mesure (crête du signal de test : 0,3).
    a.play_transition(&transition(("tone", 2_500, 2_000), ("tone", None), 15_000))
        .unwrap();
    until(|| a.peak().0 > 0.1 && a.peak().1 > 0.1).await;
    assert!(a.peak().0 <= 0.31);
    a.stop();
    assert_eq!(a.peak(), (0.0, 0.0));
}

/// Le second player ne peut pas être créé (bus plein) : le premier est rendu, une autre écoute peut le prendre (le C# le gardait jusqu'à la fermeture).
#[test]
fn a_full_bus_refuses_the_transition_and_gives_its_player_back() {
    let format = AudioFormat::new(8000, 2);
    let options = AudioEngineOptions {
        max_players_per_bus: 1,
        ..AudioEngineOptions::default()
    };
    let decoders = Arc::new(ToneDecoders { delay: Duration::ZERO });
    let audio = Arc::new(AudioEngine::new(format, Arc::new(NullAudioBackend::new()), decoders, options).unwrap());
    let bus = audio.create_bus("PFL").unwrap();
    let a = MixAuditioner::new(audio.clone(), bus.clone());
    assert!(a.play_transition(&transition(("tone", 400, 300), ("tone", None), 0)).is_err());
    assert!(!a.is_playing());
    assert!(audio.create_player(&bus).is_ok());
}

// ------------------------------------------------------------------ volumes d'écoute

const TONE: f32 = 0.5;
const BLOCK: usize = 480;
/// 5 s de signal continu : chaque échantillon rendu vaut exactement le signal multiplié par le gain, rampe comprise.
const CONST_TONE: &str = "const:0.5:240000";

/// Le poste sans carte son : bus casque et un bus d'antenne, rendus à la main par le test.
struct Bench {
    engine: Arc<AudioEngine>,
    pfl: Arc<MixBus>,
    air: Arc<MixBus>,
    listen: Arc<ListenVolumes>,
    cue: ListenedCueAudition,
    pre: ListenedCueAudition,
    mix: ListenedMixAudition,
}

impl Bench {
    fn new() -> Self {
        let options = AudioEngineOptions {
            max_players_per_bus: 48,
            player_ring_seconds: 2,
            ..AudioEngineOptions::default()
        };
        let decoders = Arc::new(SyntheticDecoderFactory::new());
        let engine = Arc::new(AudioEngine::new(AudioFormat::STUDIO48, Arc::new(NullAudioBackend::new()), decoders, options).unwrap());
        let pfl = engine.create_bus("PFL").unwrap();
        let air = engine.create_bus("AIR").unwrap();
        let listen = Arc::new(ListenVolumes::new());
        pfl.set_dsp(Some(Arc::new(DspChain::new([
            listen.stage().clone() as Arc<dyn radio_audio::DspStage>
        ]))));
        let cue = Arc::new(CueAuditioner::new(engine.clone(), pfl.clone()));
        let mix = Arc::new(MixAuditioner::new(engine.clone(), pfl.clone()));
        Bench {
            cue: ListenedCueAudition::new(cue.clone(), listen.clone(), ListenChannel::Cue),
            pre: ListenedCueAudition::new(cue, listen.clone(), ListenChannel::Pfl),
            mix: ListenedMixAudition::new(mix, listen.clone()),
            engine,
            pfl,
            air,
            listen,
        }
    }

    fn render(bus: &MixBus, blocks: usize) -> Vec<f32> {
        let mut all = vec![0f32; blocks * BLOCK * 2];
        for block in all.as_chunks_mut::<{ BLOCK * 2 }>().0 {
            bus.render(block, BLOCK);
        }
        all
    }

    /// Rend des blocs jusqu'à ce que la condition tienne (le décodeur prépare le fichier en parallèle).
    #[track_caller]
    fn render_until(bus: &MixBus, condition: impl Fn() -> bool) {
        for _ in 0..5_000 {
            if condition() {
                return;
            }
            Self::render(bus, 1);
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("la lecture ne démarre pas");
    }

    fn start_cue(&self) {
        self.cue.play(CONST_TONE, 0, None, 0.0).unwrap();
        Self::render_until(&self.pfl, || self.cue.peak().0 > 0.0);
    }

    fn gain(&self) -> f32 {
        self.listen.stage().target_gain()
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

fn short_mix() -> MixAuditionRequest {
    transition((CONST_TONE, 1_000, 500), (CONST_TONE, None), 15_000)
}

#[test]
fn the_volume_scales_the_listening_bus_at_once_without_stopping_the_listening() {
    let b = Bench::new();
    b.listen.set_percent(ListenChannel::Cue, 100);
    b.start_cue();
    assert!(Bench::render(&b.pfl, 1).iter().all(|v| *v == TONE), "100 % laisse le son tel quel");
    let before = b.cue.position_ms();

    b.listen.set_percent(ListenChannel::Cue, 50);
    assert!(
        Bench::render(&b.pfl, 1)[0] < TONE,
        "le premier bloc rendu après le geste suit déjà le curseur"
    );
    Bench::render(&b.pfl, 5);
    assert!(
        Bench::render(&b.pfl, 1).iter().all(|v| near(*v, TONE * 0.25)),
        "50 % = le carré, soit −12 dB"
    );
    assert!(b.cue.is_playing(), "le volume ne coupe pas l'écoute");
    assert!(b.cue.position_ms() > before, "la tête de lecture continue, sans repartir");
}

#[test]
fn the_change_ramps_sample_by_sample_so_that_it_cannot_click() {
    let b = Bench::new();
    b.start_cue();
    Bench::render(&b.pfl, 1);
    b.listen.set_percent(ListenChannel::Cue, 0);
    let samples = Bench::render(&b.pfl, 8);
    let largest = samples.windows(3).map(|w| (w[2] - w[0]).abs()).fold(0f32, f32::max);
    let step = (1000.0 / (ListenVolumeStage::RAMP_MS * 48_000.0)) as f32;
    assert!(
        largest <= TONE * step * 1.01,
        "aucun saut entre deux échantillons : 100 % à 0 % se fait en 30 ms"
    );
    assert!(samples[..2].iter().all(|v| *v > TONE * 0.99), "la rampe part du niveau d'avant");
    let ramp_frames = (ListenVolumeStage::RAMP_MS * 48.0).ceil() as usize;
    assert!(
        samples[ramp_frames * 2 + 2..].iter().all(|v| *v == 0.0),
        "elle est finie en 30 ms, signal coupé"
    );
    assert_eq!(b.listen.stage().current_gain(), 0.0);
}

#[test]
fn each_listening_uses_its_own_setting_and_a_setting_not_in_service_changes_nothing() {
    let b = Bench::new();
    b.listen.set_percent(ListenChannel::Cue, 80);
    b.listen.set_percent(ListenChannel::Mix, 50);
    b.listen.set_percent(ListenChannel::Pfl, 20);
    b.cue.play(CONST_TONE, 0, None, 0.0).unwrap();
    assert_eq!(b.listen.active(), Some(ListenChannel::Cue));
    assert!(near(b.gain(), 0.64));
    b.pre.play(CONST_TONE, 0, None, 0.0).unwrap();
    assert_eq!(
        b.listen.active(),
        Some(ListenChannel::Pfl),
        "le même player, mais le volume de la pré-écoute"
    );
    assert!(near(b.gain(), 0.04));
    b.listen.set_percent(ListenChannel::Cue, 10);
    assert!(near(b.gain(), 0.04), "le curseur du cue n'agit pas sur la pré-écoute en cours");
    b.listen.set_percent(ListenChannel::Pfl, 30);
    assert!(near(b.gain(), 0.09), "le sien, tout de suite");
    b.mix.play_transition(&short_mix()).unwrap();
    assert_eq!(b.listen.active(), Some(ListenChannel::Mix));
    assert!(near(b.gain(), 0.25));
}

#[test]
fn only_one_listening_at_a_time_on_the_headphone_bus() {
    let b = Bench::new();
    b.pre.play(CONST_TONE, 0, None, 0.0).unwrap();
    Bench::render_until(&b.pfl, || b.pre.peak().0 > 0.0);
    b.mix.play_transition(&short_mix()).unwrap();
    Bench::render_until(&b.pfl, || !b.pre.is_playing());
    Bench::render_until(&b.pfl, || b.mix.is_playing() && b.mix.peak().0 > 0.0);
    b.pre.play(CONST_TONE, 0, None, 0.0).unwrap();
    assert!(!b.mix.is_playing(), "la pré-écoute remplace l'écoute de la transition");
}

#[test]
fn meters_show_the_level_of_the_sound_not_the_position_of_the_slider() {
    let b = Bench::new();
    b.start_cue();
    b.listen.set_percent(ListenChannel::Cue, 10);
    // La rampe (30 ms) se termine, puis on lit un bloc qui sonne : juste après le départ, un bloc rendu trop tôt peut sortir vide.
    let sounding = |b: &Bench| {
        Bench::render(&b.pfl, 5);
        Bench::render_until(&b.pfl, || b.pfl.peak_left() > 0.0);
    };
    sounding(&b);
    assert!(near(b.cue.peak().0, TONE), "vumètre du cue : le player, avant le volume");
    assert!(near(b.pfl.peak_left(), TONE * 0.01), "ce qui part au casque suit le curseur");

    b.listen.set_percent(ListenChannel::Mix, 10);
    b.mix.play_transition(&short_mix()).unwrap();
    Bench::render_until(&b.pfl, || b.mix.peak().0 > 0.0);
    sounding(&b);
    assert!(
        near(b.mix.peak().0, TONE),
        "vumètre du mix : une saturation reste visible, volume baissé"
    );
    assert!(near(b.pfl.peak_left(), TONE * 0.01));
}

#[test]
fn the_volume_never_reaches_an_air_bus() {
    let b = Bench::new();
    let air = b.engine.create_player(&b.air).unwrap();
    air.load(PlayerItem::new(CONST_TONE, TimeSpan::ZERO, None, None, TimeSpan::ZERO))
        .unwrap();
    air.play().unwrap();
    Bench::render_until(&b.air, || air.state() == PlayerState::Playing);
    Bench::render(&b.air, 1);
    b.start_cue();
    for channel in [ListenChannel::Cue, ListenChannel::Mix, ListenChannel::Pfl] {
        b.listen.set_percent(channel, 0);
    }
    Bench::render(&b.pfl, 8);
    assert!(Bench::render(&b.pfl, 1).iter().all(|v| *v == 0.0), "le casque est coupé");
    assert!(
        Bench::render(&b.air, 20).iter().all(|v| *v == TONE),
        "l'antenne ne bouge pas d'un échantillon"
    );
    assert!(b.air.dsp().is_none(), "aucun étage d'écoute sur un bus d'antenne");
    assert_eq!((b.air.master_gain(), b.pfl.master_gain()), (1.0, 1.0));
    assert_eq!(b.pfl.dsp().unwrap().stages().count(), 1);
}

/// Du test C# du voice track et du bip de test : ce qui s'écoute sans réglage repasse le bus à 100 % et arrête l'écoute en cours. Le voice track et le bip eux-mêmes sont à
/// `radio-client-presentation`.
#[test]
fn what_has_no_setting_is_heard_at_full_level() {
    let b = Bench::new();
    b.listen.set_percent(ListenChannel::Pfl, 0);
    b.pre.play(CONST_TONE, 0, None, 0.0).unwrap();
    assert_eq!(b.gain(), 0.0);
    b.listen.begin_neutral();
    assert_eq!(b.listen.active(), None);
    assert_eq!(b.gain(), 1.0, "un volume à 0 % ne doit pas faire croire que la sortie est muette");
    Bench::render_until(&b.pfl, || !b.pre.is_playing());
}

// ------------------------------------------------------------------ micro à l'antenne

/// Entrée logicielle qui note les paramètres d'ouverture, ou refuse comme un périphérique absent.
#[derive(Default)]
struct CountingInputs {
    inner: NullAudioInputBackend,
    fail: Mutex<Option<String>>,
    opened: Mutex<Vec<AudioInputSettings>>,
}

impl AudioInputBackend for CountingInputs {
    fn name(&self) -> &str {
        "test"
    }

    fn enumerate_input_devices(&self) -> Vec<AudioInputDeviceInfo> {
        self.inner.enumerate_input_devices()
    }

    fn open_input(
        &self,
        settings: &AudioInputSettings,
        callback: Arc<dyn AudioCaptureCallback>,
    ) -> Result<Arc<dyn AudioInput>, AudioError> {
        if let Some(reason) = self.fail.lock().unwrap().clone() {
            return Err(AudioError::InvalidOperation(reason));
        }
        self.opened.lock().unwrap().push(settings.clone());
        self.inner.open_input(settings, callback)
    }
}

fn mic_config(channel_count: i32, channel_offset: i32, on_air_level_db: f64) -> MicrophoneConfig {
    MicrophoneConfig {
        device_id: Some("avio".to_owned()),
        channel_count,
        channel_offset,
        on_air_level_db,
        ..MicrophoneConfig::default()
    }
}

fn studio() -> (Arc<AudioEngine>, Arc<MixBus>, Arc<CountingInputs>) {
    let decoders = Arc::new(SyntheticDecoderFactory::new());
    let options = AudioEngineOptions {
        max_buffer_frames: 4096,
        ..AudioEngineOptions::default()
    };
    let engine = AudioEngine::new(AudioFormat::STUDIO48, Arc::new(NullAudioBackend::new()), decoders, options).unwrap();
    let air = engine.create_bus("AIR").unwrap();
    (Arc::new(engine), air, Arc::default())
}

#[test]
fn the_studio_mic_goes_on_the_player_a_bus_only_and_applies_its_settings_hot() {
    let (engine, air, backend) = studio();
    let pfl = engine.create_bus("PFL").unwrap();
    let voice = VoiceTrackingConfig::default();
    let mic = StudioMicrophone::new(
        air.clone(),
        backend.clone(),
        AudioApi::WasapiShared,
        &mic_config(1, 1, -3.0),
        &voice,
    )
    .unwrap();
    assert_eq!(air.live_inputs().len(), 1);
    assert!(Arc::ptr_eq(&air.live_inputs()[0], mic.source()));
    assert!(pfl.live_inputs().is_empty(), "jamais sur le PFL : pas de larsen au casque");
    let opened = |n: usize| {
        let opened = backend.opened.lock().unwrap();
        assert_eq!(opened.len(), n);
        (opened[n - 1].channel_count, opened[n - 1].channel_offset)
    };
    assert_eq!(opened(1), (1, 1), "Canal 2 en mono");
    assert!((mic.source().level_db() + 3.0).abs() < 1e-3);
    assert_eq!(mic.description(), "Canal 2 · Entrée logicielle");
    assert_eq!(mic.open(), None);
    assert!(mic.is_open());

    // Niveau et traitement : à chaud, sans rouvrir l'entrée.
    let processing = mic.source().processing().unwrap();
    let louder = VoiceTrackingConfig {
        makeup_gain_db: 6.0,
        ..VoiceTrackingConfig::default()
    };
    assert_eq!(
        mic.apply(&mic_config(1, 1, 4.0), &louder),
        "Micro à l'antenne : niveau et traitement appliqués tout de suite"
    );
    assert!((mic.source().level_db() - 4.0).abs() < 1e-3);
    assert!(!Arc::ptr_eq(&mic.source().processing().unwrap(), &processing));
    opened(1);

    // Autre canal : l'entrée se rouvre, le micro reste ouvert.
    let said = mic.apply(&mic_config(2, 0, 4.0), &louder);
    assert!(said.starts_with("Micro à l'antenne : entrée rouverte (1-2 · "), "{said}");
    assert_eq!(opened(2).0, 2);
    assert!(mic.is_open());
    mic.dispose();
    assert!(air.live_inputs().is_empty(), "la session fermée retire le micro du bus");
}

#[test]
fn a_missing_input_is_written_when_opening_and_retried_later() {
    let (_engine, air, backend) = studio();
    let reason = "Impossible d'ouvrir l'entrée « avio » : périphérique absent";
    *backend.fail.lock().unwrap() = Some(reason.to_owned());
    let mic = StudioMicrophone::new(
        air,
        backend.clone(),
        AudioApi::WasapiShared,
        &mic_config(0, 0, 0.0),
        &VoiceTrackingConfig::default(),
    )
    .unwrap();
    assert!(mic.input().is_none());
    assert_eq!(mic.open().as_deref(), Some(reason));
    assert!(!mic.is_open());
    *backend.fail.lock().unwrap() = None; // micro rebranché
    assert_eq!(mic.open(), None);
    assert!(mic.is_open());
    assert!(mic.input().is_some());
}
