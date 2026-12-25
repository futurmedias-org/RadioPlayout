//! Tirer la journee ou une heure, regenerer la suite d'une heure chargee, la recharger.

use std::{rc::Rc, sync::Arc};

use radio_client_core::{Error, Progress, Result, generation_tracking::GenerationProgress};
use radio_contracts::{
    DateTime, GenerationReportDto, GenerationRequestDto, loaded_hour_regeneration, loaded_hour_reload, perm, schedule_conflict_text,
    tracked_generation,
};

use super::{Hour, LogEditorViewModel, capitalize, loading::next_hour, no_right, plural};
use crate::{
    abstractions::{Inbox, start},
    services::{ConfirmRequest, ConfirmSeverity},
    view_models::GenerateViewModel,
};

impl LogEditorViewModel {
    // ------------------------------------------------------------------ dialogue « Régénérer… »

    /// Rouvert pendant sa generation, c'est le meme dialogue : une seule generation suivie, une seule interrogation du serveur.
    pub(super) fn open_generate(&self) {
        let running = self.generate.borrow().clone().filter(|vm| vm.is_running.get());
        if let Some(running) = running {
            self.generate_requested.raise(&running);
            return;
        }
        let vm = GenerateViewModel::new(
            self.store.clone(),
            self.station_id,
            self.zone,
            self.lists.to_vec(),
            self.list_id(),
            self.date.get(),
            self.utc_now.clone(),
        );
        let dialog = Rc::downgrade(&vm);
        vm.completed.on(&self.this, move |log, ()| {
            if let Some((log, dialog)) = log.this.upgrade().zip(dialog.upgrade()) {
                start(async move { log.reload_after_generation(&dialog).await });
            }
        });
        self.generate.replace(Some(vm.clone()));
        self.generate_requested.raise(&vm);
    }

    /// Fin d'une generation, meme dialogue ferme : la journee est relue, puis le resultat s'ecrit dans la barre du LOG.
    async fn reload_after_generation(&self, dialog: &GenerateViewModel) {
        self.load(None).await;
        let status = dialog.status.get();
        if !status.is_empty() {
            self.set_status(status, dialog.has_error.get());
        }
    }

    // ------------------------------------------------------------------ journee

    /// Generer la journee affichee. Sans heure planifiee, rien n'est perdu et elle part tout de suite ; sinon la confirmation nomme ce qui sera ecrase.
    pub(super) async fn generate_day(&self) {
        let (from, to) = self.day_range();
        let list = self.list_id();
        // Liste principale : toutes les listes, les ecrans d'abord. Un ecran affiche : lui seul.
        let all = self.is_main_list();
        let planned = self.hours.with(|hours| hours.iter().filter(|h| h.is_editable()).count());
        if planned > 0 {
            let what = if all { "écrans compris" } else { "de cet écran seulement" };
            let s = plural(planned);
            let question = ConfirmRequest::destructive(
                format!("Régénérer les heures planifiées du {} ?", self.date_text()),
                format!(
                    "{planned} heure{s} planifiée{s} ({what}) seront tirées à nouveau : leurs modifications à la main sont perdues. Les heures déjà chargées dans la playlist ne sont pas touchées."
                ),
                format!("Régénérer {planned} heure{s}"),
            );
            if !self.dialogs.confirm(question).await {
                return;
            }
        }
        let request = GenerationRequestDto {
            from_utc: from,
            to_utc: to,
            overwrite: planned > 0,
            log_list_id: list,
            all_lists: Some(all),
            ..GenerationRequestDto::default()
        };
        self.run(async {
            let (vm, zone) = (self.this.clone(), self.zone);
            let heard = Inbox::new(move |progress: GenerationProgress| {
                let Some(vm) = vm.upgrade() else { return };
                let again = if progress.reconnecting {
                    format!("{} ", tracked_generation::RECONNECTING)
                } else {
                    String::new()
                };
                let at = if progress.job.hours_total > 0 {
                    format!("Génération de la journée · {}", tracked_generation::progress(&progress.job, zone))
                } else {
                    "Génération de la journée…".to_owned()
                };
                vm.set_status(again + &at, false);
            });
            let progress: Progress<GenerationProgress> = Arc::new(heard.sender());
            let report = self
                .call(|store, station| async move { store.run_generation(station, &request, Some(&progress)).await })
                .await;
            drop(heard);
            match report {
                Err(Error::GenerationInterrupted(job)) => {
                    self.load(None).await;
                    let why = job.error.as_deref().unwrap_or("raison inconnue");
                    self.set_status(format!("Génération interrompue sur le serveur : {why}"), true);
                    Ok(())
                }
                report => self.say_report(report, None).await,
            }
        })
        .await;
    }

    /// La journee est relue, puis le resultat s'ecrit. Sans reponse, l'heure a pu etre ecrite : jamais « refusée ».
    async fn say_report(&self, report: Result<GenerationReportDto>, at: Option<DateTime>) -> Result<()> {
        let (text, is_error) = match report {
            Ok(report) => (schedule_conflict_text::describe(&report), report.errors() > 0),
            Err(Error::GenerationOutcomeUnknown(message)) => (message, false),
            Err(error) => return Err(error),
        };
        self.load(at).await;
        self.set_status(text, is_error);
        Ok(())
    }

    // ------------------------------------------------------------------ une heure

    pub(super) fn can_regenerate_hour(&self) -> bool {
        let is_loaded_ready = |h: &Hour| {
            self.is_loaded_hour_selected() && self.can_load_hours.get() && self.store.regenerates_loaded_hours() && !h.is_log_changed.get()
        };
        let possible = |h: Hour| h.is_editable() || is_loaded_ready(&h);
        !self.is_busy.get() && self.can_generate.get() && self.selected_hour.get().is_some_and(possible)
    }

    /// Une heure planifiee est tiree a nouveau en entier ; une heure chargee, seulement ce qui reste a venir.
    pub(super) async fn regenerate_hour(&self) {
        let Some(hour) = self.selected_hour.get() else { return };
        if self.is_loaded_hour_selected() {
            self.run(self.regenerate_loaded_hour(&hour)).await;
            return;
        }
        let free = if hour.is_free.get() {
            " Elle redevient une heure ordinaire : la marque « Heure libre » disparaît."
        } else {
            ""
        };
        let question = ConfirmRequest::destructive(
            format!("Régénérer l'heure {} ?", hour.label),
            format!(
                "Ses lignes sont tirées à nouveau avec la grille et les règles actuelles : les modifications à la main de cette heure sont perdues.{free}"
            ),
            "Régénérer l'heure",
        );
        if !self.dialogs.confirm(question).await {
            return;
        }
        let at = hour.hour_start_utc;
        self.run(async {
            let list = self.list_id();
            let report = self
                .call(move |store, station| async move { store.regenerate_hour_of(station, at, list).await })
                .await;
            self.say_report(report, Some(at)).await
        })
        .await;
    }

    /// L'heure choisie de la liste principale est dans la playlist d'antenne et pas encore finie. Une heure d'ecran se regenere par sa liste.
    pub fn is_loaded_hour_selected(&self) -> bool {
        self.is_main_list()
            && self
                .selected_hour
                .get()
                .is_some_and(|h| h.is_loaded() && next_hour(h.hour_start_utc) > self.now())
    }

    pub fn regenerate_hour_label(&self) -> &'static str {
        if self.is_loaded_hour_selected() {
            "Régénérer la suite"
        } else {
            "Régénérer l'heure"
        }
    }

    /// Ce que le geste fera, ou pourquoi il est grise.
    pub fn regenerate_hour_hint(&self) -> String {
        if !self.can_generate.get() {
            return no_right(perm::PROGRAMMATION_GENERER) + ".";
        }
        let hour = self.selected_hour.get();
        if self.is_loaded_hour_selected() {
            if !self.store.regenerates_loaded_hours() {
                return capitalize(loaded_hour_regeneration::TOO_OLD);
            }
            if hour.is_some_and(|h| h.is_log_changed.get()) {
                return capitalize(loaded_hour_reload::REGENERATE_AFTER_EDIT) + ".";
            }
            if !self.can_load_hours.get() {
                return no_right(perm::ANTENNE_HEURES) + " : la suite régénérée entre dans la playlist d'antenne.";
            }
            return "Tirer à nouveau ce qui reste à venir de l'heure, après ce qui joue et ce qui est déjà préchargé, jusqu'à la première ligne gardée, avec la grille et les règles actuelles. Ce qui joue, ce qui est passé, les ajouts et retouches à la main ne bougent pas (aperçu puis confirmation).".to_owned();
        }
        match hour {
            None => "Choisissez une heure.",
            Some(h) if h.is_loaded() && !self.is_main_list() => "Écran déjà chargé à l'antenne : il ne se régénère plus ici.",
            Some(h) if h.is_loaded() => "Heure passée : plus rien à régénérer.",
            Some(h) if !h.is_generated() => "Heure non générée : « Régénérer… » la produit.",
            Some(_) => "Tirer à nouveau l'heure choisie avec la grille et les règles actuelles (confirmation)",
        }
        .to_owned()
    }

    /// L'apercu du serveur, la confirmation qui reprend ses phrases, puis la suite est remplacee et la journee relue.
    async fn regenerate_loaded_hour(&self, hour: &Hour) -> Result<()> {
        let (at, label) = (hour.hour_start_utc, &hour.label);
        let preview = self
            .call(move |store, station| async move { store.regenerate_loaded_hour(station, at, false, None).await })
            .await?;
        if let Some(why) = preview.refusal {
            self.say_not_regenerated(label, &why).await;
            return Ok(());
        }
        let question = ConfirmRequest::destructive(
            preview
                .confirm_question
                .unwrap_or_else(|| loaded_hour_regeneration::question(label)),
            preview.confirm_detail.unwrap_or_default(),
            "Régénérer la suite",
        );
        if !self.dialogs.confirm(question.or_else("Garder la playlist")).await {
            return Ok(());
        }
        // Le jeton : si la playlist a change depuis l'apercu, le serveur refuse au lieu de remplacer autre chose.
        let token = preview.preview_token;
        let done = self
            .call(move |store, station| async move { store.regenerate_loaded_hour(station, at, true, token.as_deref()).await })
            .await;
        let done = match done {
            Err(Error::GenerationOutcomeUnknown(message)) => {
                self.load(Some(at)).await;
                self.set_status(message, false);
                return Ok(());
            }
            done => done?,
        };
        self.load(Some(at)).await;
        let (errors, warnings) = (done.errors(), done.warnings());
        if let Some(why) = done.refusal {
            self.say_not_regenerated(label, &why).await;
            return Ok(());
        }
        let said = done.message.unwrap_or_else(|| format!("suite de l'heure {label} régénérée"));
        let conflicts = match schedule_conflict_text::counts(errors, warnings) {
            counts if counts.is_empty() => counts,
            counts => format!(" · {counts}"),
        };
        self.set_status(capitalize(&said) + &conflicts, errors > 0);
        Ok(())
    }

    async fn say_not_regenerated(&self, label: &str, why: &str) {
        self.set_status(format!("Suite de l'heure {label} non régénérée : {why}"), true);
        let title = format!("Régénérer la suite de l'heure {label}");
        self.dialogs.info(&title, &(capitalize(why) + ".")).await;
    }

    // ------------------------------------------------------------------ log d'une heure chargee, « Recharger l'heure » (contrat 1.35)

    /// Le log d'une heure chargee se modifie ici : serveur assez recent, liste principale, heure ni libre ni passee.
    pub(super) fn mark_loaded_editable(&self, hour: &Hour, now: DateTime) {
        hour.loaded_editable.set(
            hour.is_loaded()
                && self.is_main_list()
                && self.store.edits_loaded_hours()
                && !hour.is_free.get()
                && next_hour(hour.hour_start_utc) > now,
        );
    }

    /// Le log de l'heure chargee a change depuis son chargement.
    pub fn show_reload_hour(&self) -> bool {
        self.is_loaded_hour_selected()
            && self.store.edits_loaded_hours()
            && self.selected_hour.get().is_some_and(|h| h.is_log_changed.get())
    }

    pub(super) fn can_reload_hour(&self) -> bool {
        self.show_reload_hour() && self.can_load_hours.get() && !self.is_busy.get()
    }

    pub fn reload_hour_hint(&self) -> String {
        if !self.store.edits_loaded_hours() {
            capitalize(loaded_hour_reload::TOO_OLD)
        } else if !self.can_load_hours.get() {
            no_right(perm::ANTENNE_HEURES) + " : la playlist d'antenne changerait."
        } else {
            "Appliquer le LOG modifié à la playlist d'antenne de l'heure : ce qui joue, ce qui est préchargé et ce qui part bientôt ne bougent pas, les ajouts à la main restent, les lignes retirées à la main ne reviennent pas (aperçu puis confirmation).".to_owned()
        }
    }

    pub(super) async fn reload_hour(&self) {
        if let Some(hour) = self.selected_hour.get() {
            self.run(self.reload_loaded_hour(&hour)).await;
        }
    }

    /// Comme la regeneration : apercu, confirmation (en rouge quand un spot sort), puis la playlist d'antenne suit le log.
    async fn reload_loaded_hour(&self, hour: &Hour) -> Result<()> {
        let (at, label) = (hour.hour_start_utc, &hour.label);
        let preview = self
            .call(move |store, station| async move { store.reload_loaded_hour(station, at, false, None).await })
            .await?;
        let severity = if preview.removes_spot() {
            ConfirmSeverity::Destructive
        } else {
            ConfirmSeverity::Normal
        };
        if let Some(why) = preview.refusal {
            self.say_not_reloaded(label, &why).await;
            self.load(Some(at)).await;
            return Ok(());
        }
        let question = ConfirmRequest::new(
            preview.confirm_question.unwrap_or_else(|| loaded_hour_reload::question(label)),
            preview.confirm_detail.unwrap_or_default(),
            loaded_hour_reload::LABEL,
            severity,
        );
        if !self.dialogs.confirm(question.or_else("Garder la playlist")).await {
            return Ok(());
        }
        let token = preview.preview_token;
        let done = self
            .call(move |store, station| async move { store.reload_loaded_hour(station, at, true, token.as_deref()).await })
            .await;
        let done = match done {
            Err(Error::GenerationOutcomeUnknown(message)) => {
                self.load(Some(at)).await;
                self.set_status(message, false);
                return Ok(());
            }
            done => done?,
        };
        self.load(Some(at)).await;
        if let Some(why) = done.refusal {
            self.say_not_reloaded(label, &why).await;
            return Ok(());
        }
        let said = done.message.unwrap_or_else(|| format!("heure {label} rechargée"));
        self.set_status(capitalize(&said), false);
        Ok(())
    }

    async fn say_not_reloaded(&self, label: &str, why: &str) {
        self.set_status(format!("Heure {label} non rechargée : {why}"), true);
        self.dialogs.info(loaded_hour_reload::LABEL, &(capitalize(why) + ".")).await;
    }
}
