//! La fenetre d'antenne sans serveur (maquette simulee), puis reliee : chaque commande part au controleur et le refus s'affiche.

use chrono::Timelike;
use radio_audio::TimeSpan;
use radio_client_presentation::{
    messaging::{AlertKind, AlertMessage, ModeChangeRequest},
    view_models::{DeckState, ItemStatus, ItemTiming, PlayoutMode, time_text},
};

use super::{
    harness::{ms, seconds},
    support::{Bench, can, can_with, run, run_with},
};

fn create() -> Bench {
    Bench::demo(PlayoutMode::Auto)
}

#[test]
fn design_data_puts_an_item_on_air_and_preloads_the_next_one() {
    let vm = create().vm;
    assert!(vm.current.get().is_some());
    assert!(vm.decks.iter().any(|d| d.is_on_air()));
    assert!(vm.decks.iter().any(|d| d.is_ready()));
    assert!(vm.next.get().is_some());
}

#[test]
fn tick_advances_position_and_countdown() {
    let Bench { vm, clock, .. } = create();
    let on_air = vm.decks.iter().find(|d| d.is_on_air()).unwrap();
    let before = on_air.position.get();
    clock.advance(seconds(1));
    assert_eq!(on_air.position.get(), before + seconds(1));
    assert!(!vm.countdown_text().is_empty());
}

#[test]
fn countdown_alert_is_raised_in_the_last_ten_seconds_only() {
    let vm = create().vm;
    vm.remaining.set(seconds(11));
    assert!(!vm.is_countdown_alert());
    vm.remaining.set(ms(9_900));
    assert!(vm.is_countdown_alert());
    assert_eq!(vm.countdown_text(), "9.9");
}

#[test]
fn auto_mode_never_leaves_silence_when_an_item_ends() {
    let Bench { vm, clock, .. } = create();
    let item = vm.decks.iter().find(|d| d.is_on_air()).unwrap().item.get().unwrap();
    clock.advance(item.duration + seconds(1));
    assert!(vm.decks.iter().any(|d| d.is_on_air()), "en AUTO le suivant demarre tout seul");
    assert_eq!(item.status.get(), ItemStatus::Played);
    assert!(item.played_at.get().is_some());
}

#[test]
fn read_only_client_cannot_trigger_anything_on_air() {
    let vm = create().vm;
    vm.has_control.set(false);
    assert!(!can(&vm.play_next_command));
    assert!(!can(&vm.stop_all_command));
    assert!(!can(&vm.fade_current_command));
    assert!(!can_with(&vm.trigger_cart_command, "1".to_owned()));
    assert!(!can_with(&vm.set_mode_command, PlayoutMode::Live));
    assert!(vm.control_label().contains("lecture seule"));
}

#[test]
fn played_or_playing_items_cannot_be_removed_or_moved() {
    let bench = create();
    bench.vm.selected_item.set(Some(bench.first(ItemStatus::Played)));
    assert!(!can(&bench.vm.remove_selected_command));
    assert!(!can(&bench.vm.play_selected_next_command));
}

#[test]
fn backtiming_is_monotonic_and_hard_times_are_pinned() {
    let vm = create().vm;
    vm.recompute_backtiming();
    let lines = vm.playlist.to_vec();
    let queued: Vec<_> = lines
        .iter()
        .filter(|p| p.is_queued())
        .map(|p| p.scheduled_at.get().unwrap())
        .collect();
    assert!(queued.is_sorted(), "les heures projetees avancent avec la playlist : {queued:?}");
    let hard = lines
        .iter()
        .find(|p| p.timing.get() == ItemTiming::Hard)
        .unwrap()
        .scheduled_at
        .get()
        .unwrap();
    assert!(matches!(hard.minute(), 15 | 45));
    assert_eq!(hard.second(), 0);
}

#[test]
fn alerts_arrive_through_the_messenger_and_are_deduplicated() {
    let vm = create().vm;
    let silence = |active| AlertMessage {
        kind: AlertKind::Silence,
        label: "SILENCE".to_owned(),
        active,
    };
    vm.receive_alert(&silence(true));
    vm.receive_alert(&silence(true));
    assert_eq!(vm.active_alerts.to_vec(), ["SILENCE"]);
    assert!(vm.has_alerts());
    vm.receive_alert(&silence(false));
    assert!(vm.active_alerts.is_empty());
}

#[test]
fn mode_change_request_is_honoured_only_with_control() {
    let vm = create().vm;
    vm.receive_mode_change(ModeChangeRequest(PlayoutMode::Live));
    assert_eq!(vm.mode.get(), PlayoutMode::Live);
    vm.has_control.set(false);
    vm.receive_mode_change(ModeChangeRequest(PlayoutMode::Auto));
    assert_eq!(vm.mode.get(), PlayoutMode::Live);
}

#[test]
fn clock_label_formats_minutes_and_hours() {
    for (minutes, secs, expected) in [(0, 0, "0:00"), (3, 5, "3:05"), (65, 9, "1:05:09")] {
        assert_eq!(
            time_text::duration(seconds(minutes * 60 + secs)),
            expected,
            "format unique T2 : jamais « 03:05 »"
        );
    }
}

#[test]
fn offset_label_is_always_signed() {
    assert_eq!(time_text::signed(seconds(12)), "+0:12");
    assert_eq!(time_text::signed(seconds(-90)), "−1:30");
}

// ---- reliee

#[test]
fn air_commands_go_to_the_controller_and_do_not_touch_local_state() {
    let (Bench { vm, .. }, air) = Bench::recorded(PlayoutMode::Assist);
    let current = vm.current.get();
    run(&vm.play_next_command);
    run(&vm.fade_current_command);
    run(&vm.stop_all_command);
    run_with(&vm.set_mode_command, PlayoutMode::Live);
    assert_eq!(air.calls(), ["PlayNext", "Fade", "Stop", "SetMode:Live"]);
    assert_eq!(vm.current.get(), current, "l'etat local n'est modifie que par la liaison serveur");
    assert_eq!(vm.mode.get(), PlayoutMode::Assist);
}

#[test]
fn playlist_edits_go_to_the_controller_and_refusals_are_shown() {
    let (bench, air) = Bench::recorded(PlayoutMode::Assist);
    let vm = &bench.vm;
    let queued = bench.first(ItemStatus::Queued);
    let count = vm.playlist.len();
    vm.selected_item.set(Some(queued.clone()));
    run(&vm.play_selected_next_command);
    air.refusal.replace(Some("L'antenne est tenue par le studio « B »".to_owned()));
    run(&vm.remove_selected_command);
    assert_eq!(air.calls(), [format!("MakeNext:{}", queued.id), format!("Remove:{}", queued.id)]);
    assert_eq!(
        vm.playlist.len(),
        count,
        "la suppression n'est appliquee qu'a la reception de l'etat serveur"
    );
    assert!(bench.last_info().contains("studio « B »"));
}

#[test]
fn ticks_do_not_segue_when_linked() {
    let (Bench { vm, clock, .. }, air) = Bench::recorded(PlayoutMode::Auto);
    vm.remaining.set(seconds(1));
    clock.advance(seconds(5));
    assert!(air.calls().is_empty(), "le segue automatique appartient au serveur");
    assert_eq!(vm.remaining.get(), TimeSpan::ZERO);
}

#[test]
fn linked_deck_stop_and_fade_target_that_line_on_the_controller_and_simulate_nothing_locally() {
    let (bench, air) = Bench::recorded(PlayoutMode::Assist);
    let [deck_a, deck_b] = bench.vm.decks.as_slice() else {
        panic!("deux decks")
    };
    let on_air = bench.first(ItemStatus::Queued);
    deck_a.item.set(Some(on_air.clone()));
    deck_a.state.set(DeckState::Playing);
    run(&deck_a.stop_command);
    let second = bench.vm.playlist.to_vec().into_iter().rfind(|p| p.is_queued()).unwrap();
    deck_b.item.set(Some(second.clone()));
    deck_b.state.set(DeckState::Playing);
    run(&deck_b.fade_command);
    assert_eq!(
        air.calls(),
        [format!("StopEntry:{}", on_air.id), format!("FadeEntry:{}", second.id)]
    );
    assert_eq!(
        deck_a.item.get(),
        Some(on_air),
        "rien n'est simule localement : l'etat du deck revient du serveur"
    );
    assert_eq!(deck_a.state.get(), DeckState::Playing);
    assert_eq!(deck_b.state.get(), DeckState::Playing);
}
