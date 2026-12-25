use std::collections::BTreeSet;

use radio_contracts::sync_domains;

use crate::abstractions::LocalEvent;

/// Domaines de synchronisation.
pub type Domains = BTreeSet<String>;

/// Domaines modifies ailleurs (administration web, autre poste, generation automatique), releves sur le fil de l'interface.
///
/// Chaque ecran s'abonne, recharge en silence ce qu'il a deja lu, se recharge a sa prochaine ouverture s'il n'est pas affiche, et n'ecrase jamais des
/// modifications non enregistrees ([`sync_text::MODIFIED_ELSEWHERE`]). Rien n'est leve en demonstration.
#[derive(Debug, Default)]
pub struct StationSync(LocalEvent<Domains>);

impl StationSync {
    /// Domaines changes, au moins un.
    pub fn changed(&self) -> &LocalEvent<Domains> {
        &self.0
    }

    pub fn notify<S: AsRef<str>>(&self, domains: impl IntoIterator<Item = S>) {
        let known: Domains = domains
            .into_iter()
            .map(|d| d.as_ref().to_owned())
            .filter(|d| sync_domains::is_known(d))
            .collect();
        if !known.is_empty() {
            self.0.raise(&known);
        }
    }
}

/// Mediatheque (arbre, categories, recherche), fiche, volet Médiathèque du LOG.
pub const LIBRARY: &[&str] = &[sync_domains::CATEGORIES, sync_domains::MEDIA];
/// Editeur de cue : les marqueurs de l'element ouvert.
pub const CUES: &[&str] = &[sync_domains::MEDIA];

/// Un de ces domaines a-t-il change ?
pub fn touches(changed: &Domains, read: &[&str]) -> bool {
    read.iter().any(|d| changed.contains(*d))
}

/// Textes de la synchronisation, partages par les ecrans.
pub mod sync_text {
    /// Bandeau d'un editeur qui garde des modifications non enregistrees.
    pub const MODIFIED_ELSEWHERE: &str = "Modifié ailleurs (administration ou autre poste)";
    pub const RELOAD: &str = "Recharger";
    pub const RELOAD_HINT: &str = "Relit la version du serveur ; vos modifications non enregistrées seront abandonnées (confirmation)";
}
