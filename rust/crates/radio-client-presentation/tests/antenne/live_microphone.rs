//! Micro a l'antenne : PAUSE en LIVE l'ouvre, REPRENDRE ne le referme que si c'est la pause qui l'avait ouvert ; refus en AUTO, bouton grise quand le serveur
//! joue l'antenne.

use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

use radio_client_core::{
    client_config::{MicrophoneConfig, VoiceTrackingConfig},
    live_microphone::{LiveMicrophone, SimulatedLiveMicrophone},
};
use radio_client_presentation::{
    shortcuts::shortcut_catalog::{self, ShortcutScope},
    view_models::{PlayoutMode, transport_lock},
};
use radio_ui::model::ToValue;

use super::{
    harness::ms,
    support::{Bench, RecordingAir, can, run},
};

const ON_SERVER: &str = "Antenne sur le serveur : le micro passe par la console";

/// Antenne de demonstration, ce poste tient l'antenne, micro simule.
fn create(mode: PlayoutMode) -> (Bench, Arc<SimulatedLiveMicrophone>) {
    let bench = Bench::demo(mode);
    let mic = Arc::new(SimulatedLiveMicrophone::default());
    bench.vm.set_microphone(Some(mic.clone()));
    (bench, mic)
}

/// Controleur d'antenne d'un studio local qui tient l'antenne, ou d'un serveur qui la joue.
fn link(bench: &Bench, post_holds_air: bool) -> Rc<RecordingAir> {
    let air = Rc::new(RecordingAir::default());
    air.can_set_gain.set(post_holds_air);
    bench.vm.set_air(Some(air.clone()));
    air
}

// ---- PAUSE en LIVE

#[test]
fn pause_in_live_freezes_the_music_and_opens_the_mic_then_resume_closes_it() {
    let (bench, mic) = create(PlayoutMode::Live);
    let vm = &bench.vm;
    assert!(vm.has_control.get() && vm.can_use_mic());
    assert!(!vm.is_mic_open.get());

    run(&vm.toggle_pause_command);
    assert!(vm.is_paused.get(), "la musique est figee");
    assert!(vm.is_mic_open.get(), "on n'entend plus que le micro");
    assert!(mic.is_open());
    assert_eq!(bench.last_info(), "Antenne en pause : seul le micro est à l'antenne (micro simulé)");
    assert_eq!(vm.mic_label(), "MICRO OUVERT");

    run(&vm.toggle_pause_command);
    assert!(!vm.is_paused.get(), "la musique repart");
    assert!(!vm.is_mic_open.get(), "la pause avait ouvert le micro : la reprise le referme");
    assert!(!mic.is_open());
    assert_eq!(bench.last_info(), "Reprise : micro refermé");
    assert_eq!(vm.mic_label(), "MICRO");
}

#[test]
fn a_mic_opened_by_hand_stays_open_after_resume() {
    let (bench, mic) = create(PlayoutMode::Live);
    let vm = &bench.vm;
    run(&vm.toggle_mic_command);
    assert!(vm.is_mic_open.get());

    run(&vm.toggle_pause_command);
    assert!(vm.is_mic_open.get());
    run(&vm.toggle_pause_command);
    assert!(!vm.is_paused.get());
    assert!(vm.is_mic_open.get(), "ouvert a la main, il reste ouvert");
    assert!(mic.is_open());
}

#[test]
fn a_mic_reopened_by_hand_during_the_pause_stays_open_and_a_resume_from_elsewhere_closes_the_pause_mic() {
    let (bench, _) = create(PlayoutMode::Live);
    let vm = &bench.vm;
    run(&vm.toggle_pause_command);
    run(&vm.toggle_mic_command); // ferme a la main
    run(&vm.toggle_mic_command); // rouvert a la main
    run(&vm.toggle_pause_command);
    assert!(vm.is_mic_open.get());

    // Pause ouverte par ce poste, reprise venue d'ailleurs : le micro de la pause se referme aussi.
    run(&vm.toggle_mic_command);
    run(&vm.toggle_pause_command);
    assert!(vm.is_mic_open.get());
    vm.is_paused.set(false);
    assert!(!vm.is_mic_open.get());
}

#[test]
fn pause_in_assist_does_not_touch_the_mic() {
    let (bench, _) = create(PlayoutMode::Assist);
    run(&bench.vm.toggle_pause_command);
    assert!(bench.vm.is_paused.get());
    assert!(!bench.vm.is_mic_open.get(), "seul LIVE ouvre le micro avec la pause");
    assert!(can(&bench.vm.toggle_mic_command), "le bouton MICRO marche en ASSIST");
}

#[test]
fn studio_local_pause_goes_through_the_controller_then_opens_and_closes_the_mic() {
    let (bench, mic) = create(PlayoutMode::Live);
    let vm = &bench.vm;
    let air = link(&bench, true);
    assert!(vm.can_use_mic(), "studio local qui tient l'antenne : le poste la joue");

    run(&vm.toggle_pause_command);
    assert_eq!(air.calls(), ["Pause"]);
    assert!(mic.is_open());
    vm.is_paused.set(true); // l'etat revient du moteur local

    run(&vm.toggle_pause_command);
    assert_eq!(air.calls(), ["Pause", "Unpause"]);
    assert!(!mic.is_open());

    // Pause refusee : la musique continue, le micro reste ferme.
    vm.is_paused.set(false);
    air.refusal.replace(Some("Pause impossible".to_owned()));
    run(&vm.toggle_pause_command);
    assert!(!mic.is_open());
    assert_eq!(bench.last_info(), "Pause impossible");
}

// ---- refus en AUTO, antenne du serveur

#[test]
fn auto_refuses_the_mic_with_the_transport_lock_sentence_and_closes_an_open_mic() {
    let (bench, mic) = create(PlayoutMode::Auto);
    let vm = &bench.vm;
    assert!(!can(&vm.toggle_mic_command), "bouton MICRO desactive en AUTO, comme le transport");
    assert_eq!(vm.mic_tool_tip(), transport_lock::hint());
    assert!(run(&vm.toggle_mic_key_command), "la touche dit pourquoi elle ne fait rien");
    assert_eq!(bench.last_info(), transport_lock::hint());
    assert!(!mic.is_open());

    vm.mode.set(PlayoutMode::Live);
    assert!(can(&vm.toggle_mic_command));
    run(&vm.toggle_mic_key_command);
    assert!(mic.is_open());
    vm.mode.set(PlayoutMode::Auto);
    assert!(
        !mic.is_open(),
        "l'automation reprend seule : un micro ouvert ne pourrait plus se fermer d'ici"
    );
    assert!(!vm.is_mic_open.get());
    assert_eq!(bench.last_info(), "Micro fermé : passage en AUTO");
}

#[test]
fn linked_to_a_server_that_plays_the_air_the_mic_is_greyed_and_says_why() {
    let (bench, _) = create(PlayoutMode::Live);
    let vm = &bench.vm;
    vm.set_microphone(None); // telecommande : aucun micro ouvert par la session
    link(&bench, false);
    assert!(vm.is_mic_on_server_air());
    assert!(!vm.can_use_mic());
    assert!(!can(&vm.toggle_mic_command), "bouton grise");
    assert!(vm.show_mic_server_hint(), "la phrase est ecrite sous la barre d'antenne");
    assert_eq!(vm.mic_unavailable_text(), ON_SERVER);
    assert_eq!(vm.mic_tool_tip(), ON_SERVER);
    assert_eq!(vm.mic_hint(), "par la console");
    run(&vm.toggle_mic_key_command);
    assert_eq!(bench.last_info(), ON_SERVER);

    // PAUSE en LIVE, en telecommande : la pause part au serveur, aucun micro ne s'ouvre ici.
    run(&vm.toggle_pause_command);
    assert!(!vm.is_mic_open.get());
}

#[test]
fn a_studio_local_that_loses_the_air_closes_its_mic_and_greys_the_button() {
    let (bench, mic) = create(PlayoutMode::Live);
    let vm = &bench.vm;
    let air = link(&bench, true);
    run(&vm.toggle_mic_command);
    assert!(mic.is_open());

    air.can_set_gain.set(false); // le serveur a repris l'antenne
    bench.clock.advance(ms(40));
    assert!(!mic.is_open());
    assert!(!vm.is_mic_open.get());
    assert!(!can(&vm.toggle_mic_command));
    assert_eq!(vm.mic_unavailable_text(), ON_SERVER);
    assert_eq!(bench.last_info(), "Micro fermé : l'antenne est repassée au serveur");
}

#[test]
fn the_demo_writes_simulated_mic_and_the_meter_moves_while_open() {
    let (bench, _) = create(PlayoutMode::Live);
    let vm = &bench.vm;
    assert!(vm.is_mic_simulated());
    assert_eq!(vm.mic_hint(), "micro simulé");
    assert!(vm.mic_tool_tip().contains("micro simulé"));
    assert_eq!(vm.mic_level_db.get(), -60.0);
    run(&vm.toggle_mic_command);
    assert_eq!(bench.last_info(), "Micro ouvert (micro simulé)");
    for _ in 0..5 {
        bench.clock.advance(ms(40));
    }
    assert!(
        (-30.0..=-5.0).contains(&vm.mic_level_db.get()),
        "le vumetre du voyant suit le niveau de parole simule"
    );
    run(&vm.toggle_mic_command);
    assert_eq!(vm.mic_level_db.get(), -60.0);
}

/// Un vrai micro, pour l'ecran : il n'est pas simule.
#[derive(Default)]
struct FakeRealMic(AtomicBool);

impl LiveMicrophone for FakeRealMic {
    fn is_simulated(&self) -> bool {
        false
    }

    fn is_open(&self) -> bool {
        self.0.load(Relaxed)
    }

    fn open(&self) -> Option<String> {
        self.0.store(true, Relaxed);
        None
    }

    fn close(&self) {
        self.0.store(false, Relaxed);
    }

    fn take_peak_dbfs(&self) -> f64 {
        -20.0
    }

    fn description(&self) -> String {
        "Canal 2 · Entrée test".to_owned()
    }

    fn apply(&self, _microphone: &MicrophoneConfig, _voice: &VoiceTrackingConfig) -> String {
        "appliqué".to_owned()
    }
}

#[test]
fn the_mic_key_is_free_remappable_and_written_for_windows_and_macos() {
    let definition = shortcut_catalog::ALL.iter().find(|d| d.key == "Microphone").unwrap();
    let gesture = definition.default_gesture;
    assert_eq!(gesture, "Ctrl+Shift+M");
    assert_eq!(shortcut_catalog::display(gesture), "Ctrl+Maj+M");
    let conflicts = shortcut_catalog::conflicts(&shortcut_catalog::resolve(None));
    assert!(
        conflicts.is_empty(),
        "la touche du micro ne prend celle d'aucune autre commande : {conflicts:?}"
    );
    assert!(
        !shortcut_catalog::FIXED_ANTENNA_GESTURES
            .iter()
            .any(|g| shortcut_catalog::same_gesture(g, gesture))
    );
    assert!(shortcut_catalog::meaning_of(gesture).is_some());
    let uses = shortcut_catalog::uses_in(ShortcutScope::Antenna);
    assert!(uses.iter().any(|u| shortcut_catalog::same_gesture(u.gesture, gesture)));

    let (bench, _) = create(PlayoutMode::Live);
    let vm = &bench.vm;
    let (command, _) = shortcut_catalog::bind(vm, "Microphone").unwrap();
    assert!(command.to_value() == vm.toggle_mic_key_command.to_value());
    assert_eq!(vm.mic_hint(), "micro simulé");
    vm.set_microphone(Some(Arc::new(FakeRealMic::default())));
    assert_eq!(vm.mic_hint(), "Ctrl+Maj+M", "un vrai micro : la touche est ecrite sur le bouton");
    vm.mic_key_gesture.set("F8");
    assert_eq!(vm.mic_hint(), "F8");
}
