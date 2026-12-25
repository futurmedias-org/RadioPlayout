//! Porte de `HourCompleteServiceTests.cs` : heure complete cote service (complements ADR-0011 / ADR-0020 du 2026-09-30), sur SQLite. « Générer » fait toutes les listes, les
//! ecrans d'abord, et la principale reserve leur place ; un ecran genere seul recalcule la duree des heures principales ; ecran sans evenement signale ; verrou de
//! generation ; generation automatique (horloge manuelle).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{NaiveTime, TimeDelta};
use radio_contracts::{
    CategoryRuleDto, ClockDto, ClockSlotDto, ClockSlotKind, DateTime, GenerationReportDto, IncidentDto, LogHourDto, ScheduleConflictKind,
    schedule_conflict_text,
};
use radio_server_core::scheduling::SchedulingError;
use radio_server_core::scheduling::auto_generation_service::{AutoGenerateSettings, AutoGenerationService};
use radio_server_core::scheduling::generation_lock::{self, GenerationLease, LockAttempt};
use radio_server_core::scheduling::log_generator::{FILL_EARLY_MS, FILL_LATE_MS, HOUR_MS};
use radio_server_core::scheduling::scheduling_service::{Author, GenerationOptions};
use radio_server_data::{LogEntryRow, MediaItem, ServerSettingRow, ServerSettingsStore, params};

use super::data::{paris, t0};
use super::library_station::{
    LibraryStation, MAIN, all_lists, clock, fill, fill_until, hours, ids, item, list_only, minutes, seeded, slot, source, week,
};
use crate::common::Clock;

/// Programmation type en petit : horloge principale par defaut, ecrans PUB15 (95 s) et PUB45 (80 s) sur toute la grille, evenements d'insertion.
struct Setup {
    st: LibraryStation,
    ad15: i32,
    ad45: i32,
}

impl Setup {
    async fn new() -> Self {
        Self::with_event(true).await
    }

    async fn with_event(ad45_event: bool) -> Self {
        let st = LibraryStation::with_spots().await;
        st.default_programming().await;
        let ad15 = st.ad_screen("PUB15", "Écran pub H15", 15, 95_000, true).await;
        let ad45 = st.ad_screen("PUB45", "Écran pub H45", 45, 80_000, ad45_event).await;
        Setup { st, ad15, ad45 }
    }

    /// Une horloge sur toute la grille de sa liste.
    async fn everywhere(&self, list: i32, code: &str, slots: Vec<ClockSlotDto>) {
        let svc = self.st.service();
        let dto = ClockDto {
            log_list_id: list,
            ..clock(self.st.id, code, code, slots)
        };
        let id = svc.save_clock(&dto, None).await.unwrap().id;
        svc.set_grid(self.st.id, &week(id, list)).await.unwrap();
    }

    fn auto(&self, clock: &Clock) -> (AutoGenerationService, Arc<Mutex<Vec<IncidentDto>>>) {
        let incidents = Arc::new(Mutex::new(Vec::new()));
        let into = incidents.clone();
        let auto = AutoGenerationService::new(self.st.id, "RADIO", paris(), self.st.db().clone(), self.st.service())
            .with_clock(clock.reader())
            .with_incidents(Arc::new(move |i| into.lock().unwrap().push(i)));
        (auto, incidents)
    }

    async fn set_auto(&self, days: i32, alert_days: i32) {
        let store = ServerSettingsStore::new(self.st.db());
        for (key, value) in [
            (ServerSettingsStore::auto_generate_days_key("RADIO"), days),
            (ServerSettingsStore::auto_generate_alert_days_key("RADIO"), alert_days),
        ] {
            store.set(&key, &value.to_string()).await.unwrap();
        }
    }
}

fn utc(day: u32, hour: u32, minute: u32, second: u32) -> DateTime {
    DateTime::utc(2026, 9, day, hour, minute, second)
}

fn by_list(report: &GenerationReportDto) -> Vec<(&str, i32)> {
    let lists = report.lists.as_ref().unwrap();
    lists.iter().map(|l| (l.code.as_str(), l.hours_generated)).collect()
}

fn has(hour: &LogHourDto, kind: ScheduleConflictKind) -> bool {
    hour.conflicts.iter().any(|c| c.kind == kind)
}

async fn attempt(st: &LibraryStation, holder: &str, now: DateTime) -> LockAttempt {
    generation_lock::try_acquire(st.db(), st.id, holder, now).await.unwrap()
}

async fn lock(st: &LibraryStation, holder: &str, now: DateTime) -> GenerationLease {
    match attempt(st, holder, now).await {
        LockAttempt::Taken(lease) => lease,
        LockAttempt::HeldBy(other) => panic!("verrou deja pris par {other}"),
    }
}

/// Toutes les listes, sans attendre un verrou pris.
fn impatient() -> GenerationOptions {
    GenerationOptions {
        all_lists: true,
        lock_wait: Some(Duration::ZERO),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn regenerating_a_screen_is_not_blocked_by_its_old_copies_in_the_main_hours() {
    // Un spot par heure, assez de spots pour tenir 4 h de separation : une regeneration tient les regles comme la premiere generation.
    let s = Setup::new().await;
    let mut db = s.st.context();
    let spots = db.query::<MediaItem>().filter("`CategoryId` = ?", params![s.st.spots]);
    let spots: Vec<i64> = spots.order_by("`Id`").columns("`Id`").await.unwrap();
    let extra = db
        .query::<MediaItem>()
        .filter("`CategoryId` = ? AND `Id` > ?", params![s.st.spots, spots[7]]);
    extra.update("`IsEnabled` = 0", params![]).await.unwrap();
    let rule = CategoryRuleDto {
        category_id: s.st.spots,
        title_separation_min: Some(180),
        artist_separation_min: Some(0),
        track_separation_min: Some(240),
        max_penalty: Some(0),
        ..Default::default()
    };
    s.st.service().save_category_rule(&rule).await.unwrap();
    // Plus qu'un ecran avec des spots, un seul par heure : seule la copie de cet ecran peut le gener.
    let spot = ClockSlotDto {
        source: source(s.st.spots),
        ..slot(0, ClockSlotKind::Pick, "Spot")
    };
    s.everywhere(s.ad15, "E1", vec![spot]).await;
    s.everywhere(s.ad45, "E2", vec![item(0, "Jingle", s.st.jingle)]).await;
    // Heure principale qui integre l'ecran : ses lignes y sont copiees.
    let screen = ClockSlotDto {
        log_list_id: Some(s.ad15),
        ..slot(1, ClockSlotKind::ListInsert, "Écran")
    };
    let music = || source(s.st.music);
    let main = vec![fill_until(0, "Bloc 1", music(), 870_000), screen, fill(2, "Bloc 2", music())];
    s.everywhere(MAIN, "MAINE", main).await;

    let relaxed = async || {
        let all = s.st.service().hours(s.st.id, t0(), t0() + hours(48), false, s.ad15).await.unwrap();
        assert_eq!(all.len(), 48);
        all.iter().filter(|h| has(h, ScheduleConflictKind::RuleRelaxed)).count()
    };
    s.st.generate(t0(), 48, &all_lists(5)).await;
    assert_eq!(relaxed().await, 0, "huit spots tiennent quatre heures de separation");
    let copies = db.query::<LogEntryRow>().filter("`ScreenListId` = ?", params![s.ad15]);
    assert!(copies.any().await.unwrap(), "les heures principales integrent l'ecran");

    s.st.generate(t0(), 48, &all_lists(6)).await;
    assert_eq!(
        relaxed().await,
        0,
        "les anciennes copies de l'ecran vont etre remplacees : elles ne comptent pas"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn generating_a_period_makes_the_screens_first_and_the_main_hours_reserve_them() {
    let s = Setup::new().await;
    let report = s.st.generate(t0(), 3, &all_lists(5)).await;
    assert_eq!(by_list(&report), [("MAIN", 3), ("PUB15", 3), ("PUB45", 3)]);
    assert_eq!(report.hours_generated, 9);
    let text = schedule_conflict_text::describe(&report);
    let expected = "9 heures générées (Liste principale 3 · Écran pub H15 3 · Écran pub H45 3)";
    assert!(text.starts_with(expected), "{text}");

    let main = s.st.hours_of(MAIN, t0(), 3).await;
    let (p15, p45) = (s.st.hours_of(s.ad15, t0(), 3).await, s.st.hours_of(s.ad45, t0(), 3).await);
    for k in 0..3 {
        let screens = p15[k].planned_ms + p45[k].planned_ms;
        assert!(
            (150_000..=200_000).contains(&screens),
            "deux ecrans de 95 s et 80 s environ : {screens}"
        );
        assert_eq!(
            main[k].screens_ms, screens,
            "la principale reserve la duree planifiee des ecrans de la meme heure, generes juste avant"
        );
        assert_sixty_minutes(&main[k]);
        assert_eq!(main[k].planned_ms, main[k].delta_ms + HOUR_MS);
        assert!(!has(&main[k], ScheduleConflictKind::ScreenNotInserted));
    }
}

/// 60:00 au total, ecrans compris.
fn assert_sixty_minutes(hour: &LogHourDto) {
    assert!(
        (-FILL_EARLY_MS..=FILL_LATE_MS).contains(&hour.delta_ms.into()),
        "ecart {}",
        hour.delta_ms
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn main_hours_reserve_list_targets_until_screens_exist_and_a_screen_generated_alone_retimes_them() {
    let s = Setup::new().await;
    assert_eq!(s.st.generate(t0(), 2, &seeded(3)).await.hours_generated, 2);
    let before = s.st.hours_of(MAIN, t0(), 2).await;
    assert!(
        before.iter().all(|h| h.screens_ms == 95_000 + 80_000),
        "ecrans pas encore generes : la duree cible de chaque liste inseree a cette heure"
    );

    // L'ecran seul : les heures principales gardent leurs lignes et recalculent leur duree avec la duree planifiee de PUB15.
    s.st.generate(t0(), 2, &list_only(3, s.ad15)).await;
    let p15 = s.st.hours_of(s.ad15, t0(), 2).await;
    let after = s.st.hours_of(MAIN, t0(), 2).await;
    for ((before, after), p15) in before.iter().zip(&after).zip(&p15) {
        assert_eq!(after.screens_ms, p15.planned_ms + 80_000);
        assert_eq!(ids(&after.entries), ids(&before.entries), "lignes inchangees");
        assert_eq!(after.version, before.version, "un recalcul de duree n'est pas une edition");
        assert_eq!(after.planned_ms, after.delta_ms + HOUR_MS, "duree et ecart recalcules ensemble");
        assert!(
            (after.delta_ms - before.delta_ms).abs() <= (p15.planned_ms - 95_000).abs(),
            "l'ecart bouge au plus de la difference entre l'ecran genere et sa duree cible"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_screen_without_insertion_event_is_not_reserved_and_the_main_hour_says_so() {
    let s = Setup::with_event(false).await;
    s.st.generate(t0(), 1, &all_lists(9)).await;
    let main = s.st.hour(t0()).await;
    assert_eq!(
        main.screens_ms,
        s.st.hour_of(s.ad15, t0()).await.planned_ms,
        "PUB45 n'est insere par aucun evenement : sa place n'est pas reservee"
    );
    let said: Vec<_> = main
        .conflicts
        .iter()
        .filter(|c| c.kind == ScheduleConflictKind::ScreenNotInserted)
        .collect();
    assert_eq!(said.len(), 1);
    assert!(said[0].message.contains("Écran pub H45"));
    assert_eq!(schedule_conflict_text::label(said[0].kind, said[0].severity), "Écran non inséré");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_generation_is_refused_while_the_lock_is_held() {
    let s = Setup::new().await;
    let svc = s.st.service();
    let lease = lock(&s.st, "génération automatique", DateTime::utc_now()).await;
    match svc.generate(s.st.id, t0(), t0() + hours(1), &impatient()).await {
        Err(SchedulingError::GenerationBusy(text)) => assert!(text.contains("génération automatique"), "{text}"),
        other => panic!("generation refusee attendue, recu {other:?}"),
    }
    match attempt(&s.st, "poste", DateTime::utc_now()).await {
        LockAttempt::HeldBy(holder) => assert!(holder.starts_with("génération automatique"), "{holder}"),
        LockAttempt::Taken(_) => panic!("le verrou est tenu"),
    }
    lease.release().await;
    assert_eq!(s.st.generate(t0(), 1, &impatient()).await.hours_generated, 3);
    let mut db = s.st.context();
    let left = db
        .query::<ServerSettingRow>()
        .filter("`Key` = ?", params![generation_lock::key(s.st.id)]);
    assert!(!left.any().await.unwrap(), "le verrou est rendu apres la generation");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_lock_is_taken_over() {
    let st = LibraryStation::new().await;
    let long_ago = DateTime::utc_now() - generation_lock::LEASE - minutes(1);
    let _stopped = lock(&st, "processus arrete", long_ago).await;
    // Un bail expire (processus arrete en pleine generation) est repris.
    lock(&st, "génération automatique", DateTime::utc_now()).await.release().await;
}

// ------------------------------------------------------------------ generation automatique

#[tokio::test(flavor = "multi_thread")]
async fn auto_generation_catches_up_at_startup_runs_at_half_past_three_keeps_existing_hours_and_raises_a_horizon_incident() {
    let s = Setup::new().await;
    s.set_auto(2, 7).await;
    let start = utc(21, 10, 5, 0); // lundi 12:05 a Paris
    let clock = Clock::at(start);
    let (auto, incidents) = s.auto(&clock);
    let tick_at = async |at: DateTime| {
        clock.advance(at - clock.now());
        auto.tick().await.unwrap();
        auto.runs()
    };
    let programming = || -> Vec<String> {
        let all = incidents.lock().unwrap();
        all.iter()
            .filter(|i| i.kind == "programmation")
            .map(|i| i.message.clone())
            .collect()
    };

    // Demarrage : rien de planifie (horizon 0 < 2 jours) → rattrapage tout de suite, toutes les listes, de 13:00 a la fin du mercredi 23.
    let runs = tick_at(start).await;
    assert_eq!(runs.len(), 1);
    let first = &runs[0];
    assert_eq!((first.reason.as_str(), &first.error), ("rattrapage au démarrage", &None));
    assert_eq!(first.from_utc, utc(21, 11, 0, 0));
    assert_eq!(first.to_utc, utc(23, 22, 0, 0), "fin de J+2 a minuit, heure de Paris");
    let report = first.report.as_ref().unwrap();
    assert_eq!(by_list(report), [("MAIN", 59), ("PUB15", 59), ("PUB45", 59)]);
    assert_eq!(first.horizon_utc, Some(first.to_utc));
    let said = programming();
    assert_eq!(said.len(), 1);
    assert!(
        said[0].contains("Programmation planifiée jusqu'au jeu. 24/09 à 00:00") && said[0].contains("seuil 7 j"),
        "{}",
        said[0]
    );

    // Une heure retouchee a la main le mercredi : la generation de la nuit ne l'ecrase pas.
    let wednesday = utc(23, 8, 0, 0);
    let line = s.st.hour(wednesday).await.entries[2].id;
    let by = Author::default();
    let edited = s.st.service().remove_entry(s.st.id, line, by, None).await.unwrap();

    // Nuit suivante : rien a 03:29, passage a 03:30 (heure de Paris), le jeudi 24 est genere ; un seul incident d'horizon par jour.
    assert_eq!(tick_at(utc(22, 1, 29, 0)).await.len(), 1, "pas avant 03:30");
    let runs = tick_at(utc(22, 1, 30, 5)).await;
    assert_eq!(runs.len(), 2);
    let night = &runs[1];
    assert_eq!(night.reason, "génération de la nuit");
    assert_eq!(night.to_utc, utc(24, 22, 0, 0));
    assert_eq!(
        by_list(night.report.as_ref().unwrap())[0],
        ("MAIN", 24),
        "seul le jeudi manquait : les heures existantes ne sont pas touchees"
    );
    let kept = s.st.hour(wednesday).await;
    assert_eq!((ids(&kept.entries), kept.version), (ids(&edited.entries), edited.version));
    assert_eq!(
        programming().len(),
        2,
        "un incident d'horizon par jour tant qu'il est sous le seuil"
    );

    // Meme jour : aucun second passage.
    assert_eq!(tick_at(utc(22, 2, 30, 0)).await.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_generation_does_not_catch_up_when_the_horizon_is_long_enough_and_stays_quiet_above_the_alert() {
    let s = Setup::new().await;
    s.set_auto(1, 1).await;
    let (hour, now) = (utc(21, 10, 0, 0), utc(21, 10, 5, 0));
    let end = now + TimeDelta::days(2);
    s.st.service().generate(s.st.id, hour, end, &seeded(1)).await.unwrap();
    let (auto, incidents) = s.auto(&Clock::at(now));
    auto.tick().await.unwrap();
    assert!(auto.runs().is_empty(), "horizon de 2 jours pour 1 jour demande : pas de rattrapage");
    assert!(incidents.lock().unwrap().is_empty());
    let horizon = auto.horizon(now, 5).await.unwrap();
    assert_eq!(horizon, utc(23, 11, 0, 0), "fin de la derniere heure planifiee sans trou");
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_generation_that_finds_the_lock_taken_raises_an_incident_and_retries_later() {
    let s = Setup::new().await;
    s.set_auto(1, 0).await;
    let clock = Clock::at(utc(21, 1, 0, 0)); // 03:00 a Paris
    let (auto, incidents) = s.auto(&clock);
    let lease = lock(&s.st, "julie (10.0.0.12)", DateTime::utc_now()).await;

    auto.tick().await.unwrap(); // demarrage : horizon 0, rattrapage... mais une generation manuelle tient le verrou
    let runs = auto.runs();
    assert_eq!(runs.len(), 1);
    assert!(runs[0].error.as_ref().unwrap().contains("julie (10.0.0.12)"));
    let said: Vec<String> = incidents.lock().unwrap().iter().map(|i| i.message.clone()).collect();
    assert_eq!(said.len(), 1);
    let expected = "Génération automatique de la programmation impossible (rattrapage au démarrage)";
    assert!(said[0].starts_with(expected), "{}", said[0]);

    clock.advance(minutes(5));
    auto.tick().await.unwrap();
    assert_eq!(auto.runs().len(), 1, "nouvel essai seulement apres le delai");

    lease.release().await;
    clock.advance(AutoGenerationService::RETRY_DELAY);
    auto.tick().await.unwrap();
    let runs = auto.runs();
    assert_eq!(runs.len(), 2);
    assert_eq!((runs[1].reason.as_str(), &runs[1].error), ("nouvel essai (2)", &None));
    assert!(runs[1].report.as_ref().unwrap().hours_generated > 0);
    assert_eq!(
        incidents.lock().unwrap().len(),
        1,
        "un seul incident pour l'echec, aucun d'horizon (seuil 0)"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_generation_settings_are_read_hot_with_defaults() {
    let s = Setup::new().await;
    let store = ServerSettingsStore::new(s.st.db());
    let at = |hour, minute| NaiveTime::from_hms_opt(hour, minute, 0).unwrap();
    let read = async || AutoGenerateSettings::read(&store, "RADIO").await.unwrap();
    let defaults = AutoGenerateSettings {
        enabled: true,
        at: at(3, 30),
        days: 14,
        alert_days: 7,
    };
    assert_eq!(AutoGenerateSettings::default(), defaults);
    assert_eq!(read().await, defaults);
    for (key, value) in [
        (ServerSettingsStore::auto_generate_enabled_key("RADIO"), "off"),
        (ServerSettingsStore::auto_generate_time_key("RADIO"), "4h15"),
        (ServerSettingsStore::auto_generate_days_key("RADIO"), "21"),
        (ServerSettingsStore::auto_generate_alert_days_key("RADIO"), "illisible"),
    ] {
        store.set(&key, value).await.unwrap();
    }
    let settings = read().await;
    let expected = AutoGenerateSettings {
        enabled: false,
        at: at(4, 15),
        days: 21,
        alert_days: 7,
    };
    assert_eq!(settings, expected);
    assert_eq!(settings.describe(), "désactivée");

    let (auto, _) = s.auto(&Clock::at(utc(21, 10, 0, 0)));
    auto.tick().await.unwrap();
    assert!(auto.runs().is_empty(), "desactivee : ni rattrapage ni passage");
}
