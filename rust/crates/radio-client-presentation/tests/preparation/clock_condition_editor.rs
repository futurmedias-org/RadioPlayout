//! Creneau « Condition » cote poste (contrat 1.30) : le compteur retient le meme cas que le serveur ; un creneau revient au serveur sans rien perdre ; face a un
//! serveur 1.29, la nature est grisee et rien n'est envoye ; une horloge rendue sans ses cas est dite ; une nature plus recente ne s'enregistre jamais.

use std::{rc::Rc, sync::Arc};

use radio_client_presentation::{
    local_time::zone_to_utc,
    view_models::{
        ClockBranchViewModel, ClockEditorViewModel, ClockSlotChoices, ClockSlotViewModel, SequenceChoice, SlotTools,
        clock_planner::{self, ClockFacts, ClockKindInfo, ConditionVerdict, HOUR_MS, NoFacts, compute, judge},
        lost_condition_cases,
    },
};
use radio_contracts::{
    ClockDto, ClockSlotBranchDto, ClockSlotDto, ClockSlotKind, DateTime, ItemKind, PickSourceDto, TimeZone,
    clock_conditions::{self, ALL_DAYS, DAY_MINUTES, MAIN_LIST_ONLY, TOO_OLD_SERVER},
};

use crate::{
    harness::{wait, wait_until},
    support::{MINUTE, ProgrammingStore, cat, category, clock, clock_slot, dialogs, find, run, run_with, screen},
};

const JINGLE_A: i64 = 9000;
const JINGLE_B: i64 = 9001;
const FLASH: i64 = 9100;
const TWO_MINUTES: i64 = 9200;
const FIVE_MINUTES: i64 = 9201;
const WEEK_DAYS: i32 = 0b11_1110;
const MONDAY: i32 = 1;
const FRIDAY: i32 = 5;
const SATURDAY: i32 = 6;

fn marker(position: i32, offset_ms: i32, timing: i32) -> ClockSlotDto {
    ClockSlotDto {
        offset_ms,
        timing,
        ..clock_slot(0, position, ClockSlotKind::Marker, "")
    }
}

fn item(position: i32, id: i64) -> ClockSlotDto {
    ClockSlotDto {
        media_item_id: Some(id),
        ..clock_slot(0, position, ClockSlotKind::Item, "")
    }
}

fn fill(position: i32, until: Option<i32>) -> ClockSlotDto {
    ClockSlotDto {
        source: cat(1),
        fill_until_ms: until,
        ..clock_slot(0, position, ClockSlotKind::Fill, "")
    }
}

fn condition(position: i32, cases: Vec<ClockSlotBranchDto>) -> ClockSlotDto {
    ClockSlotDto {
        branches: Some(cases),
        ..clock_slot(0, position, ClockSlotKind::Condition, "")
    }
}

/// Cas sans contenu : « rien ».
fn when(days_mask: i32, from_minute: i32, to_minute: i32) -> ClockSlotBranchDto {
    ClockSlotBranchDto {
        days_mask,
        from_minute,
        to_minute,
        ..ClockSlotBranchDto::default()
    }
}

fn plays(case: ClockSlotBranchDto, id: i64) -> ClockSlotBranchDto {
    ClockSlotBranchDto {
        kind: Some(ClockSlotKind::Item),
        media_item_id: Some(id),
        ..case
    }
}

fn draws(case: ClockSlotBranchDto, category_id: i32) -> ClockSlotBranchDto {
    ClockSlotBranchDto {
        kind: Some(ClockSlotKind::Pick),
        media_item_id: None,
        source: Some(cat(category_id)),
        ..case
    }
}

fn otherwise() -> ClockSlotBranchDto {
    when(ALL_DAYS, 0, DAY_MINUTES)
}

fn morning() -> Vec<ClockSlotBranchDto> {
    vec![
        plays(when(WEEK_DAYS, 6 * 60 + 30, 9 * 60 + 15), JINGLE_A),
        plays(otherwise(), JINGLE_B),
    ]
}

/// Debut local d'une heure de la semaine du 21 septembre 2026.
fn local(day: i32, hour: i32) -> DateTime {
    DateTime::local(2026, 9, 20, 0, 0, 0).add_ms(i64::from(day * 24 + hour) * i64::from(HOUR_MS))
}

fn branch(slots: &[ClockSlotDto], index: usize, day: i32, hour: i32) -> i32 {
    judge(slots, HOUR_MS, Some(local(day, hour)))[index].unwrap().branch
}

/// Le serveur juge un instant UTC dans le fuseau de la station : le poste retient le meme cas, a chaque heure de la semaine.
fn assert_same_as_the_server_all_week(slots: &[ClockSlotDto]) {
    let paris: TimeZone = "Europe/Paris".parse().unwrap();
    for day in 0..7 {
        for hour in 0..24 {
            let local = local(day, hour);
            let server = clock_conditions::resolve(slots, zone_to_utc(local.naive(), paris), paris, HOUR_MS);
            let post = judge(slots, HOUR_MS, Some(local));
            let post = post.iter().map(|v| v.map(|v| v.branch));
            assert!(post.eq(server.iter().map(|v| v.map(|v| v.branch))), "jour {day}, {hour} h");
        }
    }
}

#[test]
fn the_planner_judges_a_slot_at_the_top_or_after_a_soft_marker_like_the_generator() {
    let clock = [
        marker(0, 0, 1),
        condition(1, morning()),
        fill(2, None),
        marker(3, 30 * MINUTE, 2),
        condition(4, morning()),
        fill(5, None),
    ];
    assert_eq!(branch(&clock, 1, MONDAY, 6), 1, "06:00 est avant 06:30 : Sinon");
    assert_eq!(branch(&clock, 4, MONDAY, 6), 0, "06:30 ouvre la plage");
    assert_eq!(branch(&clock, 1, MONDAY, 9), 0, "09:00 est avant 09:15");
    assert_eq!(branch(&clock, 4, MONDAY, 9), 1, "09:30 est après 09:15");
    assert_eq!(branch(&clock, 1, SATURDAY, 7), 1, "le matin n'est coché qu'en semaine");
    let offsets: Vec<_> = judge(&clock, HOUR_MS, None).iter().map(|v| v.map(|v| v.offset_ms)).collect();
    assert_eq!(offsets, [None, Some(0), None, None, Some(30 * MINUTE), None]);
    assert_same_as_the_server_all_week(&clock);
}

#[test]
fn a_chained_slot_is_judged_at_the_time_that_opens_its_block_and_the_editor_says_when_its_start_would_change_the_case() {
    let cases = vec![plays(when(WEEK_DAYS, 12 * 60, 12 * 60 + 3), JINGLE_A), plays(otherwise(), FLASH)];
    for first in [TWO_MINUTES, FIVE_MINUTES] {
        let clock = [marker(0, 0, 1), item(1, first), condition(2, cases.clone()), fill(3, None)];
        assert_eq!(branch(&clock, 2, MONDAY, 12), 0, "jugé au top, quel que soit le titre d'avant");
        assert_same_as_the_server_all_week(&clock);
    }
    // Depart estime 2:00 : meme cas a toutes les heures ; 5:00 : a 12:05 la plage est passee, l'editeur le dit.
    assert!(!clock_planner::case_shifts(Some(&cases), 0, 2 * MINUTE));
    assert!(clock_planner::case_shifts(Some(&cases), 0, 5 * MINUTE));
    // Avec une heure souple a 5:00, il est juge a sa propre minute.
    let soft = [
        marker(0, 0, 1),
        item(1, TWO_MINUTES),
        fill(2, Some(5 * MINUTE)),
        ClockSlotDto {
            timing: 2,
            offset_ms: 5 * MINUTE,
            ..condition(3, cases)
        },
        fill(4, None),
    ];
    assert_eq!(branch(&soft, 3, MONDAY, 12), 1);
    assert_same_as_the_server_all_week(&soft);
}

#[test]
fn after_a_fill_the_slot_is_judged_at_its_bound_or_at_the_last_millisecond_of_the_hour() {
    let until = |from, to| {
        [
            marker(0, 0, 1),
            fill(1, Some(14 * MINUTE + 30_000)),
            condition(
                2,
                vec![
                    plays(when(WEEK_DAYS, 12 * 60 + from, 12 * 60 + to), JINGLE_A),
                    plays(otherwise(), JINGLE_B),
                ],
            ),
            fill(3, None),
        ]
    };
    assert_eq!(branch(&until(14, 15), 2, MONDAY, 12), 0);
    assert_eq!(branch(&until(15, 16), 2, MONDAY, 12), 1, "12:14:30 est avant 12:15");
    assert_eq!(branch(&until(0, 14), 2, MONDAY, 12), 1, "la fin 12:14 est exclue");
    // Remplissage sans borne en fin d'heure : 07:59:59,999, l'heure qui finit.
    let end = [
        marker(0, 0, 1),
        fill(1, None),
        condition(2, vec![plays(when(WEEK_DAYS, 7 * 60, 8 * 60), FLASH), otherwise()]),
    ];
    let verdict = |target| judge(&end, target, Some(local(MONDAY, 7)))[2];
    let expected = Some(ConditionVerdict {
        offset_ms: HOUR_MS - 1,
        branch: 0,
    });
    assert_eq!(verdict(HOUR_MS), expected);
    assert_eq!(
        verdict(0),
        expected,
        "écran sans durée cible : jugé sur l'heure, comme le générateur"
    );
    assert_same_as_the_server_all_week(&until(14, 15));
    assert_same_as_the_server_all_week(&end);
}

#[test]
fn a_range_over_midnight_belongs_to_the_day_it_starts() {
    let clock = [condition(0, vec![plays(when(1 << FRIDAY, 23 * 60, 2 * 60), JINGLE_A), otherwise()])];
    assert_eq!(branch(&clock, 0, FRIDAY, 23), 0);
    assert_eq!(branch(&clock, 0, SATURDAY, 1), 0, "samedi 01:00 : la veille est cochée");
    assert_eq!(branch(&clock, 0, SATURDAY, 2), 1, "02:00 est exclu");
    assert_eq!(branch(&clock, 0, FRIDAY, 1), 1, "vendredi 01:00 : le jeudi n'est pas coché");
    assert_same_as_the_server_all_week(&clock);
}

struct At(Option<DateTime>);

impl ClockFacts for At {
    fn condition_hour(&self) -> Option<DateTime> {
        self.0
    }

    fn item_duration(&self, id: i64) -> Option<i32> {
        (id == JINGLE_A).then_some(8_000)
    }

    fn item_title(&self, id: i64) -> Option<String> {
        (id == JINGLE_A).then(|| "Jingle A".to_owned())
    }

    fn category_average(&self, id: i32) -> Option<i32> {
        (id == 2).then_some(200_000)
    }

    fn category_code(&self, id: i32) -> Option<String> {
        (id == 2).then(|| "HIT".to_owned())
    }
}

#[test]
fn the_planner_counts_what_the_previewed_case_plays_and_nothing_for_rien() {
    let clock = [
        marker(0, 0, 1),
        condition(
            1,
            vec![
                plays(when(WEEK_DAYS, 7 * 60, 9 * 60), JINGLE_A),
                draws(when(WEEK_DAYS, 12 * 60, 13 * 60), 2),
                otherwise(),
            ],
        ),
    ];
    let at = |hour| {
        let plan = compute(&clock, HOUR_MS, &At(Some(local(MONDAY, hour))));
        let segment = plan.segments.iter().find(|s| s.slot_index == 1);
        (plan.slots[1].length_ms(), segment.map(|s| (s.label.clone(), s.kind)))
    };
    assert_eq!(at(7), (8_000, Some(("Jingle A".to_owned(), ClockSlotKind::Item))));
    let noon = at(12);
    assert_eq!((noon.0, noon.1.unwrap().0.as_str()), (200_000, "HIT"));
    assert_eq!(at(18).0, 0, "« Sinon : rien » ne place rien");
    // Sans heure d'apercu : le cas « Sinon ».
    assert_eq!(compute(&clock, HOUR_MS, &NoFacts).slots[1].length_ms(), 0);
    // Une horloge sans condition se compte comme avant, avec ou sans heure d'apercu.
    let plain = [marker(0, 0, 1), item(1, JINGLE_A), fill(2, None)];
    assert_eq!(
        compute(&plain, HOUR_MS, &At(Some(local(MONDAY, 7)))).slots,
        compute(&plain, HOUR_MS, &At(None)).slots
    );
}

#[test]
fn a_condition_slot_goes_back_to_the_server_exactly_as_it_came() {
    let filtered = PickSourceDto {
        year_from: Some(1990),
        year_to: Some(1999),
        energy_min: Some(3),
        energy_max: Some(7),
        genre: Some("Pop".to_owned()),
        ..cat(2)
    };
    let branches = vec![
        ClockSlotBranchDto {
            label: Some("Jingle du matin".to_owned()),
            ..morning()[0].clone()
        },
        ClockSlotBranchDto {
            source: Some(filtered),
            ..draws(when(1, 22 * 60, 2 * 60), 2)
        },
        otherwise(),
    ];
    let dto = ClockSlotDto {
        id: 7,
        label: Some("Selon l'heure".to_owned()),
        offset_ms: 30 * MINUTE,
        timing: 2,
        ..condition(3, branches.clone())
    };
    let choices = Rc::new(ClockSlotChoices::default());
    choices.categories.set(vec![category(2, "HIT", "Hits", ItemKind::Music, None)]);
    let tools = || SlotTools {
        choices: choices.clone(),
        ..SlotTools::default()
    };
    let slot = |dto: &ClockSlotDto| ClockSlotViewModel::new(dto, None, SequenceChoice::none(), None, tools());
    let vm = slot(&dto);
    let titles: Vec<_> = vm.branches.to_vec().iter().map(|b| b.title()).collect();
    assert_eq!(titles, ["Cas 1", "Cas 2", "Sinon"]);
    let second = vm.branches.get(1).unwrap();
    assert_eq!(
        second.category.get().unwrap().code,
        "HIT",
        "la catégorie du cas est retrouvée dans la liste"
    );
    assert_eq!(
        vm.to_dto(3),
        dto,
        "jours, plage, contenu, filtres et libellés reviennent tels quels"
    );
    assert_eq!(vm.copy().to_dto(4).branches, Some(branches), "la copie d'un créneau garde ses cas");
    assert_eq!(
        slot(&item(0, JINGLE_A)).to_dto(0).branches,
        None,
        "un autre créneau ne porte jamais de cas"
    );
}

#[test]
fn times_are_typed_freely_and_an_unreadable_entry_is_ignored() {
    let case = ClockBranchViewModel::new(&when(WEEK_DAYS, 6 * 60, 10 * 60), false, None);
    let range = || (case.from_minute.get(), case.to_minute.get());
    for (text, minutes) in [
        ("6:30", 390),
        ("06h30", 390),
        ("0630", 390),
        ("630", 390),
        ("6", 360),
        ("6h", 360),
        ("23:59", 1439),
    ] {
        case.set_from_text(text.to_owned());
        assert_eq!(case.from_minute.get(), minutes, "{text}");
    }
    case.set_from_text("25:00".to_owned());
    assert_eq!(case.from_minute.get(), 1439, "illisible : rien ne change");
    case.set_from_text("midi".to_owned());
    assert_eq!(case.from_text(), "23:59");
    case.set_to_text("00:00".to_owned());
    assert_eq!(case.to_minute.get(), 1440, "minuit en fin de journée");
    case.set_to_text("24:00".to_owned());
    assert_eq!((case.to_minute.get(), case.to_text().as_str()), (1440, "00:00"));
    case.set_from_text("22:00".to_owned());
    case.set_to_text("02:00".to_owned());
    assert!(case.crosses_midnight(), "une fin avant le début passe minuit");
    case.set_is_all_day(true);
    assert_eq!((range(), case.crosses_midnight()), ((0, 1440), false));
    case.set_is_all_day(false);
    assert_eq!(range(), (22 * 60, 2 * 60), "la plage d'avant revient");
    let days: Vec<_> = case.days.iter().map(|d| d.short()).collect();
    assert_eq!(days, ["lun", "mar", "mer", "jeu", "ven", "sam", "dim"]);
    case.days[6].is_checked.set(true);
    assert_eq!(case.days_mask.get(), WEEK_DAYS | 1);
    assert_eq!(case.description(), "lun–ven, dim 22:00–02:00 : rien");
}

// ------------------------------------------------------------------ face au serveur

fn weekend() -> ClockDto {
    let slots = vec![
        ClockSlotDto {
            id: 19,
            ..item(0, JINGLE_A)
        },
        ClockSlotDto {
            id: 28,
            label: Some("Selon l'heure".to_owned()),
            ..condition(1, morning())
        },
        ClockSlotDto { id: 20, ..fill(2, None) },
    ];
    clock(4, "WEEKEND", "Week-end", "#2ECC71", slots)
}

/// Sans le creneau Condition.
fn plain_weekend() -> ClockDto {
    let mut clock = weekend();
    clock.slots.remove(1);
    clock.slots[1].position = 1;
    clock
}

struct Post {
    vm: Rc<ClockEditorViewModel>,
    store: Arc<ProgrammingStore>,
}

fn connect(knows_conditions: bool, clocks: Vec<ClockDto>) -> Post {
    let store = ProgrammingStore::new();
    {
        let mut state = store.state();
        state.knows_conditions = knows_conditions;
        state.clocks = clocks;
        state.lists.truncate(1);
    }
    Post::open(store)
}

impl Post {
    fn open(store: Arc<ProgrammingStore>) -> Self {
        let vm = ClockEditorViewModel::new(store.clone(), dialogs(), 1, None);
        let editor = vm.clone();
        wait(async move { editor.load().await });
        assert!(!vm.has_error.get(), "{}", vm.status.get());
        Self { vm, store }
    }

    fn slot(&self, index: usize) -> Rc<ClockSlotViewModel> {
        self.vm.slots.get(index).unwrap()
    }

    fn condition_choice(&self) -> Rc<ClockKindInfo> {
        find(&self.vm.choices.kinds, |k| k.kind == ClockSlotKind::Condition)
    }

    fn save(&self) {
        run(&self.vm.save_command);
    }

    fn sent(&self) -> usize {
        self.store.state().sent.len()
    }

    #[track_caller]
    fn assert_status(&self, text: &str, is_error: bool) {
        assert_eq!((self.vm.status.get().as_str(), self.vm.has_error.get()), (text, is_error));
    }

    #[track_caller]
    fn assert_saved(&self) {
        assert!(!self.vm.has_error.get(), "{}", self.vm.status.get());
        assert!(!self.vm.is_dirty.get());
    }
}

#[test]
fn facing_a_1_29_server_condition_is_greyed_with_its_reason_and_never_sent() {
    let post = connect(false, vec![plain_weekend()]);
    let vm = &post.vm;
    let entry = post.condition_choice();
    assert_eq!(
        (entry.is_available(), entry.unavailable, entry.tip()),
        (false, Some(TOO_OLD_SERVER), TOO_OLD_SERVER)
    );
    let others = vm.choices.kinds.to_vec();
    assert_eq!(
        others.iter().filter(|k| k.is_available()).count(),
        9,
        "les neuf autres restent proposées"
    );

    // Le menu : rien n'est ajoute, la raison est dite.
    run_with(&vm.add_slot_command, Some(entry.clone()));
    assert_eq!(vm.slots.len(), 2);
    post.assert_status(TOO_OLD_SERVER, true);
    // La liste du volet : l'entree grisee ne change pas la nature.
    let slot = post.slot(0);
    vm.set_selected_slot(Some(slot.clone()));
    slot.set_kind_choice(Some(entry));
    assert_eq!(slot.kind.get(), ClockSlotKind::Item);
    assert!(!vm.is_dirty.get());

    // Meme si une condition arrivait dans l'horloge : l'enregistrement est refuse sur le poste.
    slot.kind.set(ClockSlotKind::Condition);
    slot.branches.get(0).unwrap().content.set(None);
    post.save();
    post.assert_status(TOO_OLD_SERVER, true);
    assert!(vm.is_dirty.get());
    assert_eq!(post.sent(), 0, "un serveur 1.29 perdrait les cas sans le dire");
    // Une horloge sans condition s'enregistre comme avant.
    slot.kind.set(ClockSlotKind::Item);
    post.save();
    post.assert_saved();
    let state = post.store.state();
    assert_eq!(state.sent.len(), 1);
    assert!(state.sent[0].slots.iter().all(|s| s.branches.is_none()));
}

#[test]
fn a_1_30_server_saves_the_cases_and_the_clock_is_clean_again() {
    let post = connect(true, vec![weekend()]);
    assert!(post.condition_choice().is_available());
    let slot = post.slot(1);
    assert_eq!(slot.branches.len(), 2);
    slot.branches.get(0).unwrap().set_from_text("7:00".to_owned());
    assert!(post.vm.is_dirty.get(), "un cas modifié modifie l'horloge");
    post.save();
    post.assert_saved();
    let sent = post.store.state().sent[0].slots[1].clone();
    assert_eq!(sent.kind, ClockSlotKind::Condition);
    assert_eq!(
        sent.branches,
        Some(vec![
            plays(when(WEEK_DAYS, 7 * 60, 9 * 60 + 15), JINGLE_A),
            plays(otherwise(), JINGLE_B)
        ])
    );
    let first = post.slot(1).branches.get(0).unwrap();
    assert_eq!(first.from_minute.get(), 7 * 60, "l'horloge relue a ses cas");
}

#[test]
fn cases_lost_by_the_server_are_said_and_the_clock_stays_unsaved() {
    let post = connect(true, vec![plain_weekend()]);
    post.store.state().loses_cases = true;
    let vm = &post.vm;
    vm.set_selected_slot(vm.slots.get(0));
    run_with(&vm.add_slot_command, Some(post.condition_choice()));
    let slot = vm.selected_slot().unwrap();
    assert_eq!(slot.kind.get(), ClockSlotKind::Condition);
    slot.branches.get(0).unwrap().set_is_nothing(true);
    post.save();

    assert_eq!(post.sent(), 1);
    post.assert_status(
        "Le serveur a enregistré l'horloge WEEKEND sans les cas du créneau 2 (condition) tels qu'ils ont été faits : à l'antenne, ce créneau ne ferait pas ce qui est prévu. Mettez le serveur à jour, puis enregistrez de nouveau ; l'horloge reste non enregistrée sur ce poste.",
        true,
    );
    assert!(vm.is_dirty.get());
    assert_eq!(vm.dirty_text(), "non enregistrée");
    assert_eq!(vm.slots.len(), 3);
    assert!(Rc::ptr_eq(&post.slot(1), &slot), "l'horloge reste telle que l'opérateur l'a faite");
    assert_eq!(slot.branches.len(), 2);
    assert_eq!(vm.selected_slot_index(), 1);
    assert_eq!(vm.selected.get().unwrap().id(), 4);
    assert!(!vm.is_new.get());
    // Le geste suivant renvoie la meme horloge, jamais une copie.
    post.save();
    assert_eq!(post.store.state().sent.iter().map(|c| c.id).collect::<Vec<_>>(), [4, 4]);
    let mut short = weekend();
    short.slots.truncate(1);
    assert_eq!(lost_condition_cases(&weekend(), &weekend()), None);
    assert_eq!(lost_condition_cases(&weekend(), &short), Some(1));
}

#[test]
fn in_the_clock_of_a_screen_condition_is_greyed_and_never_saved() {
    let store = ProgrammingStore::new();
    {
        let mut state = store.state();
        state.knows_conditions = true;
        state.lists[1] = screen(1, "PUB15", "Écran pub H15", 15, 1, Some(90_000));
        let of_screen = ClockDto {
            log_list_id: 1,
            ..clock(5, "PUB15", "Écran pub 15", "#E74C3C", vec![item(0, JINGLE_A)])
        };
        state.clocks = vec![weekend(), of_screen];
    }
    let post = Post::open(store);
    let vm = &post.vm;
    assert!(
        post.condition_choice().is_available(),
        "WEEKEND est une horloge de la liste principale"
    );

    vm.select_clock(5);
    wait_until("l'horloge de l'écran", || vm.list_id() == 1);
    let entry = post.condition_choice();
    assert_eq!((entry.is_available(), entry.tip()), (false, MAIN_LIST_ONLY));
    vm.set_selected_slot(vm.slots.get(0));
    run_with(&vm.add_slot_command, Some(entry.clone()));
    assert_eq!(vm.slots.len(), 1);
    post.assert_status(MAIN_LIST_ONLY, true);
    post.slot(0).set_kind_choice(Some(entry));
    assert_eq!(
        post.slot(0).kind.get(),
        ClockSlotKind::Item,
        "la liste du volet ne la propose pas non plus"
    );

    // Une horloge qui a une condition et passe a la liste d'un ecran : refusee sur le poste.
    vm.select_clock(4);
    wait_until("WEEKEND", || vm.list_id() == 0);
    assert!(post.condition_choice().is_available());
    vm.selected_list.set(vm.lists.get(1));
    assert_eq!(post.condition_choice().unavailable, Some(MAIN_LIST_ONLY));
    assert_eq!(post.slot(1).kind_choice().kind, ClockSlotKind::Condition);
    post.save();
    post.assert_status(MAIN_LIST_ONLY, true);
    assert_eq!(vm.selected_slot_index(), 1, "le créneau fautif est choisi");
    assert_eq!(post.sent(), 0);
    vm.selected_list.set(vm.lists.get(0));
    post.save();
    post.assert_saved();
    assert_eq!(post.sent(), 1);
}

#[test]
fn the_read_back_compares_the_cases_not_only_their_number() {
    let sent = weekend();
    let with = |cases: [ClockSlotBranchDto; 2]| {
        let mut clock = weekend();
        clock.slots[1].branches = Some(cases.to_vec());
        clock
    };
    let [first, last]: [ClockSlotBranchDto; 2] = morning().try_into().unwrap();
    let changes: [(&str, ClockSlotBranchDto); 7] = [
        (
            "jours",
            ClockSlotBranchDto {
                days_mask: 127,
                ..first.clone()
            },
        ),
        (
            "debut",
            ClockSlotBranchDto {
                from_minute: 0,
                ..first.clone()
            },
        ),
        (
            "fin",
            ClockSlotBranchDto {
                to_minute: 1440,
                ..first.clone()
            },
        ),
        (
            "nature",
            ClockSlotBranchDto {
                kind: None,
                media_item_id: None,
                ..first.clone()
            },
        ),
        ("element", plays(first.clone(), JINGLE_B)),
        ("source", draws(first.clone(), 1)),
        (
            "libelle",
            ClockSlotBranchDto {
                label: Some("autre".to_owned()),
                ..first.clone()
            },
        ),
    ];
    for (what, changed) in changes {
        assert_eq!(lost_condition_cases(&sent, &with([changed, last.clone()])), Some(1), "{what}");
    }
    assert_eq!(
        lost_condition_cases(&sent, &with([otherwise(), otherwise()])),
        Some(1),
        "des cas vidés"
    );
    // A la forme pres : une source sans critere rendue pour un cas sans source, un libelle vide.
    let picks = with([draws(first.clone(), 2), last.clone()]);
    assert_eq!(lost_condition_cases(&picks, &picks), None);
    let empty = ClockSlotBranchDto {
        source: Some(PickSourceDto::default()),
        label: Some(" ".to_owned()),
        ..first
    };
    assert_eq!(lost_condition_cases(&sent, &with([empty, last])), None);
}

#[test]
fn a_slot_of_a_newer_kind_is_read_only_and_blocks_the_save() {
    let newer = ClockSlotKind::from_value(10);
    let mut stored = weekend();
    stored.slots[1] = clock_slot(30, 1, newer, "Venu d'ailleurs");
    let post = connect(true, vec![stored]);
    let slot = post.slot(1);
    assert!(slot.is_newer_kind() && !slot.is_editable());
    assert_eq!(
        (
            slot.kind_label(),
            slot.headline().as_str(),
            slot.source_text().as_str(),
            slot.kind_help()
        ),
        (
            "Créneau d'un type plus récent",
            "Venu d'ailleurs",
            "lecture seule : mettez ce poste à jour pour le modifier",
            clock_planner::NEWER_KIND_HELP
        )
    );
    slot.set_kind_choice(post.vm.choices.kinds.get(0));
    assert_eq!(slot.kind.get(), newer, "la nature ne se change pas depuis ce poste");
    post.slot(0).label.set("Jingle");
    post.save();
    post.assert_status(
        "Créneau 2 : créneau d'un type plus récent, que ce poste ne sait pas enregistrer : mettez ce poste à jour (rien n'a été envoyé)",
        true,
    );
    assert_eq!(post.vm.selected_slot_index(), 1);
    assert_eq!(post.sent(), 0);
}

#[test]
fn the_save_names_the_slot_and_the_case_that_is_not_complete() {
    let post = connect(true, vec![weekend()]);
    let vm = &post.vm;
    let first = post.slot(1).branches.get(0).unwrap();
    vm.set_selected_slot(vm.slots.get(0));
    let refused = |problem: &str| {
        post.save();
        post.assert_status(&format!("Créneau 2 (condition), cas 1 : {problem}"), true);
        assert_eq!(vm.selected_slot_index(), 1);
    };
    first.media_item_id.set(None);
    refused("choisissez un élément");
    first.set_is_pick(true);
    refused("choisissez une catégorie");
    first.set_is_nothing(true);
    let check = |checked: bool| {
        for day in &first.days {
            day.is_checked.set(checked);
        }
    };
    check(false);
    refused("cochez au moins un jour");
    first.days[0].is_checked.set(true);
    first.set_to_text(first.from_text());
    refused("la fin doit différer du début");
    first.set_is_all_day(true);
    check(true);
    refused("un cas valable tous les jours, toute la journée, ne peut être que le dernier (« Sinon »)");
    assert_eq!(post.sent(), 0);
    first.days[6].is_checked.set(false);
    post.save();
    post.assert_saved();
    assert_eq!(post.sent(), 1);
}
