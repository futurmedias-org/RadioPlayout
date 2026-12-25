//! Ce que le generateur recoit et ce qu'il rend.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::NaiveDate;
use radio_audio::TimeSpan;
use radio_contracts::{ConflictSeverity, DateTime, ScheduleConflictDto, TimeZone};
use radio_server_data::{Clock, ClockSlot, MusicTemplate, RotationRules};

use super::planned_entry::PlannedEntry;
use crate::scheduling::catalog::MediaCatalog;
use crate::scheduling::dotnet::DotnetRandom;
use crate::scheduling::rotation_selector::CategoryRules;
use crate::scheduling::screen_reservation::{ScreenBreak, ScreenHour, screen_timeline};
use crate::scheduling::separation_index::SeparationIndex;

/// Sequences musicales d'une station, par identifiant.
pub type Templates = HashMap<i32, Arc<MusicTemplate>>;

/// Passage reserve par une campagne, aplati pour le generateur : un par (campagne, jour, heure, ecran).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampaignBooking {
    pub campaign_id: i32,
    pub name: String,
    pub media_item_id: i64,
    pub priority: i32,
    pub start_date: NaiveDate,
    pub end_date: NaiveDate,
    pub day_of_week: i32,
    pub hour: i32,
    pub log_list_id: i32,
    pub count: i32,
}

/// Tout ce dont le generateur a besoin, charge une fois par generation. Sans base : testable en memoire.
pub struct GenerationContext {
    /// Reservations des campagnes actives sur la periode (toutes listes ; le generateur filtre par ecran, jour, heure et dates).
    pub campaigns: Vec<CampaignBooking>,
    pub catalog: MediaCatalog,
    pub history: SeparationIndex,
    pub rules: RotationRules,
    pub category_rules: CategoryRules,
    pub templates: Templates,
    pub time_zone: TimeZone,
    pub rng: DotnetRandom,
    /// Heures des ecrans (listes separees) pour les heures generees de la liste principale : ce que les creneaux Ecran recopient (complement ADR-0011 du
    /// 2026-09-30, ecrans dans l'heure). Une cle (liste, heure) absente = ecran non genere a cette heure.
    pub screen_hours: HashMap<(i32, DateTime), Arc<ScreenHour>>,
}

impl GenerationContext {
    pub fn new(catalog: MediaCatalog, history: SeparationIndex, rules: RotationRules) -> Self {
        GenerationContext {
            campaigns: Vec::new(),
            catalog,
            history,
            rules,
            category_rules: HashMap::new(),
            templates: HashMap::new(),
            time_zone: TimeZone::UTC,
            rng: DotnetRandom::shared(),
            screen_hours: HashMap::new(),
        }
    }

    pub fn tolerance(&self) -> TimeSpan {
        TimeSpan::from_secs(self.rules.hour_tolerance_sec.max(0).into())
    }
}

/// Resultat de la generation d'une heure.
#[derive(Debug, Clone)]
pub struct HourPlan {
    pub hour_start_utc: DateTime,
    pub clock: Option<Arc<Clock>>,
    /// Sequence musicale de la case de grille utilisee pour cette heure (`None` : l'horloge portait ses propres sequences).
    pub music_template: Option<Arc<MusicTemplate>>,
    /// Les creneaux de l'horloge tels que l'heure les a deroules, dans l'ordre : chaque creneau Condition dont le cas retenu a un contenu y est l'element
    /// fixe ou le titre tire de ce cas (complement ADR-0011 du 2026-11-11) ; les autres creneaux sont ceux de l'horloge. Vide sans horloge. Liste construite
    /// une seule fois par heure : la boucle du generateur, la reserve d'un remplissage et « Régénérer la suite » (ce que l'horloge place a coup sur) lisent
    /// la meme.
    pub slots: Vec<ClockSlot>,
    pub entries: Vec<PlannedEntry>,
    pub conflicts: Vec<ScheduleConflictDto>,
    /// Duree planifiee ; pour la liste principale, ecrans compris.
    pub planned_ms: i32,
    pub delta_ms: i32,
    /// Ecrans inseres dans l'heure (liste principale) : leur place est reservee dans le remplissage.
    pub screens: Vec<ScreenBreak>,
    /// Ecrans integres dans l'heure par ses creneaux Ecran : leurs lignes sont dans `entries` (ils ne sont plus reserves).
    pub integrated: Vec<IntegratedScreen>,
}

impl HourPlan {
    pub fn screens_ms(&self) -> i32 {
        screen_timeline::total(&self.screens)
    }

    pub fn has_errors(&self) -> bool {
        self.conflicts.iter().any(|c| c.severity == ConflictSeverity::Error)
    }
}

/// Un ecran integre dans une heure principale : liste, code, nom, nombre de lignes recopiees et leur temps d'antenne.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegratedScreen {
    pub list_id: i32,
    pub code: String,
    pub name: String,
    pub lines: usize,
    pub air_ms: i32,
}

/// Question posee une fois sur chaque ligne produite pendant une reprise, dans l'ordre de l'horloge ; la reponse peut marquer la ligne
/// ([`PlannedEntry::occurrence`]).
pub type EntryTest<'a> = Box<dyn FnMut(&mut PlannedEntry) -> bool + Send + 'a>;

/// Reprise d'une heure deja a l'antenne (« Régénérer la suite », complement ADR-0011 du 2026-11-08) : le generateur deroule l'horloge depuis le debut de
/// l'heure, a blanc jusqu'a `at_ms` (les lignes qui partiraient avant sont du passe : ni placees, ni comptees, ni ecrites dans l'historique), puis produit la
/// suite a partir de cet instant, chaque remplissage visant toujours son repere. Ainsi la suite tombe sur les heures fixes et souples de l'horloge actuelle,
/// quelle que soit la duree reelle de ce qui a deja joue.
#[derive(Default)]
pub struct ResumePoint<'a> {
    pub at_ms: i32,
    /// Lignes jamais laissees au passe (ecrans pub, spots et infos remplaces pas encore diffuses) ; elles ouvrent la suite.
    pub must_keep: Option<EntryTest<'a>>,
    /// Lignes de l'heure deja passees, par categorie (plafond MaxPerHour).
    pub counts: HashMap<i32, i32>,
    /// La suite s'arrete la (depart d'une ligne gardee a l'antenne) : un remplissage vise au plus cet instant moins `stop_reserve_ms`, rien ne part a partir de
    /// lui ni ne le deborde de plus de [`ResumePoint::STOP_LATE_MS`], les creneaux qui suivent ne sont pas produits (ils sont deja dans la playlist) et les
    /// ecrans a venir par leur evenement ne sont pas retires du temps a remplir (l'arret est une projection de la playlist, qui ne les compte pas encore) ;
    /// `None` = jusqu'a la fin de l'heure.
    pub until_ms: Option<i32>,
    /// Spots et infos deja diffuses ou gardes ailleurs dans l'heure : jamais places une seconde fois (sans prendre de temps).
    pub already_there: Option<EntryTest<'a>>,
    pub stop_reserve_ms: i32,
    /// L'instant present depuis le debut de l'heure (`None` = `at_ms`). Sans arret, les ecrans que leur evenement inserera encore (tir a partir de maintenant)
    /// sont reserves ; ceux qui tirent avant la reprise (pendant les lignes gardees devant la suite) le sont a la reprise.
    pub now_ms: Option<i32>,
}

impl ResumePoint<'_> {
    /// Debordement tolere sur l'arret (fenetre de fin d'un remplissage) : au-dela, la ligne n'est pas placee et la generation s'arrete.
    pub const STOP_LATE_MS: i32 = 10_000;
}
