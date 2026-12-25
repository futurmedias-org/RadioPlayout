//! Selection de plusieurs lignes et retrait groupe (contrat 1.32).
//!
//! La ligne choisie reste la ligne courante ; la selection est l'ensemble des lignes marquees, designees par leur numero. Ctrl+clic ajoute ou enleve une ligne,
//! Maj+clic et Maj+↑/↓ etendent depuis l'ancre, Ctrl+A prend l'heure choisie ; un clic simple revient a une seule ligne.

use std::collections::HashSet;

use indexmap::{IndexMap, IndexSet};
use radio_client_core::Error;
use radio_contracts::{
    DateTime, ItemKind, LogEntriesRemovalDto,
    log_bulk_removal::{self, KeptLine, RemovedHour},
};

use super::{Entry, LogEditorViewModel, LogEntryViewModel, capitalize, is_same, screens::campaign_of};
use crate::{services::ConfirmRequest, support::count, view_models::time_text};

impl LogEditorViewModel {
    /// Lignes choisies, dans l'ordre de la journee.
    pub fn marked_entries(&self) -> Vec<Entry> {
        self.marked.with(|marked| {
            let lines = |lines: &[Entry]| lines.iter().filter(|e| marked.contains(&e.id())).cloned().collect();
            if marked.is_empty() {
                Vec::new()
            } else {
                self.day_entries.with(lines)
            }
        })
    }

    pub fn marked_count(&self) -> usize {
        self.marked.with(|marked| {
            let count = |lines: &[Entry]| lines.iter().filter(|e| marked.contains(&e.id())).count();
            if marked.is_empty() { 0 } else { self.day_entries.with(count) }
        })
    }

    /// « Retirer » les retire toutes, les gestes d'une seule ligne sont grises.
    pub fn has_multi_selection(&self) -> bool {
        self.marked.with(HashSet::len) > 1 && self.marked_count() > 1
    }

    pub fn is_marked(&self, entry: &LogEntryViewModel) -> bool {
        self.is_id_marked(entry.id())
    }

    fn is_id_marked(&self, id: i64) -> bool {
        self.marked.with(|marked| marked.contains(&id))
    }

    fn first_marked(&self) -> Option<Entry> {
        self.marked.with(|marked| {
            self.day_entries
                .with(|lines| lines.iter().find(|e| marked.contains(&e.id())).cloned())
        })
    }

    fn set_marks(&self, marks: impl IntoIterator<Item = i64>) {
        self.marked.set(marks.into_iter().collect::<HashSet<_>>());
    }

    /// Un choix ordinaire revient a une seule ligne. Pendant une relecture, la ligne choisie passe a vide puis revient : rien de cela ne touche la selection.
    pub(super) fn on_selection_moved(&self, entry: Option<&Entry>) {
        let id = entry.map(|e| e.id());
        if self.extending.get() || self.is_busy.get() || (id.is_some() && id == self.current.get()) {
            return;
        }
        self.current.set(id);
        self.anchor.set(id);
        self.set_marks(id);
        self.marks_changed.raise(&());
    }

    /// Fin d'une relecture : les lignes marquees disparues sont oubliees. La ligne courante revenue garde la selection ; disparue, la premiere des lignes qui
    /// restent la remplace ; sinon, seule la ligne que la relecture a choisie l'est.
    pub(super) fn reconcile_after_reread(&self) {
        let alive: HashSet<i64> = self.day_entries.with(|lines| lines.iter().map(|e| e.id()).collect());
        self.marked.update(|marked| marked.retain(|id| alive.contains(id)));
        self.anchor.set(self.anchor.get().filter(|id| alive.contains(id)));
        let current = self.selected_entry.get();
        if let Some(current) = &current {
            let id = current.id();
            let is_gone = self.current.get().is_some_and(|was| !alive.contains(&was));
            let left = self.first_marked().filter(|_| is_gone && self.marked.with(HashSet::len) > 1);
            if self.is_id_marked(id) {
                self.current.set(Some(id));
            } else if let Some(first) = left {
                self.move_current(&first);
            } else {
                self.set_marks([id]);
                self.current.set(Some(id));
                self.anchor.set(Some(id));
            }
        } else {
            self.current.set(None);
        }
        self.anchor.set(self.anchor.get().or(self.current.get()));
        self.marks_changed.raise(&());
    }

    /// Clic sur la ligne courante alors que plusieurs sont choisies : la liste ne change rien, on revient a cette seule ligne.
    pub fn plain_click(&self, entry: &Entry) {
        if self.has_multi_selection() && is_same(Some(entry), self.selected_entry.get().as_ref()) {
            self.clear_marks();
        }
    }

    fn move_current(&self, entry: &Entry) {
        self.extending.set(true);
        self.selected_entry.set(Some(entry.clone()));
        self.current.set(Some(entry.id()));
        self.extending.set(false);
    }

    /// Lignes des blocs deplies : une plage ne prend pas celles d'une heure repliee.
    fn visible_lines(&self) -> Vec<Entry> {
        let is_visible = |e: &&Entry| e.hour().is_none_or(|h| h.is_expanded.get());
        self.day_entries.with(|lines| lines.iter().filter(is_visible).cloned().collect())
    }

    /// Ctrl+clic : la ligne entre dans la selection ou en sort, et devient l'ancre.
    pub fn toggle_mark(&self, entry: &Entry) {
        if self.day_entries.index_of(entry).is_none() {
            return;
        }
        let id = entry.id();
        let current = self.selected_entry.get();
        self.marked.update(|marked| marked.extend(current.as_ref().map(|e| e.id())));
        self.anchor.set(Some(id));
        if self.is_id_marked(id) && self.marked.with(HashSet::len) > 1 {
            self.marked.update(|marked| {
                marked.remove(&id);
            });
            if let Some(other) = self.first_marked().filter(|_| is_same(current.as_ref(), Some(entry))) {
                self.move_current(&other);
            }
        } else {
            self.marked.update(|marked| {
                marked.insert(id);
            });
            self.move_current(entry);
        }
        self.marks_changed.raise(&());
    }

    /// Maj+clic : de l'ancre a la ligne visee, qui devient la ligne courante.
    pub fn extend_to(&self, entry: &Entry) {
        let lines = self.visible_lines();
        let Some(to) = lines.iter().position(|e| is_same(Some(e), Some(entry))) else {
            return;
        };
        let anchor = self.anchor.get().or_else(|| self.selected_entry.get().map(|e| e.id()));
        let from = lines.iter().position(|e| Some(e.id()) == anchor).unwrap_or_else(|| {
            self.anchor.set(Some(entry.id()));
            to
        });
        self.set_marks(lines[from.min(to)..=from.max(to)].iter().map(|e| e.id()));
        self.move_current(entry);
        self.marks_changed.raise(&());
    }

    /// Maj+↑ / Maj+↓.
    pub(super) fn extend_selection(&self, delta: i32) {
        let lines = self.visible_lines();
        let Some(current) = self.selected_entry.get() else { return };
        let Some(at) = lines.iter().position(|e| is_same(Some(e), Some(&current))) else {
            return;
        };
        let next = match delta {
            ..0 => at.saturating_sub(1),
            0 => at,
            _ => (at + 1).min(lines.len() - 1),
        };
        self.anchor.set(self.anchor.get().or(Some(current.id())));
        self.extend_to(&lines[next]);
    }

    /// Ctrl+A : l'heure choisie, ses ecrans compris (la confirmation dira qu'ils restent).
    pub(super) fn select_all_in_hour(&self) {
        let Some(hour) = self.selected_hour.get() else { return };
        let lines = hour.lines();
        let Some(first) = lines.first() else { return };
        self.set_marks(lines.iter().map(|e| e.id()));
        self.anchor.set(Some(first.id()));
        if self.selected_entry.get().and_then(|e| e.hour()).as_ref() != Some(&hour) {
            self.move_current(first);
        }
        self.marks_changed.raise(&());
    }

    /// Revient a la seule ligne courante.
    pub fn clear_marks(&self) {
        let id = self.selected_entry.get().map(|e| e.id());
        self.set_marks(id);
        if id.is_some() {
            self.anchor.set(id);
            self.current.set(id);
        }
        self.marks_changed.raise(&());
    }

    // ------------------------------------------------------------------ retrait groupe

    /// Pourquoi une ligne choisie ne partira pas ; `None` si elle part.
    fn keep_reason(&self, entry: &LogEntryViewModel, now: DateTime) -> Option<&'static str> {
        let hour = entry.hour().or_else(|| self.selected_hour.get());
        log_bulk_removal::line_refusal(&entry.dto, hour.map_or(0, |h| h.state.get()), now)
    }

    fn can_remove_marked(&self) -> bool {
        let now = self.now();
        !self.is_busy.get()
            && self.store.supports_bulk_removal()
            && self.marked_entries().iter().any(|e| self.keep_reason(e, now).is_none())
    }

    /// « Retirer » : une ligne, un ecran, ou toutes les lignes choisies.
    pub(super) fn can_remove_selection(&self) -> bool {
        if self.has_multi_selection() {
            self.can_remove_marked()
        } else if self.is_screen_selection() {
            self.can_remove_screen_selection()
        } else {
            self.can_edit_entry()
        }
    }

    pub fn remove_label(&self) -> String {
        if self.has_multi_selection() {
            format!("Retirer {} lignes", self.marked_count())
        } else {
            self.single_remove_label().to_owned()
        }
    }

    /// Ce que « Retirer » fera, ou pourquoi il est grise.
    pub fn remove_hint(&self) -> String {
        if !self.has_multi_selection() {
            return self.single_remove_hint();
        }
        if !self.store.supports_bulk_removal() {
            return capitalize(log_bulk_removal::TOO_OLD);
        }
        let marked = self.marked_entries();
        let now = self.now();
        let reasons: Vec<_> = marked.iter().map(|e| self.keep_reason(e, now)).collect();
        if let Some(reasons) = reasons.into_iter().collect::<Option<IndexSet<_>>>() {
            let reasons: Vec<_> = reasons.into_iter().collect();
            return format!("Aucune des lignes choisies ne peut être retirée : {}.", reasons.join(", "));
        }
        format!(
            "Retirer les {} lignes choisies (Suppr, confirmation qui dit lesquelles restent et pourquoi)",
            marked.len()
        )
    }

    /// « 5 lignes choisies · 14:00 et 15:00 ».
    pub fn marked_text(&self) -> String {
        let marked = self.marked_entries();
        let hours: IndexSet<String> = marked.iter().filter_map(|e| e.hour()).map(|h| h.label.clone()).collect();
        let hours: Vec<_> = hours.into_iter().collect();
        let hours = if hours.is_empty() {
            String::new()
        } else {
            format!(" · {}", log_bulk_removal::hours(&hours))
        };
        format!("{} lignes choisies{hours}", marked.len())
    }

    /// La confirmation dit combien de lignes partent, lesquelles et de quelles heures, ce qui restera et pourquoi. Seules les lignes annoncees sont envoyees ; le
    /// serveur tranche et dit ce qu'il a garde.
    pub(super) async fn remove_marked(&self) {
        if !self.store.supports_bulk_removal() {
            self.set_status(capitalize(log_bulk_removal::TOO_OLD), true);
            return;
        }
        let marked = self.marked_entries();
        let now = self.now();
        let mut go: Vec<Entry> = Vec::new();
        let mut stay = Vec::new();
        for entry in &marked {
            match self.keep_reason(entry, now) {
                None => go.push(entry.clone()),
                Some(reason) => stay.push(KeptLine {
                    hour: hour_label(entry),
                    line: line_name(entry),
                    reason: reason.to_owned(),
                }),
            }
        }
        let Some(first) = go.first() else {
            self.set_status(self.remove_hint(), true);
            return;
        };
        let mut by_hour: IndexMap<String, Vec<String>> = IndexMap::new();
        for entry in &go {
            by_hour.entry(hour_label(entry)).or_default().push(line_name(entry));
        }
        let hours: Vec<&String> = by_hour.keys().filter(|h| !h.is_empty()).collect();
        let question = log_bulk_removal::question(count(go.len()), &hours);
        let by_hour: Vec<_> = by_hour.into_iter().map(|(hour, lines)| RemovedHour { hour, lines }).collect();
        let detail = log_bulk_removal::detail(&by_hour, &stay) + &self.spots_sentence(&go);
        let verb = if go.len() == 1 {
            "Retirer 1 ligne".to_owned()
        } else {
            format!("Retirer {} lignes", go.len())
        };
        let request = ConfirmRequest::destructive(question, detail, verb).or_else("Garder les lignes");
        if !self.dialogs.confirm(request).await {
            return;
        }
        let ids: Vec<i64> = go.iter().map(|e| e.id()).collect();
        let first_hour = first.hour().map(|h| h.hour_start_utc);
        let mut to_say = None;
        self.run(async {
            let sent = ids.clone();
            let done = self
                .call(move |store, station| async move { store.remove_entries(station, &sent).await })
                .await;
            match done {
                Ok(done) => to_say = self.show_removal(done, &marked, first_hour, first.position()).await,
                Err(Error::LogRemovalUnknown) => to_say = self.look_for(&ids, first_hour).await,
                Err(Error::NotSupported(message)) => {
                    self.set_status(capitalize(&message) + " Rien n'a été retiré.", true);
                }
                Err(error) => return Err(error),
            }
            Ok(())
        })
        .await;
        if let Some((title, said)) = to_say {
            self.dialogs.info(&title, &said).await;
        }
    }

    /// Sans reponse, les lignes sont peut-etre retirees : le log relu le dit, jamais « refusé ». Rend la fenetre a montrer.
    async fn look_for(&self, ids: &[i64], first_hour: Option<DateTime>) -> Option<(String, String)> {
        self.load(first_hour).await;
        let all = ids.len();
        let left = (!self.has_error.get()).then(|| ids.iter().filter(|id| self.line_of_day(**id).is_some()).count());
        self.clear_marks();
        let said = match left {
            None => format!(
                "Le serveur ne répond pas : les {all} lignes sont peut-être retirées. Le log n'a pas pu être relu ; vérifiez-le avant de recommencer."
            ),
            Some(0) => {
                format!("Le serveur n'a pas répondu à temps, mais le log relu le confirme : les {all} lignes sont retirées.")
            }
            Some(left) if left == all => format!(
                "Le serveur n'a pas répondu à temps. Les {all} lignes sont toujours dans le log relu : recommencez si elles doivent partir."
            ),
            Some(left) => format!(
                "Le serveur n'a pas répondu à temps. Le log relu montre {} ligne(s) retirée(s) et {left} toujours là : vérifiez avant de recommencer.",
                all - left
            ),
        };
        self.set_status(said.clone(), left != Some(0));
        (left != Some(0)).then(|| ("Retrait : pas de réponse du serveur".to_owned(), said))
    }

    async fn show_removal(
        &self,
        done: LogEntriesRemovalDto,
        marked: &[Entry],
        first_hour: Option<DateTime>,
        first_position: i32,
    ) -> Option<(String, String)> {
        let read: HashSet<DateTime> = done.hours.iter().map(|h| h.hour_start_utc).collect();
        for hour in done.hours {
            self.apply_hour(hour, None);
        }
        let touched: IndexSet<DateTime> = done.removed.iter().filter_map(|r| r.hour_start_utc).collect();
        // Une heure ecrite que le serveur n'a pas pu relire.
        if touched.iter().any(|t| !read.contains(t)) {
            self.load(first_hour).await;
        }
        // La ligne courante est celle qui a pris la place de la premiere ligne retiree.
        if let Some(hour) = first_hour.and_then(|at| self.hour_at(at)) {
            let lines = hour.lines();
            if let Some(last) = lines.len().checked_sub(1) {
                if self.selected_hour.get().as_ref() != Some(&hour) {
                    self.selected_hour.set(Some(hour));
                }
                let at = usize::try_from(first_position).unwrap_or(0).min(last);
                self.selected_entry.set(Some(lines[at].clone()));
            }
        }
        self.clear_marks();
        let label = |at: DateTime| self.hour_at(at).map(|h| h.label.clone());
        let hours: Vec<String> = touched.into_iter().filter_map(label).collect();
        let hours = if hours.is_empty() {
            String::new()
        } else {
            format!(" ({})", log_bulk_removal::hours(&hours))
        };
        let removed = match done.removed.len() {
            0 => "Aucune ligne retirée".to_owned(),
            1 => format!("1 ligne retirée{hours}"),
            n => format!("{n} lignes retirées{hours}"),
        };
        if done.kept.is_empty() {
            self.set_status(removed, false);
            return None;
        }
        let kept: Vec<KeptLine> = done
            .kept
            .into_iter()
            .map(|kept| KeptLine {
                hour: kept.hour_start_utc.and_then(label).unwrap_or_default(),
                line: match marked.iter().find(|e| e.id() == kept.entry_id) {
                    Some(entry) => line_name(entry),
                    None if kept.title.is_empty() => format!("ligne n° {}", kept.entry_id),
                    None => time_text::item_label(&kept.artist, &kept.title),
                },
                reason: kept.reason.unwrap_or_else(|| log_bulk_removal::KEPT_UNKNOWN.to_owned()),
            })
            .collect();
        let said = format!("{removed}. {}", log_bulk_removal::kept_sentence(&kept, true));
        self.set_status(said.clone(), done.removed.is_empty());
        Some((removed, said))
    }

    /// Liste d'un ecran pub affichee : les spots qui partent, leur campagne, et ce que deviennent les campagnes.
    fn spots_sentence(&self, go: &[Entry]) -> String {
        if self.is_main_list() {
            return String::new();
        }
        let spots: Vec<&Entry> = go.iter().filter(|e| e.dto.kind == ItemKind::Ad).collect();
        if spots.is_empty() {
            return String::new();
        }
        let name = |e: &&Entry| {
            let campaign = campaign_of(e.dto.source_label.as_deref()).map(|c| format!(" (campagne « {c} »)"));
            format!("« {} »{}", e.label(), campaign.unwrap_or_default())
        };
        let shown = usize::try_from(log_bulk_removal::SHOWN).unwrap_or(0);
        let named: Vec<String> = spots.iter().take(shown).map(name).collect();
        let tail = match spots.len() - named.len() {
            0 => String::new(),
            1 => " et 1 autre".to_owned(),
            more => format!(" et {more} autres"),
        };
        let what = if spots.len() == 1 {
            "1 spot quitte".to_owned()
        } else {
            format!("{} spots quittent", spots.len())
        };
        format!(
            " Écran « {} » : {what} l'écran, {}{tail}. Les campagnes gardent leurs réservations : le relevé comptera un passage de moins.",
            self.list_name(),
            named.join(", ")
        )
    }
}

fn hour_label(entry: &LogEntryViewModel) -> String {
    entry.hour().map(|h| h.label.clone()).unwrap_or_default()
}

/// « Artiste — Titre », « Voix à enregistrer · VT après l'ouverture » pour un emplacement vide.
fn line_name(entry: &LogEntryViewModel) -> String {
    if entry.is_empty_voice_slot() && !entry.slot_label().is_empty() {
        format!("Voix à enregistrer · {}", entry.slot_label())
    } else {
        entry.label()
    }
}
