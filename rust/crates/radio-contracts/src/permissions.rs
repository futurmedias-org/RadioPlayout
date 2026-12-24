//! Porté de `Permissions.cs`.

use crate::{record, text, wire_enum};

wire_enum! {
    /// Ou vaut un droit : par station (une regle peut viser une station), ou pour tout le serveur (une regle ne porte jamais sur une station).
    pub enum PermissionScope {
        Station = 0,
        Server = 1,
    }
}

record! {
    /// Un droit du catalogue : code stable, libelle et explication en francais courant, portee ; `sensitive` le signale a l'ecran.
    pub struct PermissionInfo {
        pub code: String,
        pub label: String,
        pub help: String,
        pub scope: PermissionScope = PermissionScope::Station,
        pub sensitive: bool,
    }
}

record! {
    /// Une categorie de fonctions : les droits s'accordent un par un, ou d'un coup par le joker de la categorie (« antenne.* »).
    pub struct PermissionCategory {
        pub code: String,
        pub label: String,
        pub help: String,
        pub permissions: Vec<PermissionInfo>,
    }
}

record! {
    /// Regle d'un compte (contrat 1.21, ADR-0059) : motif (code exact, joker de categorie « antenne.* » ou « * »), station visee (null : toutes les stations), refus ou autorisation.
    /// Refuse par defaut ; un refus qui s'applique gagne toujours, quelle que soit sa portee.
    pub struct PermissionRuleDto {
        pub pattern: String,
        pub station: Option<String>,
        pub deny: bool,
    }
}

/// Les codes des droits, tires des routes et des pages du serveur. Un code ne change jamais : il est ecrit dans les regles en base et dans les valeurs de deploiement.
pub mod perm {
    use crate::permissions::{AccountAccess, permission_catalog};

    pub const ANTENNE_VOIR: &str = "antenne.voir";
    pub const ANTENNE_PILOTER: &str = "antenne.piloter";
    pub const ANTENNE_PLAYLIST: &str = "antenne.playlist";
    pub const ANTENNE_HEURES: &str = "antenne.heures";
    pub const ANTENNE_STUDIO: &str = "antenne.studio";
    pub const ANTENNE_FORCER: &str = "antenne.forcer";
    pub const ANTENNE_DECLENCHER: &str = "antenne.declencher";
    pub const MEDIATHEQUE_VOIR: &str = "mediatheque.voir";
    pub const MEDIATHEQUE_ECOUTER: &str = "mediatheque.ecouter";
    pub const MEDIATHEQUE_MARQUEURS: &str = "mediatheque.marqueurs";
    pub const MEDIATHEQUE_AJOUTER: &str = "mediatheque.ajouter";
    pub const MEDIATHEQUE_MODIFIER: &str = "mediatheque.modifier";
    pub const MEDIATHEQUE_CLASSER: &str = "mediatheque.classer";
    pub const MEDIATHEQUE_SUPPRIMER: &str = "mediatheque.supprimer";
    pub const MEDIATHEQUE_SOURCES: &str = "mediatheque.sources";
    pub const PROGRAMMATION_VOIR: &str = "programmation.voir";
    pub const PROGRAMMATION_LOG: &str = "programmation.log";
    pub const PROGRAMMATION_GENERER: &str = "programmation.generer";
    pub const PROGRAMMATION_HORLOGES: &str = "programmation.horloges";
    pub const PROGRAMMATION_GRILLE: &str = "programmation.grille";
    pub const PROGRAMMATION_REGLES: &str = "programmation.regles";
    pub const PROGRAMMATION_CAMPAGNES: &str = "programmation.campagnes";
    pub const PROGRAMMATION_EVENEMENTS: &str = "programmation.evenements";
    pub const VOIX_VOIR: &str = "voix.voir";
    pub const VOIX_ENREGISTRER: &str = "voix.enregistrer";
    pub const CARTWALL_VOIR: &str = "cartwall.voir";
    pub const CARTWALL_MODIFIER: &str = "cartwall.modifier";
    pub const PIGES_VOIR: &str = "piges.voir";
    pub const PIGES_ECOUTER: &str = "piges.ecouter";
    pub const PIGES_TELECHARGER: &str = "piges.telecharger";
    pub const PIGES_REGLER: &str = "piges.regler";
    pub const RAPPORTS_VOIR: &str = "rapports.voir";
    pub const RAPPORTS_EXPORTER: &str = "rapports.exporter";
    pub const DIFFUSION_VOIR: &str = "diffusion.voir";
    pub const DIFFUSION_ENCODEURS: &str = "diffusion.encodeurs";
    pub const DIFFUSION_SORTIES: &str = "diffusion.sorties";
    pub const TRAITEMENT_VOIR: &str = "traitement.voir";
    pub const TRAITEMENT_BYPASS: &str = "traitement.bypass";
    pub const TRAITEMENT_REGLER: &str = "traitement.regler";
    pub const TRAITEMENT_LICENCE: &str = "traitement.licence";
    pub const STATIONS_VOIR: &str = "stations.voir";
    pub const STATIONS_MODIFIER: &str = "stations.modifier";
    pub const STATIONS_ACTIVER: &str = "stations.activer";
    pub const STATIONS_CREER: &str = "stations.creer";
    pub const STATIONS_SUPPRIMER: &str = "stations.supprimer";
    pub const COMPTES_VOIR: &str = "comptes.voir";
    pub const COMPTES_CREER: &str = "comptes.creer";
    pub const COMPTES_MODIFIER: &str = "comptes.modifier";
    pub const COMPTES_DROITS: &str = "comptes.droits";
    pub const COMPTES_SECURITE: &str = "comptes.securite";
    pub const COMPTES_SUPPRIMER: &str = "comptes.supprimer";
    pub const SERVEUR_JOURNAL: &str = "serveur.journal";
    pub const SERVEUR_ALERTES: &str = "serveur.alertes";
    pub const SERVEUR_POSTES: &str = "serveur.postes";
    pub const SERVEUR_STOCKAGE: &str = "serveur.stockage";
    /// Tout le serveur : ce joker ne s'ecrit que pour un compte qui detient deja tout.
    pub const EVERYTHING: &str = "*";
    /// Toutes les commandes d'antenne connues, pour les tests et la documentation.
    pub const AIR_COMMANDS: &[&str] = &[
        "PlayNext",
        "Fade",
        "Stop",
        "StopEntry",
        "FadeEntry",
        "Pause",
        "Unpause",
        "SkipNext",
        "Resume",
        "SetMode",
        "PlayNow",
        "MakeNext",
        "Recycle",
        "Remove",
        "Move",
        "Insert",
        "SetCues",
        "ClearPlayed",
        "SetOverlay",
        "ClearOverlay",
        "LoadNextHour",
        "ClearPending",
        "LoadHour",
        "RemoveHour",
    ];
    /// Lectures qui restent ouvertes a un poste tant qu'il tient l'antenne en studio local, meme si le droit vient de lui etre retire : sans elles, le son s'arreterait
    /// (ADR-0059). Aucune ecriture, aucune donnee d'un autre domaine.
    pub const KEPT_WHILE_ON_AIR: &[&str] = &[
        ANTENNE_VOIR,
        ANTENNE_STUDIO,
        MEDIATHEQUE_VOIR,
        MEDIATHEQUE_ECOUTER,
        PROGRAMMATION_VOIR,
        CARTWALL_VOIR,
        VOIX_VOIR,
    ];
    /// Ce qu'une session garde tant que le code du telephone, redemande a intervalle regulier, n'est pas donne (contrat 1.23, complement ADR-0056 du 2026-11-07) : regarder, rien
    /// changer ; les lectures de l'ancien observateur, dans la limite des droits du compte. L'antenne tenue par ce poste continue en plus par son bail (`KEPT_WHILE_ON_AIR`).
    pub const KEPT_WHILE_CODE_DUE: &[&str] = &[
        ANTENNE_VOIR,
        MEDIATHEQUE_VOIR,
        MEDIATHEQUE_ECOUTER,
        PROGRAMMATION_VOIR,
        VOIX_VOIR,
        CARTWALL_VOIR,
        DIFFUSION_VOIR,
        TRAITEMENT_VOIR,
    ];

    /// Droit d'ouvrir une application declaree (ADR-0058) : « applications.<identifiant> ».
    pub fn application(client_id: &str) -> String {
        format!("{}{client_id}", permission_catalog::APPLICATIONS_PREFIX)
    }

    /// Droit exige par une commande d'antenne, poste et serveur (`AirCommandDto::kind`). Une commande inconnue demande de pouvoir piloter : le serveur la refuse ensuite comme inconnue.
    pub fn for_air_command(kind: &str) -> &'static str {
        match kind {
            "ClearPending" | "LoadHour" | "RemoveHour" => ANTENNE_HEURES,
            "MakeNext" | "Recycle" | "Remove" | "Move" | "Insert" | "SetCues" | "ClearPlayed" | "SetOverlay" | "ClearOverlay"
            | "LoadNextHour" => ANTENNE_PLAYLIST,
            _ => ANTENNE_PILOTER,
        }
    }

    /// Le compte a de quoi faire dans l'administration web, au-dela de son propre compte : le poste active alors son entree. La page reste jugee par le serveur.
    pub fn opens_administration(access: &AccountAccess) -> bool {
        [
            STATIONS_VOIR,
            COMPTES_VOIR,
            DIFFUSION_SORTIES,
            TRAITEMENT_REGLER,
            TRAITEMENT_BYPASS,
            TRAITEMENT_LICENCE,
            SERVEUR_JOURNAL,
            SERVEUR_ALERTES,
            SERVEUR_POSTES,
            SERVEUR_STOCKAGE,
        ]
        .iter()
        .any(|code| access.can_anywhere(code))
    }
}

/// Catalogue des droits, declare en code et partage par le serveur et le poste. Regroupe par categories de fonctions, avec des libelles pour un responsable d'antenne, pas pour un
/// developpeur. Aucun role ici : un compte est une liste de regles.
pub mod permission_catalog {
    use std::sync::LazyLock;

    use crate::error::ArgumentError;
    use crate::permissions::{PermissionCategory, PermissionInfo, PermissionRuleDto, PermissionScope, perm};
    use crate::text;

    pub const APPLICATIONS_PREFIX: &str = "applications.";
    pub const APPLICATIONS_CATEGORY: &str = "applications";

    fn info(code: &str, label: &str, help: &str, scope: PermissionScope, sensitive: bool) -> PermissionInfo {
        PermissionInfo {
            code: code.to_owned(),
            label: label.to_owned(),
            help: help.to_owned(),
            scope,
            sensitive,
        }
    }

    fn category(code: &str, label: &str, help: &str, permissions: Vec<PermissionInfo>) -> PermissionCategory {
        PermissionCategory {
            code: code.to_owned(),
            label: label.to_owned(),
            help: help.to_owned(),
            permissions,
        }
    }

    static CATEGORIES: LazyLock<Vec<PermissionCategory>> = LazyLock::new(|| {
        vec![
            category(
                "antenne",
                "Antenne",
                "Voir et conduire ce qui part à l'antenne.",
                vec![
                    info(
                        perm::ANTENNE_VOIR,
                        "Voir l'antenne",
                        "État en direct, playlist, santé de la station, alertes de silence.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::ANTENNE_PILOTER,
                        "Piloter",
                        "Lancer le suivant, fondre, arrêter, mettre en pause, changer de mode.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::ANTENNE_PLAYLIST,
                        "Modifier la playlist",
                        "Insérer, déplacer, retirer des lignes, recycler, régler un enchaînement, poser une voix, charger l'heure suivante.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::ANTENNE_HEURES,
                        "Charger ou retirer une heure",
                        "Choisir l'heure de log à charger, retirer une heure entière, vider ce qui reste à venir.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::ANTENNE_STUDIO,
                        "Prendre l'antenne en studio local",
                        "Faire jouer l'antenne par ce poste quand personne d'autre ne la tient.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::ANTENNE_FORCER,
                        "Forcer la prise d'antenne",
                        "Reprendre l'antenne à un autre studio qui la tient. Le geste est journalisé.",
                        PermissionScope::Station,
                        true,
                    ),
                    info(
                        perm::ANTENNE_DECLENCHER,
                        "Lancer une action programmée",
                        "Déclencher une liste d'actions par bouton, raccourci, console ou appel extérieur.",
                        PermissionScope::Station,
                        false,
                    ),
                ],
            ),
            category(
                "mediatheque",
                "Médiathèque",
                "Les sons de la station et leur classement.",
                vec![
                    info(
                        perm::MEDIATHEQUE_VOIR,
                        "Voir la médiathèque",
                        "Chercher, parcourir, lire les fiches et l'historique de diffusion.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::MEDIATHEQUE_ECOUTER,
                        "Écouter et récupérer les sons",
                        "Pré-écoute au poste, copie des fichiers vers un studio local.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::MEDIATHEQUE_MARQUEURS,
                        "Régler les marqueurs",
                        "Début, fin, enchaînement, intro d'un titre.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::MEDIATHEQUE_AJOUTER,
                        "Ajouter des sons",
                        "Envoyer des fichiers depuis le poste.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::MEDIATHEQUE_MODIFIER,
                        "Modifier une fiche",
                        "Titre, artiste, année, masque horaire, catégorie d'une fiche.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::MEDIATHEQUE_CLASSER,
                        "Classer",
                        "Créer des catégories et des dossiers, déplacer des titres.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::MEDIATHEQUE_SUPPRIMER,
                        "Supprimer des sons",
                        "Supprimer définitivement une fiche et son fichier, ou remettre en diffusion une fiche hors diffusion.",
                        PermissionScope::Station,
                        true,
                    ),
                    info(
                        perm::MEDIATHEQUE_SOURCES,
                        "Gérer les dossiers sources",
                        "Dossiers scannés par le serveur, lancement et arrêt d'un scan.",
                        PermissionScope::Station,
                        false,
                    ),
                ],
            ),
            category(
                "programmation",
                "Programmation",
                "Ce que la station diffusera.",
                vec![
                    info(
                        perm::PROGRAMMATION_VOIR,
                        "Voir la programmation",
                        "Log, horloges, grille, règles, campagnes, événements.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::PROGRAMMATION_LOG,
                        "Modifier le log",
                        "Remplacer, déplacer, insérer, retirer des lignes ; importer une heure ; gérer les listes.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::PROGRAMMATION_GENERER,
                        "Générer",
                        "Générer ou régénérer des heures de log.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::PROGRAMMATION_HORLOGES,
                        "Modifier les horloges",
                        "Horloges et séquences musicales.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::PROGRAMMATION_GRILLE,
                        "Modifier la grille",
                        "Grille de la semaine et exceptions.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::PROGRAMMATION_REGLES,
                        "Modifier les règles",
                        "Séparations et pénalités de rotation.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::PROGRAMMATION_CAMPAGNES,
                        "Modifier les campagnes",
                        "Campagnes et écrans publicitaires.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::PROGRAMMATION_EVENEMENTS,
                        "Modifier les événements",
                        "Événements, liaisons, listes d'actions, leur export et leur import.",
                        PermissionScope::Station,
                        false,
                    ),
                ],
            ),
            category(
                "voix",
                "Voice tracks",
                "Les voix préparées à l'avance.",
                vec![
                    info(
                        perm::VOIX_VOIR,
                        "Voir les voice tracks",
                        "Voix enregistrées et emplacements du log à remplir.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::VOIX_ENREGISTRER,
                        "Enregistrer une voix",
                        "Enregistrer, poser une voix sur une ligne, remplir ou vider un emplacement.",
                        PermissionScope::Station,
                        false,
                    ),
                ],
            ),
            category(
                "cartwall",
                "Cartwall",
                "Les touches de jingles du poste.",
                vec![
                    info(
                        perm::CARTWALL_VOIR,
                        "Voir le cartwall",
                        "Disposition des touches de la station.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::CARTWALL_MODIFIER,
                        "Modifier le cartwall",
                        "Changer le son et le libellé des touches.",
                        PermissionScope::Station,
                        false,
                    ),
                ],
            ),
            category(
                "piges",
                "Piges",
                "Les enregistrements de ce qui a été diffusé.",
                vec![
                    info(
                        perm::PIGES_VOIR,
                        "Voir la liste des piges",
                        "Heures enregistrées, durée de conservation et qualité.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::PIGES_ECOUTER,
                        "Écouter une pige",
                        "Lire une heure au poste, sans la garder.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::PIGES_TELECHARGER,
                        "Télécharger une pige",
                        "Enregistrer une heure dans un fichier. Chaque téléchargement est journalisé.",
                        PermissionScope::Station,
                        true,
                    ),
                    info(
                        perm::PIGES_REGLER,
                        "Régler les piges",
                        "Durée de conservation et qualité d'enregistrement.",
                        PermissionScope::Station,
                        false,
                    ),
                ],
            ),
            category(
                "rapports",
                "Rapports",
                "Le journal de diffusion.",
                vec![
                    info(
                        perm::RAPPORTS_VOIR,
                        "Voir les rapports",
                        "Résumé de ce qui a été diffusé sur une période.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::RAPPORTS_EXPORTER,
                        "Exporter les rapports",
                        "Fichiers pour les sociétés de droits d'auteur, CSV, XML.",
                        PermissionScope::Station,
                        false,
                    ),
                ],
            ),
            category(
                "diffusion",
                "Diffusion",
                "Les sorties vers les auditeurs.",
                vec![
                    info(
                        perm::DIFFUSION_VOIR,
                        "Voir les encodeurs",
                        "Profils d'encodage, titres annoncés aux auditeurs. Les mots de passe ne sont jamais montrés.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::DIFFUSION_ENCODEURS,
                        "Modifier les encodeurs",
                        "Profils d'encodage et annonce des titres.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::DIFFUSION_SORTIES,
                        "Gérer les sorties",
                        "Serveurs Icecast et SHOUTcast, mots de passe, essai de connexion.",
                        PermissionScope::Station,
                        true,
                    ),
                ],
            ),
            category(
                "traitement",
                "Traitement du son",
                "Stereo Tool, entre l'antenne et les sorties.",
                vec![
                    info(
                        perm::TRAITEMENT_VOIR,
                        "Voir l'état du traitement",
                        "Traité, contourné ou en secours.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::TRAITEMENT_BYPASS,
                        "Contourner le traitement",
                        "Passer le son brut à l'antenne, et revenir.",
                        PermissionScope::Station,
                        true,
                    ),
                    info(
                        perm::TRAITEMENT_REGLER,
                        "Régler le traitement",
                        "Réglages, presets, interface de Stereo Tool.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::TRAITEMENT_LICENCE,
                        "Gérer la licence",
                        "Enregistrer ou retirer la clé de licence.",
                        PermissionScope::Station,
                        true,
                    ),
                ],
            ),
            category(
                "stations",
                "Stations",
                "Les stations hébergées par ce serveur.",
                vec![
                    info(
                        perm::STATIONS_VOIR,
                        "Voir l'hébergement",
                        "État de la station sur ce serveur, raison d'un arrêt ou d'une erreur.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::STATIONS_MODIFIER,
                        "Modifier une station",
                        "Nom et fuseau horaire.",
                        PermissionScope::Station,
                        false,
                    ),
                    info(
                        perm::STATIONS_ACTIVER,
                        "Arrêter ou relancer une station",
                        "Désactiver une station l'arrête aussitôt.",
                        PermissionScope::Station,
                        true,
                    ),
                    info(
                        perm::STATIONS_CREER,
                        "Créer une station",
                        "Une nouvelle station démarre toute seule.",
                        PermissionScope::Server,
                        true,
                    ),
                    info(
                        perm::STATIONS_SUPPRIMER,
                        "Supprimer une station",
                        "Efface toutes ses données en base.",
                        PermissionScope::Server,
                        true,
                    ),
                ],
            ),
            category(
                "comptes",
                "Comptes",
                "Qui peut entrer, et ce qu'il peut faire. On n'accorde jamais que ce qu'on détient.",
                vec![
                    info(
                        perm::COMPTES_VOIR,
                        "Voir les comptes",
                        "Liste, droits, dernière connexion.",
                        PermissionScope::Server,
                        false,
                    ),
                    info(
                        perm::COMPTES_CREER,
                        "Créer un compte",
                        "Un compte neuf n'a aucun droit.",
                        PermissionScope::Server,
                        false,
                    ),
                    info(
                        perm::COMPTES_MODIFIER,
                        "Modifier un compte",
                        "Nom affiché, activation.",
                        PermissionScope::Server,
                        false,
                    ),
                    info(
                        perm::COMPTES_DROITS,
                        "Changer les droits",
                        "Accorder ce qu'on détient soi-même, retirer ou refuser le reste.",
                        PermissionScope::Server,
                        true,
                    ),
                    info(
                        perm::COMPTES_SECURITE,
                        "Réinitialiser l'accès",
                        "Mot de passe d'un autre compte, téléphone perdu.",
                        PermissionScope::Server,
                        true,
                    ),
                    info(
                        perm::COMPTES_SUPPRIMER,
                        "Supprimer un compte",
                        "Pour suspendre un accès, préférez la désactivation.",
                        PermissionScope::Server,
                        true,
                    ),
                ],
            ),
            category(
                "serveur",
                "Serveur",
                "Ce qui vaut pour tout le serveur.",
                vec![
                    info(
                        perm::SERVEUR_JOURNAL,
                        "Lire le journal d'audit",
                        "Toutes les actions sensibles, de tous les comptes.",
                        PermissionScope::Server,
                        false,
                    ),
                    info(
                        perm::SERVEUR_ALERTES,
                        "Gérer les alertes",
                        "Webhooks d'alerte, qui peuvent couvrir toutes les stations.",
                        PermissionScope::Server,
                        false,
                    ),
                    info(
                        perm::SERVEUR_POSTES,
                        "Gérer les versions du poste",
                        "Source des mises à jour du poste, vérification.",
                        PermissionScope::Server,
                        false,
                    ),
                    info(
                        perm::SERVEUR_STOCKAGE,
                        "Gérer le stockage des piges",
                        "Compte S3 et clés d'accès.",
                        PermissionScope::Server,
                        true,
                    ),
                ],
            ),
        ]
    });

    /// Les catégories, dans l'ordre de l'écran.
    pub fn categories() -> &'static [PermissionCategory] {
        &CATEGORIES
    }

    /// Tous les droits statiques ; les droits d'application dependent du serveur (`with_applications`).
    pub fn all() -> &'static [PermissionInfo] {
        static ALL: LazyLock<Vec<PermissionInfo>> = LazyLock::new(|| categories().iter().flat_map(|c| c.permissions.clone()).collect());
        &ALL
    }

    /// Droits valables par station (la plupart).
    pub fn station_codes() -> &'static [&'static str] {
        static CODES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
            all()
                .iter()
                .filter(|p| p.scope == PermissionScope::Station)
                .map(|p| p.code.as_str())
                .collect()
        });
        &CODES
    }

    pub fn find(code: &str) -> Option<&'static PermissionInfo> {
        all().iter().find(|p| p.code == code)
    }

    /// Libelle d'un droit, le code s'il est inconnu (application retiree du serveur).
    pub fn label_of(code: &str) -> String {
        match (find(code), code.strip_prefix(APPLICATIONS_PREFIX)) {
            (Some(p), _) => p.label.clone(),
            (None, Some(id)) => format!("Ouvrir l'application « {id} »"),
            (None, None) => code.to_owned(),
        }
    }

    /// Le catalogue complet de ce serveur : les categories, plus une pour les applications declarees (identifiant, libelle).
    pub fn with_applications(applications: &[(impl AsRef<str>, impl AsRef<str>)]) -> Vec<PermissionCategory> {
        let mut list = categories().to_vec();
        if !applications.is_empty() {
            let app = |(id, label): &(_, _)| {
                let (id, label): (&str, &str) = (AsRef::as_ref(id), AsRef::as_ref(label));
                info(
                    &perm::application(id),
                    label,
                    &format!("Se connecter à cette application avec son compte ({id})."),
                    PermissionScope::Server,
                    false,
                )
            };
            let apps = applications.iter().map(app).collect();
            list.push(category(
                APPLICATIONS_CATEGORY,
                "Applications",
                "Les applications qui confient leur connexion à ce serveur.",
                apps,
            ));
        }
        list
    }

    /// Un motif couvre un code : le motif exact, le joker de sa categorie, ou « * ».
    pub fn matches(pattern: &str, code: &str) -> bool {
        pattern == perm::EVERYTHING
            || match pattern.strip_suffix(".*") {
                Some(category) => code
                    .strip_prefix(category)
                    .is_some_and(|rest| rest.starts_with('.') && rest.len() >= 2),
                None => pattern == code,
            }
    }

    /// Droits du catalogue couverts par un motif. Le joker des applications et les applications elles-memes rendent ce qu'on leur donne : la liste depend de ce qui est declare sur le serveur.
    pub fn expand(pattern: &str, extra_codes: &[impl AsRef<str>]) -> Vec<String> {
        let mut codes: Vec<String> = Vec::new();
        for code in all().iter().map(|p| p.code.as_str()).chain(extra_codes.iter().map(AsRef::as_ref)) {
            if matches(pattern, code) && !codes.iter().any(|c| c == code) {
                codes.push(code.to_owned());
            }
        }
        codes
    }

    /// Validite d'un motif : « * », un joker de categorie connue, un droit connu, ou un droit d'application (identifiant de la forme de RADIO_OIDC_CLIENTS, meme si l'application n'est pas, ou
    /// plus, declaree). Toute autre chose est refusee : une faute de frappe ne doit jamais passer pour une regle qui ne fait rien.
    pub fn is_valid_pattern(pattern: &str) -> bool {
        if pattern.is_empty() || text::len(pattern) > 96 {
            return false;
        }
        if pattern == perm::EVERYTHING {
            return true;
        }
        if let Some(category) = pattern.strip_suffix(".*") {
            return category == APPLICATIONS_CATEGORY || categories().iter().any(|c| c.code == category);
        }
        find(pattern).is_some() || pattern.strip_prefix(APPLICATIONS_PREFIX).is_some_and(is_application_id)
    }

    fn is_application_id(id: &str) -> bool {
        let letter = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
        let bytes = id.as_bytes();
        (1..=64).contains(&bytes.len()) && letter(bytes[0]) && bytes.iter().all(|b| letter(*b) || matches!(b, b'.' | b'_' | b'-'))
    }

    /// Une regle visant une station n'a de sens que si son motif couvre au moins un droit par station : les droits de tout le serveur ne se bornent pas a une station.
    pub fn applies_to_stations(pattern: &str) -> bool {
        station_codes().iter().any(|c| matches(pattern, c))
    }

    /// En Rust, l'`ArgumentException` est une [`ArgumentError`].
    pub fn normalize(rules: &[PermissionRuleDto]) -> Result<Vec<PermissionRuleDto>, ArgumentError> {
        let mut result: Vec<PermissionRuleDto> = Vec::new();
        for rule in rules {
            let pattern = rule.pattern.trim();
            if !is_valid_pattern(pattern) {
                return Err(ArgumentError(format!("Droit inconnu : « {pattern} ».")));
            }
            let station = rule.station.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(text::upper);
            if let Some(station) = &station {
                if !applies_to_stations(pattern) {
                    return Err(ArgumentError(format!(
                        "« {pattern} » vaut pour tout le serveur : il ne se limite pas à une station."
                    )));
                }
                if text::len(station) > 32 {
                    return Err(ArgumentError(format!("Code de station trop long : « {station} ».")));
                }
            }
            let normal = PermissionRuleDto {
                pattern: pattern.to_owned(),
                station,
                deny: rule.deny,
            };
            // Meme motif et meme portee : le refus gagne, on n'en garde qu'une ligne.
            match result
                .iter_mut()
                .find(|r| r.pattern == normal.pattern && r.station == normal.station)
            {
                None => result.push(normal),
                Some(same) if rule.deny => *same = normal,
                Some(_) => {}
            }
        }
        Ok(result)
    }

    /// Ecriture courte d'une regle dans un journal ou une ligne de commande : « allow antenne.* @RADIO », « deny piges.telecharger ».
    pub fn rule_text(r: &PermissionRuleDto) -> String {
        let verb = if r.deny { "deny" } else { "allow" };
        let station = r.station.as_ref().map_or(String::new(), |s| format!(" @{s}"));
        format!("{verb} {}{station}", r.pattern)
    }

    /// Lit une regle de la ligne de commande : « antenne.* », « antenne.voir@RADIO ». `deny` vient de l'option utilisee (--allow, --deny).
    pub fn parse(text: &str, deny: bool) -> PermissionRuleDto {
        let (pattern, station) = text.split_once('@').map_or((text, None), |(p, s)| (p, Some(s)));
        PermissionRuleDto {
            pattern: pattern.trim().to_owned(),
            station: station.map(|s| s.trim().to_owned()),
            deny,
        }
    }
}

/// Les droits effectifs d'un compte : la seule evaluation, partagee par le serveur (decision) et le poste (boutons). Refuse par defaut ; un refus qui s'applique gagne, quelle que soit sa portee ;
/// le super administrateur contourne tout ; un compte desactive ou inconnu n'a aucun droit.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountAccess {
    pub is_enabled: bool,
    pub is_super_admin: bool,
    pub rules: Vec<PermissionRuleDto>,
}

impl AccountAccess {
    /// Aucun droit : compte supprime, desactive, ou inconnu.
    pub const NONE: AccountAccess = AccountAccess {
        is_enabled: false,
        is_super_admin: false,
        rules: Vec::new(),
    };
    /// Tous les droits : compte super administrateur, ligne de commande du serveur.
    pub const SUPER: AccountAccess = AccountAccess {
        is_enabled: true,
        is_super_admin: true,
        rules: Vec::new(),
    };

    /// Droits d'un compte.
    pub fn new(is_enabled: bool, is_super_admin: bool, rules: Vec<PermissionRuleDto>) -> Self {
        Self {
            is_enabled,
            is_super_admin,
            rules,
        }
    }

    fn applies(rule: &PermissionRuleDto, station: Option<&str>) -> bool {
        rule.station
            .as_deref()
            .is_none_or(|named| station.is_some_and(|s| text::eq_ignore_case(named, s)))
    }

    /// Le compte peut-il ? Un droit de tout le serveur s'interroge sans station ; un droit par station, avec sa station. Sans station, seules les regles de toutes les stations comptent.
    pub fn can(&self, code: &str, station: Option<&str>) -> bool {
        self.is_enabled && (self.is_super_admin || Self::allows(self.rules.iter().filter(|r| Self::applies(r, station)), code))
    }

    /// Au moins une autorisation, aucun refus.
    fn allows<'a>(rules: impl Iterator<Item = &'a PermissionRuleDto>, code: &str) -> bool {
        let mut allowed = false;
        for rule in rules.filter(|r| permission_catalog::matches(&r.pattern, code)) {
            if rule.deny {
                return false;
            }
            allowed = true;
        }
        allowed
    }

    /// Le compte peut, au moins sur une station (menus, droit a verifier ensuite sur la station precise).
    pub fn can_anywhere(&self, code: &str) -> bool {
        self.can(code, None)
            || self.rules.iter().any(|r| {
                !r.deny && r.station.is_some() && permission_catalog::matches(&r.pattern, code) && self.can(code, r.station.as_deref())
            })
    }

    /// Le compte peut, sur toutes les stations sans exception (actes qui ne visent pas une station precise).
    pub fn can_everywhere(&self, code: &str) -> bool {
        self.is_enabled && (self.is_super_admin || Self::allows(self.rules.iter().filter(|r| r.deny || r.station.is_none()), code))
    }

    /// La station existe pour ce compte : il y detient au moins un droit. Sinon elle n'apparait nulle part.
    pub fn can_see_station(&self, station: &str) -> bool {
        permission_catalog::station_codes().iter().any(|code| self.can(code, Some(station)))
    }

    /// Accorder ce droit a la portee de cette regle : le compte le detient-il a cette portee (garde anti-escalade) ?
    pub fn holds_for_grant(&self, code: &str, station: Option<&str>) -> bool {
        if station.is_none() {
            self.can_everywhere(code)
        } else {
            self.can(code, station)
        }
    }

    /// Les memes droits, bornes a ces codes (`perm::KEPT_WHILE_CODE_DUE`) : des regles simples, une par code et par portee, qui donnent exactement ce que ce compte detient de ces
    /// codes, partout et station par station (refus compris), jamais plus. Rien d'autre ne passe, super administrateur compris. Ce sont des regles ordinaires : le poste les recoit et
    /// les evalue comme les autres.
    pub fn within(&self, codes: &[&str]) -> AccountAccess {
        if !self.is_enabled {
            return Self::NONE;
        }
        let mut stations: Vec<&str> = Vec::new();
        for station in self.rules.iter().filter_map(|r| r.station.as_deref()) {
            if !stations.iter().any(|s| text::eq_ignore_case(s, station)) {
                stations.push(station);
            }
        }
        let mut codes = codes.to_vec();
        codes.sort_by(|a, b| text::cmp_ordinal(a, b));
        codes.dedup();
        let mut rules = Vec::new();
        for code in codes {
            let rule = |station: Option<&str>, deny| PermissionRuleDto {
                pattern: code.to_owned(),
                station: station.map(str::to_owned),
                deny,
            };
            let everywhere = self.can(code, None);
            if everywhere {
                rules.push(rule(None, false));
            }
            if self.is_super_admin {
                continue;
            }
            for station in &stations {
                let here = self.can(code, Some(station));
                if here != everywhere {
                    rules.push(rule(Some(station), !here));
                }
            }
        }
        Self::new(true, false, rules)
    }

    /// Empreinte des droits : change si une regle, le drapeau ou l'activation changent (avertit un poste connecte, ne porte aucun secret).
    pub fn fingerprint(&self) -> String {
        let mut rules: Vec<String> = self.rules.iter().map(permission_catalog::rule_text).collect();
        rules.sort_by(|a, b| text::cmp_ordinal(a, b));
        format!(
            "{}{}{}",
            i32::from(self.is_enabled),
            i32::from(self.is_super_admin),
            rules.join(";")
        )
    }
}

/// Passage par les anciens roles fixes (Observer, Host, Programmer, Admin). Ils ne decident plus de rien (ADR-0059) mais restent lisibles dans trois cas : la migration des comptes, le champ
/// `UserDto::role` des postes de moins de 1.21, et le retour arriere de l'image, qui relit les colonnes Role et AllowedStations. Aucun role n'est jamais montre a l'ecran.
pub mod legacy_roles {
    use indexmap::IndexSet;

    use crate::api::UserRole;
    use crate::permissions::{AccountAccess, PermissionRuleDto, perm, permission_catalog};
    use crate::text;

    /// Valeur de la colonne des stations d'un compte qui ne couvre aucun ancien role : pour une ancienne image, aucune station ne s'y reconnait.
    pub const NO_STATION: &str = "-";
    /// Ce qu'un ancien administrateur n'avait que sans restriction de station : un administrateur limite a des stations ne le recoit pas.
    pub const UNRESTRICTED_ADMIN_ONLY: &[&str] = &[
        perm::STATIONS_CREER,
        perm::STATIONS_SUPPRIMER,
        perm::SERVEUR_ALERTES,
        perm::SERVEUR_POSTES,
        perm::SERVEUR_STOCKAGE,
    ];

    const OBSERVER_STATION: &[&str] = &[
        perm::ANTENNE_VOIR,
        perm::MEDIATHEQUE_VOIR,
        perm::MEDIATHEQUE_ECOUTER,
        perm::PROGRAMMATION_VOIR,
        perm::VOIX_VOIR,
        perm::CARTWALL_VOIR,
        perm::DIFFUSION_VOIR,
        perm::TRAITEMENT_VOIR,
    ];
    const HOST_STATION: &[&str] = &[
        perm::ANTENNE_PILOTER,
        perm::ANTENNE_PLAYLIST,
        perm::ANTENNE_STUDIO,
        perm::ANTENNE_DECLENCHER,
        perm::MEDIATHEQUE_MARQUEURS,
        perm::VOIX_ENREGISTRER,
        perm::CARTWALL_MODIFIER,
        perm::PIGES_VOIR,
        perm::PIGES_ECOUTER,
        perm::PIGES_TELECHARGER,
    ];
    const PROGRAMMER_STATION: &[&str] = &[
        perm::ANTENNE_HEURES,
        perm::MEDIATHEQUE_AJOUTER,
        perm::MEDIATHEQUE_MODIFIER,
        perm::MEDIATHEQUE_CLASSER,
        perm::MEDIATHEQUE_SUPPRIMER,
        perm::MEDIATHEQUE_SOURCES,
        perm::PROGRAMMATION_LOG,
        perm::PROGRAMMATION_GENERER,
        perm::PROGRAMMATION_HORLOGES,
        perm::PROGRAMMATION_GRILLE,
        perm::PROGRAMMATION_REGLES,
        perm::PROGRAMMATION_CAMPAGNES,
        perm::PROGRAMMATION_EVENEMENTS,
        perm::PIGES_REGLER,
        perm::RAPPORTS_VOIR,
        perm::RAPPORTS_EXPORTER,
        perm::DIFFUSION_ENCODEURS,
    ];
    const ADMIN_STATION: &[&str] = &[
        perm::ANTENNE_FORCER,
        perm::DIFFUSION_SORTIES,
        perm::TRAITEMENT_BYPASS,
        perm::TRAITEMENT_REGLER,
        perm::TRAITEMENT_LICENCE,
        perm::STATIONS_VOIR,
        perm::STATIONS_MODIFIER,
        perm::STATIONS_ACTIVER,
    ];
    const ADMIN_SERVER: &[&str] = &[
        perm::COMPTES_VOIR,
        perm::COMPTES_CREER,
        perm::COMPTES_MODIFIER,
        perm::COMPTES_DROITS,
        perm::COMPTES_SECURITE,
        perm::COMPTES_SUPPRIMER,
        perm::SERVEUR_JOURNAL,
    ];

    /// Droits par station couverts par un ancien role (cumulatifs).
    pub fn station_permissions(role: UserRole) -> Vec<&'static str> {
        let mut codes = OBSERVER_STATION.to_vec();
        for (from, more) in [
            (UserRole::Host, HOST_STATION),
            (UserRole::Programmer, PROGRAMMER_STATION),
            (UserRole::Admin, ADMIN_STATION),
        ] {
            if role >= from {
                codes.extend(more);
            }
        }
        codes
    }

    /// Droits de tout le serveur couverts par un ancien role, hors applications.
    pub fn server_permissions(role: UserRole) -> &'static [&'static str] {
        if role >= UserRole::Admin { ADMIN_SERVER } else { &[] }
    }

    /// Un ancien administrateur sans restriction de station devient super administrateur.
    pub fn is_super_admin(role: UserRole, stations: Option<&[String]>) -> bool {
        role == UserRole::Admin && stations.is_none_or(<[String]>::is_empty)
    }

    /// Regles qui donnent exactement les droits d'un ancien role sur ses stations : des codes exacts, pas de joker, pour qu'un droit ajoute un jour au catalogue ne soit accorde a personne
    /// par ricochet. Sans liste de stations : toutes les stations. Les applications gardent le joker : tout ancien compte les ouvrait (le rôle minimal d'une application reste lu, ADR-0059).
    pub fn rules(role: UserRole, stations: Option<&[String]>) -> Vec<PermissionRuleDto> {
        let rule = |code: &str, station: Option<&String>| PermissionRuleDto {
            pattern: code.to_owned(),
            station: station.cloned(),
            deny: false,
        };
        let mut rules: Vec<PermissionRuleDto> = server_permissions(role).iter().map(|c| rule(c, None)).collect();
        rules.push(rule(&format!("{}*", permission_catalog::APPLICATIONS_PREFIX), None));
        let codes = station_permissions(role);
        match stations {
            Some(stations) if !stations.is_empty() => {
                for station in distinct(stations.iter().map(|s| text::upper(s.trim())).filter(|s| !s.is_empty())) {
                    rules.extend(codes.iter().map(|c| rule(c, Some(&station))));
                }
            }
            _ => rules.extend(codes.iter().map(|c| rule(c, None))),
        }
        rules
    }

    /// Sans doublon, dans l'ordre de la première apparition.
    pub(super) fn distinct(values: impl Iterator<Item = String>) -> Vec<String> {
        values.collect::<IndexSet<String>>().into_iter().collect()
    }

    /// Les droits d'un compte vu par un ancien serveur (contrat de moins de 1.21) : le poste 1.21 se replie sur son role et ses stations.
    pub fn access(role: UserRole, stations: Option<&[String]>, enabled: bool) -> AccountAccess {
        let super_admin = is_super_admin(role, stations);
        AccountAccess::new(enabled, super_admin, if super_admin { Vec::new() } else { rules(role, stations) })
    }

    /// L'ancien role et les stations qui disent au mieux ces droits, jamais plus qu'eux : le plus haut role entierement couvert. Ecrits dans les colonnes historiques pour le retour arriere de
    /// l'image et rendus aux postes de moins de 1.21. Un compte qui ne couvre rien recoit `NO_STATION` : une ancienne image ne lui ouvre aucune station.
    pub fn deduce(access: &AccountAccess, all_stations: &[impl AsRef<str>]) -> (UserRole, Vec<String>) {
        if access.is_super_admin {
            return (UserRole::Admin, Vec::new());
        }
        let given = all_stations
            .iter()
            .map(|s| text::upper(s.as_ref().trim()))
            .filter(|s| !s.is_empty());
        // Les stations nommees par les regles comptent meme si elles ne sont pas (ou plus) connues.
        let mut known = distinct(given.chain(access.rules.iter().filter_map(|r| r.station.as_deref()).map(text::upper)));
        known.sort_by(|a, b| text::cmp_ordinal(a, b));
        let can = |codes: &[&str], station: Option<&str>| codes.iter().all(|c| access.can(c, station));
        for role in [UserRole::Admin, UserRole::Programmer, UserRole::Host, UserRole::Observer] {
            if !can(server_permissions(role), None) {
                continue;
            }
            let codes = station_permissions(role);
            if codes.iter().all(|c| access.can_everywhere(c)) {
                // Pour une ancienne image, administrateur sans station veut dire tout le serveur : si le compte n'a pas ce reste, on nomme ses stations.
                if role == UserRole::Admin && !can(UNRESTRICTED_ADMIN_ONLY, None) {
                    return (role, if known.is_empty() { vec![NO_STATION.to_owned()] } else { known });
                }
                return (role, Vec::new());
            }
            let covered: Vec<String> = known.iter().filter(|s| can(&codes, Some(s))).cloned().collect();
            if !covered.is_empty() {
                return (role, covered);
            }
        }
        (UserRole::Observer, vec![NO_STATION.to_owned()])
    }
}

record! {
    /// Ligne du resume des droits d'un compte : categorie, ou cela vaut, ce que le compte peut y faire.
    pub struct AccessSummaryLine {
        pub category: String,
        pub r#where: String,
        pub labels: Vec<String>,
    }
}

/// Ce qu'un compte peut faire reellement, en francais : ce qu'on relit apres avoir regle ses droits, regles et refus deja appliques.
pub mod access_summary {
    use indexmap::IndexMap;

    use crate::permissions::{AccessSummaryLine, AccountAccess, PermissionCategory, PermissionScope, legacy_roles, permission_catalog};
    use crate::text;

    pub const SUPER_ADMIN_TEXT: &str = "Super administrateur : tous les droits, sur toutes les stations, sans restriction possible.";
    pub const NOTHING_TEXT: &str = "Ce compte peut se connecter, mais n'a encore aucun droit.";
    pub const DISABLED_TEXT: &str = "Compte désactivé : il ne peut rien faire.";

    /// Le resume complet : une phrase pour un super administrateur, un compte sans droit ou desactive, sinon des lignes par categorie.
    pub fn lines(access: &AccountAccess, stations: &[impl AsRef<str>], catalog: Option<&[PermissionCategory]>) -> Vec<AccessSummaryLine> {
        let mut lines = Vec::new();
        if !access.is_enabled || access.is_super_admin {
            return lines;
        }
        let mut all = legacy_roles::distinct(stations.iter().map(|s| text::upper(s.as_ref())));
        all.sort_by(|a, b| text::cmp_ordinal(a, b));
        let all = legacy_roles::distinct(
            all.into_iter()
                .chain(access.rules.iter().filter_map(|r| r.station.as_deref()).map(text::upper)),
        );
        for category in catalog.unwrap_or_else(|| permission_catalog::categories()) {
            // Un droit par station se range sous l'ensemble exact des stations ou il vaut, dans l'ordre du catalogue.
            let mut groups: IndexMap<String, Vec<String>> = IndexMap::new();
            for p in &category.permissions {
                let place = if p.scope == PermissionScope::Server {
                    access.can(&p.code, None).then(|| "tout le serveur".to_owned())
                } else {
                    place(access, &p.code, &all)
                };
                if let Some(place) = place {
                    groups.entry(place).or_default().push(p.label.clone());
                }
            }
            lines.extend(groups.into_iter().map(|(place, labels)| AccessSummaryLine {
                category: category.label.clone(),
                r#where: place,
                labels,
            }));
        }
        lines
    }

    /// La phrase seule, quand il n'y a pas de lignes a montrer ; null sinon.
    pub fn sentence(access: &AccountAccess, lines: &[AccessSummaryLine]) -> Option<&'static str> {
        if !access.is_enabled {
            Some(DISABLED_TEXT)
        } else if access.is_super_admin {
            Some(SUPER_ADMIN_TEXT)
        } else {
            lines.is_empty().then_some(NOTHING_TEXT)
        }
    }

    /// Où vaut un droit par station ; `None` s'il ne vaut nulle part.
    fn place(access: &AccountAccess, code: &str, stations: &[String]) -> Option<String> {
        if access.can_everywhere(code) {
            return Some("toutes les stations".to_owned());
        }
        let (yes, no): (Vec<&str>, Vec<&str>) = stations.iter().map(String::as_str).partition(|s| access.can(code, Some(s)));
        if yes.is_empty() {
            None
        } else if !access.can(code, None) {
            Some(yes.join(", "))
        } else if no.is_empty() {
            Some("toutes les stations".to_owned())
        } else {
            // Autorise partout sauf exceptions : c'est l'exception qu'il faut lire, y compris pour une station a venir.
            Some(format!("toutes les stations sauf {}", no.join(", ")))
        }
    }

    /// Stations ou le compte a au moins un droit : « toutes », une liste, ou « aucune ».
    pub fn stations_text(access: &AccountAccess, stations: &[impl AsRef<str>]) -> String {
        if !access.is_enabled {
            return "aucune".to_owned();
        }
        if access.is_super_admin {
            return "toutes".to_owned();
        }
        let mut seen: Vec<String> = stations
            .iter()
            .map(|s| s.as_ref().to_owned())
            .filter(|s| access.can_see_station(s))
            .collect();
        let has = |seen: &[String], s: &str| seen.iter().any(|x| text::eq_ignore_case(x, s));
        for named in access
            .rules
            .iter()
            .filter(|r| !r.deny)
            .filter_map(|r| r.station.as_deref())
            .map(text::upper)
        {
            if !has(&seen, &named) && access.can_see_station(&named) {
                seen.push(named);
            }
        }
        if seen.is_empty() {
            return "aucune".to_owned();
        }
        let everywhere = access
            .rules
            .iter()
            .any(|r| r.station.is_none() && !r.deny && permission_catalog::applies_to_stations(&r.pattern));
        if !stations.is_empty() && stations.iter().all(|s| has(&seen, s.as_ref())) && everywhere {
            "toutes".to_owned()
        } else {
            seen.join(", ")
        }
    }
}
