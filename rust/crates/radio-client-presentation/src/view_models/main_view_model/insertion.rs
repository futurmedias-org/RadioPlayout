//! Ajouts a la playlist : mediatheque, voice tracks, voix posees, reperes de ligne.

use std::rc::Rc;

use radio_audio::TimeSpan;
use radio_automation::voice_tracking::VoiceTrackPlanResult;
use radio_client_core::Result;
use radio_contracts::{CuePointsDto, VoiceOverlayDto, perm};

use super::{Line, MainViewModel, no_right};
use crate::{
    abstractions::Answer,
    view_models::{ItemStatus, ItemType, MediaSearcher, PlaylistItemViewModel},
};

/// Depot d'un element de la mediatheque a un index de la playlist ; repond le refus.
pub type MediaDropHandler = Rc<dyn Fn(i64, i32) -> Answer<Result<Option<String>>>>;

impl MainViewModel {
    pub fn set_media_drop_handler(&self, handler: Option<MediaDropHandler>) {
        self.media_drop_handler.replace(handler);
    }

    pub fn media_searcher(&self) -> Option<MediaSearcher> {
        self.media_searcher.borrow().clone()
    }

    pub fn set_media_searcher(&self, searcher: Option<MediaSearcher>) {
        self.media_searcher.replace(searcher);
    }

    /// Avis de recalage de la derniere insertion (« placé après … »), du tenant de l'antenne ou de la demonstration.
    pub fn last_insert_notice(&self) -> Option<String> {
        match self.air() {
            Some(air) => air.last_notice(),
            None => self.local_insert.borrow().1.clone(),
        }
    }

    /// Index de la ligne posee par la derniere insertion, dans la playlist du tenant de l'antenne ; `None` s'il n'est pas connu.
    pub fn last_insert_index(&self) -> Option<i32> {
        match self.air() {
            Some(air) => air.last_inserted_index(),
            None => self.local_insert.borrow().0,
        }
    }

    fn insert_here(&self, item: Line, index: i32) -> (i32, Option<String>) {
        let (target, moved) = self.judge().insert(index);
        self.playlist.insert(target as usize, item);
        self.local_insert.replace((Some(target), moved.clone()));
        self.load_next_into_free_deck();
        self.recompute_backtiming();
        (target, moved)
    }

    /// Insertion de la demonstration, en suivant ou en fin ; relie, l'insertion passe par le serveur.
    pub fn insert_local(&self, item: Line, at_end: bool) {
        let name = item.item_quoted();
        let index = self.first_queued().filter(|_| !at_end).unwrap_or(self.count());
        let (_, moved) = self.insert_here(item, index);
        self.last_info.set(match moved {
            Some(moved) => format!("{name} ajouté, {moved}"),
            None => format!("{name} ajouté {}", if at_end { "en fin de playlist" } else { "en suivant" }),
        });
    }

    /// Insertion de la demonstration a une position precise, bornee a la zone en attente.
    pub fn insert_local_at(&self, item: Line, index: i32) {
        let name = item.item_quoted();
        let first = self.first_queued().unwrap_or(self.count());
        let (target, moved) = self.insert_here(item, index.clamp(first, self.count()));
        self.last_info.set(match moved {
            Some(moved) => format!("{name} ajouté, {moved}"),
            None => format!("{name} inséré en {}ᵉ position à venir", target - first + 1),
        });
    }

    /// Index final d'un element de la mediatheque lache avant `insert_at` ; -1 si le depot est refuse (zone passee, pas de gestionnaire).
    pub fn drop_index_for_media(&self, insert_at: i32) -> i32 {
        let floor = self.first_queued().unwrap_or(self.count());
        if self.media_drop_handler.borrow().is_none() || insert_at < floor {
            return -1;
        }
        insert_at.min(self.count())
    }

    /// Depose des elements de la mediatheque, dans l'ordre : le premier a la position visee, chacun des suivants juste apres la ligne que le precedent a
    /// vraiment posee. Un recalage par les gardes du direct ne renverse donc jamais l'ordre. Un refus arrete le depot. Rend le nombre d'elements poses.
    pub async fn drop_media_range(&self, media_item_ids: &[i64], insert_at: i32) -> usize {
        let mut target = self.drop_index_for_media(insert_at);
        let handler = self.media_drop_handler.borrow().clone();
        let Some(drop) = handler.filter(|_| target >= 0) else { return 0 };
        let mut placed = 0;
        let mut notice = None;
        for id in media_item_ids {
            self.local_insert.take();
            let refusal = match drop(*id, target).await {
                Ok(refusal) => refusal,
                Err(error) => Some(format!("Insertion impossible : {error}")),
            };
            if let Some(refusal) = refusal {
                self.last_info.set(refusal);
                return placed;
            }
            placed += 1;
            notice = notice.or_else(|| self.last_insert_notice());
            // Index inconnu : juste apres la position demandee.
            target = self.last_insert_index().unwrap_or(target) + 1;
        }
        if let Some(notice) = notice {
            self.last_info.set(if placed == 1 {
                format!("Élément ajouté, {notice}")
            } else {
                format!("{placed} éléments ajoutés, à la suite : le premier {notice}")
            });
        }
        placed
    }

    /// Index d'insertion « après `anchor` » : en fin sans ancre ; juste apres elle, et apres tout l'ecran auquel elle appartient ; en suivant si elle est deja
    /// passee ou a quitte la playlist. Jamais dans ce qui est deja passe ou a l'antenne.
    pub fn insert_index_after(&self, anchor: Option<&Line>) -> i32 {
        let count = self.count();
        let floor = self.first_queued().unwrap_or(count);
        let Some(anchor) = anchor else { return count };
        // La liaison a pu recreer la ligne sous le meme identifiant.
        let at = self.playlist.with(|lines| {
            lines
                .iter()
                .position(|p| p == anchor)
                .or_else(|| lines.iter().position(|p| p.id == anchor.id))
        });
        let Some((at, line)) = at.and_then(|at| Some((at, self.playlist.get(at)?))) else {
            return floor;
        };
        if !matches!(line.status.get(), ItemStatus::Queued | ItemStatus::Playing) {
            return floor;
        }
        let mut index = at + 1;
        if let Some(screen) = line.screen.get().filter(|s| !s.is_empty()) {
            index += self.playlist.with(|lines| {
                lines[index..]
                    .iter()
                    .take_while(|p| p.screen.with(|s| s.as_ref() == Some(&screen)))
                    .count()
            });
        }
        (index as i32).clamp(floor, count)
    }

    /// Insere un element de la mediatheque apres `anchor`, ou en fin. Rend l'avis de recalage (« placé après … ») quand il n'est pas alle ou demande, ou le
    /// refus. Le poste pre-juge sur ce qu'il affiche ; relie, le tenant de l'antenne rejuge et son avis l'emporte.
    pub async fn insert_media_after(&self, media_item_id: i64, anchor: Option<&Line>) -> std::result::Result<Option<String>, String> {
        if !self.may_edit_playlist.get() {
            return Err(no_right(perm::ANTENNE_PLAYLIST));
        }
        let Some(insert) = self.media_drop_handler.borrow().clone() else {
            return Err("Insertion indisponible sur ce poste.".to_owned());
        };
        let (index, notice) = self.judge().insert(self.insert_index_after(anchor));
        match insert(media_item_id, index).await {
            Ok(None) => Ok(self.air().and_then(|air| air.last_notice()).or(notice)),
            Ok(Some(refusal)) => Err(refusal),
            Err(error) => Err(format!("Insertion impossible : {error}")),
        }
    }

    fn line(&self, id: i64) -> Option<Line> {
        self.playlist.with(|lines| lines.iter().find(|p| p.id == id).cloned())
    }

    // ---- voix

    /// Voix posee (ou retiree : `None`) sur une ligne : envoyee au tenant de l'antenne, puis refletee sur la ligne affichee. `local_file` : le fichier lisible
    /// sur ce poste (studio local). Rend le refus.
    pub async fn apply_line_overlay(&self, entry_id: i64, overlay: Option<VoiceOverlayDto>, local_file: Option<String>) -> Option<String> {
        if let Some(air) = self.air()
            && let Some(refusal) = air.set_overlay(entry_id, overlay.clone(), local_file).await
        {
            let what = if overlay.is_none() { "Voix non retirée" } else { "Voix refusée" };
            self.last_info.set(format!("{what} : {refusal}"));
            return Some(refusal);
        }
        let item = self.line(entry_id);
        let (what, link) = if overlay.is_none() {
            ("Voix retirée", "de")
        } else {
            ("Voix posée", "pendant")
        };
        if let Some(item) = &item {
            item.overlay.set(overlay);
        }
        self.last_info.set(match item {
            Some(item) => format!("{what} {link} {}", item.item_quoted()),
            None => what.to_owned(),
        });
        None
    }

    /// Ligne apres laquelle un voice track s'insere : A quand il y en a un, sinon la ligne qui precede B ; 0 quand B est en tete de playlist.
    pub fn voice_track_anchor_id(&self, previous: Option<&Line>, next: Option<&Line>) -> i64 {
        if let Some(previous) = previous {
            return previous.id;
        }
        let before = next.and_then(|next| self.playlist.index_of(next)).and_then(|at| at.checked_sub(1));
        before.and_then(|at| self.playlist.get(at)).map_or(0, |line| line.id)
    }

    /// Insere un voice track valide dans la playlist affichee, apres l'ancre ou avant `next_entry_id`. Relie, il a ete insere par le serveur et arrive par la
    /// liaison. Une voix est liee a sa voisine : la ou une insertion serait recalee, elle est refusee (`Err`), et la fenetre de voice track reste ouverte.
    pub fn insert_voice_track(
        &self,
        anchor_entry_id: i64,
        next_entry_id: Option<i64>,
        plan: &VoiceTrackPlanResult,
    ) -> std::result::Result<Option<Line>, String> {
        let anchor = self.line(anchor_entry_id);
        let next = next_entry_id.and_then(|id| self.line(id));
        let (index, place) = match (&anchor, &next) {
            (Some(anchor), next) => {
                let place = match next {
                    Some(next) if !plan.has_previous() => format!("avant « {} »", next.title),
                    _ => format!("après « {} »", anchor.title),
                };
                (self.index_of(anchor).map_or(self.count(), |at| at + 1), place)
            }
            (None, Some(next)) => (self.index_of(next).unwrap_or(self.count()), format!("avant « {} »", next.title)),
            (None, None) => {
                self.last_info.set(if plan.has_previous() {
                    "Voice track validé mais le précédent a quitté la playlist"
                } else {
                    "Voice track validé mais le suivant a quitté la playlist"
                });
                return Ok(None);
            }
        };
        let warnings = plan.warnings.join(" · ");
        if self.is_linked() {
            self.last_info.set(if warnings.is_empty() {
                format!("Voice track envoyé au serveur, inséré {place}")
            } else {
                format!("Voice track envoyé au serveur · {warnings}")
            });
            return Ok(None);
        }
        if let Some(refusal) = self.judge().bound_insert_refusal(index) {
            self.last_info.set(format!("Voice track non posé : {refusal}"));
            return Err(refusal);
        }
        let track = &plan.voice_track;
        let zero = TimeSpan::ZERO;
        let line = PlaylistItemViewModel::new(
            self.next_local_id(),
            ItemType::Voicetrack,
            "Voice track",
            &track.title,
            track.full_length(),
            zero,
            zero,
            "Voicetrack",
        );
        self.playlist.insert(index as usize, line.clone());
        self.last_info.set(if warnings.is_empty() {
            format!("Voice track inséré {place}")
        } else {
            format!("Voice track inséré · {warnings}")
        });
        Ok(Some(line))
    }

    /// Marqueurs revises d'une ligne : envoyes au tenant de l'antenne, puis refletes sur la ligne affichee. `what` nomme le geste (« Transition »,
    /// « Repères »). Rend le refus.
    pub async fn apply_line_cues(&self, entry_id: i64, cues: CuePointsDto, what: &str) -> Option<String> {
        let plural = if what.ends_with('s') { "s" } else { "e" };
        if let Some(air) = self.air()
            && let Some(refusal) = air.set_cues(entry_id, cues.clone()).await
        {
            self.last_info.set(format!("{what} refusé{plural} : {refusal}"));
            return Some(refusal);
        }
        if let Some(item) = self.line(entry_id) {
            item.cues.replace(Some(cues));
            self.on_line_cues_changed(&item);
        }
        self.last_info.set(format!("{what} appliqué{plural} à la playlist"));
        None
    }
}
