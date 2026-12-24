//! Porté de `Sync.cs`.

use indexmap::IndexMap;

use crate::media::ItemKind;
use crate::record;
use crate::time::DateTime;

/// Domaines de synchronisation des postes (contrat 1.14, ADR-0048) : chaque enregistrement qui touche ces donnees, quel que soit le processus
/// (API, administration web, ligne de commande, generation automatique), incremente la version du domaine pour la station. Le poste
/// compare les versions qu'il connait a celles du serveur et recharge les ecrans concernes.
pub mod sync_domains {

    /// Categories de la mediatheque (arbre, listes de choix des editeurs).
    pub const CATEGORIES: &str = "categories";
    /// Elements de la mediatheque et dossiers virtuels (arbre, recherche, fiche, marqueurs) ; pas les statistiques de diffusion.
    pub const MEDIA: &str = "media";
    /// Horloges et leurs creneaux.
    pub const CLOCKS: &str = "clocks";
    /// Grille jour × heure et exceptions.
    pub const GRID: &str = "grid";
    /// Sequences musicales.
    pub const SEQUENCES: &str = "sequences";
    /// Regles de rotation de la station et surcharges par categorie.
    pub const RULES: &str = "rules";
    /// Listes de la station : liste principale et ecrans.
    pub const LISTS: &str = "lists";
    /// Campagnes publicitaires et leurs reservations.
    pub const CAMPAIGNS: &str = "campaigns";
    /// Heures generees du log et leurs lignes (generation, retouches, chargement a l'antenne).
    pub const LOG: &str = "log";
    /// Voix a preparer : emplacements voice track, voix libres et voix posees des heures du log.
    pub const VOICE: &str = "voice";
    /// Reglages de la station : nom, fuseau, bouche-trous, secours, generation automatique, piges, encodeurs, now-playing.
    pub const SETTINGS: &str = "settings";
    /// Tous les domaines, dans l'ordre ecrit par la documentation.
    pub const ALL: &[&str] = &[
        CATEGORIES, MEDIA, CLOCKS, GRID, SEQUENCES, RULES, LISTS, CAMPAIGNS, LOG, VOICE, SETTINGS,
    ];

    pub fn is_known(domain: &str) -> bool {
        ALL.contains(&domain)
    }
}

record! {
    /// Versions de synchronisation d'une station (contrat 1.14, ADR-0048). `full` : tous les domaines (GET S/sync, message « sync »
    /// envoye a l'ouverture du WebSocket) ; sinon seulement les domaines qui viennent de changer (message « sync » pousse par le serveur, changements
    /// rapproches regroupes). Une version absente vaut 0 (jamais modifie). Le poste recharge un domaine quand sa version differe de celle qu'il
    /// connait, dans un sens ou dans l'autre (base restauree).
    pub struct SyncVersionsDto {
        pub station_id: i32,
        pub station_code: String,
        pub versions: IndexMap<String, i64>,
        pub full: bool,
        pub at_utc: DateTime,
    }
}

record! {
    /// Creation d'une categorie de la mediatheque par l'API (contrat 1.14, POST S/categories, programmateur) : memes regles que l'administration web.
    pub struct CategoryCreateRequest {
        pub code: String,
        pub name: Option<String>,
        pub kind: ItemKind = ItemKind::Music,
        pub color: Option<String>,
    }
}
