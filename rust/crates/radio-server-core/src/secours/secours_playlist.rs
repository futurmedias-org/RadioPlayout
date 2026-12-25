use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use radio_automation::Playlist;
use radio_contracts::DateTime;

use super::secours_model::{SecoursLive, SecoursLogHour, SecoursPlan};
use crate::scheduling::log_loader::apply_free_hours_offline;
use crate::support::lock;

/// La playlist du secours le temps d'une coupure : copie de l'instantane (ce qui joue et ce qui est en attente), puis les heures du log pas encore chargees. Heure libre
/// (complement ADR-0011 du 2026-11-17) : la meme regle que le serveur, sans base ([`apply_free_hours_offline`]) : l'heure qui suit une heure libre qui deborde reprend a
/// sa fin, sur ce qu'elle prevoit a cet instant ; rien ne coupe l'heure libre a son top. Appliquee a la prise d'antenne sur toute la playlist, puis seulement aux heures
/// ajoutees en cours de coupure : une heure deja en place n'est jamais recalee (le secours ne recale rien, comme le serveur hors AUTO).
#[derive(Default)]
pub struct SecoursPlaylist {
    playlist: Arc<Playlist>,
    hours: Mutex<Hours>,
}

#[derive(Default)]
struct Hours {
    free: HashSet<DateTime>,
    /// Heures entierement couvertes par une heure libre : retirees, jamais remises par un nouvel ajout des heures du log.
    covered: HashSet<DateTime>,
}

impl SecoursPlaylist {
    pub fn playlist(&self) -> &Arc<Playlist> {
        &self.playlist
    }

    /// Copie de l'instantane (le moteur modifie ses lignes), puis les heures a venir, puis la regle de l'heure libre.
    pub fn start(&self, live: &SecoursLive, plan: Option<&SecoursPlan>, now_utc: DateTime) {
        self.playlist.append_range(live.lines.iter().cloned());
        let hours = &mut *lock(&self.hours);
        if let Some(plan) = plan {
            hours.free.extend(&plan.free_hours);
            self.insert(hours, &plan.hours);
        }
        self.apply_free(hours, now_utc, None);
    }

    /// Heures du log pas encore dans la playlist (sans effet sur une heure deja la, ni sur une heure qu'une heure libre couvre).
    pub fn add_hours(&self, log: &[SecoursLogHour], now_utc: DateTime) {
        let hours = &mut *lock(&self.hours);
        let added = self.insert(hours, log);
        if !added.is_empty() {
            self.apply_free(hours, now_utc, Some(&added));
        }
    }

    fn insert(&self, hours: &mut Hours, log: &[SecoursLogHour]) -> HashSet<DateTime> {
        let mut added = HashSet::new();
        for hour in log {
            let start = hour.hour_start_utc;
            if hour.is_free {
                hours.free.insert(start);
            }
            if !hours.covered.contains(&start) && !self.playlist.insert_hour(start, hour.entries.iter().cloned()).is_empty() {
                added.insert(start);
            }
        }
        added
    }

    fn apply_free(&self, hours: &mut Hours, now_utc: DateTime, only: Option<&HashSet<DateTime>>) {
        if hours.free.is_empty() {
            return;
        }
        let (covered, changed) = self
            .playlist
            .with(|list| apply_free_hours_offline(list, &hours.free, now_utc, only));
        hours.covered.extend(covered);
        if changed > 0 {
            self.playlist.touch();
        }
    }
}
