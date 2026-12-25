//! Transport, compteurs, heures projetees, et l'enchainement simule de la demonstration.

use std::{collections::HashMap, rc::Rc};

use chrono::{NaiveDateTime, TimeDelta, Timelike};
use radio_audio::TimeSpan;
use radio_automation::air_time;
use radio_ui::{model::Command, value::Value};

use super::{
    Line, MainViewModel,
    decks::sync_intro,
    edit::{entry_timing, instant},
};
use crate::{
    local_time::{plus, since, to_local},
    numbers,
    services::Tick,
    view_models::{DeckState, DeckViewModel, ItemStatus, ItemTiming, PlaylistItemViewModel, time_text},
};

const DAYS: [&str; 7] = ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"];

fn whole_seconds(span: TimeSpan) -> TimeSpan {
    TimeSpan::from_secs_f64(numbers::round(span.total_seconds(), 0))
}

/// Top horaire : une heure fixe a l'heure ronde.
pub fn is_top(item: &PlaylistItemViewModel) -> bool {
    item.is_hard_time() && item.scheduled_at.get().is_none_or(|at| at.minute() == 0 && at.second() == 0)
}

/// Ligne de synthese de fin d'heure : « Fin de l'heure 01:59:54 · top 02:00:00 », plus le trou (d'au moins 3 s, le seuil du moteur) ou le debordement. Alerte
/// hors de la fenetre du generateur : plus de 5 s de trou ou plus de 10 s de debordement. `top` : heure nominale ; `top_start` : son depart reel, avance d'ancre
/// comprise.
pub fn hour_end_summary(end: NaiveDateTime, top: NaiveDateTime, top_start: NaiveDateTime, gap_filled: bool) -> (String, bool) {
    let late = whole_seconds(since(end, top_start));
    let head = format!(
        "Fin de l'heure {} · top {}",
        time_text::time_of_day(end),
        time_text::time_of_day(top)
    );
    if late >= TimeSpan::from_secs(1) {
        let text = format!("{head} · déborde de {}, coupé en fondu", time_text::duration(late));
        return (text, late > TimeSpan::from_secs(10));
    }
    let gap = -late;
    if gap >= TimeSpan::from_secs(3) {
        let how = if gap_filled { "comblé par le bouche-trou" } else { "avant le top" };
        let text = format!("{head} · trou de {} {how}", time_text::duration(gap));
        return (text, gap > TimeSpan::from_secs(5));
    }
    (head, false)
}

impl MainViewModel {
    // ---- transport

    pub(super) fn play_next(&self) {
        if !self.refused_in_auto() {
            self.start_next();
        }
    }

    /// Enchainement ; aussi utilise par l'AUTO simule, jamais verrouille.
    pub(super) fn start_next(&self) {
        if self.is_linked() {
            self.send(|air| air.play_next());
            return;
        }
        let ready = self.decks.iter().find(|d| d.state.get() == DeckState::Ready);
        let Some(deck) = ready.or_else(|| self.decks.iter().find(|d| !d.is_on_air())) else {
            return;
        };
        for on_air in self.decks.iter().filter(|d| d.is_on_air()) {
            on_air.state.set(DeckState::Fading);
        }
        self.start_deck(deck);
    }

    pub(super) fn fade_current(&self) {
        if self.refused_in_auto() {
            return;
        }
        if self.is_linked() {
            self.send(|air| air.fade());
            return;
        }
        for deck in self.decks.iter().filter(|d| d.state.get() == DeckState::Playing) {
            deck.state.set(DeckState::Fading);
        }
    }

    pub(super) fn stop_all(&self) {
        if self.refused_in_auto() {
            return;
        }
        if self.is_linked() {
            self.send(|air| air.stop());
            return;
        }
        for deck in self.decks.iter().filter(|d| d.is_on_air()) {
            self.finish_deck(deck);
        }
        self.current.set(None);
        self.remaining.set(TimeSpan::ZERO);
    }

    /// Touches de transport, executables des que ce poste tient l'antenne : hors AUTO, elles font ce que fait le bouton ; en AUTO, elles disent pourquoi elles
    /// ne font rien.
    pub(super) fn transport_key(&self, command: &Command) {
        if !self.refused_in_auto() {
            command.execute(&Value::Null);
        }
    }

    pub(super) fn start_deck(&self, deck: &Rc<DeckViewModel>) {
        let Some(item) = deck.item.get() else { return };
        deck.position.set(TimeSpan::ZERO);
        deck.state.set(DeckState::Playing);
        item.status.set(ItemStatus::Playing);
        item.played_at.set(Some(self.now()));
        self.offset
            .set(item.scheduled_at.get().map_or(TimeSpan::ZERO, |at| since(self.now(), at)));
        self.remaining.set(item.duration);
        self.current.set(Some(item));
        self.load_next_into_free_deck();
    }

    pub(super) fn finish_deck(&self, deck: &Rc<DeckViewModel>) {
        if let Some(item) = deck.item.get().filter(|item| item.is_playing()) {
            item.status.set(ItemStatus::Played);
        }
        Self::unload(deck);
        deck.position.set(TimeSpan::ZERO);
        self.load_next_into_free_deck();
    }

    pub(super) fn unload(deck: &DeckViewModel) {
        deck.state.set(DeckState::Empty);
        deck.item.set(None);
    }

    /// Charge le prochain element de la playlist dans le premier deck libre.
    pub fn load_next_into_free_deck(&self) {
        let loaded: Vec<Line> = self.decks.iter().filter_map(|d| d.item.get()).collect();
        let current = self.current.get();
        let queued = |is_wanted: &dyn Fn(&Line) -> bool| {
            self.playlist
                .with(|lines| lines.iter().find(|p| p.is_queued() && is_wanted(p)).cloned())
        };
        let to_load = queued(&|p| !loaded.contains(p));
        self.next.set(queued(&|p| Some(p) != current.as_ref()));
        let Some((next, free)) = to_load.zip(self.decks.iter().find(|d| d.state.get() == DeckState::Empty)) else {
            return;
        };
        free.item.set(Some(next));
        free.position.set(TimeSpan::ZERO);
        free.state.set(DeckState::Ready);
        if let Some(ready) = self.decks.iter().find(|d| d.is_ready()).and_then(|d| d.item.get()) {
            self.next.set(Some(ready));
        }
    }

    // ---- horloge

    pub(super) fn on_tick(&self, tick: &Tick) {
        let Tick { delta, now } = *tick;
        self.now.set(now);
        self.clock_text.set(time_text::time_of_day(now));
        self.date_text.set(date_text(now));
        for deck in &self.decks {
            deck.now.set(Some(now));
        }
        if self.is_pfl_playing() && self.pfl().is_some_and(|pfl| !pfl.is_playing()) {
            self.pfl_title.set(None);
        }
        self.tick_mic(delta);
        if self.is_linked() {
            self.smooth_counters(delta);
        } else {
            self.simulate(delta, now);
        }
        self.recompute_backtiming();
    }

    /// Relie a un serveur : l'etat de reference arrive par la liaison ; entre deux etats, seuls les compteurs avancent.
    fn smooth_counters(&self, delta: TimeSpan) {
        if self.is_paused.get() {
            return;
        }
        for deck in self.decks.iter().filter(|d| d.is_on_air()) {
            if deck.item.get().is_some_and(|item| deck.position.get() < item.duration) {
                deck.position.set(deck.position.get() + delta);
            }
            sync_intro(deck);
        }
        if let Some(current) = self.current.get().filter(|_| self.remaining.get() > TimeSpan::ZERO) {
            let left = (self.remaining.get() - delta).max(TimeSpan::ZERO);
            self.remaining.set(left);
            current.remaining.set(left);
        }
    }

    /// Demonstration : niveaux synthetiques et enchainement simule, aucun son.
    fn simulate(&self, delta: TimeSpan, now: NaiveDateTime) {
        if self.is_paused.get() {
            let floor = DeckViewModel::LEVEL_FLOOR_DB;
            self.set_levels(floor, floor, floor, floor);
            return;
        }
        let t = f64::from(now.num_seconds_from_midnight()) + f64::from(now.nanosecond()) / 1e9;
        let rms = -18.0 + 5.0 * (t * 4.7).sin() + 2.0 * (t * 13.1).sin();
        self.set_levels(rms + 8.0, rms + 7.5, rms, rms - 0.5);

        for deck in &self.decks {
            let Some(item) = deck.item.get().filter(|_| deck.is_on_air()) else {
                continue;
            };
            deck.position.set(deck.position.get() + delta);
            let fade_end = item.duration - TimeSpan::from_secs(3) + delta * 40;
            let is_faded = deck.state.get() == DeckState::Fading && deck.position.get() >= fade_end;
            if is_faded || deck.position.get() >= item.duration {
                self.finish_deck(deck);
            }
        }

        let playing = self.decks.iter().find(|d| d.state.get() == DeckState::Playing);
        let on_air = playing.or_else(|| self.decks.iter().find(|d| d.is_on_air()));
        let drives = self.is_auto() && self.has_control.get();
        if let Some((deck, item)) = on_air.and_then(|deck| Some((deck, deck.item.get()?))) {
            let left = deck.remaining();
            item.remaining.set(left);
            self.current.set(Some(item));
            self.remaining.set(left);
            sync_intro(deck);
            // Point de mix par defaut : 3 s avant la fin, le suivant demarre.
            if drives && deck.state.get() == DeckState::Playing && left <= TimeSpan::from_secs(3) {
                self.start_next();
            }
        } else if on_air.is_none() {
            if self.has_current() {
                self.current.set(None);
                self.remaining.set(TimeSpan::ZERO);
            }
            // AUTO : jamais de blanc.
            if let Some(ready) = self.decks.iter().find(|d| d.is_ready()).filter(|_| drives) {
                self.start_deck(ready);
            }
        }
    }

    /// Heure projetee de chaque element a venir, a partir de l'element en cours. Meme regle que le moteur et le generateur : chaque ligne compte son temps
    /// d'antenne, une heure fixe part a son heure (ce qui deborde est coupe), une heure souple jamais avant la sienne.
    pub fn recompute_backtiming(&self) {
        let now = self.now();
        let current = self.current.get();
        let mut t = if current.is_some() { plus(now, self.remaining.get()) } else { now };
        let gap_filled = self.server_gap_fill.get() && self.is_auto();
        let mut queued = 0;
        let mut next_fixed: Option<Line> = None;
        let mut balance = None;
        // Derniere ligne non passee : c'est sous elle que s'ecrit la fin de l'heure quand un top la suit.
        let mut last = current.clone().filter(|c| c.is_playing());
        let mut summaries: HashMap<i64, (Line, String, bool)> = HashMap::new();
        let mut summarize = |line: &Line, (text, alert): (String, bool)| {
            summaries.insert(line.id, (line.clone(), text, alert));
        };
        let lines = self.playlist.to_vec();
        for item in &lines {
            if item.is_played() {
                item.end_at.set(None);
                continue;
            }
            if item.is_playing() {
                let is_current = current.as_ref() == Some(item);
                item.end_at.set(is_current.then(|| plus(now, self.remaining.get())));
                last = Some(item.clone());
                continue;
            }
            queued += 1;
            let is_hard = item.is_hard_time();
            let at = item.fixed_at.get().or_else(|| item.scheduled_at.get().filter(|_| is_hard));
            if is_hard && next_fixed.is_none() {
                next_fixed = Some(item.clone());
                // Negatif : trou avant l'heure fixe ; positif : l'element precedent sera coupe.
                balance = at.map(|at| since(t, at));
            }
            if let Some((last, at)) = last.as_ref().zip(at).filter(|_| is_top(item)) {
                summarize(last, hour_end_summary(t, item.scheduled_at.get().unwrap_or(at), at, gap_filled));
            }
            let start = air_time::next_start_at(instant(t), TimeSpan::ZERO, entry_timing(item.timing.get()), at.map(instant)).naive();
            if item.timing.get() != ItemTiming::Hard {
                item.scheduled_at.set(Some(start));
            }
            t = plus(start, item.air_length.get());
            item.end_at.set(Some(t));
            last = Some(item.clone());
        }
        // Fin de playlist, l'heure suivante pas encore chargee : le top attendu est la fin de l'heure de log de la derniere ligne. Rien si la fin tombe a plus
        // de 15 min du top (heure incomplete).
        if let Some((last, hour)) = last.as_ref().and_then(|last| Some((last, last.log_hour_utc.get()?)))
            && !summaries.contains_key(&last.id)
            && !is_top(last)
        {
            let top = to_local(hour + TimeDelta::hours(1));
            if since(top, t) <= TimeSpan::from_secs(15 * 60) {
                let (text, alert) = hour_end_summary(t, top, top, gap_filled);
                summaries.insert(last.id, (last.clone(), text, alert));
            }
        }
        for item in &lines {
            let summary = summaries.get(&item.id).filter(|(line, ..)| line == item);
            item.hour_end_text.set(summary.map(|(_, text, _)| text.clone()));
            item.is_hour_end_alert.set(summary.is_some_and(|(.., alert)| *alert));
        }
        PlaylistItemViewModel::apply_screen_headers(&lines);
        PlaylistItemViewModel::apply_hour_headers(&lines, self.station_time_zone.get(), &self.log_changed_hours.get());
        self.watch_log_hours();
        self.queued_count.set(queued);
        self.playlist_end_text.set(if queued == 0 && current.is_none() {
            "—".to_owned()
        } else {
            time_text::time_of_day(t)
        });
        let next_fixed = next_fixed.map(|item| time_text::time_of_day(item.scheduled_at.get().unwrap_or_default()));
        self.next_fixed_text.set(next_fixed.unwrap_or_default());
        self.hour_balance.set(balance.map(whole_seconds));
    }
}

/// « lundi 21.09.2026 ».
fn date_text(now: NaiveDateTime) -> String {
    use chrono::Datelike;
    let day = DAYS[now.weekday().num_days_from_monday() as usize];
    format!("{day} {:02}.{:02}.{:04}", now.day(), now.month(), now.year())
}
