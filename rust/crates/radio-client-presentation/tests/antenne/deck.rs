//! Decks : pause, niveaux, forme d'onde chargee a l'element, PFL de deck, fader en studio local seulement, exclusivite A/B et verrou d'AUTO.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use radio_client_presentation::{
    services::answered,
    view_models::{DeckActions, DeckState, DeckViewModel, ItemStatus, ItemType, PlaylistItemViewModel, PlayoutMode, transport_lock},
};
use radio_contracts::{CuePointsDto, MediaCueDto, WaveformDto};
use radio_ui::model::{Dispatcher, watch};

use super::{
    harness::seconds,
    support::{Bench, FakePfl, can, run, run_with},
};

const FLOOR: f64 = DeckViewModel::LEVEL_FLOOR_DB;

fn on_air(bench: &Bench) -> Rc<DeckViewModel> {
    bench.vm.decks.iter().find(|d| d.is_on_air()).unwrap().clone()
}

fn ready(bench: &Bench) -> Rc<DeckViewModel> {
    bench.vm.decks.iter().find(|d| d.is_ready()).unwrap().clone()
}

/// Antenne de demonstration ; ASSIST, ou le transport des decks agit (en AUTO il est verrouille).
fn create() -> Bench {
    Bench::demo(PlayoutMode::Assist)
}

#[test]
fn demo_pause_freezes_the_counters_and_labels_the_deck() {
    let bench = create();
    let (vm, deck) = (&bench.vm, on_air(&bench));
    assert!(run(&vm.toggle_pause_command));
    assert!(vm.is_paused.get());
    assert!(deck.is_paused.get());
    assert_eq!(deck.state_label(), "PAUSE");
    assert_eq!(deck.pause_label(), "REPRENDRE");
    let (position, remaining) = (deck.position.get(), vm.remaining.get());
    bench.clock.advance(seconds(2));
    assert_eq!(deck.position.get(), position);
    assert_eq!(vm.remaining.get(), remaining);
    assert_eq!(deck.peak_left_db.get(), FLOOR, "pas de signal en pause");
    run(&vm.toggle_pause_command);
    bench.clock.advance(seconds(1));
    assert!(deck.position.get() > position);
    assert!(deck.peak_left_db.get() > FLOOR, "niveaux synthetiques de la demonstration");
}

#[test]
fn linked_pause_goes_to_the_controller_and_the_state_comes_back_from_the_server() {
    let bench = create();
    let (vm, air) = (&bench.vm, bench.record());
    run(&vm.toggle_pause_command);
    assert_eq!(air.calls(), ["Pause"]);
    assert!(!vm.is_paused.get(), "seul le serveur confirme la pause");
    vm.is_paused.set(true); // comme le ferait la liaison
    assert_eq!(on_air(&bench).state_label(), "PAUSE");
    run(&vm.toggle_pause_command);
    assert_eq!(air.calls(), ["Pause", "Unpause"]);
    vm.is_paused.set(false); // confirmation serveur de la reprise
    run(&on_air(&bench).pause_command);
    assert_eq!(air.calls().last().unwrap(), "Pause");
}

#[test]
fn levels_go_to_the_on_air_deck_only_and_are_clamped() {
    let bench = create();
    bench.vm.set_levels(-3.2, -4.1, -12.5, -13.0);
    let deck = on_air(&bench);
    assert_eq!((deck.peak_left_db.get(), deck.rms_right_db.get()), (-3.2, -13.0));
    assert!(
        bench
            .vm
            .decks
            .iter()
            .filter(|d| !d.is_on_air())
            .all(|d| d.peak_left_db.get() == FLOOR)
    );
    bench.vm.set_levels(f64::NEG_INFINITY, 12.0, f64::NAN, -200.0);
    assert_eq!((deck.peak_left_db.get(), deck.peak_right_db.get()), (FLOOR, 6.0));
    assert_eq!((deck.rms_left_db.get(), deck.rms_right_db.get()), (FLOOR, FLOOR));
}

#[test]
fn waveform_and_markers_are_loaded_when_a_deck_receives_an_item() {
    let bench = create();
    let loaded: Rc<RefCell<Vec<i64>>> = Rc::default();
    let asked = loaded.clone();
    bench.vm.set_cue_loader(Some(Rc::new(move |item: &Rc<PlaylistItemViewModel>| {
        asked.borrow_mut().push(item.id);
        let cues = CuePointsDto {
            cue_in_ms: 500,
            cue_out_ms: Some(180_000),
            intro_end_ms: Some(12_500),
            outro_start_ms: Some(170_000),
            segue_ms: Some(176_000),
            fade_out_ms: Some(2000),
            ..CuePointsDto::default()
        };
        answered(Ok(Some(MediaCueDto {
            media_item_id: item.id,
            title: item.title.clone(),
            artist: item.artist.clone(),
            file_path: "/m.mp3".to_owned(),
            duration_ms: 181_000,
            auto: cues.clone(),
            effective: cues,
            loudness_lufs: Some(-12.0),
            replay_gain_db: Some(0.0),
            waveform: Some(WaveformDto {
                duration_ms: 181_000,
                ms_per_column: 20,
                peaks: vec![10, 200, 30],
            }),
            ..MediaCueDto::default()
        })))
    })));
    // On libere le deck pret pour lui donner un nouvel element.
    let deck = bench.vm.decks.iter().find(|d| !d.is_on_air()).unwrap();
    deck.item.set(None);
    deck.state.set(DeckState::Empty);
    Dispatcher::advance(Duration::ZERO);
    loaded.borrow_mut().clear();
    let item = bench.first(ItemStatus::Queued);
    deck.item.set(Some(item.clone()));
    Dispatcher::advance(Duration::ZERO);
    assert!(loaded.borrow().contains(&item.id));
    assert!(deck.has_waveform());
    assert_eq!(deck.waveform_peaks().as_deref(), Some(&[10, 200, 30][..]));
    assert_eq!((deck.cue_in_ms.get(), deck.cue_out_ms.get()), (500, 180_000));
    assert_eq!((deck.intro_end_ms.get(), deck.segue_ms.get()), (Some(12_500), Some(176_000)));
    assert_eq!(deck.view_length_ms(), 179_500);
    deck.position.set(seconds(10));
    assert_eq!(deck.playhead_ms(), 10_500, "tete de lecture = position d'antenne + cue-in");
    deck.item.set(None);
    Dispatcher::advance(Duration::ZERO);
    assert!(!deck.has_waveform());
}

#[test]
fn deck_pfl_plays_the_loaded_item_on_a_ready_deck_only() {
    let bench = create();
    let pfl = FakePfl::new();
    bench.vm.set_pfl(Some(pfl.clone()));
    let ready = ready(&bench);
    assert!(!can(&on_air(&bench).pfl_command), "pas de PFL d'un element a l'antenne");
    assert!(run(&ready.pfl_command));
    assert_eq!(*pfl.played.borrow(), [ready.item.get().unwrap().title.clone()]);
    assert!(bench.vm.is_pfl_playing());
    run(&ready.pfl_command);
    assert!(!bench.vm.is_pfl_playing());
}

#[test]
fn fader_is_shown_and_active_only_when_the_controller_can_set_gain() {
    let bench = create();
    assert!(bench.vm.decks.iter().all(|d| !d.show_fader()), "en demonstration, pas de fader");
    let air = bench.record();
    air.can_set_gain.set(true);
    bench.vm.refresh_faders();
    let deck = bench.vm.decks.iter().find(|d| d.has_item()).unwrap();
    assert!(deck.show_fader());
    deck.gain_db.set(-6.0);
    assert_eq!(air.calls(), [format!("Gain:{}:-6.0", deck.item.get().unwrap().id)]);
    let text = deck.gain_text();
    assert!(text.starts_with("-6") && text.ends_with(" dB"), "{text}");
    deck.gain_db.set(-60.0);
    assert_eq!(deck.gain_text(), "−∞ dB");
    air.can_set_gain.set(false);
    bench.vm.refresh_faders();
    assert!(!deck.show_fader());
}

// ---- exclusivite A/B

#[test]
fn only_one_deck_can_be_launched_at_a_time() {
    let bench = create();
    let (vm, on_air, ready) = (&bench.vm, on_air(&bench), ready(&bench));
    let blocked: Rc<Cell<u32>> = Rc::default();
    let (seen, deck) = (blocked.clone(), ready.clone());
    let _watch = watch(move || deck.has_blocked_text(), move |_| seen.set(seen.get() + 1));
    assert!(
        ready.remaining_text().starts_with('−'),
        "le temps restant d'un deck pret est connu des le chargement"
    );
    assert!(ready.is_blocked.get(), "le deck {} tient l'antenne", on_air.name);
    assert!(ready.blocked_text().contains(&on_air.name));
    assert!(!run(&ready.play_command));
    assert!(!ready.is_on_air(), "PLAY est refuse tant que l'autre deck joue");

    let before = blocked.get();
    run(&on_air.stop_command);
    assert!(vm.decks.iter().all(|d| !d.is_blocked.get()), "plus personne a l'antenne");
    assert!(blocked.get() > before, "la vue doit etre prevenue quand le blocage tombe");
    assert!(run(&ready.play_command));
    assert!(ready.is_on_air());
    assert_eq!(vm.decks.iter().filter(|d| d.is_on_air()).count(), 1);
    let other = vm.decks.iter().find(|d| **d != ready).unwrap();
    assert!(other.is_blocked.get(), "a son tour, l'autre deck attend");
    assert!(other.is_ready(), "le deck libere a recharge le suivant");
    assert!(
        other.has_blocked_text(),
        "le texte d'attente suit l'etat PRET, pas seulement le blocage"
    );
    assert!(other.remaining_text().starts_with('−'));
}

// ---- verrou de transport en AUTO

#[test]
fn locked_deck_disables_play_pause_fade_and_stop_but_keeps_pfl() {
    let calls: Rc<Cell<u32>> = Rc::default();
    let action = || {
        let calls = calls.clone();
        Rc::new(move |_: &Rc<DeckViewModel>| calls.set(calls.get() + 1))
    };
    let actions = DeckActions {
        play: action(),
        stop: action(),
        fade: action(),
        pause: Some(action()),
        pfl: Some(action()),
        gain: None,
    };
    let deck = DeckViewModel::new("B", "Deck B", actions);
    let line = PlaylistItemViewModel::new(
        1,
        ItemType::Music,
        "Angèle",
        "Bruxelles je t'aime",
        seconds(194),
        seconds(15),
        seconds(12),
        "Gold",
    );
    deck.item.set(Some(line));
    deck.state.set(DeckState::Ready);
    let play_changed: Rc<Cell<u32>> = Rc::default();
    let (seen, play) = (play_changed.clone(), deck.play_command.clone());
    let _watch = watch(move || can(&play), move |_| seen.set(seen.get() + 1));
    let before = play_changed.get();
    assert!(can(&deck.play_command));
    assert_eq!(deck.transport_tool_tip(), None, "pas d'infobulle de verrou hors AUTO");

    deck.is_transport_locked.set(true);
    Dispatcher::advance(Duration::ZERO);
    assert!(play_changed.get() > before, "le bouton se grise des le passage en AUTO");
    assert!(!can(&deck.play_command));
    assert!(can(&deck.pfl_command), "la pre-ecoute au casque n'interrompt rien");
    assert_eq!(deck.transport_tool_tip(), Some(transport_lock::hint()));
    deck.state.set(DeckState::Playing);
    for command in [&deck.stop_command, &deck.fade_command, &deck.pause_command] {
        assert!(!can(command));
    }

    deck.is_transport_locked.set(false);
    assert_eq!(deck.transport_tool_tip(), None);
    for command in [&deck.stop_command, &deck.fade_command, &deck.pause_command] {
        assert!(can(command));
    }
    assert_eq!(calls.get(), 0);
}

#[test]
fn auto_locks_both_decks_and_assist_or_live_unlock_them_at_once() {
    let bench = Bench::demo(PlayoutMode::Auto);
    let (vm, deck) = (&bench.vm, on_air(&bench));
    assert!(
        vm.decks.iter().all(|d| d.is_transport_locked.get()),
        "les decks A et B suivent le mode"
    );
    for command in [
        &deck.stop_command,
        &deck.fade_command,
        &deck.pause_command,
        &vm.toggle_pause_command,
    ] {
        assert!(!run(command), "rien ne bouge");
    }
    assert!(deck.is_on_air());
    assert_eq!(deck.state.get(), DeckState::Playing);
    assert!(!vm.is_paused.get());

    run_with(&vm.set_mode_command, PlayoutMode::Assist);
    assert!(vm.decks.iter().all(|d| !d.is_transport_locked.get()));
    assert!(can(&deck.stop_command), "ASSIST reactive tout aussitot");
    assert!(can(&vm.toggle_pause_command));
    run_with(&vm.set_mode_command, PlayoutMode::Live);
    assert!(can(&deck.fade_command), "LIVE aussi");
    run_with(&vm.set_mode_command, PlayoutMode::Auto);
    assert!(!can(&deck.fade_command), "retour en AUTO : verrouille de nouveau");
}

#[test]
fn linked_auto_sends_no_deck_command_to_the_controller() {
    let (bench, air) = Bench::recorded(PlayoutMode::Auto);
    let deck = on_air(&bench);
    for command in [
        &deck.stop_command,
        &deck.fade_command,
        &deck.pause_command,
        &bench.vm.toggle_pause_command,
    ] {
        run(command);
    }
    assert!(air.calls().is_empty(), "ni StopEntry, ni FadeEntry, ni Pause en AUTO");
    bench.vm.mode.set(PlayoutMode::Assist); // comme le ferait la liaison apres le changement de mode
    run(&deck.stop_command);
    assert_eq!(air.calls(), [format!("StopEntry:{}", deck.item.get().unwrap().id)]);
}

#[test]
fn the_simulated_automation_still_chains_in_auto_while_the_operator_transport_is_locked() {
    let bench = Bench::demo(PlayoutMode::Auto);
    let (on_air, ready) = (on_air(&bench), ready(&bench));
    bench.clock.advance(on_air.remaining() - seconds(2));
    assert!(
        ready.is_on_air(),
        "3 s avant la fin, l'AUTO enchaine tout seul : seul le geste de l'animateur est verrouille"
    );
    assert_eq!(on_air.state.get(), DeckState::Fading);
}

// ---- compte a rebours d'intro (`ExtendedMarkersTests.cs`)

/// Deck qui joue un titre de 3:05 dont la ligne porte une intro de 8 s.
fn with_intro() -> Rc<DeckViewModel> {
    let deck = DeckViewModel::new("A", "F1", DeckActions::new(|_| {}, |_| {}, |_| {}));
    deck.item.set(Some(PlaylistItemViewModel::new(
        1,
        ItemType::Music,
        "Dua Lipa",
        "Houdini",
        seconds(185),
        seconds(8),
        seconds(0),
        "Current",
    )));
    deck.state.set(DeckState::Playing);
    deck
}

fn intro_cues(intro2_ms: Option<i32>, intro3_ms: Option<i32>) -> MediaCueDto {
    let cues = CuePointsDto {
        cue_out_ms: Some(185_000),
        intro_end_ms: Some(8000),
        outro_start_ms: Some(179_000),
        segue_ms: Some(181_000),
        intro2_ms,
        intro3_ms,
        ..CuePointsDto::default()
    };
    MediaCueDto {
        media_item_id: 1,
        duration_ms: 185_000,
        auto: cues.clone(),
        effective: cues,
        ..MediaCueDto::default()
    }
}

#[test]
fn deck_intro_countdown_moves_to_the_next_intro_point() {
    let deck = with_intro();
    deck.set_cues(Some(&intro_cues(Some(12_000), Some(16_000))));
    assert_eq!(deck.intro_points_ms(), [8000, 12_000, 16_000]);
    for (at, label, left) in [(2, "INTRO 1", "6"), (9, "INTRO 2", "3"), (13, "INTRO 3", "3")] {
        deck.position.set(seconds(at));
        assert!(deck.is_in_intro(), "a {at} s");
        assert_eq!((deck.intro_label().as_str(), deck.intro_seconds_text().as_str()), (label, left));
    }
    assert_eq!(deck.intro_remaining(), seconds(3));
    deck.position.set(seconds(17));
    assert!(!deck.is_in_intro(), "plus aucun point d'intro devant");
    assert_eq!(deck.intro_seconds_text(), "");
}

#[test]
fn deck_with_a_single_intro_keeps_the_plain_label_and_no_cues_falls_back_to_the_line() {
    let deck = with_intro();
    deck.set_cues(Some(&intro_cues(None, None)));
    deck.position.set(seconds(3));
    assert_eq!((deck.intro_label().as_str(), deck.intro_seconds_text().as_str()), ("INTRO", "5"));
    deck.set_cues(None);
    assert!(deck.intro_points_ms().is_empty());
    assert!(deck.is_in_intro(), "l'intro de la ligne sert de repli");
    assert_eq!(deck.intro_seconds_text(), "5");
    deck.position.set(seconds(9));
    assert!(!deck.is_in_intro());
}
