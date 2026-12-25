//! Verrou de transport en AUTO : boutons desactives, touches qui ecrivent la phrase du verrou, ce qui reste actif ; meme regle en studio local.

use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use radio_audio::{
    AudioError, AudioFormat,
    decoding::{AudioDecoder, AudioDecoderFactory},
};
use radio_automation::auto_transport_lock;
use radio_client_presentation::{
    services::{AirController, LocalAirController},
    shortcuts::shortcut_catalog::{self, ShortcutScope},
    view_models::{ItemStatus, PlayoutMode, transport_lock},
};
use radio_ui::model::{Dispatcher, ToValue, watch};

use super::{
    harness::{Scratch, wait},
    support::{Bench, FakePfl, RecordingAir, StudioLocal, can, run},
};

/// Antenne de demonstration (AUTO, ce poste tient l'antenne) reliee a un controleur qui note.
fn create() -> (Bench, Rc<RecordingAir>) {
    let (bench, air) = Bench::recorded(PlayoutMode::Auto);
    bench.vm.set_pfl(Some(FakePfl::new()));
    (bench, air)
}

#[test]
fn auto_disables_play_next_fade_stop_on_and_pause_with_the_lock_tooltip() {
    let (bench, _) = create();
    let vm = &bench.vm;
    assert_eq!(vm.mode.get(), PlayoutMode::Auto);
    vm.selected_item.set(Some(bench.first(ItemStatus::Queued)));
    assert!(vm.is_transport_locked());
    for command in [
        &vm.play_next_command,
        &vm.fade_current_command,
        &vm.stop_all_command,
        &vm.play_selected_now_command,
        &vm.toggle_pause_command,
    ] {
        assert!(!can(command));
    }
    let hint = transport_lock::hint();
    assert_eq!(hint, "Désactivé en AUTO (sécurité) : passez en ASSIST (Ctrl+2) ou LIVE (Ctrl+3)");
    for tip in [
        vm.play_next_tool_tip(),
        vm.fade_tool_tip(),
        vm.stop_tool_tip(),
        vm.play_now_tool_tip(),
    ] {
        assert_eq!(tip, hint);
    }
    assert!(vm.show_transport_lock_hint(), "la ligne d'aide est ecrite sous les decks");
    assert!(
        vm.decks
            .iter()
            .all(|d| d.is_transport_locked.get() && d.transport_tool_tip().as_ref() == Some(&hint))
    );
}

#[test]
fn assist_or_live_reenable_everything_at_once() {
    for mode in [PlayoutMode::Assist, PlayoutMode::Live] {
        let (bench, _) = create();
        let vm = &bench.vm;
        vm.selected_item.set(Some(bench.first(ItemStatus::Queued)));
        let changed: Rc<RefCell<Vec<&str>>> = Rc::default();
        let follow = |name, command: &radio_ui::model::Command| {
            let (command, changed) = (command.clone(), changed.clone());
            watch(move || can(&command), move |_| changed.borrow_mut().push(name))
        };
        let _watches = [follow("PlayNext", &vm.play_next_command), follow("Stop", &vm.stop_all_command)];
        Dispatcher::advance(Duration::ZERO);
        changed.borrow_mut().clear();
        vm.mode.set(mode); // le serveur confirme le changement de mode : la liaison le pose
        Dispatcher::advance(Duration::ZERO);
        changed.borrow_mut().sort_unstable();
        assert_eq!(
            *changed.borrow(),
            ["PlayNext", "Stop"],
            "les boutons se rallument sans attendre un autre evenement"
        );
        assert!(!vm.is_transport_locked());
        for command in [
            &vm.play_next_command,
            &vm.fade_current_command,
            &vm.stop_all_command,
            &vm.play_selected_now_command,
            &vm.toggle_pause_command,
        ] {
            assert!(can(command));
        }
        assert_eq!(vm.play_next_tool_tip(), "PLAY NEXT : lancer le suivant (Espace)");
        assert_eq!(vm.stop_tool_tip(), "STOP : arrêt de l'antenne (F12)");
        assert!(!vm.show_transport_lock_hint());
        assert!(
            vm.decks
                .iter()
                .all(|d| !d.is_transport_locked.get() && d.transport_tool_tip().is_none())
        );
    }
}

#[test]
fn in_auto_the_transport_keys_do_nothing_and_write_the_lock_in_the_last_information() {
    let (bench, air) = create();
    let vm = &bench.vm;
    vm.selected_item.set(Some(bench.first(ItemStatus::Queued)));
    for key in [
        &vm.play_next_key_command,
        &vm.fade_key_command,
        &vm.stop_key_command,
        &vm.play_selected_now_key_command,
    ] {
        vm.last_info.set("");
        assert!(run(key), "la touche reste branchee pour dire pourquoi elle ne fait rien");
        assert_eq!(bench.last_info(), transport_lock::hint());
    }
    assert!(air.calls().is_empty(), "Espace, F10, F12 et Ctrl+Entrée ne partent pas en AUTO");
    assert!(
        bench.dialogs.asked.borrow().is_empty(),
        "jamais de boite de dialogue : la phrase s'ecrit dans la derniere information"
    );

    for command in [
        &vm.play_next_command,
        &vm.fade_current_command,
        &vm.stop_all_command,
        &vm.play_selected_now_command,
        &vm.toggle_pause_command,
    ] {
        assert!(!run(command));
    }
    assert!(air.calls().is_empty());
}

#[test]
fn out_of_auto_the_transport_keys_do_what_the_buttons_do() {
    let (bench, air) = create();
    let vm = &bench.vm;
    vm.mode.set(PlayoutMode::Assist); // comme le ferait la liaison apres Ctrl+2
    let queued = bench.first(ItemStatus::Queued);
    vm.selected_item.set(Some(queued.clone()));
    run(&vm.play_next_key_command);
    run(&vm.fade_key_command);
    run(&vm.stop_key_command);
    run(&vm.play_selected_now_key_command);
    assert_eq!(air.calls(), ["PlayNext", "Fade", "Stop", &format!("PlayNow:{}", queued.id)]);
    assert_ne!(bench.last_info(), transport_lock::hint());
}

#[test]
fn read_only_post_keeps_its_keys_silent_and_shows_no_lock_line() {
    let (Bench { vm, .. }, air) = create();
    vm.has_control.set(false);
    assert!(
        !vm.show_transport_lock_hint(),
        "en lecture seule, ce n'est pas le verrou AUTO qui empeche d'agir"
    );
    assert!(!can(&vm.play_next_key_command));
    assert!(!can(&vm.stop_key_command));
    assert!(air.calls().is_empty());
}

#[test]
fn shortcut_catalog_routes_transport_keys_through_the_lock_and_says_so() {
    let (Bench { vm, .. }, _) = create();
    for (key, command) in [
        ("PlayNext", &vm.play_next_key_command),
        ("Fade", &vm.fade_key_command),
        ("Stop", &vm.stop_key_command),
        ("PlaySelectedNow", &vm.play_selected_now_key_command),
    ] {
        let (bound, _) = shortcut_catalog::bind(&vm, key).unwrap();
        assert!(bound.to_value() == command.to_value(), "{key}");
    }
    for gesture in ["Space", "F10", "F12", "Ctrl+Return"] {
        let meaning = shortcut_catalog::meaning_of(gesture).unwrap().meaning;
        assert!(
            meaning.contains("sans effet en AUTO"),
            "le sens de {} le dit",
            shortcut_catalog::display(gesture)
        );
        let uses: Vec<_> = shortcut_catalog::uses_in(ShortcutScope::Antenna)
            .into_iter()
            .filter(|u| shortcut_catalog::same_gesture(u.gesture, gesture))
            .collect();
        assert_eq!(uses.len(), 1);
        assert!(uses[0].action.contains("sans effet en AUTO"));
    }
    assert_eq!(
        shortcut_catalog::meaning_of("Ctrl+D2").unwrap().meaning,
        "Mode ASSIST.",
        "les touches de mode ne changent pas"
    );
}

/// Playlist vide : aucun fichier n'est jamais ouvert.
struct NoDecoders;

impl AudioDecoderFactory for NoDecoders {
    fn supports(&self, _path: &str) -> bool {
        false
    }

    fn open(&self, path: &str, _target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        Err(AudioError::FileNotFound {
            message: String::new(),
            path: path.to_owned(),
        })
    }
}

#[test]
fn studio_local_refuses_transport_in_auto_and_accepts_it_in_assist_or_live() {
    let scratch = Scratch::new();
    let studio = StudioLocal::new(&scratch, Arc::new(NoDecoders), AudioFormat::new(8000, 2));
    assert!(studio.session.holds_air());
    let engine = &studio.engine;
    assert_eq!(
        engine.mode(),
        radio_automation::PlayoutMode::Auto,
        "le studio reprend le mode du serveur"
    );
    let air = LocalAirController::new(studio.session.clone());

    let locked = Some(auto_transport_lock::REFUSAL.to_owned());
    for refusal in [
        air.play_next(),
        air.fade(),
        air.stop(),
        air.stop_entry(1),
        air.fade_entry(1),
        air.pause(),
        air.unpause(),
        air.play_now(1),
    ] {
        assert_eq!(wait(refusal), locked, "meme regle que le serveur, meme phrase");
    }
    assert!(!engine.is_paused(), "la pause n'est pas partie");

    // Le reste agit en AUTO : changement de mode, nettoyage de la playlist.
    assert_eq!(wait(air.clear_played()), None);
    assert_eq!(wait(air.set_mode(PlayoutMode::Assist)), None);
    assert_eq!(engine.mode(), radio_automation::PlayoutMode::Assist);
    assert_eq!(wait(air.play_next()), None, "en ASSIST, PLAY NEXT part au moteur local");
    assert_eq!(wait(air.stop()), None);
    assert_eq!(
        wait(air.play_now(987)).as_deref(),
        Some("Cet élément n'est plus en attente."),
        "hors AUTO, ON passe la garde et le moteur repond"
    );
    engine.set_mode(radio_automation::PlayoutMode::Live);
    assert_eq!(wait(air.fade()), None, "LIVE aussi");
    engine.set_mode(radio_automation::PlayoutMode::Auto);
    assert_eq!(wait(air.stop_entry(1)), locked);
}
