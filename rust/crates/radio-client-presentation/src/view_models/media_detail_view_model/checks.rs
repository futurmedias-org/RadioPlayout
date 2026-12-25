//! Categories a cocher : l'arbre des categories de la mediatheque reduit a celles que la nature enregistree du titre admet, leurs parents pour les situer, et la
//! categorie principale. Chaque case est un geste immediat, le meme que les etiquettes. En lecture seule l'arbre ne se montre pas et la raison est ecrite.

use std::{collections::HashSet, rc::Rc};

use radio_contracts::media_category_rules;
use radio_ui::{bindable, model::Observable};

use super::MediaDetailViewModel;
use crate::{
    abstractions::start,
    view_models::{CategoryTreePickerViewModel, CategoryTreeRow},
};

pub const CHECKS_PRIMARY_PENDING: &str =
    "Enregistrez d'abord la nouvelle catégorie principale : les cases suivent la catégorie enregistrée.";
pub const CHECKS_KIND_PENDING: &str = "Enregistrez d'abord la nouvelle nature : les catégories possibles en dépendent.";

/// Une ligne de l'arbre : une categorie que la nature du titre admet (case), la categorie principale (marquee PRINCIPALE, sans case), ou un parent montre pour
/// situer ses enfants (texte seul).
#[derive(Debug)]
pub struct SecondaryCategoryCheck {
    node: Rc<CategoryTreeRow>,
    pub is_primary: bool,
    pub is_checkable: bool,
    /// Le titre est aussi dans cette categorie. La vue l'ecrit au clic ; la fiche la remet ensuite a l'etat que le serveur a dit, jamais a ce que l'operateur
    /// esperait.
    pub is_checked: Observable<bool>,
}

bindable!(SecondaryCategoryCheck {
    fn id,
    fn name,
    fn path,
    fn indent,
    is_primary,
    is_checkable,
    fn is_context,
    is_checked,
    fn hint
});

impl SecondaryCategoryCheck {
    pub fn id(&self) -> i32 {
        self.node.id()
    }

    pub fn name(&self) -> String {
        self.node.name()
    }

    /// « Gold › Club » : distingue deux homonymes.
    pub fn path(&self) -> &str {
        self.node.path()
    }

    pub fn indent(&self) -> f64 {
        self.node.indent()
    }

    /// Parent montre pour situer ses enfants : ni case, ni principale.
    pub fn is_context(&self) -> bool {
        !self.is_primary && !self.is_checkable
    }

    pub fn hint(&self) -> String {
        let path = self.path();
        if self.is_primary {
            format!("« {path} » : catégorie principale du titre. Elle se change dans la liste « Catégorie principale », pas ici.")
        } else if self.is_context() {
            format!("« {path} » : ce titre n'y entre pas (nature), seulement dans les catégories cochables en dessous.")
        } else if self.is_checked.get() {
            format!("Aussi dans « {path} ». Décocher l'en retire tout de suite, sans Enregistrer.")
        } else {
            format!("Cocher pour ajouter aussi le titre à « {path} », tout de suite, sans Enregistrer.")
        }
    }
}

/// Ce qui fait une ligne, sans l'etat de sa case.
#[derive(Debug, PartialEq)]
pub(super) struct Shape {
    id: i32,
    path: String,
    is_primary: bool,
    is_checkable: bool,
}

struct Row {
    node: Rc<CategoryTreeRow>,
    is_primary: bool,
    is_checkable: bool,
}

impl MediaDetailViewModel {
    /// L'arbre se montre : les categories secondaires se changent, la fiche n'attend pas une autre principale ou nature, et au moins une case existe.
    pub fn show_category_checks(&self) -> bool {
        self.can_edit_secondary()
            && self.category_checks_reason().is_empty()
            && self.category_checks.with(|checks| checks.iter().any(|check| check.is_checkable))
    }

    /// Pourquoi l'arbre est cache alors que les etiquettes se changent : une principale ou une nature choisies mais pas encore enregistrees (cocher la future
    /// principale l'enverrait en secondaire). Vide sinon.
    pub fn category_checks_reason(&self) -> &'static str {
        let Some(dto) = self.dto.get().filter(|_| self.can_edit_secondary()) else {
            return "";
        };
        if self.category_id() != dto.category_id {
            CHECKS_PRIMARY_PENDING
        } else if self.kind.get().0 != dto.kind {
            CHECKS_KIND_PENDING
        } else {
            ""
        }
    }

    pub fn has_category_checks_reason(&self) -> bool {
        !self.category_checks_reason().is_empty()
    }

    // ------------------------------------------------------------------ cases en attente

    fn set_pending(&self, id: i32, wanted: bool) {
        let mut pending = self.pending_checks.borrow_mut();
        pending.retain(|(other, _)| *other != id);
        pending.push((id, wanted));
    }

    fn pending_for(&self, id: i32) -> Option<bool> {
        self.pending_checks
            .borrow()
            .iter()
            .find(|(other, _)| *other == id)
            .map(|(_, wanted)| *wanted)
    }

    /// Des cases attendent d'etre envoyees : fermer la fiche le demande.
    pub fn has_pending_checks(&self) -> bool {
        !self.pending_checks.borrow().is_empty()
    }

    /// « « Club », « Récurrents » ».
    pub fn pending_checks_text(&self) -> String {
        let pending = self.pending_checks.borrow();
        let names = pending.iter().map(|(id, _)| format!("« {} »", self.category_name(*id)));
        names.collect::<Vec<_>>().join(", ")
    }

    /// Case partie au serveur et pas encore repondue (nom) : fermer la fiche le dit, sa reponse ne s'afficherait plus.
    pub fn sending_check(&self) -> Option<String> {
        self.sending_check.borrow().clone()
    }

    /// Fermeture confirmee, ou « Recharger » demande par l'operateur : rien ne part apres, les cases reprennent l'etat connu. Rend les noms abandonnes.
    pub fn drop_pending_checks(&self) -> String {
        if !self.has_pending_checks() {
            return String::new();
        }
        let names = self.pending_checks_text();
        self.pending_checks.borrow_mut().clear();
        self.refresh_category_checks();
        names
    }

    // ------------------------------------------------------------------ l'arbre

    fn check_rows(&self) -> Vec<Row> {
        let Some(dto) = self.dto.get().filter(|_| self.can_edit_secondary()) else {
            return Vec::new();
        };
        let tree = CategoryTreePickerViewModel::new();
        tree.set_categories(
            &self
                .categories
                .with(|all| all.iter().map(|category| category.dto().clone()).collect::<Vec<_>>()),
        );
        let secondary = self.secondary_ids();
        let is_primary = |row: &CategoryTreeRow| Some(row.id()) == dto.category_id;
        // Une categorie deja secondaire reste cochable meme si la nature ne l'admet plus : on doit pouvoir l'en retirer.
        let is_checkable = |row: &CategoryTreeRow| {
            !is_primary(row) && (media_category_rules::can_also_belong(dto.kind, row.kind()) || secondary.contains(&row.id()))
        };
        let all = tree.all_rows();
        let mut kept = HashSet::new();
        for row in all.iter().filter(|row| is_primary(row) || is_checkable(row)) {
            let mut next = Some(row.clone());
            while let Some(row) = next.filter(|row| kept.insert(Rc::as_ptr(row))) {
                next = row.parent();
            }
        }
        all.into_iter()
            .filter(|row| kept.contains(&Rc::as_ptr(row)))
            .map(|node| Row {
                is_primary: is_primary(&node),
                is_checkable: is_checkable(&node),
                node,
            })
            .collect()
    }

    pub(super) fn refresh_category_checks(&self) {
        let secondary = self.secondary_ids();
        let is_shown = |id: i32| self.pending_for(id).unwrap_or_else(|| secondary.contains(&id));
        let rows = self.check_rows();
        let shape: Vec<Shape> = rows
            .iter()
            .map(|row| Shape {
                id: row.node.id(),
                path: row.node.path().to_owned(),
                is_primary: row.is_primary,
                is_checkable: row.is_checkable,
            })
            .collect();
        if *self.checks_shape.borrow() == shape {
            for check in self.category_checks.to_vec() {
                check.is_checked.set(check.is_checkable && is_shown(check.id()));
            }
            return;
        }
        self.checks_shape.replace(shape);
        self.category_checks.replace_all(rows.into_iter().map(|row| {
            Rc::new(SecondaryCategoryCheck {
                is_checked: Observable::new(row.is_checkable && is_shown(row.node.id())),
                is_primary: row.is_primary,
                is_checkable: row.is_checkable,
                node: row.node,
            })
        }));
    }

    /// Clic ou Espace sur une case : la vue l'a deja basculee. Fiche libre : le geste part tout de suite, puis la case reprend l'etat que la fiche connait. Fiche
    /// occupee : l'etat voulu est note, la case le montre, la fiche le dit, et le geste part des qu'elle est libre.
    pub(super) fn toggle_category_check(&self, row: &Rc<SecondaryCategoryCheck>) {
        if !row.is_checkable {
            return;
        }
        let (id, wanted) = (row.id(), row.is_checked.get());
        let reason = self.category_checks_reason();
        if !reason.is_empty() {
            row.is_checked.set(self.secondary_ids().contains(&id));
            self.set_status(reason, true);
            return;
        }
        self.set_pending(id, wanted);
        if self.can_change_secondary() {
            self.send_pending_checks();
            return;
        }
        let busy = if self.is_secondary_busy.get() {
            "le geste en cours"
        } else {
            "de se relire ou de s'enregistrer"
        };
        let (state, gesture) = if wanted {
            ("cochée", "l'ajout")
        } else {
            ("décochée", "le retrait")
        };
        self.set_status(
            format!("« {} » {state} : {gesture} part dès que la fiche a fini {busy}.", row.name()),
            false,
        );
    }

    /// Fin d'une relecture, d'un enregistrement ou d'un geste : les cases notees entre-temps partent.
    pub(super) fn resume_pending_checks(&self) {
        if self.has_pending_checks() && !self.is_busy.get() && !self.is_secondary_busy.get() {
            self.send_pending_checks();
        }
    }

    /// Un seul envoi a la fois : celui en cours traite aussi les gestes ajoutes.
    fn send_pending_checks(&self) {
        if let Some(sheet) = self.this.upgrade().filter(|_| !self.draining.replace(true)) {
            start(async move {
                sheet.drain_checks().await;
                sheet.draining.set(false);
            });
        }
    }

    /// Envoie, un par un, les gestes notes dont l'etat voulu differe de l'etat connu du serveur : un double clic revenu a cet etat n'envoie rien.
    async fn drain_checks(&self) {
        // Compte rendu cumule : un succes n'efface jamais un refus ou un « peut-être » ecrit juste avant.
        let mut reports: Vec<(String, bool)> = Vec::new();
        while self.has_pending_checks() && self.can_change_secondary() && !self.has_category_checks_reason() {
            let (id, wanted) = self.pending_checks.borrow_mut().remove(0);
            let is_there = self.secondary_ids().contains(&id);
            if is_there != wanted {
                let name = self.category_name(id);
                self.sending_check.replace(Some(name.clone()));
                self.change_secondary(id, &name, is_there).await;
                self.sending_check.replace(None);
                reports.push((self.status.get(), self.has_error.get()));
            }
            // Refus ou reponse perdue : la case reprend l'etat connu.
            self.refresh_category_checks();
        }
        if self.has_pending_checks() && (!self.can_edit_secondary() || self.has_category_checks_reason()) {
            // La fiche ne permet plus le geste (droit, hors diffusion, principale ou nature en attente) : rien n'est envoye, et c'est dit.
            let names = self.drop_pending_checks();
            let mut reason = self.secondary_read_only_reason();
            if reason.is_empty() {
                reason = self.category_checks_reason().to_owned();
            }
            reports.push((format!("Cases non envoyées ({names}) : {reason}"), true));
        }
        if reports.is_empty() {
            return;
        }
        // Les refus et les doutes d'abord, puis le reste, dans l'ordre des clics.
        let is_error = reports.iter().any(|(_, is_error)| *is_error);
        reports.sort_by_key(|(_, is_error)| !is_error);
        let texts: Vec<_> = reports.into_iter().map(|(text, _)| text).collect();
        self.set_status(texts.join(" "), is_error);
    }
}
