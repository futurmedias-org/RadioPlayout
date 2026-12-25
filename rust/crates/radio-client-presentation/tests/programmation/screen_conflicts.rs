//! Les conflits d'un ecran pub comptent dans l'heure principale qui l'integre.

use radio_contracts::{
    ConflictSeverity, ItemKind, LogEntryDto, LogHourDto, LogListDto, ScheduleConflictKind, clock_conditions::MAIN_LIST_ONLY,
};

use super::support::{Desk, FakeLogStore, at, at_time, conflict, entry, hour, run};

const SCREEN: i32 = 7;

fn spot(id: i64, hour: u32, position: i32, list: i32, name: &str) -> LogEntryDto {
    LogEntryDto {
        kind: ItemKind::Ad,
        screen_list_id: Some(list),
        screen_name: Some(name.to_owned()),
        ..entry(id, at_time(hour, 0), position, "Artiste", &format!("Titre {id}"))
    }
}

fn refusal() -> String {
    format!("{MAIN_LIST_ONLY} Rien n'a été programmé pour ce créneau.")
}

/// 10:00 integre l'ecran PUB15 (deux copies) ; 11:00 ne l'integre pas, l'ecran y passe par son evenement.
fn day() -> FakeLogStore {
    let store = FakeLogStore::default();
    store.add_screen_list();
    let (ten, eleven) = (at_time(10, 0), at_time(11, 0));
    let name = "Écran pub H15";
    store.put(hour(
        ten,
        0,
        vec![
            entry(1, ten, 0, "Artiste", "Titre 1"),
            spot(2, 10, 1, SCREEN, name),
            spot(3, 10, 2, SCREEN, name),
            entry(4, ten, 3, "Artiste", "Titre 4"),
        ],
    ));
    store.put(hour(eleven, 0, vec![entry(5, eleven, 0, "Artiste", "Titre 5")]));
    let refused = |hour| {
        conflict(
            ScheduleConflictKind::ItemUnavailable,
            ConflictSeverity::Error,
            hour,
            Some(1),
            &refusal(),
        )
    };
    store.put(LogHourDto {
        log_list_id: SCREEN,
        conflicts: vec![
            refused(ten),
            conflict(
                ScheduleConflictKind::ManualEdit,
                ConflictSeverity::Info,
                ten,
                None,
                "Heure modifiée à la main.",
            ),
        ],
        ..hour(ten, 0, vec![entry(20, ten, 0, "", "Spot")])
    });
    store.put(LogHourDto {
        log_list_id: SCREEN,
        conflicts: vec![refused(eleven)],
        ..hour(eleven, 0, Vec::new())
    });
    store
}

/// (à corriger, à vérifier) de l'heure.
fn counts(desk: &Desk, hour: u32) -> (i32, i32) {
    let hour = desk.hour(hour);
    (hour.errors.get(), hour.warnings.get())
}

#[test]
fn a_main_hour_counts_the_conflicts_of_the_screen_it_integrates() {
    let desk = Desk::of(day());
    assert_eq!(counts(&desk, 10), (1, 0));
    assert_eq!(desk.hour(10).badge_text(), "1 à corriger");
    assert_eq!(desk.vm.conflicts.len(), 1);
    let row = &at(&desk.vm.conflicts, 0).row;
    assert_eq!(row.message(), format!("Écran « Écran pub H15 » : {}", refusal()));
    assert_eq!(
        row.position_text, "",
        "la position est celle de l'heure de l'ecran, pas de cette heure"
    );
    assert_eq!(
        counts(&desk, 11).0,
        0,
        "11:00 n'integre pas l'ecran : son conflit reste dans la liste de l'ecran"
    );
    assert!(desk.vm.day_summary.get().ends_with("1 à corriger"));
    assert_eq!(
        desk.store.calls_of("get-list-").len(),
        1,
        "une lecture par ecran present dans la journee"
    );
}

#[test]
fn an_operation_on_the_hour_keeps_them_while_the_screen_is_still_there() {
    let desk = Desk::of(day());
    desk.select(0);
    assert!(run(&desk.vm.remove_selected_command));
    assert_eq!(desk.store.calls_of("remove"), ["remove:1"]);
    assert_eq!(counts(&desk, 10).0, 1, "l'ecran est toujours dans l'heure");
    assert_eq!(desk.vm.conflicts.len(), 1);
}

#[test]
fn without_an_answer_for_the_screen_the_main_hour_says_it_could_not_read_it() {
    let store = day();
    *store.screens_fail.lock().unwrap() = true;
    let desk = Desk::of(store);
    assert!(!desk.vm.has_error.get(), "{}", desk.status());
    assert_eq!(desk.vm.entries.len(), 4, "l'heure se lit quand meme");
    assert_eq!(counts(&desk, 10), (0, 1), "jamais « rien à corriger » en silence");
    assert_eq!(desk.hour(10).badge_text(), "1 à vérifier");
    assert_eq!(desk.vm.conflicts.len(), 1);
    let row = &at(&desk.vm.conflicts, 0).row;
    assert_eq!(row.label, "Écran non lu");
    assert_eq!(
        row.message(),
        "Écran « Écran pub H15 » : ses conflits n'ont pas pu être lus ; cette heure peut avoir des problèmes que le poste ne voit pas."
    );
    assert_eq!(counts(&desk, 11).1, 0, "11:00 n'integre pas l'ecran");
}

#[test]
fn hours_answered_for_another_list_are_not_taken_for_the_screen() {
    // Un serveur qui ignore la liste demandee et rend les heures principales : ce ne sont pas celles de l'ecran.
    let store = day();
    let ten = at_time(10, 0);
    let too_long = conflict(
        ScheduleConflictKind::HourOverrun,
        ConflictSeverity::Warning,
        ten,
        None,
        "Heure trop longue",
    );
    let of_main = LogHourDto {
        conflicts: vec![too_long],
        ..hour(ten, 0, vec![entry(30, ten, 0, "Artiste", "Titre 30")])
    };
    store.hours().retain(|(list, _), _| *list == 0);
    store.hours().insert((SCREEN, ten), of_main);
    let desk = Desk::of(store);
    assert_eq!(counts(&desk, 10), (0, 1));
    assert_eq!(at(&desk.vm.conflicts, 0).row.label, "Écran non lu");
}

#[test]
fn every_screen_of_the_day_is_read_once() {
    let store = day();
    let eleven = at_time(11, 0);
    store.lists.lock().unwrap().push(LogListDto {
        id: 8,
        station_id: 1,
        code: "PUB45".to_owned(),
        name: "Écran pub H45".to_owned(),
        insert_offset_min: Some(45),
        sort_order: 2,
        ..LogListDto::default()
    });
    store.put(hour(
        eleven,
        0,
        vec![entry(5, eleven, 0, "Artiste", "Titre 5"), spot(6, 11, 1, 8, "Écran pub H45")],
    ));
    store.put(LogHourDto {
        log_list_id: 8,
        conflicts: vec![conflict(
            ScheduleConflictKind::ScreenFull,
            ConflictSeverity::Warning,
            eleven,
            Some(0),
            "Écran plein",
        )],
        ..hour(eleven, 0, vec![entry(40, eleven, 0, "", "Spot")])
    });
    let desk = Desk::of(store);
    assert_eq!(desk.store.calls_of("get-list-").len(), 2);
    assert_eq!(
        counts(&desk, 11),
        (0, 1),
        "11:00 integre PUB45, pas PUB15 : seul le conflit de PUB45 compte"
    );
    desk.select_hour(11);
    assert_eq!(at(&desk.vm.conflicts, 0).row.message(), "Écran « Écran pub H45 » : Écran plein");
}
