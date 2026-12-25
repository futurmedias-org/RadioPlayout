//! Porte de `ScreensInHourServiceTests.cs` : ecrans dans l'heure cote service (complement ADR-0011 du 2026-09-30), sur SQLite. Generer toutes les listes recopie les ecrans
//! dans les heures principales et marque leurs heures integrees ; une liste sans creneau Ecran passe par son evenement ; un ecran regenere ou edite seul met sa copie a jour ;
//! ses lignes se modifient dans sa liste ; le chargeur les amene avec leur groupe et charge l'heure de l'ecran. Les deux tests `Clock_screens_…` sont avec la mise en place
//! des creneaux (`tests/migration/screen_slot_converter.rs`).

mod air;
mod edits;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::{Days, TimeDelta};
use radio_automation::{DateTimeSpans as _, EntryRef, EntryStatus, EntryTiming, PlaylistEntry, playlist_dto_mapping};
use radio_contracts::{
    AdCampaignDto, AdCampaignSlotDto, ClockDto, ClockSlotDto, ClockSlotKind, DateTime, ItemKind, LogEntryDto, LogHourDto, LogListDto,
    PickSourceDto, ScheduleConflictKind, media_delete_rules,
};
use radio_server_core::CoreError;
use radio_server_core::scheduling::log_generator::{FILL_EARLY_MS, FILL_LATE_MS, HOUR_MS};
use radio_server_core::scheduling::log_loader::{LoaderPlaylist, RegenerateRequest};
use radio_server_core::scheduling::scheduling_service::Author;
use radio_server_core::scheduling::screen_reservation::screen_integration::INTEGRATED_STATE;
use radio_server_core::scheduling::{SchedulingError, SchedulingService};
use radio_server_data::{LogEntryRow, MediaItem, params};
use radio_server_encoders::UtcNow;

use super::data::{paris, t0};
use super::library_station::{
    LibraryStation, MAIN, all_lists, clock, core, fill, fill_until, hours, ids, item, list_only, marker, media_ids, minutes, slot, source,
    week,
};
use crate::common::{invalid, refused, sql};

const H15: &str = "Ecran pub H15";
const H45: &str = "Ecran pub H45";

/// Une station type en petit : ecrans PUB15 (95 s) et PUB45 (80 s) generes par leur horloge sur toute la grille, evenements qui les inserent actifs, horloge principale avec
/// deux creneaux Ecran a 15:00 et 45:00 en heure fixe (ou seulement PUB15).
struct Station {
    st: LibraryStation,
    svc: SchedulingService,
    id: i32,
    pub15: i32,
    pub45: i32,
    main_clock: i32,
}

impl Station {
    async fn new() -> Self {
        Self::with_slots(true).await
    }

    /// La station, avec `n` heures generees dans toutes les listes.
    async fn generated(n: i64, seed: i32) -> Self {
        let s = Self::new().await;
        s.st.generate(t0(), n, &all_lists(seed)).await;
        s
    }

    async fn with_slots(pub45_slot: bool) -> Self {
        let st = LibraryStation::with_spots().await;
        let pub15 = st.ad_screen("PUB15", H15, 15, 95_000, true).await;
        let pub45 = st.ad_screen("PUB45", H45, 45, 80_000, true).await;
        let screen = |position, name, offset_ms, list| ClockSlotDto {
            offset_ms,
            timing: 1,
            log_list_id: Some(list),
            ..slot(position, ClockSlotKind::ListInsert, name)
        };
        let music = || source(st.music);
        let mut slots = vec![
            item(0, "TOP HORAIRE", st.jingle),
            fill_until(1, "Bloc 1", music(), 870_000),
            screen(2, H15, 900_000, pub15),
            item(3, "JINGLE COURT", st.jingle),
            fill_until(4, "Bloc 2", music(), 2_660_000),
        ];
        if pub45_slot {
            slots.push(screen(5, H45, 2_700_000, pub45));
        }
        slots.extend([
            item(6, "JINGLE COURT", st.jingle),
            fill(7, "Bloc 3", music()),
            marker(8, 3_600_000, 1),
        ]);
        let svc = st.service();
        let main = clock(st.id, "FLUX_GENERAL_SANS_INFO", "FLUX - General sans info", slots);
        let main_clock = svc.save_clock(&main, None).await.unwrap().id;
        svc.set_grid(st.id, &week(main_clock, MAIN)).await.unwrap();
        Station {
            id: st.id,
            svc,
            st,
            pub15,
            pub45,
            main_clock,
        }
    }

    async fn hour(&self, hour: DateTime) -> LogHourDto {
        self.st.hour(hour).await
    }

    async fn state_of(&self, list: i32, hour: DateTime) -> i32 {
        self.st.hour_of(list, hour).await.state
    }

    /// Les lignes en base des copies d'un ecran dans une heure principale.
    async fn copies(&self, list: i32, hour: DateTime) -> Vec<LogEntryRow> {
        let mut rows = self.st.rows_of(MAIN, hour).await;
        rows.retain(|r| r.screen_list_id == Some(list));
        rows
    }

    /// L'horloge principale enregistree.
    async fn main_clock(&self) -> ClockDto {
        let clocks = self.svc.clocks(self.id).await.unwrap();
        clocks.into_iter().find(|c| c.id == self.main_clock).unwrap()
    }

    /// Le chargement automatique, `now` a dix minutes de l'heure.
    async fn load(&self, store: &Arc<dyn LoaderPlaylist>, now: DateTime) -> usize {
        self.st.load_due(&self.st.loader(), store, now, minutes(20)).await
    }

    /// Une campagne sur le premier spot, reservee le lundi a 13 h (heure de Paris) dans l'ecran de :15.
    async fn campaign(&self) -> i32 {
        let monday = t0().in_zone(paris()).date();
        let mut db = self.st.context();
        let spots = db.query::<MediaItem>().filter("`Kind` = ?", params![ItemKind::Ad.value()]);
        let campaign = AdCampaignDto {
            station_id: self.id,
            name: "Garage".into(),
            media_item_id: spots.order_by("`Id`").column("`Id`").await.unwrap().unwrap(),
            start_date: monday,
            end_date: monday + Days::new(6),
            priority: 5,
            is_active: true,
            slots: vec![AdCampaignSlotDto {
                day_of_week: 1,
                hour: 13,
                log_list_id: self.pub15,
                ..Default::default()
            }],
            ..Default::default()
        };
        self.svc.save_campaign(&campaign).await.unwrap().id
    }

    /// Passages reserves d'une campagne sur les trois premieres heures.
    async fn booked(&self, campaign: i32) -> i32 {
        let report = self.svc.campaign_report(self.id, campaign, t0(), t0() + hours(3)).await;
        report.unwrap().booked
    }

    /// Les lignes des heures principales autres que `hour`, sur trois heures.
    async fn other_hours(&self, hour: DateTime) -> Vec<Vec<i64>> {
        let all = self.st.hours_of(MAIN, t0(), 3).await;
        all.iter().filter(|h| h.hour_start_utc != hour).map(|h| ids(&h.entries)).collect()
    }

    async fn remove_line(&self, hour: DateTime, list: i32, entry: i64, now: DateTime) -> Result<LogHourDto, SchedulingError> {
        let by = Author::new("steven", Some("poste-1"));
        let done = self.svc.remove_screen_line_from_hour(self.id, hour, list, entry, now, by).await;
        done.map(|d| d.hour)
    }

    /// Chaque ligne d'ecran chargee est reliee a une ligne de playlist du meme element (facturation : as-run → liste de l'ecran).
    async fn assert_links(&self, store: &Arc<dyn LoaderPlaylist>, list: i32, hour: DateTime) {
        let by_id: HashMap<i64, Option<i64>> = snapshot(store).iter().map(|e| (e.id, e.media_item_id)).collect();
        let rows = self.st.rows_of(list, hour).await;
        assert!(!rows.is_empty());
        let mut seen = HashSet::new();
        for row in rows {
            let id = row
                .playlist_entry_id
                .expect("la ligne de l'ecran est reliee a sa ligne de playlist");
            assert_eq!(by_id[&id], row.media_item_id, "« {} » reliee a la ligne du meme element", row.title);
            assert!(seen.insert(id), "deux lignes reliees a la meme ligne de playlist");
        }
    }
}

fn snapshot(store: &Arc<dyn LoaderPlaylist>) -> Vec<PlaylistEntry> {
    store.playlist().snapshot()
}

fn of_screen(hour: &LogHourDto, list: i32) -> Vec<LogEntryDto> {
    let copies = hour.entries.iter().filter(|e| e.screen_list_id == Some(list));
    copies.cloned().collect()
}

fn position(entries: &[LogEntryDto], list: i32) -> usize {
    entries.iter().position(|e| e.screen_list_id == Some(list)).unwrap()
}

fn row_media(rows: &[LogEntryRow]) -> Vec<Option<i64>> {
    rows.iter().map(|r| r.media_item_id).collect()
}

fn row_ids(rows: &[LogEntryRow]) -> Vec<i64> {
    rows.iter().map(|r| r.id).collect()
}

fn links(rows: &[LogEntryRow]) -> Vec<Option<i64>> {
    rows.iter().map(|r| r.playlist_entry_id).collect()
}

fn anonymous() -> Author<'static> {
    Author::default()
}

/// 60:00 au total, lignes d'ecran comprises.
fn assert_sixty_minutes(hour: &LogHourDto) {
    assert!(
        (-FILL_EARLY_MS..=FILL_LATE_MS).contains(&hour.delta_ms.into()),
        "ecart {}",
        hour.delta_ms
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn generating_all_lists_integrates_both_screens_marks_their_hours_and_totals_sixty_minutes() {
    let s = Station::new().await;
    let report = s.st.generate(t0(), 3, &all_lists(5)).await;
    let codes: Vec<&str> = report.lists.as_ref().unwrap().iter().map(|l| l.code.as_str()).collect();
    assert_eq!(codes, ["MAIN", "PUB15", "PUB45"]);

    let main = s.st.hours_of(MAIN, t0(), 3).await;
    let (p15, p45) = (s.st.hours_of(s.pub15, t0(), 3).await, s.st.hours_of(s.pub45, t0(), 3).await);
    for (k, h) in main.iter().enumerate() {
        let titles = |entries: &[LogEntryDto]| -> Vec<_> { entries.iter().map(|e| (e.media_item_id, e.title.clone())).collect() };
        let copy = of_screen(h, s.pub15);
        assert_eq!(titles(&copy), titles(&p15[k].entries), "les lignes de l'ecran H15, dans l'ordre");
        assert!(copy.iter().all(|e| e.screen_name.as_deref() == Some(H15)));
        assert_eq!(titles(&of_screen(h, s.pub45)), titles(&p45[k].entries));
        assert_eq!(copy[0].timing, 1);
        assert_eq!(
            copy[0].scheduled_at_utc,
            h.hour_start_utc + minutes(15),
            "l'ecran a heure fixe part a 15:00"
        );
        assert_eq!(
            h.screens_ms, 0,
            "les deux ecrans sont dans l'heure : rien a reserver pour leurs evenements"
        );
        assert_sixty_minutes(h);
        let unwanted = [
            ScheduleConflictKind::ScreenNotInserted,
            ScheduleConflictKind::ScreenMissing,
            ScheduleConflictKind::MarkerGap,
        ];
        assert!(h.conflicts.iter().all(|c| !unwanted.contains(&c.kind)));
        assert_eq!(
            [p15[k].state, p45[k].state],
            [INTEGRATED_STATE; 2],
            "l'heure de l'ecran est marquee integree : son evenement ne l'insere pas"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_without_screen_slot_still_goes_through_its_event() {
    let s = Station::with_slots(false).await;
    s.st.generate(t0(), 2, &all_lists(8)).await;
    let main = s.st.hours_of(MAIN, t0(), 2).await;
    let p45 = s.st.hours_of(s.pub45, t0(), 2).await;
    for (h, p45) in main.iter().zip(&p45) {
        assert!(!of_screen(h, s.pub15).is_empty());
        assert!(of_screen(h, s.pub45).is_empty());
        assert_eq!(
            h.screens_ms, p45.planned_ms,
            "PUB45 garde sa reservation : son evenement l'insere, comme avant"
        );
        assert_sixty_minutes(h);
        assert_eq!(p45.state, 0, "pas integree : l'evenement de :45 l'insere");
        assert_eq!(s.state_of(s.pub15, h.hour_start_utc).await, INTEGRATED_STATE);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_screen_regenerated_or_edited_alone_updates_its_copy_in_the_main_hour() {
    let s = Station::generated(2, 3).await;
    let others = |h: &LogHourDto| -> Vec<i64> { h.entries.iter().filter(|e| e.screen_list_id.is_none()).map(|e| e.id).collect() };
    let before = s.hour(t0()).await;

    // L'ecran seul avec une autre graine : il change, la copie de l'heure principale suit ; l'heure reste integree.
    s.st.generate(t0(), 2, &list_only(99, s.pub15)).await;
    let screen = s.st.hour_of(s.pub15, t0()).await;
    let after = s.hour(t0()).await;
    let copy = of_screen(&after, s.pub15);
    assert_eq!(media_ids(&copy), media_ids(&screen.entries), "la copie suit l'ecran regenere");
    assert_eq!(others(&after), others(&before), "les autres lignes ne bougent pas");
    assert_eq!(after.version, before.version, "ce n'est pas une edition de l'heure principale");
    assert_eq!(copy[0].scheduled_at_utc, t0() + minutes(15), "l'heure fixe du creneau est gardee");
    assert_eq!(
        screen.state, INTEGRATED_STATE,
        "l'ecran regenere reste integre : son evenement ne le double pas"
    );
    assert_eq!(after.delta_ms, after.planned_ms - HOUR_MS);

    // Edition de l'ecran (ligne retiree) : la copie perd la meme ligne.
    let line = screen.entries[1].id;
    s.svc.remove_entry(s.id, line, anonymous(), None).await.unwrap();
    assert_eq!(of_screen(&s.hour(t0()).await, s.pub15).len(), screen.entries.len() - 1);
    assert_eq!(s.state_of(s.pub15, t0()).await, INTEGRATED_STATE);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_main_hour_regenerated_without_screen_slot_releases_the_screen_to_its_event() {
    let s = Station::generated(1, 4).await;
    assert_eq!(s.state_of(s.pub45, t0()).await, INTEGRATED_STATE);
    let mut clock = s.main_clock().await;
    clock.slots.retain(|slot| slot.log_list_id != Some(s.pub45));
    s.svc.save_clock(&clock, None).await.unwrap();

    s.st.generate(t0(), 1, &list_only(4, MAIN)).await;
    assert_eq!(
        s.state_of(s.pub45, t0()).await,
        0,
        "l'horloge n'integre plus PUB45 : son evenement l'insere de nouveau"
    );
    assert_eq!(s.state_of(s.pub15, t0()).await, INTEGRATED_STATE);
    let main = s.hour(t0()).await;
    assert!(of_screen(&main, s.pub45).is_empty());
    assert!(main.screens_ms > 0, "PUB45 est reserve de nouveau");
}

#[tokio::test(flavor = "multi_thread")]
async fn screen_lines_are_edited_in_the_screen_list_and_the_main_hour_stays_consistent() {
    let s = Station::generated(1, 6).await;
    let main = s.hour(t0()).await.entries;
    let first = position(&main, s.pub15);
    let refusal = refused(core(s.svc.replace_entry(s.id, main[first].id, None, None, anonymous(), None).await));
    assert!(refusal.contains(H15) && refusal.contains("liste de l'écran"), "{refusal}");
    refused(core(s.svc.remove_entry(s.id, main[first].id, anonymous(), None).await));

    // Insertion au milieu de l'ecran : ramenee apres lui (le groupe reste d'un seul tenant).
    let mut db = s.st.context();
    let songs = db.query::<MediaItem>().filter("`Kind` = ?", params![ItemKind::Music.value()]);
    let song: i64 = songs.order_by("`Id` DESC").column("`Id`").await.unwrap().unwrap();
    let inside = first as i32 + 2;
    let edited = s.svc.insert_entry(s.id, t0(), inside, song, MAIN, anonymous(), None).await.unwrap();
    let (first, end) = block_of(&edited.entries, s.pub15);
    assert_eq!(of_screen(&edited, s.pub15).len(), end - first, "le groupe de l'ecran reste contigu");
    assert_eq!(
        edited.entries[end].media_item_id,
        Some(song),
        "l'element insere passe juste apres l'ecran"
    );

    // Import d'un fichier dans l'heure principale : plus de copie, l'ecran repasse par son evenement.
    let xml = s.svc.export_hour(s.id, t0(), "xml", MAIN).await.unwrap();
    s.svc.import_hour(s.id, t0(), &xml, MAIN, anonymous()).await.unwrap();
    assert_eq!(
        s.state_of(s.pub15, t0()).await,
        0,
        "l'heure importee ne porte plus l'ecran : il n'est plus integre"
    );
}

/// Debut et fin (exclue) du bloc d'un ecran.
fn block_of(entries: &[LogEntryDto], list: i32) -> (usize, usize) {
    radio_contracts::screen_blocks::range(entries, position(entries, list), |e| e.screen_list_id)
}

#[tokio::test(flavor = "multi_thread")]
async fn log_loader_brings_the_screen_lines_with_their_group_and_loads_the_screen_hour() {
    let s = Station::generated(2, 2).await;
    let store = s.st.store();
    s.load(&store, t0() - minutes(10)).await;
    let screen: Vec<PlaylistEntry> = snapshot(&store).into_iter().filter(|e| e.screen.as_deref() == Some(H15)).collect();
    let own = s.st.hour_of(s.pub15, t0()).await;
    assert_eq!(
        screen.len(),
        own.entries.len(),
        "les lignes de l'ecran arrivent avec l'heure, a l'avance"
    );
    let noted = |e: &PlaylistEntry| e.note.as_deref() == Some("PUB15") && e.log_hour_utc == Some(t0());
    assert!(
        screen.iter().all(noted),
        "note = code de la liste (reporting), heure de log d'origine"
    );
    assert_eq!(
        (screen[0].timing, screen[0].fixed_time_utc),
        (EntryTiming::Hard, Some(t0() + minutes(15)))
    );
    let dto = playlist_dto_mapping::to_dto(&screen[0]);
    assert_eq!(dto.screen.as_deref(), Some(H15), "contrat 1.5 : le poste groupe les lignes");

    assert_eq!(own.state, 1, "l'heure de l'ecran est chargee avec l'heure principale");
    let lines: Vec<Option<i64>> = screen.iter().map(|e| Some(e.id)).collect();
    assert_eq!(
        links(&s.st.rows_of(s.pub15, t0()).await),
        lines,
        "chaque ligne de l'ecran est reliee a sa ligne de playlist (as-run → liste d'origine)"
    );
    let again = s.st.generate(t0(), 1, &list_only(7, s.pub15)).await;
    assert_eq!(again.hours_skipped, 1, "l'ecran charge est verrouille");
}

/// « Régénérer la suite » d'une heure chargee avec ses deux ecrans encore a venir : ils sont recopies une fois chacun dans la suite, a leur heure fixe, et les lignes de leur
/// liste sont reliees aux NOUVELLES lignes de playlist (as-run → liste d'origine), heures d'ecran chargees.
#[tokio::test(flavor = "multi_thread")]
async fn regenerating_the_rest_of_a_loaded_hour_copies_its_screens_again_and_links_them_to_the_new_playlist_lines() {
    let s = Station::generated(2, 2).await;
    let store = s.st.store();
    let loader = s.st.loader().with_scheduling(s.svc.clone());
    s.st.load_due(&loader, &store, t0() - minutes(10), minutes(20)).await;
    let old: Vec<i64> = snapshot(&store).iter().filter(|e| e.screen.is_some()).map(|e| e.id).collect();
    assert!(!old.is_empty());

    // L'antenne a joue le top et deux titres, joue le troisieme depuis 30 s.
    let now = store.playlist().mutate(|list| {
        let hour: Vec<EntryRef> = list.iter().filter(|e| e.log_hour_utc() == Some(t0())).cloned().collect();
        for line in &hour[..3] {
            line.update(|e| {
                (e.status, e.started_at_utc) = (EntryStatus::Played, e.scheduled_at_utc);
                e.ended_at_utc = e.scheduled_at_utc.map(|at| at.plus(e.air_length()));
            });
        }
        hour[3].update(|e| {
            (e.status, e.started_at_utc) = (EntryStatus::Playing, e.scheduled_at_utc);
            e.scheduled_at_utc.unwrap() + TimeDelta::seconds(30)
        })
    });

    let clock: UtcNow = Arc::new(move || now);
    let request = RegenerateRequest {
        confirmed: true,
        requested_by: Some("steven".into()),
        ..Default::default()
    };
    let done = loader.regenerate_loaded_hour(s.id, &store, t0(), &clock, &request).await.unwrap();
    assert!(done.applied, "{:?}", done.refusal);
    let replaced: Vec<i64> = done.replaced.iter().filter_map(|r| r.playlist_entry_id).collect();
    assert!(old.iter().all(|id| replaced.contains(id)), "les deux ecrans sont dans la suite");
    let snap = snapshot(&store);
    assert!(snap.iter().all(|e| !old.contains(&e.id)));
    for (list, label, minute) in [(s.pub15, H15, 15), (s.pub45, H45, 45)] {
        let copies: Vec<&PlaylistEntry> = snap.iter().filter(|e| e.screen.as_deref() == Some(label)).collect();
        let own = s.st.hour_of(list, t0()).await;
        assert_eq!(copies.len(), own.entries.len(), "{label} recopie une fois, en entier");
        assert_eq!(copies[0].timing, EntryTiming::Hard, "l'ecran garde son heure fixe, encore a venir");
        assert_eq!(copies[0].fixed_time_utc, Some(t0() + minutes(minute)));
        assert_eq!(own.state, 1, "l'heure de l'ecran reste chargee");
        let lines: Vec<Option<i64>> = copies.iter().map(|e| Some(e.id)).collect();
        assert_eq!(
            links(&s.st.rows_of(list, t0()).await),
            lines,
            "chaque ligne de {label} suit sa nouvelle copie"
        );
    }
    let mut main = s.st.rows_of(MAIN, t0()).await;
    main.retain(|r| r.screen_list_id.is_some());
    let on_screen = |id: i64| snap.iter().any(|e| e.id == id && e.screen.is_some());
    assert!(
        main.iter().all(|r| r.playlist_entry_id.is_some_and(on_screen)),
        "le log de l'heure suit les nouvelles copies"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn clock_validation_refuses_a_screen_slot_without_list_elsewhere_than_main_or_twice() {
    let s = Station::new().await;
    let clock = s.main_clock().await;
    let refusal = async |list_of: &dyn Fn(Option<i32>) -> Option<i32>| {
        let mut changed = clock.clone();
        for slot in changed.slots.iter_mut().filter(|s| s.kind == ClockSlotKind::ListInsert) {
            slot.log_list_id = list_of(slot.log_list_id);
        }
        invalid(s.svc.save_clock(&changed, None).await)
    };
    let instead_of_45 = |list: i32| move |id: Option<i32>| if id == Some(s.pub45) { Some(list) } else { id };
    // Poste 0.2.11 : le creneau revient sans sa liste.
    let text = refusal(&|_| None).await;
    assert!(text.contains("écran sans liste") && text.contains("0.2.12"), "{text}");
    let text = refusal(&instead_of_45(s.pub15)).await;
    assert!(text.contains("deux fois"), "{text}");
    let text = refusal(&instead_of_45(999)).await;
    assert!(text.contains("inconnue"), "{text}");
    let clocks = s.svc.clocks(s.id).await.unwrap();
    let mut in_screen = clocks.into_iter().find(|c| c.code == "EPUB15").unwrap();
    in_screen.slots.push(ClockSlotDto {
        log_list_id: Some(s.pub45),
        source: PickSourceDto::default(),
        ..slot(3, ClockSlotKind::ListInsert, H45)
    });
    let text = invalid(s.svc.save_clock(&in_screen, None).await);
    assert!(text.contains("liste principale"), "{text}");
    assert_eq!(s.main_clock().await, clock, "rien n'a ete perdu");
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_screen_list_removes_its_copies_and_its_slots() {
    let s = Station::generated(1, 1).await;
    assert!(s.svc.delete_list(s.id, s.pub45).await.unwrap());
    let main = s.hour(t0()).await;
    assert!(of_screen(&main, s.pub45).is_empty());
    assert!(!of_screen(&main, s.pub15).is_empty());
    assert!(s.main_clock().await.slots.iter().all(|slot| slot.log_list_id != Some(s.pub45)));
}

/// « Retirer l'écran de cette heure » (contrat 1.29) : l'heure de l'ecran est videe dans sa liste (« modifiée à la main »), ses copies quittent l'heure principale, son heure
/// n'est plus integree (son evenement n'inserera rien) ; les autres ecrans et les autres heures ne bougent pas ; la campagne garde sa reservation.
#[tokio::test(flavor = "multi_thread")]
async fn removing_a_screen_from_an_hour_empties_its_hour_in_its_list_and_only_that_hour_changes() {
    let s = Station::new().await;
    let campaign = s.campaign().await;
    s.st.generate(t0(), 3, &all_lists(5)).await;
    let hour = t0() + hours(1);
    let lines = s.st.hour_of(s.pub15, hour).await.entries;
    let (booked, others) = (s.booked(campaign).await, s.other_hours(hour).await);
    let by = || Author::new("steven", Some("poste-1"));

    let done = s.svc.remove_screen_from_hour(s.id, hour, s.pub15, t0(), by()).await.unwrap();
    assert_eq!(done.screen_name, H15);
    let labels = lines.iter().map(|e| media_delete_rules::label(Some(&e.artist), Some(&e.title)));
    assert!(done.removed.iter().cloned().eq(labels), "les lignes retirees, pour l'audit");
    assert!(of_screen(&done.hour, s.pub15).is_empty(), "les copies quittent l'heure principale");
    assert!(!of_screen(&done.hour, s.pub45).is_empty(), "l'autre ecran reste");
    let screen = s.st.hour_of(s.pub15, hour).await;
    assert!(
        screen.entries.is_empty(),
        "l'heure de l'ecran est videe dans sa liste : son evenement n'inserera rien"
    );
    assert!(screen.is_manually_edited);
    assert_eq!(screen.edited_by.as_deref(), Some("steven"));
    assert_eq!(screen.state, 0, "plus integree : rendue a son evenement, qui la trouve vide");
    assert_eq!(s.state_of(s.pub45, hour).await, INTEGRATED_STATE);
    assert_eq!(s.other_hours(hour).await, others, "les autres heures ne changent pas");
    assert_eq!(s.state_of(s.pub15, t0()).await, INTEGRATED_STATE);
    assert_eq!(s.booked(campaign).await, booked, "la reservation reste");

    // Recalcul de l'heure principale (un autre ecran edite) : l'ecran retire ne revient pas.
    s.svc.retime_main_hours(s.id, hour, hour + hours(1), &HashSet::new()).await.unwrap();
    assert!(of_screen(&s.hour(hour).await, s.pub15).is_empty());
    // Deja vide : rien a faire, rien n'est ecrit.
    let again = s.svc.remove_screen_from_hour(s.id, hour, s.pub15, t0(), by()).await.unwrap();
    assert!(again.removed.is_empty());
    assert_eq!(s.st.hour_of(s.pub15, hour).await.version, screen.version);
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_screen_from_a_screen_inserted_by_its_event_works_too_and_refusals_are_written() {
    let s = Station::with_slots(false).await;
    s.st.generate(t0(), 3, &all_lists(8)).await;
    let (h1, h2) = (t0() + hours(1), t0() + hours(2));
    let remove = async |hour, list, now| core(s.svc.remove_screen_from_hour(s.id, hour, list, now, anonymous()).await);
    assert!(
        s.hour(h2).await.screens_ms > 0,
        "PUB45 passe par son evenement : son temps est reserve"
    );
    let done = remove(h2, s.pub45, t0()).await.unwrap();
    assert!(!done.removed.is_empty());
    assert!(s.st.hour_of(s.pub45, h2).await.entries.is_empty());
    assert_eq!(done.hour.screens_ms, 0, "plus rien a reserver pour l'ecran retire");

    // Heure principale chargee, ecran deja insere par son evenement, heure passee, liste principale : refus.
    s.load(&s.st.store(), t0() - minutes(10)).await;
    assert!(refused(remove(t0(), s.pub15, t0()).await).contains("déjà chargée"));
    s.st.set_hour(s.pub45, h1, "`State` = 1").await;
    assert!(refused(remove(h1, s.pub45, t0()).await).contains("déjà passé"));
    assert!(refused(remove(h1, s.pub15, t0() + hours(3)).await).contains("passée"));
    invalid(remove(h1, LogListDto::MAIN_ID, t0()).await);
}

/// Propre au Rust : le C# ecrit les lignes de l'heure, puis dans un second enregistrement la marque d'integration des ecrans ; une panne entre les deux laissait un ecran
/// « intégré » que plus aucune heure ne portait, donc jamais diffuse.
#[tokio::test]
async fn a_retime_that_fails_halfway_leaves_the_hour_and_its_screens_as_they_were() {
    let s = Station::generated(1, 42).await;
    let copies = s.copies(s.pub15, t0()).await.len();
    assert!(copies > 0);
    let of_screen = "SELECT Id FROM LogHours WHERE LogListId =";
    sql(
        s.st.db(),
        &format!("DELETE FROM LogEntries WHERE LogHourId IN ({of_screen} {})", s.pub15),
    )
    .await;
    let refuse = "CREATE TRIGGER refuse BEFORE UPDATE ON LogHours WHEN OLD.State = 2 AND NEW.State = 0 BEGIN SELECT RAISE(ABORT, 'écriture refusée (test)'); END";
    sql(s.st.db(), refuse).await;
    let nothing = HashSet::new();
    let retime = || s.svc.retime_main_hours(s.id, t0(), t0() + hours(1), &nothing);

    assert!(retime().await.is_err());
    assert_eq!(s.copies(s.pub15, t0()).await.len(), copies, "les lignes de l'heure sont restees");
    assert_eq!(s.state_of(s.pub15, t0()).await, INTEGRATED_STATE);

    sql(s.st.db(), "DROP TRIGGER refuse").await;
    assert_eq!(retime().await.unwrap(), 1);
    assert!(s.copies(s.pub15, t0()).await.is_empty());
    assert_eq!(s.state_of(s.pub15, t0()).await, 0);
}
