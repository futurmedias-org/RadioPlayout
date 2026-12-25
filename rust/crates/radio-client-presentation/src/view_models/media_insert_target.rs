use crate::abstractions::Answer;

/// Cible d'insertion du navigateur de mediatheque : playlist, heure de log, cart en edition.
pub trait MediaInsertTarget {
    /// Libelle ecrit sur les boutons (« playlist », « heure 16:00 »).
    fn label(&self) -> String;

    fn can_insert(&self) -> bool;

    /// `None` si l'insertion a reussi, sinon le message a afficher.
    fn insert(&self, media_item_id: i64, at_end: bool) -> Answer<Option<String>>;

    /// Libelle du bouton principal (« En suivant · playlist » ; « PLACER SUR LE CART » pour un cart).
    fn next_label(&self) -> String {
        format!("En suivant · {}", self.label())
    }

    /// Faux quand la cible n'a pas de « fin » (un cart) : le bouton EN FIN disparait.
    fn supports_end(&self) -> bool {
        true
    }

    /// Message ecrit apres une insertion reussie.
    fn confirmation(&self, title: &str, at_end: bool) -> String {
        let place = if at_end { "en fin" } else { "en suivant" };
        format!("« {title} » ajouté {place} ({})", self.label())
    }

    /// Insertion a une position precise (glisser-deposer) ; par defaut la cible ignore la position et insere en suivant.
    fn insert_at(&self, media_item_id: i64, _index: i32) -> Answer<Option<String>> {
        self.insert(media_item_id, false)
    }

    /// Avertissement de la derniere insertion reussie (hors masque de diffusion, hors periode…) : ecrit apres la confirmation, n'empeche rien.
    fn last_warning(&self) -> Option<String> {
        None
    }

    /// Avis de recalage de la derniere insertion reussie par les gardes du direct (« placé après … »).
    fn last_notice(&self) -> Option<String> {
        None
    }
}
