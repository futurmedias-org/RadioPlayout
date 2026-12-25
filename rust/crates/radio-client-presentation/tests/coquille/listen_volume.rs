//! Volume d'ecoute (cue, mix, PFL) sur un vrai moteur dont les blocs sont rendus a la main : il agit pendant l'ecoute, sur le seul bus casque, jamais sur un bus
//! d'antenne ; il se garde dans le fichier du poste.

use std::sync::Arc;

use radio_audio::{
    AudioEngine, AudioEngineOptions, AudioError, AudioFormat, DspStage, MixBus, NullAudioBackend, PlayerItem, PlayerState, TimeSpan,
    decoding::{AudioDecoder, AudioDecoderFactory},
    recording::NullAudioInputBackend,
};
use radio_automation::PlaylistEntry;
use radio_client_core::{
    ClientConfig, SharedConfig,
    listen_volume::{ListenChannel, ListenVolumes},
    mix_auditioner::MixAuditionRequest,
};
use radio_client_presentation::{
    abstractions::flush_disk,
    services::ManualUiClock,
    session::{StationAudio, StationStudio},
    view_models::ListenVolumesViewModel,
};
use radio_contracts::CuePointsDto;

use crate::{
    harness::{DemoPost, Scratch, wait, wait_until},
    support::{press, run},
};

const TONE: f32 = 0.3;
const BLOCK: usize = 480;

/// Signal continu de 5 s : chaque echantillon rendu vaut exactement le signal multiplie par le gain.
struct ConstantDecoders;

struct Constant {
    format: AudioFormat,
    left: i64,
}

impl AudioDecoderFactory for ConstantDecoders {
    fn supports(&self, _path: &str) -> bool {
        true
    }

    fn open(&self, _path: &str, target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        let left = i64::from(target.sample_rate) * 5;
        Ok(Box::new(Constant { format: target, left }))
    }
}

impl AudioDecoder for Constant {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn total_duration(&self) -> Option<TimeSpan> {
        Some(TimeSpan::from_secs(5))
    }

    fn seek(&mut self, position: TimeSpan) -> Result<(), AudioError> {
        self.left = (i64::from(self.format.sample_rate) * 5 - self.format.frames_from_duration(position)).max(0);
        Ok(())
    }

    fn read(&mut self, interleaved: &mut [f32], frames: usize) -> Result<usize, AudioError> {
        let count = frames.min(self.left as usize);
        interleaved[..count * self.format.channels].fill(TONE);
        self.left -= count as i64;
        Ok(count)
    }
}

/// Le poste sans carte son : bus casque, cartoucheur et un bus d'antenne, rendus a la main par le test.
struct Bench {
    scratch: Scratch,
    engine: Arc<AudioEngine>,
    pfl: Arc<MixBus>,
    carts: Arc<MixBus>,
    air: Arc<MixBus>,
    audio: Arc<StationAudio>,
}

impl Bench {
    fn new() -> Self {
        let options = AudioEngineOptions {
            max_players_per_bus: 48,
            player_ring_seconds: 2,
            ..AudioEngineOptions::default()
        };
        let backend = Arc::new(NullAudioBackend::new());
        let engine = Arc::new(AudioEngine::new(AudioFormat::STUDIO48, backend, Arc::new(ConstantDecoders), options).unwrap());
        let [pfl, carts, air] = ["PFL", "CARTWALL", "AIR"].map(|name| engine.create_bus(name).unwrap());
        Self {
            scratch: Scratch::new(),
            audio: StationAudio::new(engine.clone(), pfl.clone(), carts.clone(), true),
            engine,
            pfl,
            carts,
            air,
        }
    }

    fn listen(&self) -> &ListenVolumes {
        &self.audio.listen
    }

    fn studio(&self) -> StationStudio {
        StationStudio::for_audio(&self.audio, self.scratch.dir(), None, None, None)
    }

    fn target_gain(&self) -> f32 {
        self.listen().stage().target_gain()
    }

    fn play_cue(&self) {
        self.audio.cue_audition.play("tone", 0, None, 0.0).unwrap();
        self.render_until("le cue", &self.pfl, || self.audio.cue_audition.peak().0 > 0.0);
    }

    fn play_pfl(&self) {
        self.audio.pfl_audition.play("tone", 0, None, 0.0).unwrap();
    }

    /// Rend des blocs jusqu'a ce que la condition tienne : le decodeur prepare le fichier en parallele.
    #[track_caller]
    fn render_until(&self, what: &str, bus: &MixBus, mut done: impl FnMut() -> bool) {
        wait_until(what, || {
            render(bus);
            done()
        });
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.audio.dispose();
    }
}

fn render(bus: &MixBus) -> Vec<f32> {
    let mut block = vec![0.0; BLOCK * 2];
    bus.render(&mut block, BLOCK);
    block
}

/// Un bloc entier de son : un bloc rendu avant que le decodeur n'ait rempli l'anneau sort vide et ne prouve rien.
#[track_caller]
fn sounding(bus: &MixBus) -> Vec<f32> {
    let mut block = Vec::new();
    wait_until("un bloc qui sonne", || {
        block = render(bus);
        block.iter().all(|sample| *sample != 0.0)
    });
    block
}

/// Assez de blocs pour que la rampe du volume (30 ms) se termine.
fn settle_ramp(bus: &MixBus) {
    (0..5).for_each(|_| drop(render(bus)));
}

#[track_caller]
fn near(value: f32, expected: f32, tolerance: f32) {
    assert!((value - expected).abs() <= tolerance, "{value}, attendu {expected}");
}

fn transition() -> MixAuditionRequest {
    MixAuditionRequest {
        previous_path: "tone".to_owned(),
        previous_cue_out_ms: 1000,
        previous_segue_ms: 500,
        next_path: "tone".to_owned(),
        ..MixAuditionRequest::default()
    }
}

// ---- pendant l'ecoute

#[test]
fn the_volume_scales_the_listening_bus_at_once_without_stopping_the_listening() {
    let b = Bench::new();
    b.listen().set_percent(ListenChannel::Cue, 100);
    b.play_cue();
    assert!(sounding(&b.pfl).iter().all(|v| *v == TONE), "100 % laisse le son tel quel");
    let before = b.audio.cue_audition.position_ms();

    b.listen().set_percent(ListenChannel::Cue, 50);
    assert!(
        sounding(&b.pfl)[0] < TONE,
        "le premier bloc rendu apres le geste suit deja le curseur"
    );
    settle_ramp(&b.pfl);
    sounding(&b.pfl).into_iter().for_each(|v| near(v, TONE * 0.25, 1e-5));

    assert!(b.audio.cue_audition.is_playing(), "le volume ne coupe pas l'ecoute");
    assert!(
        b.audio.cue_audition.position_ms() > before,
        "la tete de lecture continue, sans repartir"
    );
}

#[test]
fn each_listening_uses_its_own_setting_and_a_setting_not_in_service_changes_nothing() {
    let b = Bench::new();
    let listen = b.listen();
    for (channel, percent) in [(ListenChannel::Cue, 80), (ListenChannel::Mix, 50), (ListenChannel::Pfl, 20)] {
        listen.set_percent(channel, percent);
    }

    b.audio.cue_audition.play("tone", 0, None, 0.0).unwrap();
    assert_eq!(listen.active(), Some(ListenChannel::Cue));
    near(b.target_gain(), 0.64, 1e-5);

    b.play_pfl();
    assert_eq!(
        listen.active(),
        Some(ListenChannel::Pfl),
        "le meme player, mais le volume de la pre-ecoute"
    );
    near(b.target_gain(), 0.04, 1e-5);

    listen.set_percent(ListenChannel::Cue, 10);
    near(b.target_gain(), 0.04, 1e-5);
    listen.set_percent(ListenChannel::Pfl, 30);
    near(b.target_gain(), 0.09, 1e-5);

    let studio = b.studio();
    studio.mix_audition().play_transition(&transition()).unwrap();
    assert_eq!(listen.active(), Some(ListenChannel::Mix));
    near(b.target_gain(), 0.25, 1e-5);
    studio.dispose();
}

#[test]
fn only_one_listening_at_a_time_on_the_headphone_bus() {
    let b = Bench::new();
    let studio = b.studio();
    let (mix, pfl) = (studio.mix_audition(), &b.audio.pfl_audition);

    b.play_pfl();
    b.render_until("la pre-ecoute", &b.pfl, || pfl.peak().0 > 0.0);
    mix.play_transition(&transition()).unwrap();
    b.render_until("la fin de la pre-ecoute", &b.pfl, || !pfl.is_playing());

    b.render_until("la transition", &b.pfl, || mix.is_playing() && mix.peak().0 > 0.0);
    b.play_pfl();
    assert!(!mix.is_playing(), "la pre-ecoute remplace l'ecoute de la transition");
    studio.dispose();
}

#[test]
fn meters_show_the_level_of_the_sound_not_the_position_of_the_slider() {
    let b = Bench::new();
    let studio = b.studio();

    b.play_cue();
    b.listen().set_percent(ListenChannel::Cue, 10);
    settle_ramp(&b.pfl);
    sounding(&b.pfl);
    near(b.audio.cue_audition.peak().0, TONE, 1e-4);
    near(b.pfl.peak_left(), TONE * 0.01, 1e-4);

    let mix = studio.mix_audition();
    b.listen().set_percent(ListenChannel::Mix, 10);
    mix.play_transition(&transition()).unwrap();
    b.render_until("la transition", &b.pfl, || mix.peak().0 > 0.0);
    settle_ramp(&b.pfl);
    sounding(&b.pfl);
    near(mix.peak().0, TONE, 1e-4);
    near(b.pfl.peak_left(), TONE * 0.01, 1e-4);
    studio.dispose();
}

// ---- jamais l'antenne

#[test]
fn the_volume_never_reaches_an_air_bus() {
    let b = Bench::new();
    let air = b.engine.create_player(&b.air).unwrap();
    air.load(PlayerItem::new("tone", TimeSpan::ZERO, None, None, TimeSpan::ZERO))
        .unwrap();
    air.play().unwrap();
    b.render_until("l'antenne", &b.air, || air.state() == PlayerState::Playing);
    sounding(&b.air);
    b.play_cue();

    for channel in [ListenChannel::Cue, ListenChannel::Mix, ListenChannel::Pfl] {
        b.listen().set_percent(channel, 0);
    }
    settle_ramp(&b.pfl);
    assert!(render(&b.pfl).iter().all(|v| *v == 0.0), "le casque est coupe");

    for _ in 0..20 {
        assert!(
            sounding(&b.air).iter().all(|v| *v == TONE),
            "l'antenne ne bouge pas d'un echantillon"
        );
    }
    assert!(b.air.dsp().is_none(), "aucun etage d'ecoute sur un bus d'antenne");
    assert_eq!(b.air.master_gain(), 1.0);
    assert!(b.carts.dsp().is_none(), "le cartoucheur non plus");
    assert_eq!(b.pfl.master_gain(), 1.0);
    let chain = b.pfl.dsp().unwrap();
    let stage: Arc<dyn DspStage> = b.listen().stage().clone();
    assert_eq!(chain.stages().count(), 1);
    assert!(chain.stages().all(|own| Arc::ptr_eq(own, &stage)));
}

#[test]
fn a_voice_track_is_heard_at_full_level_whatever_the_other_settings() {
    let b = Bench::new();
    b.listen().set_percent(ListenChannel::Pfl, 20);
    b.play_pfl();
    b.render_until("la pre-ecoute", &b.pfl, || b.audio.pfl_audition.peak().0 > 0.0);

    let microphone = Arc::new(NullAudioInputBackend::new());
    let studio = StationStudio::for_audio(&b.audio, b.scratch.dir(), Some(microphone), None, None);
    let previous = PlaylistEntry {
        id: 1,
        title: "avant".to_owned(),
        file_path: "tone".to_owned(),
        duration_ms: 5000,
        cues: CuePointsDto {
            cue_out_ms: Some(5000),
            segue_ms: Some(4000),
            ..CuePointsDto::default()
        },
        ..PlaylistEntry::default()
    };
    let session = wait(studio.voice_track_session(Some(previous), None)).unwrap().session;
    assert!(!studio.last_session_simulated());
    session.start_preview().unwrap();

    assert_eq!(b.listen().active(), None, "le voice track n'a pas de reglage");
    assert_eq!(b.target_gain(), 1.0);
    b.render_until("la fin de la pre-ecoute", &b.pfl, || !b.audio.pfl_audition.is_playing());
    drop(session);
    studio.dispose();
}

// ---- le reglage du poste

#[test]
fn the_slider_writes_the_post_file_shortly_after_it_stops_and_nothing_else_in_it() {
    let post = DemoPost::new();
    let path = post.config.read(|c| c.storage_path.clone()).unwrap();
    // Le fichier a change depuis le demarrage : il garde ce qu'il dit.
    let mut disk = ClientConfig::default();
    disk.storage_path = Some(path.clone());
    disk.client_name = "ECRIT-AILLEURS".to_owned();
    disk.save(None).unwrap();
    let pfl = post.shell.antenne.pfl_volume.clone().unwrap();
    let saved = || {
        flush_disk();
        ClientConfig::load(Some(&path))
    };

    pfl.set_percent(42.0);
    assert_eq!(post.config.read(|c| c.listen_volume.pfl_percent), 42, "en memoire tout de suite");
    assert_eq!(
        saved().listen_volume.pfl_percent,
        100,
        "pas d'ecriture a chaque mouvement du curseur"
    );

    post.tick((ListenVolumesViewModel::SAVE_DELAY.total_milliseconds() / 40.0) as u32 + 2);
    let read = saved();
    assert_eq!(read.listen_volume.pfl_percent, 42);
    assert_eq!(read.client_name, "ECRIT-AILLEURS");

    // Session suivante : le reglage revient, sur le curseur et dans le moteur.
    let volumes = Arc::new(ListenVolumes::new());
    let next = ListenVolumesViewModel::new(&volumes, Some(&SharedConfig::new(read)), Some(ManualUiClock::new()));
    assert_eq!(next.pfl.percent(), 42.0);
    assert_eq!(next.pfl.percent_text(), "42\u{a0}%");
    assert_eq!(next.cue.percent(), 100.0);
    assert_eq!(volumes.percent(ListenChannel::Pfl), 42);
}

#[test]
fn the_speaker_cuts_the_volume_and_brings_back_the_level_before() {
    let scratch = Scratch::new();
    let config = scratch.config();
    let all = ListenVolumesViewModel::new(&Arc::new(ListenVolumes::new()), Some(&config), Some(ManualUiClock::new()));
    let volume = &all.cue;
    volume.set_percent(60.0);
    assert_eq!(volume.icon_key(), "Icon.volume-2");

    run(&volume.toggle_mute_command);
    assert_eq!(volume.percent(), 0.0);
    assert!(volume.is_muted());
    assert_eq!(volume.icon_key(), "Icon.volume-x");
    assert_eq!(config.read(|c| c.listen_volume.cue_percent), 0);

    run(&volume.toggle_mute_command);
    assert_eq!(volume.percent(), 60.0, "le niveau d'avant revient");

    volume.set_percent(30.0);
    assert_eq!(volume.icon_key(), "Icon.volume-1", "le haut-parleur dit le niveau");
}

#[test]
fn the_pfl_slider_is_the_same_on_every_screen_and_the_item_gain_is_passed_unchanged() {
    let post = DemoPost::new();
    let pfl = post.shell.antenne.pfl_volume.clone().unwrap();
    pfl.set_percent(60.0);
    assert_eq!(pfl.percent_text(), "60\u{a0}%");
    assert_eq!(pfl.db_text(), "−8,9 dB");
}

#[test]
fn the_written_level_is_readable() {
    let all = ListenVolumesViewModel::new(&Arc::new(ListenVolumes::new()), None, None);
    let vm = &all.cue;
    assert_eq!(vm.percent_text(), "100\u{a0}%");
    assert_eq!(vm.db_text(), "0,0 dB");
    vm.set_percent(50.0);
    assert_eq!(vm.db_text(), "−12,0 dB");
    let tip = vm.tool_tip();
    for part in ["50\u{a0}%", "−12,0 dB", "ni l'antenne"] {
        assert!(tip.contains(part), "{part} : {tip}");
    }
    vm.set_percent(0.0);
    assert_eq!(vm.db_text(), "coupé");
    vm.set_percent(250.0);
    assert_eq!(vm.percent(), 100.0, "le curseur ne pousse pas au-dela de 100 %");
}

#[test]
fn antenna_keys_still_work_with_the_focus_on_the_slider() {
    let post = DemoPost::new();
    let main = post.main();
    assert!(main.is_auto());
    let long =
        |line: &radio_client_presentation::view_models::PlaylistItemViewModel| line.is_queued() && line.duration > TimeSpan::from_secs(60);
    main.selected_item.set(main.playlist.to_vec().into_iter().find(|line| long(line)));
    press(&post, "Ctrl+P");
    post.tick_until("Ctrl+P lance la pre-ecoute", || main.is_pfl_playing());
    assert_eq!(post.session.studio().unwrap().listen.active(), Some(ListenChannel::Pfl));
    press(&post, "Ctrl+P");
    post.tick_until("Ctrl+P l'arrete", || !main.is_pfl_playing());
}
