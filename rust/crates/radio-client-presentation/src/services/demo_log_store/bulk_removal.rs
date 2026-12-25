//! Retrait groupe de lignes du log (contrat 1.32) : memes regles que le serveur, une ecriture par heure touchee.

use std::collections::{BTreeSet, HashMap, HashSet};

use radio_client_core::{Error, Result};
use radio_contracts::log_bulk_removal::{self as rules, LogEntriesRemovalDto, LogEntryRemovalLineDto};
use radio_contracts::{DateTime, LogEntryDto, LogHourDto, LogListDto};

use super::hours::{edited_by, take_line};
use super::{State, invalid, unsupported};
use crate::support::count;

fn line(hour: &LogHourDto, e: &LogEntryDto, reason: Option<&str>) -> LogEntryRemovalLineDto {
    LogEntryRemovalLineDto {
        entry_id: e.id,
        hour_start_utc: Some(hour.hour_start_utc),
        artist: e.artist.clone(),
        title: e.title.clone(),
        reason: reason.map(str::to_owned),
    }
}

impl State {
    pub(super) fn remove_entries(&mut self, entry_ids: &[i64], now: DateTime) -> Result<LogEntriesRemovalDto> {
        if !self.options.bulk_removal {
            return unsupported(rules::TOO_OLD);
        }
        self.calls.bulk_removals += 1;
        self.calls.last_bulk_removal = entry_ids.to_vec();
        let lose = self.options.lose_next_bulk_answer.take();
        if lose == Some(false) {
            return Err(Error::LogRemovalUnknown);
        }
        if entry_ids.is_empty() {
            return invalid("Aucune ligne à retirer.");
        }
        let mut order = HashMap::new();
        for (i, id) in entry_ids.iter().enumerate() {
            order.entry(*id).or_insert(i);
        }
        // Liste principale et listes des ecrans pub (selecteur LISTE), comme le serveur.
        let screens = self.list_hours.iter().map(|((list, _), hour)| (*list, hour));
        let mut touched: BTreeSet<(DateTime, i32)> = BTreeSet::new();
        let mut known = HashSet::new();
        for (list, hour) in self.hours.values().map(|h| (LogListDto::MAIN_ID, h)).chain(screens) {
            for e in hour.entries.iter().filter(|e| order.contains_key(&e.id)) {
                known.insert(e.id);
                touched.insert((hour.hour_start_utc, list));
            }
        }
        let mut answer = LogEntriesRemovalDto::default();
        for id in order.keys().filter(|id| !known.contains(id)) {
            let reason = Some(rules::KEPT_UNKNOWN.to_owned());
            answer.kept.push(LogEntryRemovalLineDto {
                entry_id: *id,
                reason,
                ..Default::default()
            });
        }
        for (at, list) in touched {
            let Some(mut hour) = self.hour_of(list, at).cloned() else {
                continue;
            };
            hour.entries.sort_by_key(|e| e.position);
            let mut gone = Vec::new();
            let mut i = 0;
            while let Some(e) = hour.entries.get(i) {
                if !order.contains_key(&e.id) {
                    i += 1;
                } else if let Some(reason) = rules::line_refusal(e, hour.state, now) {
                    answer.kept.push(line(&hour, e, Some(reason)));
                    i += 1;
                } else {
                    gone.push(line(&hour, e, None));
                    take_line(&mut hour.entries, i);
                }
            }
            if gone.is_empty() {
                continue;
            }
            hour.entries.iter_mut().enumerate().for_each(|(i, e)| e.position = count(i));
            hour = edited_by(hour, &self.options.current_user);
            if list == LogListDto::MAIN_ID {
                hour = self.store_timed(hour);
            } else {
                self.put(list, hour.clone());
                self.follow_screen(at, list, &gone);
            }
            answer.hours.push(hour);
            answer.removed.append(&mut gone);
        }
        let rank = |l: &LogEntryRemovalLineDto| order.get(&l.entry_id).copied();
        answer.removed.sort_by_key(rank);
        answer.kept.sort_by_key(rank);
        if lose == Some(true) {
            Err(Error::LogRemovalUnknown)
        } else {
            Ok(answer)
        }
    }

    /// Ecran retouche dans sa liste : ses copies dans l'heure principale suivent, comme sur le serveur.
    fn follow_screen(&mut self, at: DateTime, list: i32, gone: &[LogEntryRemovalLineDto]) {
        let Some(mut main) = self.hour_of(LogListDto::MAIN_ID, at).cloned() else {
            return;
        };
        if main.entries.iter().any(|e| e.screen_list_id == Some(list)) {
            main.entries
                .retain(|e| e.screen_list_id != Some(list) || !gone.iter().any(|g| g.title == e.title && g.artist == e.artist));
            self.store_timed(main);
        }
    }
}
