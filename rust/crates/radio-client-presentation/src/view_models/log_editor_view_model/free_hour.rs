//! Heure libre, et retrait d'un ecran d'une heure (contrat 1.29).

use radio_client_core::Error;
use radio_contracts::{DateTime, DateTimeKind, free_hour_on_air_rules, free_hour_rules};

use super::{Entry, Hour, LogEditorViewModel, LogEntryViewModel, capitalize, loading::next_hour, plural};
use crate::{
    services::{ConfirmRequest, ConfirmSeverity},
    view_models::time_text,
};

impl LogEditorViewModel {
    /// Masques face a un serveur qui ne connait pas l'heure libre.
    pub fn show_free_hour_gestures(&self) -> bool {
        self.store.supports_free_hours() && self.is_main_list()
    }

    /// Un ecran est affiche et le serveur sait le retirer d'une heure.
    pub fn show_remove_this_screen(&self) -> bool {
        self.store.supports_free_hours() && !self.is_main_list()
    }

    pub(super) fn is_not_past(&self, hour: &Hour) -> bool {
        next_hour(hour.hour_start_utc) > self.now()
    }

    pub(super) fn can_toggle_free_hour(&self) -> bool {
        let possible = |h: Hour| (h.state.get() == 0 || self.is_loaded_not_started(&h)) && self.is_not_past(&h);
        self.show_free_hour_gestures() && !self.is_busy.get() && self.selected_hour.get().is_some_and(possible)
    }

    /// Heure chargee qu'un serveur 1.31 marque encore : son top est a plus de 20 s. Le serveur juge sur la playlist et dit la raison d'un refus.
    fn is_loaded_not_started(&self, hour: &Hour) -> bool {
        hour.is_loaded()
            && self.store.supports_loaded_free_hours()
            && free_hour_on_air_rules::before_its_start(hour.hour_start_utc, self.now())
    }

    pub fn free_hour_label(&self) -> &'static str {
        if self.selected_hour.get().is_some_and(|h| h.is_free.get()) {
            "Rendre ordinaire"
        } else {
            free_hour_rules::LABEL
        }
    }

    /// Ce que le geste fera, ou pourquoi il est grise.
    pub fn free_hour_hint(&self) -> &'static str {
        let Some(h) = self.selected_hour.get() else {
            return "Choisissez une heure.";
        };
        let is_free = h.is_free.get();
        if !h.is_generated() {
            "Heure non générée : générez-la d'abord."
        } else if h.is_loaded() && !self.store.supports_loaded_free_hours() {
            "Heure déjà chargée dans la playlist d'antenne : ce serveur ne la marque plus (contrat 1.31 requis pour marquer une heure chargée). Mettez le serveur à jour."
        } else if h.is_loaded() && !self.is_loaded_not_started(&h) {
            "L'heure a commencé à l'antenne (ou part dans moins de 20 secondes) : elle ne peut plus être marquée ni rendue ordinaire."
        } else if h.is_loaded() && is_free {
            "Rendre l'heure ordinaire : déjà chargée, elle garde ses lignes telles qu'elles sont dans la playlist d'antenne ; l'heure suivante partira à son top."
        } else if h.is_loaded() {
            "Déjà chargée : elle passera en entier, ses heures fixes internes sont retirées aussi dans la playlist d'antenne (son top reste). L'heure suivante reprendra à sa fin (confirmation)."
        } else if !self.is_not_past(&h) {
            "Heure passée."
        } else if is_free {
            "Rendre l'heure ordinaire : l'heure suivante partira de nouveau à son top et coupera ce qui joue encore. Les heures fixes retirées ne reviennent pas."
        } else {
            "L'heure passera en entier, même au-delà de 60:00 : rien n'y sera coupé ni sauté. L'heure suivante reprendra à sa fin, sur ce qu'elle prévoit à cet instant (confirmation)."
        }
    }

    /// Bandeau de l'heure libre choisie : sa duree, et ce que fera l'heure suivante, calcule sur le plan avec la regle du chargeur. Vide hors heure libre.
    pub fn free_hour_banner(&self) -> String {
        let Some((hour, dto)) = self
            .selected_hour
            .get()
            .filter(|h| self.is_main_list() && h.is_free.get())
            .and_then(|h| h.dto().map(|dto| (h, dto)))
        else {
            return String::new();
        };
        let start = hour.hour_start_utc;
        let next = next_hour(start);
        let next_label = format!("{:02} h", next.in_zone(self.zone).hour());
        let end = start.add_ms(dto.planned_ms.max(0).into());
        let length = end - start;
        let nothing: [String; 0] = [];
        if end <= next {
            return free_hour_rules::banner(length, &next_label, None, None, &nothing, 0, false);
        }
        const SECOND: i64 = 10_000_000;
        let rounded = DateTime::from_ticks((end.ticks() + SECOND / 2) / SECOND * SECOND, DateTimeKind::Utc);
        let resume_at = time_text::time_of_day(rounded.in_zone(self.zone).naive());
        let resume_at = Some(resume_at.as_str());
        let after = self
            .hour_at(next)
            .and_then(|h| h.dto())
            .or_else(|| self.after_day.get().filter(|after| after.hour_start_utc == next));
        let Some(after) = after.filter(|after| !after.entries.is_empty()) else {
            return free_hour_rules::banner(length, &next_label, resume_at, None, &nothing, 0, false);
        };
        let count = after.entries.len() as i32;
        if after.is_free {
            return free_hour_rules::banner(length, &next_label, resume_at, None, &nothing, count, true);
        }
        let mut lines = after.entries.clone();
        lines.sort_by_key(|e| e.position);
        let plan: Vec<_> = lines
            .iter()
            .map(|e| {
                let ms = if e.air_length_ms > 0 { e.air_length_ms } else { e.duration_ms };
                (e.scheduled_at_utc, ms, e.screen_list_id)
            })
            .collect();
        let n = free_hour_rules::resume_index(&plan, end);
        let name = |e: &radio_contracts::LogEntryDto| time_text::item_label(&e.artist, &e.title);
        // Un emplacement voice track encore vide n'est jamais diffuse : la reprise se fait sur la ligne d'apres.
        let resume = lines.iter().skip(n).find(|e| !e.is_empty_voice_slot()).map(name);
        let skipped: Vec<String> = lines.iter().take(n).map(name).collect();
        free_hour_rules::banner(length, &next_label, resume_at, resume.as_deref(), &skipped, count, false)
    }

    pub fn has_free_hour_banner(&self) -> bool {
        !self.free_hour_banner().is_empty()
    }

    /// Marquer demande une confirmation : les heures fixes internes sont retirees et ne reviennent pas. Rendre ordinaire, non.
    pub(super) async fn toggle_free_hour(&self) {
        let Some(hour) = self.selected_hour.get() else { return };
        let free = !hour.is_free.get();
        let (at, label, was_loaded) = (hour.hour_start_utc, hour.label.clone(), hour.is_loaded());
        if free {
            let fixed = hour.lines().iter().skip(1).filter(|l| l.dto.timing != 0).count();
            let times = match fixed {
                0 => String::new(),
                1 => " Son heure fixe interne est retirée (elle ne reviendra pas si vous la rendez ordinaire).".to_owned(),
                n => format!(
                    " Ses {n} heures fixes ou souples internes sont retirées (elles ne reviendront pas si vous la rendez ordinaire)."
                ),
            };
            // Serveur 1.31 : un evenement a heure fixe ne coupe plus une heure libre ; avant, si.
            let events = if self.store.supports_loaded_free_hours() {
                " Un événement à heure fixe ne la coupe pas non plus : un écran pub inséré à heure fixe passe après la ligne à l'antenne (retirez-le de l'heure s'il ne doit pas passer)."
            } else {
                " Seul un événement à heure fixe (un écran pub inséré par son événement à heure fixe) coupe encore l'heure libre : retirez-le de l'heure."
            };
            let loaded = if was_loaded {
                " Elle est déjà dans la playlist d'antenne : la règle s'applique tout de suite à ses lignes à venir."
            } else {
                ""
            };
            let severity = if fixed > 0 {
                ConfirmSeverity::Destructive
            } else {
                ConfirmSeverity::Normal
            };
            let question = ConfirmRequest::new(
                format!("Passer l'heure {label} en heure libre ?"),
                format!(
                    "Elle partira à son top et passera en entier, même au-delà de 60:00 : ni le top ni les heures fixes de l'heure suivante ne la couperont.{times}{loaded} L'heure suivante reprendra à sa fin réelle, sur ce qu'elle prévoit à cet instant : ce qu'elle prévoyait avant, top compris, ne passera pas. Si la fin change (titre ajouté ou retiré, pause), le serveur recale l'heure suivante en AUTO seulement : en ASSIST, en LIVE, en pause ou quand un studio local tient l'antenne, elle garde son dernier calage.{events}"
                ),
                "Passer en heure libre",
                severity,
            );
            if !self.dialogs.confirm(question.or_else("Garder l'heure ordinaire")).await {
                return;
            }
        }
        self.run(async {
            let dto = self
                .call(move |store, station| async move { store.set_hour_free(station, at, free).await })
                .await?;
            self.apply_hour(dto, None);
            let on_air = if was_loaded { " (la playlist d'antenne suit)" } else { "" };
            self.set_status(
                if free {
                    format!("Heure {label} passée en heure libre : elle passera en entier{on_air}")
                } else {
                    format!("Heure {label} redevenue ordinaire{on_air}")
                },
                false,
            );
            Ok(())
        })
        .await;
    }

    // ------------------------------------------------------------------ retirer un ecran de l'heure

    /// `first` : premiere ligne d'un ecran, dans une heure planifiee de la liste principale.
    pub(super) fn can_remove_screen_from_hour(&self, first: Option<&LogEntryViewModel>) -> bool {
        let hour = first.filter(|first| first.is_in_screen()).and_then(LogEntryViewModel::hour);
        self.show_free_hour_gestures() && !self.is_busy.get() && hour.is_some_and(|h| h.state.get() == 0 && self.is_not_past(&h))
    }

    pub(super) async fn remove_screen_from_hour(&self, first: Option<Entry>) {
        let Some(first) = first else { return };
        let Some((list, hour)) = first.dto.screen_list_id.zip(first.hour()) else {
            return;
        };
        let name = first.screen_name().unwrap_or("écran");
        self.remove_screen(&hour, list, name, &screen_lines(&hour, list), false).await;
    }

    pub(super) fn can_remove_this_screen(&self) -> bool {
        let possible =
            |h: Hour| h.is_editable() && self.is_not_past(&h) && self.main_loaded.with(|loaded| !loaded.contains(&h.hour_start_utc));
        self.show_remove_this_screen() && !self.is_busy.get() && self.selected_hour.get().is_some_and(possible)
    }

    /// « Retirer cet écran de l'heure », quand sa liste est affichee.
    pub(super) async fn remove_this_screen(&self) {
        if let Some(hour) = self.selected_hour.get() {
            let lines: Vec<String> = hour.lines().iter().map(|l| l.label()).collect();
            self.remove_screen(&hour, self.list_id(), &self.list_name(), &lines, false).await;
        }
    }

    /// L'ecran est vide pour cette heure dans sa liste, son evenement n'y insere plus rien. `is_confirmed` : la question a deja ete posee.
    pub(super) async fn remove_screen(&self, hour: &Hour, list: i32, name: &str, lines: &[String], is_confirmed: bool) {
        if !self.store.supports_free_hours() {
            self.set_status(capitalize(free_hour_rules::TOO_OLD), true);
            return;
        }
        let (at, label) = (hour.hour_start_utc, &hour.label);
        if !is_confirmed {
            const SHOWN: usize = 4;
            let mut shown = lines.iter().take(SHOWN).map(|l| format!("« {l} »")).collect::<Vec<_>>().join(", ");
            if let Some(more) = lines.len().checked_sub(SHOWN).filter(|more| *more > 0) {
                shown += &format!(" et {more} autre{}", plural(more));
            }
            let what = match lines.len() {
                0 => "Il ne passera pas".to_owned(),
                1 => format!("Sa ligne ({shown}) ne passera pas"),
                n => format!("Ses {n} lignes ({shown}) ne passeront pas"),
            };
            let question = ConfirmRequest::destructive(
                format!("Retirer l'écran « {name} » de l'heure {label} ?"),
                format!(
                    "{what} à {label} : l'écran est vidé pour cette heure dans sa liste, son événement n'insérera rien. Les autres heures de l'écran ne changent pas ; les campagnes gardent leurs réservations (le relevé comptera un passage de moins)."
                ),
                "Retirer l'écran",
            );
            if !self.dialogs.confirm(question.or_else("Garder l'écran")).await {
                return;
            }
        }
        self.run(async {
            let main = self
                .call(move |store, station| async move { store.remove_screen_from_hour(station, at, list).await })
                .await;
            let main = match main {
                // Sans reponse, l'ecran a peut-etre ete retire : jamais « refusé », l'heure est relue.
                Err(Error::LogEditOutcomeUnknown(message)) => {
                    self.load(Some(at)).await;
                    self.set_status(message, false);
                    return Ok(());
                }
                main => main?,
            };
            if self.is_main_list() {
                self.apply_hour(main, None);
            } else {
                self.load(Some(at)).await;
            }
            self.set_status(format!("Écran « {name} » retiré de l'heure {label}"), false);
            Ok(())
        })
        .await;
    }
}

/// Noms des lignes d'un ecran dans une heure.
pub(super) fn screen_lines(hour: &Hour, list: i32) -> Vec<String> {
    let lines = hour.lines();
    let of_screen = lines.iter().filter(|l| l.dto.screen_list_id == Some(list));
    of_screen.map(|l| l.label()).collect()
}
