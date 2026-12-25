//! Ouvertures demandees depuis l'antenne : la coquille montre l'ecran.

use super::{Line, MainViewModel};
use crate::view_models::ItemStatus;

impl MainViewModel {
    /// Sorties, Stereo Tool, comptes et reglages de la station, dans le navigateur.
    pub(super) fn open_server_admin(&self) {
        let (Ok(said) | Err(said)) = self.server_admin.get().open();
        self.last_info.set(said);
    }

    fn next_queued_after(&self, item: &Line) -> Option<Line> {
        let at = self.playlist.index_of(item).map_or(0, |at| at + 1);
        self.playlist.with(|lines| lines[at..].iter().find(|p| p.is_queued()).cloned())
    }

    fn selection_and_next(&self) -> Option<(Line, Line)> {
        let selected = self.selected_item.get()?;
        let next = self.next_queued_after(&selected)?;
        Some((selected, next))
    }

    pub(super) fn can_open_voice_track_between(&self) -> bool {
        self.is_selection_queued() && self.selection_and_next().is_some()
    }

    /// Entre l'element choisi et le suivant en attente ; sans suivant, apres l'element seul.
    pub(super) fn open_voice_track(&self) {
        if let Some(selected) = self.selected_item.get() {
            let next = self.next_queued_after(&selected);
            self.voice_track_requested.raise(&(Some(selected), next));
        }
    }

    pub(super) fn open_voice_track_between(&self) {
        if let Some((selected, next)) = self.selection_and_next() {
            self.voice_track_requested.raise(&(Some(selected), Some(next)));
        }
    }

    /// Avant l'element choisi : pas de precedent ecoute, la prise demarre seule, Espace le lance.
    pub(super) fn open_voice_track_before(&self) {
        if let Some(selected) = self.selected_item.get() {
            self.voice_track_requested.raise(&(None, Some(selected)));
        }
    }

    /// Apres l'element choisi : sur sa fin, aucun suivant lance, la prise s'arrete au STOP.
    pub(super) fn open_voice_track_after(&self) {
        if let Some(selected) = self.selected_item.get() {
            self.voice_track_requested.raise(&(Some(selected), None));
        }
    }

    pub(super) fn can_open_voice_over(&self) -> bool {
        self.selected_item.get().is_some_and(|s| s.is_queued() && s.can_host_voice())
    }

    /// Une voix par-dessus l'element choisi, qui baisse sous elle ; rouvre la voix deja posee.
    pub(super) fn open_voice_over(&self) {
        if let Some(selected) = self.selected_item.get() {
            self.voice_over_requested.raise(&selected);
        }
    }

    pub(super) fn can_open_mix_editor(&self) -> bool {
        let selection = self.selection_and_next();
        selection.is_some_and(|(selected, _)| matches!(selected.status.get(), ItemStatus::Queued | ItemStatus::Playing))
    }

    /// Transition entre l'element choisi et le suivant en attente.
    pub(super) fn open_mix_editor(&self) {
        if let Some(pair) = self.selection_and_next() {
            self.mix_editor_requested.raise(&pair);
        }
    }

    /// Reperes de la ligne elle-meme ; sans abonne, ceux du media.
    pub(super) fn open_cue_editor(&self) {
        let Some(selected) = self.selected_item.get() else { return };
        if self.line_cue_editor_requested.has_subscribers() {
            self.line_cue_editor_requested.raise(&selected);
        } else {
            self.cue_editor_requested.raise(&selected.media_item_id.unwrap_or(selected.id));
        }
    }

    /// Inser, menu de la ligne, « + » de la barre : chercher un element de la mediatheque et l'inserer apres la ligne choisie.
    pub(super) fn open_add_item(&self) {
        if self.add_item_requested.has_subscribers() {
            self.add_item_requested.raise(&self.selected_item.get());
        } else {
            self.last_info
                .set("Ajouter un élément : disponible dans le nouveau poste d'antenne.");
        }
    }
}
