//! « Régénérer la suite » : cas de la troisieme relecture, sur le vrai moteur d'antenne ([`AirSimulation`]). Top d'une heure a venir regeneree avec une horloge sans repere a
//! :00 (type staging, mAirList) ; ecrans PUB15 / PUB45 inseres par leur evenement pendant les lignes prechargees ; duree de l'heure ecrite au log telle que l'antenne la joue
//! ; spot tire dans une categorie ; jeton d'apercu a travers un enchainement ; conflits et notes des regenerations precedentes gardes ; regenerations successives sans doublon
//! ni ligne remplacee qui part.

use std::collections::{HashSet, VecDeque};

use chrono::TimeDelta;
use radio_automation::{EntryEventKind, EntryStatus, EntryTiming, PlaylistEntry};
use radio_contracts::{DateTime, ItemKind, ScheduleConflictKind};
use radio_server_core::scheduling::scheduling_mapping as mapping;
use radio_server_data::{LogEntryRow, LogHourRow, params};

use super::air::AirSimulation;
use super::data::t0;
use super::loaded_hour::{
    OnAir, add_screen, add_screen_event, add_spots, close, confirm, confirm_preview, default_station, fill, index_of, item, line_ids,
    manual, marker, mins, pick, preview, screen_slot, t1, use_clock,
};
use super::station::FreeHourStation;

const TOP: TimeDelta = TimeDelta::milliseconds(50);

/// Horloge par defaut seule ; avec les ecrans PUB15 / PUB45 inseres par leur evenement ; horloge type staging (sans repere a :00) qui les integre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    EventScreens,
    IntegratedStaging,
    DefaultNoScreens,
}

/// Station programmee, sa categorie de spots, et ses ecrans : minute et liste.
pub async fn programmed(mode: Mode) -> (FreeHourStation, i32, Vec<(i64, i32)>) {
    let st = default_station().await;
    let spots = add_spots(&st).await;
    if mode == Mode::DefaultNoScreens {
        return (st, spots, Vec::new());
    }
    let mut screens = Vec::new();
    for (minute, target_ms) in [(15, 95_000), (45, 80_000)] {
        screens.push((i64::from(minute), add_screen(&st, spots, minute, target_ms).await));
        add_screen_event(&st, minute).await;
    }
    if mode == Mode::IntegratedStaging {
        let slots = vec![
            item("TOP HORAIRE", st.top_id),
            fill(st.music, Some(870_000)),
            screen_slot(15, screens[0].1),
            item("JINGLE COURT", st.top_id),
            fill(st.music, Some(2_660_000)),
            screen_slot(45, screens[1].1),
            item("JINGLE COURT", st.top_id),
            fill(st.music, None),
            marker(60, 1),
        ];
        use_clock(&st, "FLUX", 0, slots).await;
    }
    (st, spots, screens)
}

/// Les heures T0 et T0+1 a l'antenne ; en mode [`Mode::EventScreens`], les ecrans tirent a leur minute.
pub struct Played {
    pub s: OnAir,
    pub sim: AirSimulation,
    /// Ecrans que leur evenement inserera : instant de tir et liste, dans l'ordre.
    to_fire: VecDeque<(DateTime, i32)>,
}

impl Played {
    pub async fn new(mode: Mode, seed: i32) -> Self {
        let (st, _, screens) = programmed(mode).await;
        let mut played = Self::on(st, seed).await;
        if mode == Mode::EventScreens {
            let fires = |hour: DateTime| screens.iter().map(move |(minute, list)| (hour + mins(*minute), *list));
            played.to_fire = fires(t0()).chain(fires(t1())).collect();
        }
        played
    }

    pub async fn on(st: FreeHourStation, seed: i32) -> Self {
        let s = OnAir::load(st, 2, seed, true).await.and_next(10).await;
        let sim = s.simulation();
        Played {
            s,
            sim,
            to_fire: VecDeque::new(),
        }
    }

    pub fn now(&self) -> DateTime {
        self.sim.now()
    }

    pub async fn run_until(&mut self, until: DateTime) {
        while let Some((at, list)) = self.to_fire.pop_front_if(|f| f.0 < until) {
            self.sim.run_until(at);
            self.fire_screen(list, at).await;
        }
        self.sim.run_until(until);
    }

    /// L'action InsertList d'un ecran (position Next) a l'instant de son evenement, comme sur le serveur.
    async fn fire_screen(&self, list_id: i32, at: DateTime) {
        let hour = if at < t1() { t0() } else { t1() };
        let mut db = self.s.st.context();
        let one = "`StationId` = ? AND `LogListId` = ? AND `HourStartUtc` = ? AND `State` IN (0, 2)";
        let screen = db.query::<LogHourRow>().filter(one, params![self.s.st.station_id, list_id, hour]);
        let Some(mut screen) = screen.include().first().await.unwrap() else {
            return;
        };
        screen.entries.sort_by_key(|r| r.position);
        let list = self.s.list();
        let next = list
            .iter()
            .position(PlaylistEntry::is_pending)
            .map_or(list.len(), |first| first + 1);
        for (index, row) in (next..).zip(&screen.entries) {
            let line = PlaylistEntry {
                screen: Some(format!("Ecran pub H{}", (at - hour).num_minutes())),
                timing: EntryTiming::Normal,
                fixed_time_utc: None,
                ..mapping::to_playlist_entry(row)
            };
            let id = self.s.insert(index, line).id;
            let row = db.query::<LogEntryRow>().filter("`Id` = ?", params![row.id]);
            row.update("`State` = 1, `PlaylistEntryId` = ?", params![id]).await.unwrap();
        }
        let screen = db.query::<LogHourRow>().filter("`Id` = ?", params![screen.id]);
        screen.update("`State` = 1", params![]).await.unwrap();
    }

    fn top_is_on_time(&self, top: i64) {
        close(self.sim.start_of(top).unwrap(), t1(), TOP, "le top suivant part à 11:00:00");
    }
}

// ---------------------------------------------------------------- B1 : top d'une heure a venir regeneree, horloge sans repere a :00

/// Horloge type staging (« TOP HORAIRE » sans repere a :00) : a 10:50, l'heure de 11:00 est regeneree ; sa premiere ligne garde son heure fixe 11:00:00, une seconde
/// regeneration n'est pas refusee, et le top part a 11:00:00 meme si l'animateur ajoute 2 minutes en fin de 10h.
#[tokio::test]
async fn an_upcoming_hour_regenerated_with_a_clock_without_top_marker_keeps_its_top_at_its_hour() {
    let mut p = Played::new(Mode::IntegratedStaging, 3).await;
    p.to_fire.clear();
    p.run_until(t0() + mins(50)).await;

    p.s.regenerated(t1(), p.now(), confirm(Some(9))).await;
    let first = p.s.of(t1()).remove(0);
    assert_eq!(
        (first.timing, first.fixed_time_utc),
        (EntryTiming::Hard, Some(t1())),
        "la première ligne d'une heure part à son top, comme au chargement"
    );
    p.s.regen_preview(t1(), p.now()).await; // l'heure suivante est toujours a sa place

    // L'animateur ajoute une annonce de 2 min juste avant l'heure suivante : le top coupe a 11:00.
    let announce = PlaylistEntry {
        kind: ItemKind::Jingle,
        ..manual("Annonce longue", 120)
    };
    p.s.insert(index_of(&p.s.list(), first.id), announce);
    p.run_until(t1() + mins(1)).await;
    p.top_is_on_time(first.id);
}

// ---------------------------------------------------------------- B2 + I1 : ecrans a venir par leur evenement, duree ecrite au log

/// Ecrans PUB15 (1:43) et PUB45 (1:15) inseres par leur evenement. La suite regeneree leur garde leur temps, y compris quand leur evenement tire avant la reprise (pendant les
/// lignes prechargees) : le dernier titre de l'heure n'est pas coupe au top, et le log ecrit la duree de l'heure telle que l'antenne la joue (pas de faux depassement, ecrans
/// absorbes par les reperes souples).
#[tokio::test]
async fn screens_still_to_come_by_their_event_keep_their_time_and_the_log_tells_what_the_air_plays() {
    for minute in [7, 10, 12, 42] {
        let mut p = Played::new(Mode::EventScreens, 3).await;
        let top = p.s.of(t1())[0].id;
        p.run_until(t0() + mins(minute)).await;

        p.s.regenerated(t0(), p.now(), confirm(Some(13))).await;
        let hour = p.s.hour(t0()).await;
        p.run_until(t1() + mins(1)).await;

        for cut in p.sim.events().iter().filter(|e| e.kind == EntryEventKind::Cut) {
            let (played, planned) = (cut.played.total_seconds(), cut.entry.air_length().total_seconds());
            assert!(
                cut.entry.log_hour_utc != Some(t0()) || planned - played <= 15.0,
                ":{minute} les écrans à venir ont gardé leur temps, rien n'est coupé au top : « {} » {played} s sur {planned} s",
                cut.entry.title
            );
        }
        p.top_is_on_time(top);
        let length = [ScheduleConflictKind::HourOverrun, ScheduleConflictKind::HourUnderrun];
        assert!(
            !hour.conflicts.iter().any(|c| length.contains(&c.kind)),
            ":{minute} l'antenne finit à l'heure, le log ne dit pas le contraire : {:?}",
            hour.conflicts
        );
    }
}

// ---------------------------------------------------------------- I2 : spot tire dans une categorie

/// Horloge avec un creneau Tirage dans la categorie des spots (promo tournante, hors ecran) : le nouveau tirage en prend un autre, ce n'est pas un spot reserve ; la suite de
/// l'heure en cours et l'heure suivante entiere se regenerent, quelle que soit la graine.
#[tokio::test]
async fn a_spot_drawn_from_a_category_does_not_block_the_regeneration() {
    for seed in 1..=3 {
        let (st, spots, _) = programmed(Mode::DefaultNoScreens).await;
        let slots = vec![
            marker(0, 1),
            item("Jingle", st.top_id),
            fill(st.music, Some(25 * 60_000)),
            pick("Promo", spots),
            marker(30, 2),
            item("Jingle", st.top_id),
            fill(st.music, None),
        ];
        use_clock(&st, "PROMO", 0, slots).await;
        let mut p = Played::on(st, seed).await;
        p.run_until(t0() + mins(7)).await;
        p.s.regenerated(t0(), p.now(), confirm(Some(seed + 20))).await;
        p.s.regenerated(t1(), p.now(), confirm(Some(seed + 20))).await;
    }
}

// ---------------------------------------------------------------- mineurs : jeton a travers un enchainement, conflits gardes

/// Entre l'apercu et la confirmation, l'antenne enchaine (une ligne part, une autre se precharge) : la suite a seulement glisse, le jeton reste valable et la confirmation
/// remplace ce qui reste a remplacer, sans refus.
#[tokio::test]
async fn the_preview_token_survives_a_handover_between_the_preview_and_the_confirmation() {
    let mut p = Played::new(Mode::DefaultNoScreens, 1).await;
    let playing = |p: &Played| p.s.list().iter().rfind(|e| e.status == EntryStatus::Playing).unwrap().id;
    p.run_until(t0() + mins(7)).await;
    let before = playing(&p);
    let shown = p.s.regen_preview(t0(), p.now()).await;
    p.run_until(t0() + mins(12)).await;
    assert_ne!(playing(&p), before, "l'antenne a enchaîné");

    let res = p.s.regenerated(t0(), p.now(), confirm_preview(&shown, None)).await;
    assert!(res.from_utc > shown.from_utc, "la suite repart de l'instant relu");
}

/// Deux regenerations de suite : la note de la premiere et les conflits de la partie deja jouee restent au log de l'heure.
#[tokio::test]
async fn a_second_regeneration_keeps_the_notes_and_conflicts_already_written() {
    let mut p = Played::new(Mode::DefaultNoScreens, 1).await;
    for (minute, by) in [(7, "steven"), (25, "julie")] {
        p.run_until(t0() + mins(minute)).await;
        let mut request = confirm(None);
        request.requested_by = Some(by.into());
        p.s.regenerated(t0(), p.now(), request).await;
    }
    let mut notes = p.s.hour(t0()).await.conflicts;
    notes.retain(|c| c.kind == ScheduleConflictKind::ManualEdit && c.message.starts_with("Suite de l'heure régénérée"));
    assert_eq!(notes.len(), 2, "la note de la première régénération reste");
    for by in ["steven", "julie"] {
        assert!(notes.iter().any(|n| n.message.contains(by)), "{by}");
    }
}

// ---------------------------------------------------------------- non-regression : regenerations successives sur le vrai moteur

/// Regenerations successives a :07, :25, :50 puis de l'heure suivante, ecrans par evenement ou integres : aucune ligne remplacee ne part, aucun titre ne passe deux fois dans
/// l'heure, le top suivant part a l'heure.
#[tokio::test]
async fn successive_regenerations_never_air_a_replaced_line_nor_a_title_twice() {
    for (mode, seed) in [
        (Mode::EventScreens, 1),
        (Mode::EventScreens, 2),
        (Mode::IntegratedStaging, 1),
        (Mode::DefaultNoScreens, 4),
    ] {
        let mut p = Played::new(mode, seed).await;
        let mut replaced = HashSet::new();
        for (minute, hour) in [(7, t0()), (25, t0()), (50, t0()), (51, t1())] {
            p.run_until(t0() + mins(minute)).await;
            let mut res = p.s.regen(hour, p.now(), preview()).await;
            if res.refusal.is_none() {
                let request = confirm_preview(&res, Some(seed * 7 + minute as i32));
                res = p.s.regen(hour, p.now(), request).await;
            }
            replaced.extend(line_ids(&res.replaced));
        }
        let top = p.s.of(t1())[0].id;
        p.run_until(t1() + mins(1)).await;
        let started = p.sim.started();
        assert!(
            started.iter().all(|id| !replaced.contains(id)),
            "{mode:?} {seed} : aucune ligne remplacée ne part"
        );
        let mut titles = HashSet::new();
        for started in p.sim.events().iter().filter(|e| e.kind == EntryEventKind::Started) {
            let e = &started.entry;
            assert!(
                e.kind != ItemKind::Music || e.log_hour_utc != Some(t0()) || titles.insert(e.media_item_id),
                "{mode:?} {seed} : « {} » passe deux fois dans l'heure",
                e.title
            );
        }
        p.top_is_on_time(top);
    }
}
