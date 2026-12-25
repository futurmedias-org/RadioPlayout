//! Nettoyage de la playlist (retirer les elements joues, vider) et menu HEURES : relies a une antenne, puis en demonstration.

use std::{cell::Cell, rc::Rc};

use chrono::{NaiveTime, TimeDelta};
use radio_client_presentation::{
    services::{AirController, ConfirmSeverity, Refusal, answered},
    view_models::{ItemStatus, PlayoutMode, load_hour_choices},
};
use radio_contracts::{AirCommandDto, CuePointsDto, DateTime, LogEntryDto, LogHourDto, TimeZone, contract_version, json};
use radio_ui::model::ToValue;

use super::{
    harness::wait,
    support::{Bench, can, can_with, run, run_with},
};

/// Un controleur qui ne connait pas les commandes de nettoyage : il garde les reponses par defaut.
struct LegacyAir;

macro_rules! nothing_to_say {
    ($($name:ident($($argument:ty),*);)*) => {$(
        fn $name(&self, $(_: $argument),*) -> Refusal {
            answered(None)
        }
    )*};
}

impl AirController for LegacyAir {
    nothing_to_say! {
        play_next();
        fade();
        stop();
        set_mode(PlayoutMode);
        make_next(i64);
        move_to(i64, i32);
        play_now(i64);
        recycle(i64);
        remove(i64);
        insert(i64, bool);
        pause();
        unpause();
        set_cues(i64, CuePointsDto);
        set_gain(i64, f64);
    }

    fn can_set_gain(&self) -> bool {
        false
    }
}

fn create() -> Bench {
    Bench::demo(PlayoutMode::Auto)
}

/// La derniere confirmation nomme l'action : verbe sur le bouton rouge (T7).
fn assert_destructive(bench: &Bench, verb: &str) {
    let confirmations = bench.dialogs.confirmations.borrow();
    let last = confirmations.last().unwrap();
    assert_eq!((last.verb.as_str(), last.severity), (verb, ConfirmSeverity::Destructive));
}

#[test]
fn linked_cleanup_commands_go_to_the_controller_and_nothing_is_simulated_locally() {
    let bench = create();
    let (vm, air) = (&bench.vm, bench.record());
    let (played, queued) = (bench.count(ItemStatus::Played), bench.count(ItemStatus::Queued));
    assert!(played > 0 && queued > 0);

    run(&vm.clear_played_command);
    assert_eq!(air.calls(), ["ClearPlayed"]);
    assert!(
        bench.dialogs.asked.borrow().is_empty(),
        "retirer l'historique affiche ne se confirme pas : l'as-run garde tout"
    );
    assert_eq!(bench.count(ItemStatus::Played), played, "la playlist revient par l'etat serveur");

    run(&vm.clear_pending_command);
    assert_eq!(*bench.dialogs.asked.borrow(), ["Vider la playlist ?"]);
    assert_destructive(&bench, "Vider la playlist");
    assert_eq!(air.calls(), ["ClearPlayed", "ClearPending"]);
    assert_eq!(bench.count(ItemStatus::Queued), queued);

    bench.dialogs.answer.set(false);
    run(&vm.clear_pending_command);
    assert_eq!(air.calls(), ["ClearPlayed", "ClearPending"], "annule : rien n'est envoye");
}

#[test]
fn legacy_controller_answers_unavailable_through_the_default_interface_members() {
    assert!(wait(LegacyAir.clear_played()).unwrap().contains("indisponible"));
    assert!(wait(LegacyAir.clear_pending()).unwrap().contains("indisponible"));
}

#[test]
fn demo_clear_played_removes_the_history_only() {
    let bench = create();
    let vm = &bench.vm;
    assert!(vm.air().is_none(), "mode demonstration");
    let (total, played) = (vm.playlist.len(), bench.count(ItemStatus::Played));
    assert!(played > 0);
    vm.selected_item.set(Some(bench.first(ItemStatus::Played)));

    run(&vm.clear_played_command);

    assert_eq!(bench.count(ItemStatus::Played), 0);
    assert_eq!(vm.playlist.len(), total - played);
    assert!(bench.count(ItemStatus::Playing) > 0, "la ligne a l'antenne reste");
    assert!(bench.count(ItemStatus::Queued) > 0, "la suite reste");
    assert_eq!(vm.selected_item.get(), None, "la selection portait sur une ligne retiree");
    let said = if played == 1 {
        "1 élément joué retiré".to_owned()
    } else {
        format!("{played} éléments joués retirés")
    };
    assert!(bench.last_info().contains(&said), "{}", bench.last_info());

    run(&vm.clear_played_command);
    assert!(bench.last_info().contains("Aucun élément joué"));
}

#[test]
fn demo_clear_pending_empties_the_queue_after_confirmation_and_frees_the_ready_deck() {
    let bench = create();
    let vm = &bench.vm;
    let total = vm.playlist.len();
    let pending = bench.count(ItemStatus::Queued) + bench.count(ItemStatus::Missing);
    assert!(pending > 0);
    assert!(vm.decks.iter().any(|d| d.is_ready()), "un deck tient le suivant");

    bench.dialogs.answer.set(false);
    run(&vm.clear_pending_command);
    assert_eq!(*bench.dialogs.asked.borrow(), ["Vider la playlist ?"]);
    assert_destructive(&bench, "Vider la playlist");
    assert_eq!(vm.playlist.len(), total, "annule : rien ne bouge");

    bench.dialogs.answer.set(true);
    run(&vm.clear_pending_command);

    assert_eq!(bench.count(ItemStatus::Queued) + bench.count(ItemStatus::Missing), 0);
    assert_eq!(vm.playlist.len(), total - pending);
    assert!(bench.count(ItemStatus::Playing) > 0, "l'element a l'antenne va jusqu'au bout");
    assert!(bench.count(ItemStatus::Played) > 0, "l'historique de l'heure reste");
    assert!(
        !vm.decks.iter().any(|d| d.is_ready()),
        "le deck qui tenait un element retire est libere"
    );
    assert!(vm.decks.iter().any(|d| d.is_on_air()), "le deck a l'antenne n'est pas touche");
    assert_eq!(vm.next.get(), None);
    assert_eq!(vm.queued_count.get(), 0);
    assert!(bench.last_info().starts_with("Playlist vidée"));
}

#[test]
fn load_next_hour_is_asked_to_the_server() {
    let bench = create();
    let air = bench.record();
    run(&bench.vm.load_next_hour_command);
    assert_eq!(air.calls(), ["LoadNextHour"]);
    assert!(
        bench.dialogs.asked.borrow().is_empty(),
        "charger l'heure suivante ne se confirme pas"
    );
    assert_eq!(bench.last_info(), "Heure suivante chargée dans la playlist");
}

#[test]
fn load_next_hour_without_server_only_informs() {
    let bench = create();
    run(&bench.vm.load_next_hour_command);
    assert!(bench.last_info().contains("Sans serveur"));
}

fn hour(start: DateTime, lines: usize, state: i32) -> LogHourDto {
    LogHourDto {
        station_id: 1,
        hour_start_utc: start,
        clock_id: Some(1),
        clock_name: Some("FLUX".to_owned()),
        generated_at_utc: Some(start),
        planned_ms: 3_600_000,
        state,
        entries: vec![LogEntryDto::default(); lines],
        ..LogHourDto::default()
    }
}

#[test]
fn hour_choices_cover_the_station_day_with_the_current_hour_aligned_first_then_whole() {
    let paris: TimeZone = "Europe/Paris".parse().unwrap();
    let at = |day, hour, minute| DateTime::utc(2026, 11, day, hour, minute, 0);
    let now = at(4, 21, 30); // 22 h 30 a Paris (UTC+1)
    assert_eq!(
        load_hour_choices::window(now, paris),
        (at(3, 23, 0), at(4, 23, 0)),
        "minuit heure de la station"
    );

    let hours = [hour(at(4, 20, 0), 41, 1), hour(at(4, 21, 0), 43, 0), hour(at(4, 22, 0), 0, 0)];
    let choices = load_hour_choices::build(&hours, now, paris);
    assert_eq!(choices.len(), 25, "24 heures, l'heure en cours deux fois");
    assert_eq!(choices[0].hour, "00h");
    let current: Vec<_> = choices.iter().filter(|c| c.is_current).collect();
    let [aligned, whole] = current[..] else { panic!("{current:?}") };
    assert!(aligned.hour == "22h" && aligned.at_current_time);
    assert!(aligned.label.contains("calée sur l'heure") && aligned.label.contains("remplace ce qui est à venir"));
    assert!(whole.hour == "22h" && !whole.at_current_time && whole.label.contains("en entier"));
    assert_eq!(aligned.detail, "FLUX · 43 élément(s) · à charger");
    let of = |hour: &str| choices.iter().find(|c| c.hour == hour).unwrap();
    assert_eq!(
        of("21h").detail,
        "FLUX · 41 élément(s) · déjà chargée",
        "une heure déjà chargée se recharge"
    );
    assert!(
        of("23h").is_available && of("23h").detail.contains("vide"),
        "le serveur la regénère d'après la grille"
    );
    assert!(!of("03h").is_available);
    assert_eq!(of("03h").detail, "non générée");

    let (_, late) = load_hour_choices::window(at(4, 22, 40), paris);
    assert_eq!(late, at(5, 0, 0), "à 23 h 40, l'heure suivante (minuit) est proposée aussi");
}

#[test]
fn choosing_an_hour_sends_it_to_the_server_aligned_or_whole_and_without_server_the_menu_says_why() {
    let bench = create();
    let vm = &bench.vm;
    run(&vm.refresh_hour_choices_command);
    let choices = vm.hour_choices.to_vec();
    assert_eq!(choices.len(), 2);
    assert!(choices[0].header().starts_with("Vider la playlist"));
    assert!(
        choices[0].load.to_value() == vm.clear_pending_command.to_value(),
        "vider puis charger, dans le même menu"
    );
    assert!(choices[1].header().contains("Sans serveur"));
    assert!(!can(&choices[1].load));

    let air = bench.record();
    vm.station_time_zone.set(TimeZone::UTC);
    let asked: Rc<Cell<Option<DateTime>>> = Rc::default();
    let from_asked = asked.clone();
    vm.set_log_hours_source(Some(Rc::new(move |from, _| {
        from_asked.set(Some(from));
        answered(Ok((0..24).map(|h| hour(from + TimeDelta::hours(h), 10, 0)).collect()))
    })));
    run(&vm.refresh_hour_choices_command);
    assert_eq!(asked.get().unwrap().naive().time(), NaiveTime::MIN, "minuit heure de la station");
    let choices = vm.hour_choices.to_vec();
    let aligned = choices.iter().find(|c| c.is_current()).unwrap();
    assert!(aligned.header().contains("remplace ce qui est à venir"));
    assert!(bench.count(ItemStatus::Queued) > 0, "la démo a une suite");

    // L'heure en cours remplace la suite : confirmation, refusee = rien n'est envoye.
    bench.dialogs.answer.set(false);
    run(&aligned.load);
    assert_eq!(bench.dialogs.confirmations.borrow().len(), 1);
    assert_destructive(&bench, &format!("Charger {}", aligned.spec.hour));
    assert!(air.calls().is_empty());
    bench.dialogs.answer.set(true);
    run(&aligned.load);
    let start = |at: DateTime| at.naive().format("%H:%M").to_string();
    assert_eq!(air.calls(), [format!("LoadHour:{}:calée", start(aligned.spec.hour_start_utc))]);
    assert!(bench.last_info().contains("calée sur l'heure à la place de ce qui était à venir"));

    // Une autre heure part en suivant, sans confirmation : rien de ce qui est a venir n'est retire.
    let other = choices
        .iter()
        .find(|c| !c.is_current() && c.spec.hour_start_utc != DateTime::default())
        .unwrap();
    run(&other.load);
    assert_eq!(
        *air.calls().last().unwrap(),
        format!("LoadHour:{}:entière", start(other.spec.hour_start_utc))
    );
    assert!(bench.last_info().contains("en entier, en suivant"));
    assert_eq!(bench.dialogs.confirmations.borrow().len(), 2, "seule l'heure en cours se confirme");
}

#[test]
fn removing_an_hour_asks_first_then_goes_to_the_server_and_the_hour_headers_follow_the_lines() {
    let bench = create();
    let (vm, air) = (&bench.vm, bench.record());
    vm.station_time_zone.set(TimeZone::UTC);
    let queued: Vec<_> = vm.playlist.to_vec().into_iter().filter(|p| p.is_queued()).collect();
    assert!(queued.len() > 3);
    for line in &queued[..3] {
        line.log_hour_utc.set(Some(DateTime::utc(2026, 11, 5, 22, 0, 0)));
    }
    vm.recompute_backtiming();

    let head = &queued[0];
    assert_eq!(head.hour_header_text.get().as_deref(), Some("22H · 3 À VENIR"));
    assert!(head.can_remove_hour.get());
    assert!(!queued[1].has_hour_header(), "un seul en-tête par heure");
    assert!(can_with(&vm.remove_hour_command, queued[2].clone()));
    assert!(
        !can_with(&vm.remove_hour_command, queued[3].clone()),
        "une ligne sans heure de log : rien à retirer en bloc"
    );

    bench.dialogs.answer.set(false);
    run_with(&vm.remove_hour_command, queued[1].clone());
    assert_eq!(bench.dialogs.confirmations.borrow().len(), 1);
    assert_destructive(&bench, "Retirer 22h");
    assert!(air.calls().is_empty(), "annulé : rien n'est envoyé");

    bench.dialogs.answer.set(true);
    run_with(&vm.remove_hour_command, queued[1].clone());
    assert_eq!(air.calls(), ["RemoveHour:22:00"]);
    assert_eq!(bench.last_info(), "Heure 22h retirée de la playlist");
    assert!(
        queued.iter().all(|p| vm.playlist.index_of(p).is_some()),
        "la playlist revient par l'état serveur"
    );

    // Plus rien a venir pour cette heure : l'en-tete reste, sans bouton.
    for line in &queued[..3] {
        line.status.set(ItemStatus::Played);
    }
    vm.recompute_backtiming();
    assert_eq!(head.hour_header_text.get().as_deref(), Some("22H"));
    assert!(!head.can_remove_hour.get());
}

#[test]
fn the_hours_menu_offers_to_remove_each_hour_with_upcoming_lines() {
    let bench = create();
    let vm = &bench.vm;
    bench.record();
    vm.station_time_zone.set(TimeZone::UTC);
    let queued: Vec<_> = vm.playlist.to_vec().into_iter().filter(|p| p.is_queued()).collect();
    for (line, hour) in queued.iter().zip([23, 23, 22]) {
        line.log_hour_utc.set(Some(DateTime::utc(2026, 11, 5, hour, 0, 0)));
    }
    run(&vm.refresh_hour_choices_command);
    let headers: Vec<_> = vm.hour_choices.to_vec().iter().take(3).map(|c| c.header()).collect();
    assert_eq!(
        headers,
        [
            "Vider la playlist (ce qui reste à venir)…",
            "Retirer 22h de la playlist (1 élément)…",
            "Retirer 23h de la playlist (2 éléments)…"
        ]
    );
}

#[test]
fn load_hour_goes_to_the_server_as_a_contract_command() {
    assert!(
        wait(LegacyAir.load_hour(DateTime::utc_now(), true))
            .unwrap()
            .contains("indisponible")
    );
    assert!(wait(LegacyAir.remove_hour(DateTime::utc_now())).unwrap().contains("indisponible"));
    let command = AirCommandDto {
        kind: "LoadHour".to_owned(),
        hour_utc: Some(DateTime::utc(2026, 11, 4, 21, 0, 0)),
        at_current_time: Some(true),
        ..AirCommandDto::default()
    };
    let json = String::from_utf8(json::WEB.to_vec(&command).unwrap()).unwrap();
    assert!(
        json.contains("\"hourUtc\":\"2026-11-04T21:00:00Z\"") && json.contains("\"atCurrentTime\":true"),
        "{json}"
    );
    assert_eq!(contract_version::full(), "1.39");
}
