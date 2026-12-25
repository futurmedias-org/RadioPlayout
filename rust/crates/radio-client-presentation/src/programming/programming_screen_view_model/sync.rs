//! Ce qui change ailleurs (contrat 1.14) : administration, autre poste, generation automatique.
//!
//! Un onglet deja lu se relit en silence s'il est affiche, a son ouverture sinon. Un editeur qui garde des modifications n'est jamais relu : un bandeau le dit si sa
//! propre donnee a change, et il se relit des qu'il redevient propre.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
};

use radio_contracts::{DateTime, sync_domains as domains};
use radio_ui::model::Observable;

use super::ProgrammingScreenViewModel;
use crate::{
    abstractions::start,
    programming::ProgrammingTab,
    services::{
        ConfirmRequest, Domains,
        station_sync::{LIBRARY, touches},
    },
};

/// L'echo de l'enregistrement fait ici n'allume pas le bandeau d'un editeur de nouveau modifie.
const OWN_SAVE_ECHO_MS: i64 = 3_000;

#[derive(Debug, Default)]
pub(super) struct Pending {
    /// Domaines a relire, par onglet.
    waiting: RefCell<BTreeMap<ProgrammingTab, Domains>>,
    /// Onglets modifies ici dont la donnee a change ailleurs.
    external: Observable<BTreeSet<ProgrammingTab>>,
    /// Quand un editeur est redevenu propre pour la derniere fois.
    clean_at: RefCell<HashMap<ProgrammingTab, DateTime>>,
    was_dirty: RefCell<BTreeSet<ProgrammingTab>>,
    is_media_stale: Cell<bool>,
    reloading: RefCell<HashSet<ProgrammingTab>>,
}

/// Domaines d'un onglet : ce qu'il montre et modifie, puis ce dont il tire ses listes de choix (relu sans bandeau).
pub fn tab_domains(tab: ProgrammingTab) -> (&'static [&'static str], &'static [&'static str]) {
    match tab {
        ProgrammingTab::Log => (&[domains::LOG], &[domains::LISTS]),
        ProgrammingTab::Grid => (&[domains::GRID], &[domains::CLOCKS, domains::SEQUENCES, domains::LISTS]),
        ProgrammingTab::Clocks => (&[domains::CLOCKS], &[domains::CATEGORIES, domains::SEQUENCES, domains::LISTS]),
        ProgrammingTab::Sequences => (&[domains::SEQUENCES], &[domains::CATEGORIES, domains::CLOCKS, domains::GRID]),
        ProgrammingTab::Rules => (&[domains::RULES], &[domains::CATEGORIES]),
        ProgrammingTab::Campaigns => (&[domains::CAMPAIGNS], &[domains::LISTS, domains::MEDIA]),
        ProgrammingTab::VoiceTracks => (&[domains::VOICE, domains::LOG], &[]),
    }
}

impl ProgrammingScreenViewModel {
    /// L'onglet affiche garde des modifications alors que sa donnee a change ailleurs.
    pub fn has_external_change(&self) -> bool {
        let tab = self.selected_tab.get();
        self.sync.external.with(|tabs| tabs.contains(&tab))
    }

    fn set_external(&self, tab: ProgrammingTab, is_external: bool) {
        self.sync.external.update(|tabs| {
            if is_external {
                tabs.insert(tab);
            } else {
                tabs.remove(&tab);
            }
        });
    }

    fn is_visible(&self, tab: ProgrammingTab) -> bool {
        self.base.is_active.get() && self.selected_tab.get() == tab
    }

    fn is_loaded(&self, tab: ProgrammingTab) -> bool {
        match tab {
            ProgrammingTab::Log => self.can_program && self.is_open.get(),
            ProgrammingTab::VoiceTracks => self.voice_page.is_loaded(),
            _ => self.page(tab).is_some_and(|page| page.is_loaded()),
        }
    }

    fn is_waiting(&self, tab: ProgrammingTab) -> bool {
        self.sync.waiting.borrow().contains_key(&tab)
    }

    fn reload_media(&self) {
        self.sync.is_media_stale.set(false);
        if let Some(media) = self.log_page.media.clone() {
            start(async move { media.reload_silently().await });
        }
    }

    fn is_media_visible(&self) -> bool {
        self.is_visible(ProgrammingTab::Log) && self.log.is_media_open.get()
    }

    pub(super) fn on_sync(&self, changed: &Domains) {
        if touches(changed, LIBRARY) && self.log_page.is_media_loaded() {
            if self.is_media_visible() {
                self.reload_media();
            } else {
                self.sync.is_media_stale.set(true);
            }
        }
        for tab in self.tabs.iter().map(|item| item.tab) {
            let (own, context) = tab_domains(tab);
            let hit: Domains = own
                .iter()
                .chain(context)
                .filter(|d| changed.contains(**d))
                .map(|d| (*d).to_owned())
                .collect();
            if hit.is_empty() || !self.is_loaded(tab) {
                continue;
            }
            let is_own = touches(&hit, own);
            self.sync.waiting.borrow_mut().entry(tab).or_default().extend(hit);
            if !self.is_dirty(tab) {
                if self.is_visible(tab) {
                    self.start_reload(tab);
                }
            } else if is_own && !self.is_own_echo(tab) {
                self.set_external(tab, true);
            }
        }
    }

    fn is_own_echo(&self, tab: ProgrammingTab) -> bool {
        let now = (self.utc_now)();
        let clean_at = self.sync.clean_at.borrow().get(&tab).copied();
        clean_at.is_some_and(|clean| now < clean.add_ms(OWN_SAVE_ECHO_MS))
    }

    /// L'ecran ou l'onglet s'affiche : ce qui a change pendant qu'il etait cache se relit.
    pub(super) fn apply_pending_sync(&self) {
        if !self.base.is_active.get() {
            return;
        }
        let tab = self.selected_tab.get();
        if self.is_waiting(tab) && !self.is_dirty(tab) {
            self.start_reload(tab);
        }
        if self.sync.is_media_stale.get() && self.is_media_visible() {
            self.reload_media();
        }
    }

    /// Un editeur redevenu propre se relit s'il est affiche, sinon a son ouverture.
    pub(super) fn resume_deferred_sync(&self, dirty: &BTreeSet<ProgrammingTab>) {
        let before = self.sync.was_dirty.replace(dirty.clone());
        for tab in before.difference(dirty).copied() {
            self.sync.clean_at.borrow_mut().insert(tab, (self.utc_now)());
            if self.is_waiting(tab) {
                self.set_external(tab, false);
                if self.is_visible(tab) {
                    self.start_reload(tab);
                }
            }
        }
    }

    fn start_reload(&self, tab: ProgrammingTab) {
        if let Some(screen) = self.this.upgrade() {
            start(async move { screen.reload_tab(tab).await });
        }
    }

    /// Relit un onglet en gardant ce qui y est choisi. Une relecture a la fois : ce qui change pendant qu'elle tourne la relance a la fin.
    async fn reload_tab(&self, tab: ProgrammingTab) {
        if !self.sync.reloading.borrow_mut().insert(tab) {
            return;
        }
        loop {
            let changed = self.sync.waiting.borrow_mut().remove(&tab).unwrap_or_default();
            self.set_external(tab, false);
            match tab {
                ProgrammingTab::Log => self.log.reload_from_server(changed.contains(domains::LISTS)).await,
                ProgrammingTab::VoiceTracks => self.voice_page.load(None).await,
                _ => {
                    if let Some(page) = self.page(tab) {
                        page.reload(&changed).await;
                    }
                }
            }
            if !self.is_waiting(tab) || self.is_dirty(tab) || !self.is_visible(tab) {
                break;
            }
        }
        self.sync.reloading.borrow_mut().remove(&tab);
    }

    /// « Recharger » du bandeau : la version du serveur remplace les modifications, apres une confirmation qui dit ce qui sera perdu.
    pub(super) async fn reload_external(&self) {
        let tab = self.selected_tab.get();
        if self.is_dirty(tab) {
            let question = ConfirmRequest::destructive(
                format!("Recharger l'onglet {} ?", tab.label()),
                format!(
                    "{}. La version du serveur, modifiée ailleurs, remplacera ces modifications.",
                    self.unsaved_text()
                ),
                "Recharger",
            );
            if !self.dialogs.confirm(question.or_else("Continuer l'édition")).await {
                return;
            }
            if let Some(page) = self.page(tab) {
                page.discard_edits();
            }
        }
        self.reload_tab(tab).await;
    }
}
