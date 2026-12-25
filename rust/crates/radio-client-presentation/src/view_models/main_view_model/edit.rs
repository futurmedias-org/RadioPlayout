//! Edition de la playlist en direct, sous les memes gardes que le serveur et le studio local (`playlist_edit_rules`).

use std::{collections::HashSet, rc::Rc, sync::Arc};

use chrono::NaiveDateTime;
use radio_audio::TimeSpan;
use radio_automation::{
    EntryStatus, EntryTiming, PlaylistEntry,
    playlist_edit_rules::{self, PlaylistEdit, PlaylistEditContext, PlaylistEditVerdict},
};
use radio_contracts::{DateTime, DateTimeKind, ItemKind, perm};
use radio_ui::model::{Command, ToValue};

use super::{Line, MainViewModel, no_right};
use crate::{
    abstractions::start,
    local_time::plus,
    services::ConfirmRequest,
    shortcuts::shortcut_catalog,
    view_models::{ItemStatus, ItemTiming, ItemType, PlayoutMode},
};

/// Marge ajoutee a la garde de 20 s pour choisir les lignes a juger (le reste part trop tard pour etre protege).
const CANDIDATE_MARGIN: TimeSpan = TimeSpan::from_secs(30);

/// Les regles comparent des instants entre eux : l'heure locale du poste convient, notee UTC.
pub(super) fn instant(local: NaiveDateTime) -> DateTime {
    DateTime::new(local, DateTimeKind::Utc)
}

pub(super) fn entry_timing(timing: ItemTiming) -> EntryTiming {
    match timing {
        ItemTiming::Hard => EntryTiming::Hard,
        ItemTiming::Soft => EntryTiming::Soft,
        ItemTiming::Normal => EntryTiming::Normal,
    }
}

/// Nature pour la regle : une Commande ne prend jamais l'antenne (ni depart estime, ni barriere).
pub(crate) fn kind_of(item: ItemType) -> ItemKind {
    match item {
        ItemType::Music => ItemKind::Music,
        ItemType::Jingle => ItemKind::Jingle,
        ItemType::Ad => ItemKind::Ad,
        ItemType::News => ItemKind::News,
        ItemType::Voicetrack => ItemKind::Voicetrack,
        ItemType::Bed => ItemKind::Bed,
        ItemType::Hook => ItemKind::Hook,
        ItemType::Stream => ItemKind::Stream,
        ItemType::Command => ItemKind::Command,
    }
}

/// La playlist affichee et l'etat de l'antenne, dans la forme que juge la regle partagee.
pub(super) struct Judge {
    entries: Vec<PlaylistEntry>,
    /// `None` : le poste ne pre-juge rien, le serveur tranche et sa raison s'affiche.
    context: Option<PlaylistEditContext>,
}

impl Judge {
    fn evaluate(&self, id: i64, edit: PlaylistEdit, to_index: i32) -> PlaylistEditVerdict {
        match &self.context {
            Some(context) => playlist_edit_rules::evaluate(&self.entries, id, edit, context, to_index),
            None => PlaylistEditVerdict {
                index: to_index,
                ..PlaylistEditVerdict::default()
            },
        }
    }

    /// Index d'une insertion, recale apres la ligne qui part, apres un ecran, apres une heure fixe imminente ; l'avis dit le recalage.
    pub(super) fn insert(&self, index: i32) -> (i32, Option<String>) {
        match &self.context {
            Some(context) => {
                let verdict = playlist_edit_rules::evaluate_insert(&self.entries, index, context);
                (verdict.index, verdict.moved)
            }
            None => (index, None),
        }
    }

    /// Pourquoi une voix liee a sa voisine ne peut pas se poser la.
    pub(super) fn bound_insert_refusal(&self, index: i32) -> Option<String> {
        playlist_edit_rules::bound_insert_refusal(&self.entries, index, self.context.as_ref()?)
    }
}

/// Etat d'antenne ecrit sur une ligne a venir : la puce et son explication.
type AirState = (Option<&'static str>, Option<String>);

impl MainViewModel {
    /// Studio local : la ligne est deja engagee par le moteur du poste. Appelee sur le fil de l'interface, elle ne doit rien attendre. `None` : seul le temps
    /// compte (depart estime dans moins de 20 s).
    pub fn set_committed_probe(&self, probe: Option<Rc<dyn Fn(i64) -> bool>>) {
        self.committed_probe.replace(probe);
    }

    /// En ASSIST, l'automation qui tient l'antenne tire-t-elle les heures fixes ? `None` quand le poste ne le sait pas (le serveur tient l'antenne).
    pub fn set_assist_hard_times_probe(&self, probe: Option<Rc<dyn Fn() -> Option<bool>>>) {
        self.assist_hard_times_probe.replace(probe);
    }

    /// Studio local : le poste tient l'antenne, ses decks sont ceux du moteur (« PRÊT » est vrai). Sans elle, relie a un serveur, la ligne suivante dit
    /// seulement « SUIVANT ».
    pub fn set_holds_air_probe(&self, probe: Option<Rc<dyn Fn() -> bool>>) {
        self.holds_air_probe.replace(probe);
    }

    pub(super) fn judge(&self) -> Judge {
        let assist = || self.assist_hard_times_probe.borrow().clone().and_then(|probe| probe());
        let hard_times_fire = match self.mode.get() {
            PlayoutMode::Auto => Some(true),
            PlayoutMode::Live => Some(false),
            PlayoutMode::Assist => assist(),
        };
        // « Lancee » comme le moteur : le poste n'en est sur que si une ligne est a l'antenne.
        let is_live = self.has_current();
        let context = hard_times_fire.map(|fire| PlaylistEditContext {
            now_utc: instant(self.now()),
            on_air_remaining: is_live.then(|| self.remaining.get()),
            auto_chain: is_live && self.is_auto() && !self.is_paused.get(),
            hard_times_fire: fire && is_live,
            is_committed: self
                .committed_lines()
                .map(|committed| Arc::new(move |id| committed.contains(&id)) as _),
        });
        Judge {
            entries: self.playlist.with(|lines| lines.iter().map(to_entry).collect()),
            context,
        }
    }

    fn committed_lines(&self) -> Option<HashSet<i64>> {
        let probe = self.committed_probe.borrow().clone()?;
        Some(self.playlist.with(|lines| {
            lines
                .iter()
                .filter(|p| p.is_queued())
                .map(|p| p.id)
                .filter(|id| probe(*id))
                .collect()
        }))
    }

    pub(super) fn index_of(&self, item: &Line) -> Option<i32> {
        self.playlist.index_of(item).map(|i| i as i32)
    }

    pub(super) fn count(&self) -> i32 {
        self.playlist.len() as i32
    }

    pub(super) fn first_queued(&self) -> Option<i32> {
        self.playlist
            .with(|lines| lines.iter().position(|p| p.is_queued()))
            .map(|i| i as i32)
    }

    pub(super) fn count_where(&self, test: impl Fn(&Line) -> bool) -> usize {
        self.playlist.with(|lines| lines.iter().filter(|p| test(p)).count())
    }

    pub(super) fn can_edit_selection(&self) -> bool {
        self.may_edit_playlist.get() && self.is_selection_queued()
    }

    pub(super) fn is_selection_queued(&self) -> bool {
        self.selected_item.get().is_some_and(|item| item.is_queued())
    }

    /// Verdict de la regle partagee pour un geste sur une ligne ; `to_index` : index final voulu (deplacement).
    pub fn evaluate_edit(&self, item: &Line, edit: PlaylistEdit, to_index: i32) -> PlaylistEditVerdict {
        self.judge().evaluate(item.id, edit, to_index)
    }

    /// Pourquoi ce geste est refuse sur cette ligne ; `None` s'il est permis, ou s'il n'existe pas (ligne passee ou a l'antenne). Pour un deplacement :
    /// pourquoi la ligne ne peut aller nulle part.
    pub fn edit_refusal(&self, item: &Line, edit: PlaylistEdit) -> Option<String> {
        self.refusal_by(&self.judge(), item, edit)
    }

    fn refusal_by(&self, judge: &Judge, item: &Line, edit: PlaylistEdit) -> Option<String> {
        self.index_of(item)?;
        if !self.may_edit_playlist.get() {
            return Some(no_right(perm::ANTENNE_PLAYLIST));
        }
        if !item.is_queued() {
            return None;
        }
        if edit == PlaylistEdit::Move {
            return self.move_refusal_by(judge, item);
        }
        judge.evaluate(item.id, edit, 0).refusal
    }

    /// Raison du refus de « Retirer » sur la ligne choisie, sinon son role.
    pub fn remove_tool_tip(&self) -> String {
        let role = || format!("Retirer la ligne ({}, confirmation)", shortcut_catalog::display("Delete"));
        self.remove_why.get().unwrap_or_else(role)
    }

    pub fn play_selected_next_tool_tip(&self) -> String {
        let role = || {
            format!(
                "Jouer ensuite : la ligne passe en suivant ({})",
                shortcut_catalog::display("Ctrl+N")
            )
        };
        self.next_why.get().unwrap_or_else(role)
    }

    pub fn move_tool_tip(&self) -> String {
        self.move_why.get().unwrap_or_else(|| {
            let (up, down) = (shortcut_catalog::display("Ctrl+Up"), shortcut_catalog::display("Ctrl+Down"));
            format!("Monter ou descendre la ligne ({up} · {down}), ou la glisser à la souris")
        })
    }

    /// Gardes recalculees chaque seconde et a chaque changement de selection : commandes grisees ou non, infobulles qui disent pourquoi, puces « PRÊT »,
    /// « PART » et « SUIVANT ». Seules les lignes qui peuvent etre protegees sont jugees.
    pub fn refresh_edit_guards(&self) {
        let judge = self.judge();
        let holds_air = self.holds_air_probe.borrow().clone();
        let decks_known = !self.is_linked() || holds_air.is_some_and(|probe| probe());
        let armed: Vec<Line> = if decks_known {
            self.decks.iter().filter(|d| d.is_ready()).filter_map(|d| d.item.get()).collect()
        } else {
            Vec::new()
        };
        let horizon = plus(self.now(), playlist_edit_rules::imminent_guard() + CANDIDATE_MARGIN);
        let is_near = |at: Option<NaiveDateTime>| at.is_some_and(|at| at <= horizon);
        let is_committed = |id| {
            judge
                .context
                .as_ref()
                .and_then(|c| c.is_committed.as_ref())
                .is_some_and(|committed| committed(id))
        };
        let mut is_first = true;
        for line in self.playlist.to_vec() {
            let (mut label, mut tip): AirState = (None, None);
            if line.is_queued() {
                let is_candidate = std::mem::take(&mut is_first)
                    || line.scheduled_at.get().is_none()
                    || is_near(line.scheduled_at.get())
                    || is_near(line.fixed_at.get())
                    || is_committed(line.id);
                let refusal = is_candidate
                    .then(|| judge.evaluate(line.id, PlaylistEdit::Remove, 0).refusal)
                    .flatten();
                if refusal.is_some() {
                    (label, tip) = (Some("PART"), refusal);
                } else if armed.contains(&line) {
                    let why = "Chargée sur un deck, prête à partir : elle se retire ou se déplace encore.";
                    (label, tip) = (Some("PRÊT"), Some(why.to_owned()));
                } else if line.is_next_up.get() {
                    (label, tip) = (Some("SUIVANT"), Some("La prochaine à partir.".to_owned()));
                }
            }
            line.air_state_label.set(label);
            line.air_state_tip.set(tip);
        }
        let selected = self.selected_item.get();
        let why = |edit| self.refusal_by(&judge, selected.as_ref()?, edit);
        self.remove_why.set(why(PlaylistEdit::Remove));
        self.next_why.set(why(PlaylistEdit::MakeNext));
        self.move_why.set(why(PlaylistEdit::Move));
        let can_go = |step: i32| {
            let place = selected.as_ref().and_then(|s| Some((s, self.index_of(s)?)));
            place.is_some_and(|(s, at)| self.drop_by(&judge, s, at + step).is_ok())
        };
        self.can_up.set(can_go(-1));
        self.can_down.set(can_go(2));
    }

    /// Un geste grise demande au clavier : la raison s'ecrit dans le bandeau au lieu d'un silence. Vrai si une raison a ete ecrite.
    pub fn explain_refused(&self, command: &Command) -> bool {
        let is = |other: &Command| command.to_value() == other.to_value();
        let up = is(&self.move_selected_up_command);
        let edit = if is(&self.remove_selected_command) {
            PlaylistEdit::Remove
        } else if is(&self.play_selected_next_command) {
            PlaylistEdit::MakeNext
        } else if up || is(&self.move_selected_down_command) {
            PlaylistEdit::Move
        } else {
            return false;
        };
        let Some(selected) = self.selected_item.get().filter(|s| s.is_queued()) else {
            return false;
        };
        let mut why = self.edit_refusal(&selected, edit);
        if why.is_none()
            && edit == PlaylistEdit::Move
            && let Some(at) = self.index_of(&selected)
        {
            why = self.drop_refusal(&selected, if up { at - 1 } else { at + 2 });
        }
        why.is_some_and(|why| {
            self.say_refusal(&why);
            true
        })
    }

    /// Ecrit un refus dans le bandeau, meme s'il repete le precedent : deux essais, deux bandeaux.
    pub fn say_refusal(&self, why: &str) {
        if self.last_info.with(|info| info == why) {
            self.last_info.set("");
        }
        self.last_info.set(why);
    }

    // Les verdicts qui grisent les commandes datent de la derniere passe, jusqu'a une seconde : en demonstration, chaque geste est rejuge au moment d'agir.

    pub(super) fn play_selected_next(&self) {
        let Some(item) = self.selected_item.get() else { return };
        if self.is_linked() {
            self.send(|air| air.make_next(item.id));
            return;
        }
        if let Some(why) = self.edit_refusal(&item, PlaylistEdit::MakeNext) {
            self.say_refusal(&why);
            return;
        }
        if let Some((at, first)) = self.index_of(&item).zip(self.first_queued()).filter(|(at, first)| at != first) {
            self.playlist.move_item(at as usize, first as usize);
            self.recompute_backtiming();
        }
    }

    pub(super) fn remove_selected(&self) {
        let Some((item, this)) = self.selected_item.get().zip(self.me()) else {
            return;
        };
        if let Some(why) = self.edit_refusal(&item, PlaylistEdit::Remove) {
            self.say_refusal(&why);
            return;
        }
        let question = ConfirmRequest::destructive(
            format!("Retirer {} de la playlist ?", item.item_quoted()),
            "L'élément quitte la playlist d'antenne ; il reste dans la médiathèque et peut y être repris.",
            "Retirer",
        );
        start(async move {
            if !this.dialogs.confirm(question).await {
                return;
            }
            if this.is_linked() {
                this.send(|air| air.remove(item.id));
                return;
            }
            // L'antenne a avance pendant la confirmation : la ligne part peut-etre deja.
            if let Some(why) = this.edit_refusal(&item, PlaylistEdit::Remove) {
                this.say_refusal(&why);
                return;
            }
            this.playlist.retain(|line| *line != item);
            this.recompute_backtiming();
            this.last_info.set(format!("{} retiré de la playlist", item.item_quoted()));
        });
    }

    // ---- deplacement a chaud (glisser-deposer, Ctrl+Haut et Ctrl+Bas)

    /// Seule une ligne encore en attente se deplace, et la regle partagee garde la ligne qui part et celle a heure fixe ou souple.
    pub fn can_move_item(&self, item: &Line) -> bool {
        self.may_edit_playlist.get() && item.is_queued() && self.index_of(item).is_some() && self.move_refusal(item).is_none()
    }

    /// Pourquoi cette ligne ne se deplace pas du tout : la regle refuse de la monter comme de la descendre d'un rang. `None` si elle peut bouger, ou s'il n'y a
    /// nulle part ou aller.
    pub fn move_refusal(&self, item: &Line) -> Option<String> {
        self.move_refusal_by(&self.judge(), item)
    }

    fn move_refusal_by(&self, judge: &Judge, item: &Line) -> Option<String> {
        let at = self.index_of(item).filter(|_| item.is_queued())?;
        if !self.may_edit_playlist.get() {
            return Some(no_right(perm::ANTENNE_PLAYLIST));
        }
        let first = self.first_queued().unwrap_or(0);
        let mut refusal = None;
        for to in [at - 1, at + 1] {
            if to < first || to >= self.count() {
                continue;
            }
            let why = judge.evaluate(item.id, PlaylistEdit::Move, to).refusal?;
            refusal.get_or_insert(why);
        }
        refusal
    }

    /// Index final d'une ligne lachee avant la position `insert_at` (0 a `count`) ; -1 si le depot est refuse ou si rien ne bouge. Un depot au milieu d'un
    /// ecran est ramene a son bord, comme le fera le serveur.
    pub fn drop_index_for(&self, item: &Line, insert_at: i32) -> i32 {
        self.drop_by(&self.judge(), item, insert_at).unwrap_or(-1)
    }

    /// Pourquoi ce depot est refuse ; `None` s'il passe, ou si rien ne bouge.
    pub fn drop_refusal(&self, item: &Line, insert_at: i32) -> Option<String> {
        self.drop_by(&self.judge(), item, insert_at).err().flatten()
    }

    fn drop_by(&self, judge: &Judge, item: &Line, insert_at: i32) -> Result<i32, Option<String>> {
        let from = self
            .index_of(item)
            .filter(|_| self.may_edit_playlist.get() && item.is_queued())
            .ok_or(None)?;
        let target = if insert_at > from { insert_at - 1 } else { insert_at };
        if target >= self.count() || target == from {
            return Err(None);
        }
        if target < self.first_queued().unwrap_or(0) {
            return Err(Some(
                "Une ligne ne remonte pas au-dessus de ce qui est déjà passé ou à l'antenne.".to_owned(),
            ));
        }
        let verdict = judge.evaluate(item.id, PlaylistEdit::Move, target);
        if verdict.refusal.is_some() {
            return Err(verdict.refusal);
        }
        // Recalee au bord d'un ecran, la ligne retombe a sa place : rien ne bouge, et la raison se dit.
        if verdict.index == from {
            let stays = |screen| format!("{} reste à sa place : l'écran « {screen} » ne se coupe pas.", item.item_quoted());
            return Err(verdict.snapped.map(stays));
        }
        Ok(verdict.index)
    }

    /// Deplace une ligne en attente. Relie au serveur, la playlist revient par la liaison ; en demonstration, elle bouge tout de suite.
    pub fn move_item(&self, item: &Line, new_index: i32) {
        let Some((from, first)) = self.index_of(item).zip(self.first_queued()).filter(|_| self.can_move_item(item)) else {
            return;
        };
        let target = new_index.clamp(first, self.count() - 1);
        if target == from {
            return;
        }
        if self.is_linked() {
            self.send(|air| air.move_to(item.id, target));
            return;
        }
        let verdict = self.evaluate_edit(item, PlaylistEdit::Move, target);
        if let Some(why) = &verdict.refusal {
            self.say_refusal(why);
            return;
        }
        if verdict.index == from {
            return;
        }
        self.playlist.move_item(from as usize, verdict.index as usize);
        self.recompute_backtiming();
        self.last_info
            .set(format!("{} déplacé : {}ᵉ à venir", item.item_quoted(), verdict.index - first + 1));
    }

    pub(super) fn move_selected(&self, step: i32) {
        let Some(item) = self.selected_item.get() else { return };
        let Some(at) = self.index_of(&item) else { return };
        let to = self.drop_index_for(&item, at + step);
        if to >= 0 {
            self.move_item(&item, to);
        }
    }

    // ---- ON et recycler

    /// Meme effet d'interruption que PLAY NEXT : verrouille en AUTO comme lui.
    pub(super) fn can_play_selected_now(&self) -> bool {
        self.can_transport() && self.is_selection_queued()
    }

    /// ON : la ligne choisie passe en suivant et demarre tout de suite (fondu de l'element en cours).
    pub(super) fn play_selected_now(&self) {
        let Some(item) = self.selected_item.get() else { return };
        if self.refused_in_auto() {
            return;
        }
        if self.is_linked() {
            self.send(|air| air.play_now(item.id));
            return;
        }
        if let Some((at, first)) = self.index_of(&item).zip(self.first_queued()).filter(|(at, first)| at != first) {
            self.playlist.move_item(at as usize, first as usize);
        }
        // Le deck pret tient peut-etre un autre element : il se libere pour que le suivant soit bien la selection.
        for deck in self.decks.iter().filter(|d| d.is_ready() && d.item.get().as_ref() != Some(&item)) {
            Self::unload(deck);
        }
        self.load_next_into_free_deck();
        self.start_next();
    }

    pub(super) fn can_recycle_selected(&self) -> bool {
        self.may_edit_playlist.get() && self.selected_item.get().is_some_and(|item| item.is_played())
    }

    /// Remet un element deja passe en attente, juste apres l'element en cours (copie ; l'historique reste).
    pub(super) fn recycle_selected(&self) {
        let Some(item) = self.selected_item.get() else { return };
        if self.is_linked() {
            // La copie est recalee par les gardes de l'insertion : le recalage se dit.
            self.send_then(
                |air| air.recycle(item.id),
                None,
                |vm| {
                    if let Some(moved) = vm.air().and_then(|air| air.last_notice()) {
                        vm.last_info.set(moved);
                    }
                },
            );
            return;
        }
        let copy = crate::view_models::PlaylistItemViewModel::of(crate::view_models::PlaylistItemFacts {
            id: self.next_local_id(),
            ..item.facts()
        });
        let (target, moved) = self.judge().insert(self.first_queued().unwrap_or(self.count()));
        self.playlist.insert(target as usize, copy);
        self.load_next_into_free_deck();
        self.recompute_backtiming();
        let item = item.item_quoted();
        self.last_info.set(match moved {
            Some(moved) => format!("{item} recyclé, {moved}"),
            None => format!("{item} recyclé en suivant"),
        });
    }

    /// Prochain identifiant libre pour une ligne creee ici (demonstration).
    pub fn next_local_id(&self) -> i64 {
        self.playlist.with(|lines| lines.iter().map(|p| p.id).max()).map_or(1, |id| id + 1)
    }
}

/// Temps d'antenne porte par la duree, avec des marqueurs neutres ; l'heure fixe est deja l'instant de depart, avance de l'ancre deduite.
fn to_entry(line: &Line) -> PlaylistEntry {
    let timing = line.timing.get();
    let fixed = line
        .fixed_at
        .get()
        .or_else(|| line.scheduled_at.get().filter(|_| timing == ItemTiming::Hard));
    let is_command = line.type_ == ItemType::Command;
    PlaylistEntry {
        id: line.id,
        title: line.title.clone(),
        kind: kind_of(line.type_),
        file_path: if is_command {
            PlaylistEntry::COMMAND_SCHEME.to_owned()
        } else {
            String::new()
        },
        duration_ms: line.air_length.get().total_milliseconds().max(0.0) as i32,
        status: match line.status.get() {
            ItemStatus::Queued => EntryStatus::Queued,
            ItemStatus::Playing => EntryStatus::Playing,
            ItemStatus::Played => EntryStatus::Played,
            ItemStatus::Missing => EntryStatus::Error,
        },
        timing: entry_timing(timing),
        fixed_time_utc: fixed.map(instant),
        screen: line.screen.get(),
        ..PlaylistEntry::default()
    }
}
