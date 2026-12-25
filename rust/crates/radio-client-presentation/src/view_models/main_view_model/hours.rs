//! Heures de log : le menu « HEURES », « Retirer », « Recharger » quand le LOG a change, et le nettoyage de la playlist.

use std::{
    collections::{BTreeMap, HashSet},
    rc::Rc,
};

use chrono::TimeDelta;
use radio_client_core::Error;
use radio_contracts::{DateTime, loaded_hour_reload, perm};
use radio_ui::model::Command;

use super::{Line, LogHoursSource, MainViewModel, ReloadHourSource, no_right};
use crate::{
    abstractions::start,
    services::{ConfirmRequest, ConfirmSeverity},
    view_models::{ItemStatus, LoadHourChoice, LoadHourSpec, PlaylistItemViewModel, PlayoutMode, load_hour_choices},
};

fn elements(count: usize) -> String {
    if count == 1 {
        "1 élément".to_owned()
    } else {
        format!("{count} éléments")
    }
}

/// Ligne du menu qui n'est pas une heure a charger.
fn entry(hour: &str, label: String, is_available: bool) -> LoadHourSpec {
    LoadHourSpec {
        hour_start_utc: DateTime::default(),
        hour: hour.to_owned(),
        label,
        detail: String::new(),
        at_current_time: false,
        is_available,
        is_current: false,
    }
}

fn unavailable(why: String) -> Rc<LoadHourChoice> {
    let nothing = Rc::new(());
    LoadHourChoice::new(
        entry("", why, false),
        Command::from_fn(|_| {}).when(&Rc::downgrade(&nothing), |()| false),
    )
}

impl MainViewModel {
    pub fn set_log_hours_source(&self, source: Option<LogHoursSource>) {
        self.log_hours_source.replace(source);
    }

    pub fn log_hours_source(&self) -> Option<LogHoursSource> {
        self.log_hours_source.borrow().clone()
    }

    pub fn set_reload_hour_source(&self, source: Option<ReloadHourSource>) {
        self.reload_hour_source.replace(source);
    }

    /// Le serveur relie accepte le LOG d'une heure chargee et sait la recharger ; absent ou faux : ni puce ni bouton.
    pub fn set_reloads_hours(&self, reloads: Option<Rc<dyn Fn() -> bool>>) {
        self.reloads_hours.replace(reloads);
    }

    fn hour_label(&self, hour: DateTime) -> String {
        PlaylistItemViewModel::hour_label(hour, self.station_time_zone.get())
    }

    /// Le serveur met la prochaine heure planifiee dans la playlist sans attendre son chargement automatique (vers H:45).
    pub(super) fn load_next_hour(&self) {
        if !self.may_edit_playlist.get() {
            self.last_info.set(no_right(perm::ANTENNE_PLAYLIST));
        } else if !self.is_linked() {
            self.last_info.set("Sans serveur relié, il n'y a pas de programmation à charger");
        } else {
            self.send_then(
                |air| air.load_next_hour(),
                Some("Heure suivante chargée dans la playlist".to_owned()),
                |_| {},
            );
        }
    }

    /// Menu « HEURES », relu a chaque ouverture : vider ce qui reste a venir, retirer ou recharger une heure presente, puis les heures du jour a charger.
    pub(super) async fn refresh_hour_choices(self: Rc<Self>) {
        let choices = &self.hour_choices;
        choices.clear();
        let clear = entry("", "Vider la playlist (ce qui reste à venir)…".to_owned(), true);
        choices.push(LoadHourChoice::new(clear, self.clear_pending_command.clone()));
        let mut hours: BTreeMap<DateTime, Vec<Line>> = BTreeMap::new();
        for line in self.playlist.to_vec().into_iter().filter(|p| p.is_queued()) {
            if let Some(hour) = line.log_hour_utc.get() {
                hours.entry(hour).or_default().push(line);
            }
        }
        for (hour, lines) in hours {
            let label = self.hour_label(hour);
            let remove = entry(&label, format!("Retirer {label} de la playlist ({})…", elements(lines.len())), true);
            choices.push(LoadHourChoice::new(
                remove,
                Command::new(&self.this, move |vm: &Self| vm.remove_log_hour(hour)),
            ));
            if let Some(first) = lines.first().filter(|_| self.log_changed_hours.get().contains(&hour)) {
                let reload = entry(&label, format!("Recharger {label} (LOG modifié)…"), true);
                let (run, can) = (first.clone(), first.clone());
                let command = Command::future(&self.this, move |vm: Rc<Self>| {
                    let line = run.clone();
                    async move { vm.reload_hour(&line).await }
                });
                choices.push(LoadHourChoice::new(
                    reload,
                    command.when(&self.this, move |vm: &Self| vm.can_reload_hour(&can)),
                ));
            }
        }
        let Some(source) = self.log_hours_source().filter(|_| self.is_linked()) else {
            choices.push(unavailable(
                "Sans serveur relié, il n'y a pas de programmation à charger".to_owned(),
            ));
            return;
        };
        let (now, zone) = (DateTime::utc_now(), self.station_time_zone.get());
        let (from, to) = load_hour_choices::window(now, zone);
        match source(from, to).await {
            Ok(hours) => {
                for spec in load_hour_choices::build(&hours, now, zone) {
                    let chosen = spec.clone();
                    let is_available = spec.is_available;
                    let load =
                        Command::new(&self.this, move |vm: &Self| vm.load_hour(&chosen)).when(&self.this, move |_: &Self| is_available);
                    choices.push(LoadHourChoice::new(spec, load));
                }
            }
            Err(error) => choices.push(unavailable(format!("Programmation illisible : {error}"))),
        }
    }

    /// Charge l'heure choisie. L'heure en cours remplace tout ce qui reste a venir (confirmation quand il y a quelque chose) ; une autre heure part en suivant et
    /// remplace seulement ses propres lignes a venir.
    fn load_hour(&self, spec: &LoadHourSpec) {
        if !self.may_manage_hours.get() {
            self.last_info.set(no_right(perm::ANTENNE_HEURES));
            return;
        }
        let hour = &spec.hour;
        let pending = self.count_where(|p| p.is_queued());
        let question = (spec.is_current && pending > 0).then(|| {
            let what = if pending == 1 {
                "L'élément à venir est remplacé".to_owned()
            } else {
                format!("Les {pending} éléments à venir sont remplacés")
            };
            let how = if spec.at_current_time {
                "calée sur l'heure : les lignes déjà passées quand l'antenne se libère arrivent expirées, l'heure reprend à la ligne prévue à ce moment-là"
            } else {
                "en entier, depuis son début"
            };
            ConfirmRequest::destructive(
                format!("Remplacer la playlist par l'heure {hour} ?"),
                format!(
                    "{what} par l'heure {hour}, {how}. L'élément à l'antenne va jusqu'au bout.\n\nLes heures suivantes retirées reviendront d'elles-mêmes à leur heure."
                ),
                format!("Charger {hour}"),
            )
        });
        let done = if !spec.is_current {
            format!("Heure {hour} chargée en entier, en suivant")
        } else if spec.at_current_time {
            format!("Heure {hour} calée sur l'heure à la place de ce qui était à venir : les lignes passées sont expirées")
        } else {
            format!("Heure {hour} en entier à la place de ce qui était à venir")
        };
        let (start_utc, at_current_time) = (spec.hour_start_utc, spec.at_current_time);
        self.after(question, move |vm| {
            vm.send_then(|air| air.load_hour(start_utc, at_current_time), Some(done), |_| {});
        });
    }

    /// Fait `then` apres l'accord de l'operateur ; tout de suite sans question.
    fn after(&self, question: Option<ConfirmRequest>, then: impl FnOnce(&Self) + 'static) {
        let Some(this) = self.me() else { return };
        start(async move {
            let accepted = match question {
                Some(question) => this.dialogs.confirm(question).await,
                None => true,
            };
            if accepted {
                then(&this);
            }
        });
    }

    // ---- LOG modifie et « Recharger l'heure »

    fn log_hours(&self) -> HashSet<DateTime> {
        self.playlist.with(|lines| {
            lines
                .iter()
                .filter(|p| p.is_queued())
                .filter_map(|p| p.log_hour_utc.get())
                .collect()
        })
    }

    /// Une heure de log arrive dans la playlist ou en part : les heures modifiees sont relues.
    pub(super) fn watch_log_hours(&self) {
        if self.reload_hour_source.borrow().is_none() || self.log_hours_source.borrow().is_none() {
            return;
        }
        let hours = self.log_hours();
        if hours == *self.watched_hours.borrow() {
            return;
        }
        self.watched_hours.replace(hours);
        if let Some(this) = self.me() {
            start(async move { this.refresh_log_changed().await });
        }
    }

    /// Relit au serveur les heures de la playlist dont le LOG a change depuis leur chargement : leur en-tete porte « LOG MODIFIÉ » et « RECHARGER… », et
    /// une alerte le dit une seule fois. Rien ne change a l'antenne : seul le geste de l'operateur recharge.
    pub async fn refresh_log_changed(&self) {
        // Lectures qui se croisent : seule la plus recente s'applique.
        let ticket = self.log_changed_ticket.get() + 1;
        self.log_changed_ticket.set(ticket);
        let hours = self.log_hours();
        let reloads = self.reloads_hours.borrow().clone().is_some_and(|reloads| reloads()) && self.reload_hour_source.borrow().is_some();
        let source = self.log_hours_source().filter(|_| reloads);
        let mut changed = HashSet::new();
        if let Some(((first, last), source)) = hours.iter().min().zip(hours.iter().max()).zip(source) {
            // Lecture impossible : l'etat affiche reste le dernier connu.
            let Ok(read) = source(*first, *last + TimeDelta::hours(1)).await else {
                return;
            };
            if ticket != self.log_changed_ticket.get() {
                return;
            }
            for hour in read.iter().filter(|h| loaded_hour_reload::changed_since_load(h)) {
                changed.insert(hour.hour_start_utc);
                if self
                    .log_changed_announced
                    .borrow_mut()
                    .insert((hour.hour_start_utc, hour.loaded_version))
                {
                    self.last_info.set(format!(
                        "LOG de l'heure {} modifié : la playlist d'antenne passe telle qu'elle était chargée. « RECHARGER… » dans l'en-tête de l'heure y applique le LOG.",
                        self.hour_label(hour.hour_start_utc)
                    ));
                }
            }
        }
        let changed = Rc::new(changed);
        self.log_changed_hours.set(changed.clone());
        PlaylistItemViewModel::apply_hour_headers(&self.playlist.to_vec(), self.station_time_zone.get(), &changed);
    }

    pub(super) fn can_reload_hour(&self, line: &Line) -> bool {
        // La liste est lue pour que la commande suive l'arrivee et le depart des lignes.
        let _ = self.playlist.len();
        let changed = self.log_changed_hours.get();
        self.reload_hour_source.borrow().is_some() && line.log_hour_utc.get().is_some_and(|hour| changed.contains(&hour))
    }

    /// « RECHARGER… » : apercu du serveur, confirmation qui reprend ses phrases, puis rechargement.
    pub(super) async fn reload_hour(&self, line: &Line) {
        let source = self.reload_hour_source.borrow().clone();
        let Some((hour, reload)) = line.log_hour_utc.get().zip(source) else {
            return;
        };
        if !self.may_manage_hours.get() {
            self.last_info.set(no_right(perm::ANTENNE_HEURES));
            return;
        }
        let label = self.hour_label(hour);
        let preview = match reload(hour, false, None).await {
            Ok(preview) => preview,
            Err(Error::NotSupported(why)) => {
                self.last_info.set(why);
                return;
            }
            Err(error) => {
                self.last_info.set(format!("Heure {label} : aperçu impossible ({error})"));
                return;
            }
        };
        if let Some(why) = preview.refusal {
            self.last_info.set(format!("Heure {label} non rechargée : {why}"));
            self.refresh_log_changed().await;
            return;
        }
        let severity = if preview.removes_spot() {
            ConfirmSeverity::Destructive
        } else {
            ConfirmSeverity::Normal
        };
        let question = ConfirmRequest::new(
            preview.confirm_question.unwrap_or_else(|| loaded_hour_reload::question(&label)),
            preview.confirm_detail.unwrap_or_default(),
            loaded_hour_reload::LABEL,
            severity,
        );
        if !self.dialogs.confirm(question.or_else("Garder la playlist")).await {
            return;
        }
        let said = match reload(hour, true, preview.preview_token).await {
            Ok(done) => match done.refusal {
                Some(why) => format!("Heure {label} non rechargée : {why}"),
                None => done.message.unwrap_or_else(|| format!("Heure {label} rechargée")),
            },
            // Sans reponse, l'heure a peut-etre ete rechargee : jamais « refusé », l'etat est relu.
            Err(Error::GenerationOutcomeUnknown(unknown)) => unknown,
            Err(error) => {
                self.last_info.set(format!("Heure {label} non rechargée : {error}"));
                return;
            }
        };
        self.last_info.set(said);
        self.refresh_log_changed().await;
    }

    // ---- retirer une heure, vider

    pub(super) fn can_remove_hour(&self, line: &Line) -> bool {
        self.may_manage_hours.get()
            && line
                .log_hour_utc
                .get()
                .is_some_and(|hour| self.count_where(|p| p.log_hour_utc.get() == Some(hour) && p.is_queued()) > 0)
    }

    /// Les lignes a venir d'une heure de log quittent la playlist apres confirmation. L'heure ne revient pas d'elle-meme : le menu HEURES la remet.
    pub(super) fn remove_log_hour(&self, hour: DateTime) {
        let is_of_hour = move |p: &Line| p.log_hour_utc.get() == Some(hour);
        let label = self.hour_label(hour);
        let what = match self.count_where(|p| is_of_hour(p) && p.is_queued()) {
            0 => {
                self.last_info.set(format!("Plus rien à venir pour l'heure {label}"));
                return;
            }
            1 => "L'élément à venir de cette heure quitte la playlist".to_owned(),
            upcoming => format!("Les {upcoming} éléments à venir de cette heure quittent la playlist"),
        };
        let back = if self.is_linked() {
            "\n\nL'heure ne reviendra pas d'elle-même : pour la remettre, passez par le menu HEURES."
        } else {
            ""
        };
        let question = ConfirmRequest::destructive(
            format!("Retirer l'heure {label} de la playlist ?"),
            format!("{what} ; l'élément à l'antenne va jusqu'au bout.{back}"),
            format!("Retirer {label}"),
        );
        self.after(Some(question), move |vm| {
            if vm.is_linked() {
                vm.send_then(
                    |air| air.remove_hour(hour),
                    Some(format!("Heure {label} retirée de la playlist")),
                    |_| {},
                );
                return;
            }
            let removed = vm.take_upcoming(is_of_hour);
            if vm.next.get().is_some_and(|next| removed.contains(&next)) {
                vm.next.set(None);
            }
            vm.load_next_into_free_deck();
            vm.recompute_backtiming();
            vm.last_info
                .set(format!("Heure {label} retirée de la playlist : {}", elements(removed.len())));
        });
    }

    /// Demonstration : retire des lignes a venir, des decks qui ne jouent pas, et de la selection.
    fn take_upcoming(&self, which: impl Fn(&Line) -> bool) -> Vec<Line> {
        let is_upcoming = |p: &Line| matches!(p.status.get(), ItemStatus::Queued | ItemStatus::Missing) && which(p);
        let removed: Vec<Line> = self.playlist.to_vec().into_iter().filter(is_upcoming).collect();
        self.playlist.retain(|p| !removed.contains(p));
        for deck in self
            .decks
            .iter()
            .filter(|d| !d.is_on_air() && d.item.get().is_some_and(|item| removed.contains(&item)))
        {
            Self::unload(deck);
        }
        if self.selected_item.get().is_some_and(|selected| removed.contains(&selected)) {
            self.selected_item.set(None);
        }
        removed
    }

    /// Retirer les elements joues : la ligne a l'antenne et ce qui reste a venir restent.
    pub(super) fn clear_played(&self) {
        if !self.may_edit_playlist.get() {
            self.last_info.set(no_right(perm::ANTENNE_PLAYLIST));
            return;
        }
        if self.is_linked() {
            self.send_then(
                |air| air.clear_played(),
                Some("Éléments joués retirés de la playlist".to_owned()),
                |_| {},
            );
            return;
        }
        let played = self.count_where(|p| p.is_played());
        if played == 0 {
            self.last_info.set("Aucun élément joué à retirer");
            return;
        }
        self.playlist.retain(|p| !p.is_played());
        if self.selected_item.get().is_some_and(|selected| self.index_of(&selected).is_none()) {
            self.selected_item.set(None);
        }
        self.recompute_backtiming();
        self.last_info.set(if played == 1 {
            "1 élément joué retiré de la playlist".to_owned()
        } else {
            format!("{played} éléments joués retirés de la playlist")
        });
    }

    /// Tout ce qui reste a venir part, apres confirmation ; l'element a l'antenne va jusqu'au bout.
    pub(super) fn clear_pending(&self) {
        if !self.may_manage_hours.get() {
            self.last_info.set(no_right(perm::ANTENNE_HEURES));
            return;
        }
        let is_linked = self.is_linked();
        // En demonstration, une ligne MANQUANT est encore a venir ; reliee a une antenne, elle est terminee et le serveur decide.
        let pending = self.count_where(|p| p.is_queued() || (!is_linked && p.is_missing()));
        if pending == 0 {
            self.last_info.set("La playlist ne contient plus rien à venir");
            return;
        }
        let is_auto = self.mode.get() == PlayoutMode::Auto;
        let mut note = if is_auto {
            "En AUTO, la playlist vide déclenche la catégorie de secours (anti-silence) si elle est configurée sur le serveur, sinon le silence."
        } else {
            "En ASSIST / LIVE, rien ne repartira tout seul : l'antenne s'arrêtera à la fin de l'élément en cours."
        }
        .to_owned();
        let what = if pending == 1 {
            "L'élément à venir quitte la playlist".to_owned()
        } else {
            format!("Les {pending} éléments à venir quittent la playlist")
        };
        if is_linked {
            note += "\n\nLes heures suivantes reviendront d'elles-mêmes à leur heure ; l'heure en cours se recharge avec « Charger une heure ».";
        }
        let question = ConfirmRequest::destructive(
            "Vider la playlist ?",
            format!("{what} ; l'élément à l'antenne va jusqu'au bout.\n\n{note}"),
            "Vider la playlist",
        );
        self.after(Some(question), |vm| {
            if vm.is_linked() {
                let done = if vm.is_auto() {
                    "Playlist vidée : la catégorie de secours prendra le relais"
                } else {
                    "Playlist vidée"
                };
                vm.send_then(|air| air.clear_pending(), Some(done.to_owned()), |_| {});
                return;
            }
            let removed = vm.take_upcoming(|_| true).len();
            vm.next.set(None);
            vm.recompute_backtiming();
            vm.last_info.set(if removed == 1 {
                "Playlist vidée : 1 élément retiré".to_owned()
            } else {
                format!("Playlist vidée : {removed} éléments retirés")
            });
        });
    }
}
