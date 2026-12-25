//! Apports des regies du metier : resume de playlist, compte a rebours d'intro, ON, recycler, PFL.

use chrono::NaiveDate;
use radio_audio::TimeSpan;
use radio_client_presentation::{
    services::PflPlayer,
    view_models::{DeckState, ItemStatus, ItemTiming, PlayoutMode, time_text, transport_lock},
};

use super::{
    harness::{ms, seconds},
    support::{Bench, FakePfl, can, run},
};

#[test]
fn playlist_summary_counts_queued_items_and_projects_the_end_and_the_next_fixed_time() {
    let bench = Bench::demo(PlayoutMode::Auto);
    let vm = &bench.vm;
    vm.recompute_backtiming();
    let waiting = bench.count(ItemStatus::Queued) + bench.count(ItemStatus::Missing);
    assert_eq!(vm.queued_count.get() as usize, waiting);
    let end = vm.playlist_end_text.get();
    assert!(
        chrono::NaiveTime::parse_from_str(&end, "%H:%M:%S").is_ok() && end.len() == 8,
        "{end}"
    );
    let hard = vm
        .playlist
        .to_vec()
        .into_iter()
        .find(|p| p.timing.get() == ItemTiming::Hard)
        .unwrap();
    assert_eq!(vm.next_fixed_text.get(), time_text::time_of_day(hard.scheduled_at.get().unwrap()));
    assert!(vm.has_hour_balance());
    // Le signe depend de l'heure du test : on verifie la coherence, pas le signe.
    let balance = vm.hour_balance.get().unwrap();
    assert!(vm.hour_balance_text().starts_with(if balance < TimeSpan::ZERO { '−' } else { '+' }));
    assert!(
        balance.max(-balance) < seconds(30 * 60),
        "l'heure fixe de la maquette est dans le quart d'heure qui vient"
    );
    assert_eq!(vm.is_hour_balance_large(), balance.max(-balance) >= seconds(30));
}

#[test]
fn intro_countdown_is_shown_on_the_deck_and_the_playing_row_only_during_the_intro() {
    let bench = Bench::demo(PlayoutMode::Auto);
    let deck = bench.vm.decks.iter().find(|d| d.is_on_air()).unwrap();
    // Le deck de demonstration tient un jingle sans intro : on y met un titre qui en a une.
    let lines = bench.vm.playlist.to_vec();
    let item = lines.iter().find(|p| p.is_queued() && p.intro > seconds(5)).unwrap();
    if let Some(before) = deck.item.get() {
        before.status.set(ItemStatus::Played);
    }
    item.status.set(ItemStatus::Playing);
    deck.item.set(Some(item.clone()));
    deck.state.set(DeckState::Playing);
    deck.position.set(TimeSpan::ZERO);
    bench.clock.advance(ms(40));
    assert!(deck.is_in_intro());
    assert_eq!(
        deck.intro_seconds_text(),
        format!("{:.0}", deck.intro_remaining().total_seconds().ceil())
    );
    assert!(item.has_intro_countdown());
    assert!(item.intro_countdown_text().starts_with("INTRO "));
    deck.position.set(item.intro + seconds(1));
    bench.clock.advance(ms(40));
    assert!(!deck.is_in_intro());
    assert_eq!(deck.intro_seconds_text(), "");
    assert!(!item.has_intro_countdown());
}

#[test]
fn play_now_puts_the_selection_on_air_immediately_in_demo_mode() {
    let Bench { vm, .. } = Bench::demo(PlayoutMode::Assist);
    let target = vm.playlist.to_vec().into_iter().filter(|p| p.is_queued()).nth(3).unwrap();
    vm.selected_item.set(Some(target.clone()));
    assert!(run(&vm.play_selected_now_command));
    assert_eq!(vm.current.get(), Some(target.clone()));
    assert_eq!(target.status.get(), ItemStatus::Playing);
}

/// ON coupe le titre en cours comme PLAY NEXT : verrouille en AUTO comme lui ; « Jouer ensuite », « Recycler » et PFL restent actifs.
#[test]
fn play_now_is_locked_in_auto_but_play_next_recycle_and_pfl_stay_active() {
    let (bench, air) = Bench::recorded(PlayoutMode::Auto);
    let vm = &bench.vm;
    vm.set_pfl(Some(FakePfl::new()));
    let (queued, played) = (bench.first(ItemStatus::Queued), bench.first(ItemStatus::Played));
    vm.selected_item.set(Some(queued.clone()));
    assert_eq!(vm.play_now_tool_tip(), transport_lock::hint());
    assert!(
        !run(&vm.play_selected_now_command),
        "ON coupe le titre en cours : verrouille en AUTO"
    );
    assert!(
        run(&vm.play_selected_now_key_command),
        "la touche reste branchee pour dire pourquoi elle ne fait rien"
    );
    assert!(air.calls().is_empty(), "rien ne part en AUTO, ni par le bouton ni par Ctrl+Entrée");
    assert_eq!(bench.last_info(), transport_lock::hint());

    assert!(run(&vm.play_selected_next_command));
    assert!(can(&vm.pfl_selected_command));
    vm.selected_item.set(Some(played.clone()));
    assert!(run(&vm.recycle_selected_command));
    assert_eq!(air.calls(), [format!("MakeNext:{}", queued.id), format!("Recycle:{}", played.id)]);

    vm.mode.set(PlayoutMode::Assist);
    vm.selected_item.set(Some(queued.clone()));
    assert!(can(&vm.play_selected_now_command), "ASSIST reactive ON aussitot");
    assert!(vm.play_now_tool_tip().starts_with("ON : "));
    run(&vm.play_selected_now_key_command);
    assert_eq!(
        *air.calls().last().unwrap(),
        format!("PlayNow:{}", queued.id),
        "Ctrl+Entrée fait ce que fait le bouton hors AUTO"
    );
}

#[test]
fn pfl_toggles_and_reports_unreadable_files() {
    let bench = Bench::demo(PlayoutMode::Auto);
    let vm = &bench.vm;
    assert!(!can(&vm.pfl_selected_command), "pas de lecteur PFL");
    let pfl = FakePfl::new();
    vm.set_pfl(Some(pfl.clone()));
    vm.selected_item.set(Some(bench.first(ItemStatus::Queued)));
    run(&vm.pfl_selected_command);
    assert_eq!(pfl.played.borrow().len(), 1);
    assert!(vm.is_pfl_playing());
    assert!(vm.pfl_label().starts_with("PFL : "));
    run(&vm.pfl_selected_command);
    assert!(!vm.is_pfl_playing());
    assert!(!pfl.is_playing());

    pfl.accept.set(false);
    run(&vm.pfl_selected_command);
    assert!(!vm.is_pfl_playing());
    assert!(bench.last_info().contains("Pré-écoute impossible"));

    // Fin naturelle de la pre-ecoute : l'etat suit au tic suivant.
    pfl.accept.set(true);
    run(&vm.pfl_selected_command);
    assert!(vm.is_pfl_playing());
    pfl.stop();
    bench.clock.advance(ms(40));
    assert!(!vm.is_pfl_playing());
}

#[test]
fn linked_play_now_and_recycle_go_to_the_controller() {
    let (bench, air) = Bench::recorded(PlayoutMode::Assist);
    let (queued, played) = (bench.first(ItemStatus::Queued), bench.first(ItemStatus::Played));
    bench.vm.selected_item.set(Some(queued.clone()));
    run(&bench.vm.play_selected_now_command);
    bench.vm.selected_item.set(Some(played.clone()));
    run(&bench.vm.recycle_selected_command);
    assert_eq!(air.calls(), [format!("PlayNow:{}", queued.id), format!("Recycle:{}", played.id)]);
    assert_eq!(queued.status.get(), ItemStatus::Queued, "rien n'est simule localement");
}

#[test]
fn date_is_written_in_full_under_the_clock() {
    let Bench { vm, clock, .. } = Bench::demo(PlayoutMode::Auto);
    clock.advance_to(
        ms(40),
        NaiveDate::from_ymd_opt(2026, 9, 21).unwrap().and_hms_opt(16, 46, 34).unwrap(),
    );
    assert_eq!(vm.date_text.get(), "lundi 21.09.2026");
    assert_eq!(vm.clock_text.get(), "16:46:34");
}
