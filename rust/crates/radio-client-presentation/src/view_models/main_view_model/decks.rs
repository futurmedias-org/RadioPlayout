//! Decks : pause, PFL, fader, forme d'onde, niveaux.

use std::rc::{Rc, Weak};

use radio_audio::TimeSpan;
use radio_client_core::Result;
use radio_contracts::{CuePointsDto, MediaCueDto};

use super::{Line, MainViewModel};
use crate::{
    abstractions::{Answer, start},
    services::PflPlayer,
    view_models::{DeckActions, DeckState, DeckViewModel},
};

/// Charge marqueurs et forme d'onde d'une ligne.
pub type CueLoader = Rc<dyn Fn(&Line) -> Answer<Result<Option<MediaCueDto>>>>;

/// Reperes du deck : ceux que la ligne porte vraiment, ceux de la fiche pour les marqueurs etendus que les lignes du serveur ne transportent pas (intro 2 et 3,
/// extrait, boucle, ancre). Intro 2 et 3 ne valent que si la ligne a une fin d'intro : une ligne sans intro n'a pas de points de parole.
pub fn deck_cues(line: &CuePointsDto, library: &CuePointsDto) -> CuePointsDto {
    let has_intro = line.intro_end_ms.is_some();
    CuePointsDto {
        intro2_ms: line.intro2_ms.or(library.intro2_ms.filter(|_| has_intro)),
        intro3_ms: line.intro3_ms.or(library.intro3_ms.filter(|_| has_intro)),
        hook_in_ms: line.hook_in_ms.or(library.hook_in_ms),
        hook_fade_ms: line.hook_fade_ms.or(library.hook_fade_ms),
        hook_out_ms: line.hook_out_ms.or(library.hook_out_ms),
        loop_in_ms: line.loop_in_ms.or(library.loop_in_ms),
        loop_out_ms: line.loop_out_ms.or(library.loop_out_ms),
        anchor_ms: line.anchor_ms.or(library.anchor_ms),
        ..line.clone()
    }
}

/// La ligne de la playlist reprend le decompte d'intro du deck a l'antenne : la ligne et la puce du deck ne disent jamais deux secondes differentes.
pub(super) fn sync_intro(deck: &DeckViewModel) {
    if !deck.is_on_air() {
        return;
    }
    if let Some(item) = deck.item.get() {
        item.intro_remaining.set(if deck.is_in_intro() {
            deck.intro_remaining()
        } else {
            TimeSpan::ZERO
        });
        item.intro_label.set(deck.intro_label());
    }
}

impl MainViewModel {
    pub(super) fn new_decks(this: &Weak<Self>) -> Vec<Rc<DeckViewModel>> {
        let action = |act: fn(&Self, &Rc<DeckViewModel>)| {
            let this = this.clone();
            move |deck: &Rc<DeckViewModel>| {
                if let Some(this) = this.upgrade() {
                    act(&this, deck);
                }
            }
        };
        let mut actions = DeckActions::new(action(Self::play_deck), action(Self::stop_deck), action(Self::fade_deck));
        actions.pause = Some(Rc::new(action(|vm, _| {
            if !vm.refused_in_auto() && vm.can_toggle_pause() {
                vm.toggle_pause();
            }
        })));
        actions.pfl = Some(Rc::new(action(|vm, deck| {
            if let Some(vm) = vm.me() {
                let deck = deck.clone();
                start(async move { vm.pfl_deck(&deck).await });
            }
        })));
        let gain = this.clone();
        actions.gain = Some(Rc::new(move |deck, gain_db| {
            if let Some((this, item)) = gain.upgrade().zip(deck.item.get())
                && this.air_can_set_gain()
            {
                this.send(|air| air.set_gain(item.id, gain_db));
            }
        }));
        ["A", "B"]
            .map(|name| DeckViewModel::new(name, &format!("Deck {name}"), actions.clone()))
            .into()
    }

    pub(super) fn follow_decks(&self) {
        for deck in &self.decks {
            deck.is_transport_locked.set(self.is_transport_locked());
            let of_item = Rc::downgrade(deck);
            deck.item.changed(&self.this, move |vm, _| {
                if let Some(deck) = of_item.upgrade() {
                    vm.on_deck_item_changed(&deck);
                }
            });
            deck.state.changed(&self.this, |vm, _| vm.refresh_deck_exclusivity());
        }
    }

    pub fn pause_label(&self) -> &'static str {
        if self.is_paused.get() { "REPRENDRE" } else { "PAUSE" }
    }

    pub(super) fn on_paused_changed(&self, paused: bool) {
        for deck in &self.decks {
            deck.is_paused.set(paused);
        }
        // Reprise, d'ou qu'elle vienne : le micro que la pause avait ouvert se referme.
        if !paused {
            self.close_mic_opened_by_pause();
        }
    }

    pub(super) fn can_toggle_pause(&self) -> bool {
        self.can_transport() && self.has_current()
    }

    /// PAUSE / REPRENDRE. En LIVE, PAUSE fige la musique et ouvre le micro s'il etait ferme : on n'entend plus que le micro. REPRENDRE relance la musique et ne
    /// referme le micro que si c'est la pause qui l'avait ouvert.
    pub(super) fn toggle_pause(&self) {
        if self.refused_in_auto() {
            return;
        }
        let pause = !self.is_paused.get();
        if self.is_linked() {
            let command = move |air: &dyn crate::services::AirController| if pause { air.pause() } else { air.unpause() };
            self.send_then(command, None, move |vm| {
                if pause {
                    vm.open_mic_for_pause(None);
                } else {
                    vm.close_mic_opened_by_pause();
                }
            });
            return;
        }
        // Demonstration : une seule phrase par geste, celle du micro quand il bouge.
        if pause {
            self.is_paused.set(true);
            self.open_mic_for_pause(Some("Antenne en pause"));
        } else {
            let mic_closing = self.mic_opened_by_pause.get() && self.is_mic_open.get();
            self.is_paused.set(false);
            if !mic_closing {
                self.last_info.set("Reprise");
            }
        }
    }

    /// Apres une pause acceptee en LIVE, le micro s'ouvre ; sinon ecrit `otherwise`.
    fn open_mic_for_pause(&self, otherwise: Option<&str>) {
        if !self.is_live() || self.is_mic_open.get() || !self.can_use_mic() {
            if let Some(text) = otherwise {
                self.last_info.set(text);
            }
            return;
        }
        let Some(this) = self.me() else { return };
        start(async move {
            if !this.open_mic().await {
                return; // la raison du refus est ecrite
            }
            // Reprise pendant que l'entree s'ouvrait.
            if !this.is_paused.get() && !this.is_linked() {
                this.close_mic();
                return;
            }
            this.mic_opened_by_pause.set(true);
            this.last_info.set(if this.is_mic_simulated() {
                "Antenne en pause : seul le micro est à l'antenne (micro simulé)"
            } else {
                "Antenne en pause : seul le micro est à l'antenne"
            });
        });
    }

    fn close_mic_opened_by_pause(&self) {
        if self.mic_opened_by_pause.replace(false) && self.is_mic_open.get() {
            self.close_mic();
            self.last_info.set("Reprise : micro refermé");
        }
    }

    /// Raccourcis ecrits sur les boutons des decks : PLAY du deck pret = PLAY NEXT, FADE et STOP du deck a l'antenne.
    pub fn set_deck_hints(&self, play: &str, fade: &str, stop: &str) {
        for deck in &self.decks {
            deck.play_hint.set(play);
            deck.fade_hint.set(fade);
            deck.stop_hint.set(stop);
        }
    }

    // ---- pre-ecoute

    pub fn pfl(&self) -> Option<Rc<dyn PflPlayer>> {
        self.pfl_changed.track();
        self.pfl.borrow().clone()
    }

    pub fn set_pfl(&self, pfl: Option<Rc<dyn PflPlayer>>) {
        self.pfl.replace(pfl);
        self.pfl_changed.raise();
    }

    pub fn is_pfl_playing(&self) -> bool {
        self.pfl_title.with(Option::is_some)
    }

    pub fn pfl_label(&self) -> String {
        self.pfl_title
            .get()
            .map_or_else(|| "PFL".to_owned(), |title| format!("PFL : {title}"))
    }

    /// PFL d'un deck pret, au casque, sans toucher a l'antenne ; son bouton reste allume le temps de l'ecoute.
    async fn pfl_deck(&self, deck: &Rc<DeckViewModel>) {
        if let Some(item) = deck.item.get()
            && self.toggle_pfl(&item).await
        {
            deck.is_pfl_playing.set(true);
        }
    }

    /// Lance la pre-ecoute d'une ligne, ou arrete celle qui joue. Vrai si elle a demarre.
    async fn toggle_pfl(&self, item: &Line) -> bool {
        let Some(pfl) = self.pfl() else { return false };
        if self.is_pfl_playing() {
            pfl.stop();
            self.pfl_title.set(None);
            return false;
        }
        match pfl.play(item).await {
            Ok(true) => {
                self.pfl_title.set(Some(item.title.clone()));
                true
            }
            Ok(false) => {
                let item = item.item_quoted();
                self.last_info
                    .set(format!("Pré-écoute impossible : fichier de {item} introuvable depuis ce poste"));
                false
            }
            Err(error) => {
                self.last_info.set(format!("Pré-écoute impossible : {error}"));
                false
            }
        }
    }

    pub(super) fn can_pfl_selected(&self) -> bool {
        self.pfl().is_some_and(|pfl| pfl.is_available()) && (self.selected_item.with(Option::is_some) || self.is_pfl_playing())
    }

    /// Pre-ecoute de la ligne selectionnee au casque ; un second appui arrete.
    pub(super) async fn pfl_selected(&self) {
        match self.selected_item.get() {
            Some(item) => {
                self.toggle_pfl(&item).await;
            }
            None if self.is_pfl_playing() => {
                if let Some(pfl) = self.pfl() {
                    pfl.stop();
                }
                self.pfl_title.set(None);
            }
            None => {}
        }
    }

    // ---- marqueurs, gain, niveaux

    pub fn set_cue_loader(&self, loader: Option<CueLoader>) {
        self.cue_loader.replace(loader);
    }

    fn on_deck_item_changed(&self, deck: &Rc<DeckViewModel>) {
        deck.reset_gain();
        deck.clear_levels();
        deck.fader_enabled.set(self.air_can_set_gain());
        self.load_deck_cues(deck);
    }

    /// Marqueurs et forme d'onde du deck, sans toucher au gain ni aux niveaux.
    fn load_deck_cues(&self, deck: &Rc<DeckViewModel>) {
        let loader = self.cue_loader.borrow().clone();
        let Some((item, loader)) = deck.item.get().zip(loader) else {
            deck.set_cues(None);
            return;
        };
        let (loading, deck) = (loader(&item), Rc::downgrade(deck));
        start(async move {
            let cue = loading.await;
            let Some(deck) = deck.upgrade().filter(|deck| deck.item.get().as_ref() == Some(&item)) else {
                return;
            };
            let Ok(cue) = cue else {
                deck.set_cues(None);
                return;
            };
            // Le deck montre les reperes que la ligne joue, pas ceux de la fiche : une ligne generee avant une retouche, ou retouchee seule, garde les siens.
            let cue = cue.map(|mut cue| {
                if let Some(line) = &*item.cues.borrow() {
                    cue.effective = deck_cues(line, &cue.effective);
                }
                cue
            });
            deck.set_cues(cue.as_ref());
            sync_intro(&deck);
        });
    }

    /// Les reperes d'une ligne ont change (serveur, autre poste, voix posee) : un deck qui la tient les relit, sans toucher au gain.
    pub fn on_line_cues_changed(&self, item: &Line) {
        for deck in &self.decks {
            if deck.item.get().as_ref() == Some(item) {
                self.load_deck_cues(deck);
            }
        }
    }

    /// Recharge marqueurs et formes d'onde des decks deja garnis, apres le branchement du chargeur.
    pub fn reload_deck_cues(&self) {
        for deck in &self.decks {
            if deck.has_item() {
                self.on_deck_item_changed(deck);
            }
        }
    }

    /// Niveaux recus : le deck a l'antenne les affiche ; les autres restent au plancher.
    pub fn set_levels(&self, peak_left: f64, peak_right: f64, rms_left: f64, rms_right: f64) {
        for deck in &self.decks {
            if deck.is_on_air() {
                deck.set_levels(peak_left, peak_right, rms_left, rms_right);
            } else {
                deck.clear_levels();
            }
        }
    }

    /// Le fader n'agit qu'en studio local : recalcule apres un changement de controleur ou de verrou.
    pub fn refresh_faders(&self) {
        let enabled = self.air_can_set_gain();
        for deck in &self.decks {
            deck.fader_enabled.set(enabled);
        }
    }

    // ---- boutons des decks

    /// Un seul player a l'antenne a la fois (regle de regie).
    fn other_deck_on_air(&self, deck: &DeckViewModel) -> Option<&Rc<DeckViewModel>> {
        self.decks.iter().find(|other| ***other != *deck && other.is_on_air())
    }

    fn refresh_deck_exclusivity(&self) {
        for deck in &self.decks {
            let other = self.other_deck_on_air(deck);
            deck.blocked_by.set(other.map(|other| other.name.clone()).unwrap_or_default());
            deck.is_blocked.set(other.is_some());
        }
    }

    fn play_deck(&self, deck: &Rc<DeckViewModel>) {
        let Some(item) = deck.item.get() else { return };
        if self.refused_in_auto() {
            return;
        }
        if let Some(other) = self.other_deck_on_air(deck) {
            self.last_info.set(format!(
                "Deck {} à l'antenne : arrêtez-le (STOP ou FADE) avant de lancer le deck {}",
                other.name, deck.name
            ));
        } else if self.is_linked() {
            self.send(|air| air.play_now(item.id));
        } else {
            self.start_deck(deck);
        }
    }

    /// Relie a une antenne, STOP et FADE portent sur la ligne du deck et l'etat revient par la liaison ; en demonstration, le deck se libere ici.
    fn stop_deck(&self, deck: &Rc<DeckViewModel>) {
        if self.refused_in_auto() {
            return;
        }
        if !self.is_linked() {
            self.finish_deck(deck);
        } else if let Some(item) = deck.item.get() {
            self.send(|air| air.stop_entry(item.id));
        }
    }

    fn fade_deck(&self, deck: &Rc<DeckViewModel>) {
        if self.refused_in_auto() {
            return;
        }
        if !self.is_linked() {
            if deck.is_on_air() {
                deck.state.set(DeckState::Fading);
            }
        } else if let Some(item) = deck.item.get() {
            self.send(|air| air.fade_entry(item.id));
        }
    }
}
