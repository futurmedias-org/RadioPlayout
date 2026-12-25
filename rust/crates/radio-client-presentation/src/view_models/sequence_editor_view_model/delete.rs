//! Suppression d'une sequence qui ne sert plus (contrat 1.28), et ce qui la retient sinon.

use std::rc::Rc;

use radio_client_core::Error;
use radio_contracts::{sequence_deletion, text};

use super::{SequenceEditorViewModel, background};
use crate::{services::ConfirmRequest, view_models::media_browser_view_model::server_reason};

/// Un serveur qui annonce le contrat 1.28 sans dire ce qui retient ses sequences.
pub const DELETE_NOT_TOLD_HINT: &str =
    "Ce serveur ne dit pas ce qui retient cette séquence : la suppression est indisponible. Mettez-le à jour.";
pub const DELETE_NEW_HINT: &str =
    "Cette séquence n'est pas encore enregistrée : il n'y a rien à supprimer (« Annuler » abandonne la saisie).";
pub const DELETE_NONE_HINT: &str = "Choisissez d'abord une séquence dans la liste.";

/// L'horloge de l'onglet HORLOGES, modifiee sans etre enregistree, cite la sequence. Sans code : une nouvelle horloge.
pub fn unsaved_clock_cites(clock_code: Option<&str>) -> String {
    match clock_code.map(str::trim).filter(|code| !code.is_empty()) {
        None => {
            "La nouvelle horloge, pas encore enregistrée, la cite : enregistrez-la ou abandonnez-la d'abord (onglet HORLOGES).".to_owned()
        }
        Some(code) => format!(
            "L'horloge {}, non enregistrée, la cite : enregistrez-la ou annulez ses modifications d'abord (onglet HORLOGES).",
            text::upper(code)
        ),
    }
}

/// La grille, modifiee sans etre enregistree, pose la sequence sur des cases.
pub fn unsaved_grid_cites(cells: usize) -> String {
    format!(
        "La grille, non enregistrée, la pose sur {cells} case(s) : enregistrez-la ou annulez ses modifications d'abord (onglet GRILLE)."
    )
}

/// Ce que le serveur a repondu a la demande.
enum Outcome {
    Deleted,
    Unanswered,
    Refused(String),
}

impl SequenceEditorViewModel {
    /// Ce que ce poste cite sans l'avoir encore enregistre : le serveur ne le sait pas, « Supprimer… » reste grisee avec ces raisons.
    pub fn set_unsaved_uses(&self, uses: impl Fn(i32) -> Vec<String> + 'static) {
        self.unsaved_uses.replace(Some(Rc::new(uses)));
    }

    pub(super) fn local_blockers(&self, sequence_id: i32) -> Vec<String> {
        let uses = self.unsaved_uses.borrow().clone();
        uses.map(|uses| uses(sequence_id)).unwrap_or_default()
    }

    /// Les raisons du serveur, puis celles de ce poste ; vide : elle peut partir ; aucune reponse : le serveur ne sait pas le faire, ou ne le dit pas.
    pub fn delete_blockers(&self) -> Option<Vec<String>> {
        self.delete_state.track();
        let sequence = self.selected.get()?;
        let server = sequence.delete_blockers.clone().filter(|_| self.store.deletes_templates())?;
        Some([server, self.local_blockers(sequence.id)].concat())
    }

    /// Pourquoi « Supprimer » est grisee, une raison par ligne ; vide quand elle peut partir, et sans sequence enregistree affichee.
    pub fn delete_reason(&self) -> String {
        if self.is_new.get() || self.selected.with(Option::is_none) {
            return String::new();
        }
        if !self.store.deletes_templates() {
            return sequence_deletion::TOO_OLD.to_owned();
        }
        self.delete_blockers()
            .map_or_else(|| DELETE_NOT_TOLD_HINT.to_owned(), |reasons| reasons.join("\n"))
    }

    /// Un autre onglet vient de changer : le bouton, ses raisons et « INUTILISÉE » se relisent.
    pub fn refresh_delete_state(&self) {
        if self.loaded.get() && !self.edited_gone.get() {
            self.update_usage();
        }
        self.delete_state.raise();
    }

    pub fn has_delete_reason(&self) -> bool {
        !self.delete_reason().is_empty()
    }

    /// La meme raison sur une ligne, sous le titre.
    pub fn delete_reason_line(&self) -> String {
        match self.delete_reason() {
            reason if reason.is_empty() => reason,
            reason => format!("Ne peut pas être supprimée. {}", reason.replace('\n', " ")),
        }
    }

    pub fn delete_hint(&self) -> String {
        if self.is_new.get() {
            return DELETE_NEW_HINT.to_owned();
        }
        let Some(sequence) = self.selected.get() else {
            return DELETE_NONE_HINT.to_owned();
        };
        match self.delete_reason() {
            reason if !reason.is_empty() => reason,
            _ => format!(
                "Supprimer la séquence {} : plus rien ne s'en sert (confirmation). Les heures déjà générées ne changent pas.",
                sequence.code
            ),
        }
    }

    pub(super) fn can_delete(&self) -> bool {
        !self.is_busy.get() && !self.is_new.get() && self.delete_blockers().is_some_and(|blockers| blockers.is_empty())
    }

    /// Supprime la sequence affichee apres confirmation, puis relit la liste : c'est elle qui dit si la sequence est partie. Sans reponse, rien n'est conclu
    /// avant cette relecture. La voisine s'affiche, sauf si une autre sequence a ete ouverte entre-temps.
    pub(super) async fn delete(&self) {
        let Some(sequence) = self.selected.get().filter(|_| self.can_delete()) else {
            return;
        };
        let (id, code) = (sequence.id, &sequence.code);
        let edits = if self.is_dirty.get() {
            " Ses modifications non enregistrées sont perdues avec elle."
        } else {
            ""
        };
        let question = ConfirmRequest::destructive(
            format!("Supprimer la séquence {code} ?"),
            format!(
                "« {} » disparaît de la station : aucune horloge, case de grille ni exception de date enregistrée ne s'en sert. Les heures déjà générées ne changent pas : elles gardent leurs titres et le nom de la séquence.{edits} C'est définitif.",
                sequence.name
            ),
            "Supprimer la séquence",
        );
        if !self.dialogs.confirm(question.or_else("Garder la séquence")).await {
            return;
        }
        // Pendant la question, ce poste a pu se mettre a la citer.
        if self.shown_id() == Some(id)
            && let Some(local) = self.local_blockers(id).first()
        {
            self.set_status(format!("Séquence {code} non supprimée : {local}"), true);
            return;
        }
        self.start_writing();
        self.is_deleting.set(true);
        self.set_status(format!("Suppression de la séquence {code}…"), false);
        let trouble = self.delete_now(id, code).await;
        self.is_deleting.set(false);
        self.end_writing().await;
        // Trop long pour la barre d'etat : ecrit aussi en entier.
        if let Some((title, said)) = trouble {
            self.dialogs.info(&title, &said).await;
        }
    }

    fn shown_id(&self) -> Option<i32> {
        self.selected.with(|item| item.as_ref().map(|item| item.id))
    }

    /// Rend, si la sequence n'est pas partie, le titre et la phrase a montrer.
    async fn delete_now(&self, id: i32, code: &str) -> Option<(String, String)> {
        // Par son numero : la liste a pu etre relue pendant la question.
        let index = self
            .sequences
            .with(|items| items.iter().position(|item| item.id == id))
            .unwrap_or(0);
        let (store, station) = (self.store.clone(), self.station_id);
        let outcome = match background(async move { store.delete_template(station, id).await }).await {
            Ok(_) => Outcome::Deleted,
            Err(Error::SequenceDeleteUnknown) => Outcome::Unanswered,
            Err(error) => Outcome::Refused(server_reason(&error)),
        };
        let is_deleted = matches!(outcome, Outcome::Deleted);
        let is_reread = self.reread().await;
        if is_deleted && self.sequence(id).is_some() {
            // La relecture n'a pas abouti : la liste de ce poste la retire d'elle-meme.
            self.quietly(|| {
                self.sequences.retain(|item| item.id != id);
                if self.shown_id() == Some(id) {
                    self.selected.set(None);
                }
            });
        }
        if is_deleted || is_reread && self.sequence(id).is_none() {
            if !self.is_new.get() && self.shown_id().is_none_or(|shown| shown == id) {
                self.show_neighbour(index);
            }
            self.set_status(
                match outcome {
                    Outcome::Deleted => format!("Séquence {code} supprimée · les heures déjà générées ne changent pas"),
                    Outcome::Unanswered => {
                        format!("Séquence {code} supprimée (la réponse du serveur s'était perdue, la liste relue le confirme)")
                    }
                    Outcome::Refused(_) => format!("Séquence {code} : déjà supprimée par ailleurs, la liste est relue"),
                },
                false,
            );
            self.deleted.raise(&id);
            return None;
        }
        if let Outcome::Refused(reason) = outcome {
            self.set_status(format!("Séquence {code} non supprimée : {reason}"), true);
            return Some((format!("Séquence {code} non supprimée"), reason));
        }
        let said = if is_reread {
            format!(
                "Le serveur n'a pas répondu à temps. La séquence {code} est toujours dans la liste relue : recommencez si elle doit partir."
            )
        } else {
            format!(
                "Le serveur ne répond pas : la séquence {code} est peut-être supprimée. La liste n'a pas pu être relue ; vérifiez-la avant de recommencer."
            )
        };
        self.set_status(said.clone(), true);
        Some((format!("Séquence {code} : pas de réponse du serveur"), said))
    }
}
