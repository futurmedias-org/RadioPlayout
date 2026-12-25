//! La generation elle-meme. Le serveur la fait en tache de fond (contrat 1.27) et le poste la suit jusqu'au rapport ; la fenetre peut se fermer. Face a un serveur
//! plus ancien, une requete par jour. Le poste ne dit « refusée » que pour un vrai refus ; quand il ne sait pas, il le dit et relit les heures.

use std::{rc::Rc, sync::Arc};

use indexmap::IndexMap;
use radio_client_core::{
    Error, Progress, Result,
    generation_tracking::{GenerationProgress, GenerationRunning},
};
use radio_contracts::{
    DateTime, GenerationJobDto, GenerationJobState, GenerationListReportDto, GenerationReportDto, GenerationRequestDto,
    schedule_conflict_text::describe, tracked_generation,
};

use super::{GenerateAction, GenerateViewModel, hours, local_hour_utc, shift};
use crate::abstractions::{Inbox, start};

/// Une autre generation tenait la station : la demande n'est jamais partie.
const NOT_LAUNCHED: &str = "Votre génération n'a pas été lancée (une autre était en cours) : relancez-la si besoin.";
const NO_REASON: &str = "raison inconnue";

impl GenerateViewModel {
    pub(super) fn can_run(&self) -> bool {
        let writes = |action| self.count_of(action) > 0;
        !self.is_busy.get()
            && self.has_preview.get()
            && !self.is_too_long()
            && (writes(GenerateAction::Generate) || writes(GenerateAction::Overwrite))
    }

    /// Avant une generation : plus de rapport precedent.
    fn clear_report(&self) {
        self.report.set(None);
        self.report_text.set("");
        self.conflicts.clear();
        self.groups.clear();
        self.is_uncertain.set(false);
    }

    fn end_progress(&self) {
        self.progress_text.set("");
        self.is_busy.set(false);
    }

    fn begin(&self, total: usize, is_tracked: bool) {
        self.progress_total.set(total);
        self.progress_done.set(0usize);
        self.job_fraction.set(0.0);
        self.is_tracked.set(is_tracked);
    }

    pub(super) async fn run(self: Rc<Self>) {
        self.is_busy.set(true);
        self.clear_report();
        self.last_run_text.set("");
        self.stop_after_current_day.set(false);
        // Une seule generation pour toute la demande, plage d'heures comprise. Un serveur plus ancien ne connait pas la plage : une requete par jour.
        let is_tracked = self.store.tracks_generations();
        let ranges = if is_tracked {
            let end = shift(self.to_date.get().0, 1);
            vec![(
                local_hour_utc(self.from_date.get().0, 0, self.zone),
                local_hour_utc(end, 0, self.zone),
            )]
        } else {
            self.ranges()
        };
        let total = ranges.len();
        let written = self.count_of(GenerateAction::Generate) + self.count_of(GenerateAction::Overwrite);
        self.begin(total, is_tracked);
        self.progress_text.set(if total > 1 {
            format!("Génération : jour 1 sur {total}…")
        } else {
            format!("Génération de {}…", hours(written))
        });
        let said = if is_tracked {
            "Génération en cours sur le serveur : vous pouvez fermer cette fenêtre, elle continue et se retrouve ici."
        } else {
            ""
        };
        self.set_status(said, false);
        let mut parts = Vec::new();
        match self.run_ranges(&ranges, is_tracked, &mut parts).await {
            Ok(()) => {
                let stopped = (parts.len() < total).then(|| {
                    format!(
                        "Génération arrêtée après le jour {} sur {total} (fenêtre fermée ; les jours suivants n'ont pas été lancés)",
                        parts.len()
                    )
                });
                self.show_report(combine(parts, self.now()), stopped.as_deref());
            }
            Err(Error::GenerationInProgress(busy)) if busy.running.is_some() => self.follow_other(*busy).await,
            Err(error) => self.fail(&error, parts.len(), total),
        }
        self.end_progress();
    }

    async fn run_ranges(
        self: &Rc<Self>,
        ranges: &[(DateTime, DateTime)],
        one_request: bool,
        parts: &mut Vec<GenerationReportDto>,
    ) -> Result<()> {
        let window = one_request && !self.is_whole_day();
        let all_lists = self.is_all_lists();
        let request = GenerationRequestDto {
            overwrite: self.overwrite.get(),
            keep_manual: self.keep_manual.get(),
            seed: self.seed_text.with(|seed| seed.trim().parse().ok()),
            log_list_id: self.list_id_for_server(),
            all_lists: Some(all_lists),
            hour_from: window.then(|| self.hour_from.get()),
            hour_to: window.then(|| self.hour_to.get()),
            ..GenerationRequestDto::default()
        };
        for (from_utc, to_utc) in ranges.iter().copied() {
            let done = parts.len();
            if done > 0 {
                // Fenetre fermee : le jour en cours est alle au bout, les suivants ne partent pas.
                if self.stop_after_current_day.get() {
                    break;
                }
                self.progress_text
                    .set(format!("Génération : jour {} sur {}…", done + 1, ranges.len()));
            }
            let request = GenerationRequestDto {
                from_utc,
                to_utc,
                ..request.clone()
            };
            let heard = self.tracker(ranges.len(), None);
            let progress: Progress<GenerationProgress> = Arc::new(heard.sender());
            let part = self
                .call(move |store, station| async move { store.run_generation(station, &request, Some(&progress)).await })
                .await;
            drop(heard);
            parts.push(part?);
            self.progress_done.set(done + 1);
            self.job_fraction.set(0.0);
        }
        Ok(())
    }

    /// Une autre generation tient la station : le poste la suit jusqu'a sa fin (ce qu'elle ecrit change l'apercu), puis dit que la demande n'est pas partie.
    async fn follow_other(self: &Rc<Self>, busy: GenerationRunning) {
        let Some(running) = busy.running else { return };
        self.set_status(busy.message, false);
        match self.follow_job(running).await {
            Ok((title, last)) => {
                let outcome = match &last.report {
                    Some(report) if last.state == GenerationJobState::Succeeded => format!("terminée : {}", describe(report)),
                    _ => format!("interrompue : {}", last.error.as_deref().unwrap_or(NO_REASON)),
                };
                self.set_status(format!("{NOT_LAUNCHED} {title}, {outcome}"), false);
                self.reread();
            }
            Err(error) => self.fail(&error, 0, 1),
        }
    }

    /// Fermeture du dialogue pendant une generation : rien ne s'arrete sur le serveur. Rend la phrase de la barre du LOG.
    pub fn detach(&self) -> String {
        let total = self.progress_total.get();
        if self.is_tracked.get() || total <= 1 {
            return "Génération en cours sur le serveur : elle continue. Rouvrez « Régénérer… » pour la suivre ; le LOG sera relu à la fin."
                .to_owned();
        }
        self.stop_after_current_day.set(true);
        format!(
            "Génération : jour {} sur {total} en cours sur le serveur (il va au bout) ; les jours suivants ne seront pas lancés, la fenêtre est fermée. Rouvrez « Régénérer… » pour les relancer.",
            self.progress_done.get() + 1
        )
    }

    /// Ouverture du dialogue : la generation en cours de la station est suivie jusqu'a son rapport ; sinon l'apercu se calcule, et la derniere generation est
    /// rappelee. Rouvert pendant sa generation, il ne relance rien.
    pub async fn open(self: Rc<Self>) {
        if self.is_busy.get() {
            return;
        }
        let mut current = None;
        if self.store.tracks_generations() {
            // Sans reponse, l'etat se relira a la prochaine ouverture ; l'apercu dit si le serveur repond.
            let read = self
                .call(|store, station| async move { store.current_generation(station).await })
                .await;
            current = read.ok().flatten();
        }
        let zone = self.zone;
        let when = |utc| tracked_generation::when(utc, zone, self.now());
        if let Some(running) = current.take_if(|job| job.state == GenerationJobState::Running && !self.is_busy.get()) {
            self.is_busy.set(true);
            self.clear_report();
            let who = tracked_generation::who(&running);
            let since = when(running.started_utc);
            self.set_status(
                format!("Génération en cours sur le serveur, lancée par {who} {since} : ce poste la suit."),
                false,
            );
            if let Err(error) = self.follow(running).await {
                self.fail(&error, 0, 1);
            }
            self.end_progress();
            return;
        }
        if let Some((job, end)) = current.and_then(|job| job.finished_utc.map(|end| (job, end))) {
            let outcome = match &job.report {
                Some(report) if job.state == GenerationJobState::Succeeded => format!("terminée {} : {}", when(end), describe(report)),
                _ => format!("interrompue {} : {}", when(end), job.error.as_deref().unwrap_or_default()),
            };
            self.last_run_text.set(format!(
                "Dernière génération, lancée par {} {}, {outcome}",
                tracked_generation::who(&job),
                when(job.started_utc)
            ));
        }
        if self.can_preview() {
            self.compute_preview().await;
        }
    }

    /// Une generation trouvee a l'ouverture : son rapport est celui de ce qui a ete ecrit.
    async fn follow(self: &Rc<Self>, job: GenerationJobDto) -> Result<()> {
        let (title, last) = self.follow_job(job).await?;
        match last.report {
            Some(report) if last.state == GenerationJobState::Succeeded => {
                self.show_report(report, Some(&format!("{title}, terminée")));
                Ok(())
            }
            _ => Err(Error::GenerationInterrupted(Box::new(last))),
        }
    }

    /// Suit jusqu'a sa fin une generation que ce dialogue n'a pas lancee ; rend son titre (qui, quand) et son dernier etat.
    async fn follow_job(self: &Rc<Self>, job: GenerationJobDto) -> Result<(String, GenerationJobDto)> {
        let started = tracked_generation::when(job.started_utc, self.zone, self.now());
        let title = format!("Génération lancée par {} {started}", tracked_generation::who(&job));
        self.begin(1, true);
        self.job_fraction.set(tracked_generation::fraction(&job));
        self.progress_text
            .set(format!("{title} · {}", tracked_generation::progress(&job, self.zone)));
        let heard = self.tracker(1, Some(title.clone()));
        let progress: Progress<GenerationProgress> = Arc::new(heard.sender());
        let last = self
            .call(move |store, station| async move { store.follow_generation(station, job, Some(&progress)).await })
            .await;
        drop(heard);
        let last = last?;
        self.progress_done.set(1usize);
        Ok((title, last))
    }

    fn tracker(self: &Rc<Self>, ranges: usize, title: Option<String>) -> Inbox<GenerationProgress> {
        let vm = Rc::downgrade(self);
        Inbox::new(move |progress: GenerationProgress| {
            let Some(vm) = vm.upgrade() else { return };
            let job = &progress.job;
            let mut text = "Lancement de la génération…".to_owned();
            if job.hours_total > 0 {
                vm.job_fraction.set(tracked_generation::fraction(job));
                text = tracked_generation::progress(job, vm.zone);
            }
            if let Some(title) = &title {
                text = format!("{title} · {text}");
            }
            if ranges > 1 {
                text = format!("Jour {} sur {ranges} · {text}", vm.progress_done.get() + 1);
            }
            if progress.reconnecting {
                text = format!("{} {text}", tracked_generation::RECONNECTING);
            }
            vm.progress_text.set(text);
        })
    }

    fn now(&self) -> DateTime {
        (self.utc_now)()
    }

    fn show_report(&self, report: GenerationReportDto, title: Option<&str>) {
        let title = title.map_or(String::new(), |title| format!("{title} : "));
        let text = title + &describe(&report);
        self.report_text.set(text.clone());
        self.show_conflicts(&report.conflicts);
        self.set_status(text, report.errors() > 0);
        self.report.set(Some(Rc::new(report)));
        self.has_preview.set(false);
        self.completed.raise(&());
    }

    /// Un refus n'a rien lance ; une generation arretee en route a pu ecrire ; sans certitude, l'etat est relu et le message dit de verifier.
    fn fail(self: &Rc<Self>, error: &Error, done: usize, total: usize) {
        let days = match done {
            0 => String::new(),
            _ if total <= 1 => String::new(),
            1 => format!(" (jour 1 sur {total} déjà écrit)"),
            _ => format!(" (jours 1 à {done} sur {total} déjà écrits)"),
        };
        match error {
            Error::GenerationInProgress(_) | Error::Api(_) => self.set_status(format!("Génération refusée : {error}{days}"), true),
            Error::GenerationInterrupted(job) => {
                let why = job.error.as_deref().unwrap_or(NO_REASON);
                self.set_status(format!("Génération interrompue sur le serveur : {why}{days}"), true);
                self.reread();
            }
            Error::GenerationOutcomeUnknown(message) => {
                self.set_status(format!("{message}{days}"), false);
                self.is_uncertain.set(true);
                self.reread();
            }
            error => {
                self.set_status(
                    format!(
                        "Génération : le poste n'a pas pu suivre ({error}). Le serveur l'a peut-être faite : les heures sont relues, vérifiez-les avant de relancer.{days}"
                    ),
                    false,
                );
                self.is_uncertain.set(true);
                self.reread();
            }
        }
    }

    /// L'editeur relit ses heures, l'apercu se recalcule sans toucher au message.
    fn reread(self: &Rc<Self>) {
        self.has_preview.set(false);
        self.completed.raise(&());
        let vm = self.clone();
        start(async move {
            // Sans reponse, le message en place dit deja de verifier les heures.
            let _ = vm.load_preview().await;
        });
    }
}

/// Un seul rapport pour des generations faites jour par jour.
fn combine(parts: Vec<GenerationReportDto>, now: DateTime) -> GenerationReportDto {
    let mut lists: IndexMap<i32, GenerationListReportDto> = IndexMap::new();
    let mut whole = GenerationReportDto {
        station_id: parts.first().map_or(0, |p| p.station_id),
        from_utc: parts.first().map_or(now, |p| p.from_utc),
        to_utc: parts.last().map_or(now, |p| p.to_utc),
        ..GenerationReportDto::default()
    };
    for part in parts {
        whole.hours_generated += part.hours_generated;
        whole.hours_skipped += part.hours_skipped;
        whole.entries += part.entries;
        whole.elapsed_seconds += part.elapsed_seconds;
        whole.conflicts.extend(part.conflicts);
        for list in part.lists.into_iter().flatten() {
            if let Some(sum) = lists.get_mut(&list.log_list_id) {
                sum.hours_generated += list.hours_generated;
                sum.hours_skipped += list.hours_skipped;
                sum.entries += list.entries;
            } else {
                lists.insert(list.log_list_id, list);
            }
        }
    }
    whole.lists = (!lists.is_empty()).then(|| lists.into_values().collect());
    whole
}
