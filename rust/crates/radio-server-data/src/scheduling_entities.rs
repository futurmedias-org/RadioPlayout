//! Programmation musicale : séquences, horloges, grille, règles, log, campagnes.

use std::fmt;

use chrono::NaiveDate;
use radio_contracts::{CategoryRuleDto, ClockSlotKind, DateTime, ItemKind, PickSourceDto, RotationRulesDto};

use crate::sync_versions;

owned! {
    /// Source d'un choix musical (type possede : colonnes Source_* sur la ligne porteuse).
    pub struct PickSource, prefix = "Source"
    {
        pub category_id: Option<i32> => "CategoryId",
        pub virtual_folder_id: Option<i32> => "VirtualFolderId",
        pub year_from: Option<i32> => "YearFrom",
        pub year_to: Option<i32> => "YearTo",
        pub energy_min: Option<i32> => "EnergyMin",
        pub energy_max: Option<i32> => "EnergyMax",
        pub genre: Option<String> => "Genre",
        pub mood: Option<String> => "Mood",
    }
}

impl PickSource {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn to_dto(&self) -> PickSourceDto {
        PickSourceDto {
            category_id: self.category_id,
            virtual_folder_id: self.virtual_folder_id,
            year_from: self.year_from,
            year_to: self.year_to,
            energy_min: self.energy_min,
            energy_max: self.energy_max,
            genre: self.genre.clone(),
            mood: self.mood.clone(),
        }
    }
}

impl From<Option<PickSourceDto>> for PickSource {
    fn from(dto: Option<PickSourceDto>) -> Self {
        dto.map_or_else(Self::default, |d| Self {
            category_id: d.category_id,
            virtual_folder_id: d.virtual_folder_id,
            year_from: d.year_from,
            year_to: d.year_to,
            energy_min: d.energy_min,
            energy_max: d.energy_max,
            genre: d.genre,
            mood: d.mood,
        })
    }
}

impl fmt::Display for PickSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let range = |from: Option<i32>, to: Option<i32>| {
            let text = |v: Option<i32>| v.map(|v| v.to_string()).unwrap_or_default();
            (from.is_some() || to.is_some()).then(|| format!("{}-{}", text(from), text(to)))
        };
        let parts: Vec<String> = [
            self.category_id.map(|c| format!("cat {c}")),
            self.virtual_folder_id.map(|v| format!("dossier {v}")),
            range(self.year_from, self.year_to),
            range(self.energy_min, self.energy_max).map(|r| format!("energie {r}")),
            self.genre.clone(),
            self.mood.clone(),
        ]
        .into_iter()
        .flatten()
        .collect();
        if parts.is_empty() {
            f.write_str("toute la mediatheque")
        } else {
            f.write_str(&parts.join(", "))
        }
    }
}

entity! {
    /// Modele musical : suite ordonnee de choix (sources) reutilisable dans plusieurs horloges.
    pub struct MusicTemplate, table = "MusicTemplates", auto = (id), owner = sync_versions::own_music_template, sync = sync_versions::note_music_template
    {
        pub id: i32,
        pub station_id: i32,
        pub code: String,
        pub name: String,
        pub notes: Option<String>,
        pub updated_at_utc: DateTime = DateTime::utc_now(),
        children {
            pub slots: MusicTemplateSlot by music_template_id,
        }
    }
}

entity! {
    pub struct MusicTemplateSlot, table = "MusicTemplateSlots", auto = (id), sync = sync_versions::note_music_template_slot
    {
        pub id: i32,
        pub music_template_id: i32,
        pub position: i32,
        pub label: Option<String>,
        pub source: PickSource,
        /// Bloc de l'heure que ce creneau alimente (1 = premier bloc musical).
        pub block: i32 = 1,
    }
}

entity! {
    /// Horloge (hour template) : suite ordonnee de creneaux couvrant une heure.
    pub struct Clock, table = "Clocks", auto = (id), owner = sync_versions::own_clock, sync = sync_versions::note_clock
    {
        pub id: i32,
        pub station_id: i32,
        pub code: String,
        pub name: String,
        pub color: Option<String>,
        /// Liste de log a laquelle l'horloge appartient (0 = liste principale).
        pub log_list_id: i32,
        pub notes: Option<String>,
        pub updated_at_utc: DateTime = DateTime::utc_now(),
        children {
            pub slots: ClockSlot by clock_id,
        }
    }
}

entity! {
    pub struct ClockSlot, table = "ClockSlots", auto = (id), sync = sync_versions::note_clock_slot
    {
        pub id: i32,
        pub clock_id: i32,
        pub position: i32,
        pub kind: ClockSlotKind,
        pub label: Option<String>,
        /// Decalage depuis le debut de l'heure (ms). Obligatoire pour un Marker ou un creneau a heure fixe / souple.
        pub offset_ms: i32,
        /// 0 Normal, 1 Hard, 2 Soft (Radio.Automation.EntryTiming).
        pub timing: i32,
        pub media_item_id: Option<i64>,
        pub music_template_id: Option<i32>,
        pub source: PickSource,
        /// Fill : cible de remplissage (ms depuis le debut de l'heure) ; null = prochain repere ou fin d'heure.
        pub fill_until_ms: Option<i32>,
        /// Fill : nombre maximal d'elements.
        pub max_items: Option<i32>,
        /// Template / Fill : bloc de la sequence musicale a utiliser (1, 2, 3…) ; MusicTemplateId null = sequence de la case de grille.
        pub block: i32 = 1,
        /// ListInsert (creneau Ecran, complement ADR-0011 du 2026-09-30) : liste separee dont l'heure est recopiee a cette place ; null sinon.
        pub log_list_id: Option<i32>,
        /// VoiceTrack (complement ADR-0014 du 2026-11-02) : duree nominale de l'emplacement (ms), null = 20 s ; null pour les autres natures.
        pub duration_ms: Option<i32>,
        children {
            /// Condition (complement ADR-0011 du 2026-11-11) : les cas du creneau, dans l'ordre de `ClockSlotBranch::position` ; vide pour les
            /// autres natures. Toujours charges avec le creneau (AutoInclude dans `RadioDbContext`) : un Include oublie ne peut pas vider une
            /// condition.
            pub branches: ClockSlotBranch by clock_slot_id always,
        }
    }
}

entity! {
    /// Un cas d'un creneau Condition (contrat 1.30, complement ADR-0011 du 2026-11-11) : quand il vaut (jours, plage en minutes du jour, heure
    /// locale de la station) et ce qu'il donne (element fixe, titre tire dans une source, ou rien). Le premier cas qui correspond gagne ; le dernier
    /// est « Sinon » (127, 0, 1440). Table fille et non JSON : les controles de reference (suppression d'un media, d'une categorie, d'un dossier,
    /// purge des voice tracks, deplacement) sont des requetes sur ces colonnes.
    pub struct ClockSlotBranch, table = "ClockSlotBranches", auto = (id)
    {
        pub id: i32,
        pub clock_slot_id: i32,
        pub position: i32,
        /// Libelle des lignes que le cas produit ; null = celui du creneau.
        pub label: Option<String>,
        /// Jours ou le cas vaut : bit n = System.DayOfWeek n (bit 0 dimanche … bit 6 samedi), 1 a 127.
        pub days_mask: i32,
        /// Debut de la plage, inclus, en minutes depuis minuit (0 a 1439).
        pub from_minute: i32,
        /// Fin de la plage, exclue (1 a 1440 ; 1440 = minuit en fin de journee). Avant le debut : la plage passe minuit.
        pub to_minute: i32,
        /// Contenu : Item (element fixe `media_item_id`), Pick (titre tire dans `source`), null = rien.
        pub kind: Option<ClockSlotKind>,
        pub media_item_id: Option<i64>,
        pub source: PickSource,
    }
}

entity! {
    /// Grille hebdomadaire : une horloge par jour de semaine et heure locale.
    pub struct GridAssignment, table = "GridAssignments", auto = (id), sync = sync_versions::note_grid_assignment
    {
        pub id: i32,
        pub station_id: i32,
        /// System.DayOfWeek : 0 dimanche .. 6 samedi.
        pub day_of_week: i32,
        pub hour: i32,
        pub clock_id: i32,
        /// Rotation (GridRotation) : « default », « w1of2 », « month-first »… Une case par rotation.
        pub rotation: String = "default".into(),
        /// Liste de log (0 = principale).
        pub log_list_id: i32,
        /// Sequence musicale de la case (null = aucune : les creneaux Template / Fill sans sequence propre sont en erreur).
        pub music_template_id: Option<i32>,
    }
}

entity! {
    /// Exception de date (jour ferie, evenement) : prioritaire sur la grille. Hour null = toute la journee.
    pub struct GridException, table = "GridExceptions", auto = (id), sync = sync_versions::note_grid_exception
    {
        pub id: i32,
        pub station_id: i32,
        pub date: NaiveDate = DateTime::MIN.date(),
        pub hour: Option<i32>,
        pub clock_id: i32,
        pub note: Option<String>,
        pub log_list_id: i32,
        pub music_template_id: Option<i32>,
    }
}

entity! {
    /// Regles de rotation d'une station. Une ligne par station (valeurs par defaut du metier sinon).
    pub struct RotationRules, table = "RotationRules", auto = (station_id), sync = sync_versions::note_rotation_rules
    {
        pub station_id: i32,
        pub artist_separation_min: i32 = 60,
        pub title_separation_min: i32 = 180,
        pub album_separation_min: i32 = 30,
        /// Jamais deux titres lents (energie <= SlowEnergyMax) a la suite.
        pub no_consecutive_slow: bool = true,
        pub slow_energy_max: i32 = 3,
        /// Le tirage se fait au hasard parmi les N % les moins recemment diffuses des candidats eligibles.
        pub random_window_percent: i32 = 15,
        /// Tolerance de duree d'heure et de trou / debordement avant un repere.
        pub hour_tolerance_sec: i32 = 30,
        /// Separation « piste » (meme fichier), distincte du titre (meme artiste + titre, reprises comprises). ADR-0027.
        pub track_separation_min: i32 = 180,
        /// Budget de penalite accepte sans assouplissement (0 = regles dures : jamais d'assouplissement).
        pub max_penalty: i32,
        pub track_penalty: i32 = 100,
        pub title_penalty: i32 = 80,
        pub artist_penalty: i32 = 50,
        pub album_penalty: i32 = 20,
        pub energy_penalty: i32 = 10,
    }
}

entity! {
    /// Surcharge des regles pour une categorie.
    pub struct CategoryRule, table = "CategoryRules", key = (category_id), sync = sync_versions::note_category_rule
    {
        pub category_id: i32,
        pub title_separation_min: Option<i32>,
        pub artist_separation_min: Option<i32>,
        pub max_per_hour: Option<i32>,
        pub track_separation_min: Option<i32>,
        pub album_separation_min: Option<i32>,
        /// Budget de penalite propre a la categorie (null = celui de la station).
        pub max_penalty: Option<i32>,
    }
}

entity! {
    /// Entete d'une heure de log generee. State : 0 planifie, 1 charge dans la playlist (lignes : 3 = sautee au chargement, heure deja entamee), 2 =
    /// heure d'un ecran integree a l'heure principale par un creneau Ecran (ses lignes y sont recopiees ; l'evenement InsertList ne l'insere pas).
    pub struct LogHourRow, table = "LogHours", auto = (id), sync = sync_versions::note_log_hour
    {
        pub id: i64,
        pub station_id: i32,
        pub hour_start_utc: DateTime,
        pub clock_id: Option<i32>,
        pub clock_name: Option<String>,
        pub generated_at_utc: DateTime = DateTime::utc_now(),
        /// Duree planifiee de l'heure ; pour la liste principale, ecrans reserves compris (complement ADR-0011 du 2026-09-30).
        pub planned_ms: i32,
        pub delta_ms: i32,
        /// Liste principale : temps d'antenne reserve aux ecrans (listes separees) inseres dans l'heure ; 0 pour un ecran.
        pub screens_ms: i32,
        pub state: i32,
        pub conflicts_json: String = "[]".into(),
        /// Liste de log (0 = principale ; les ecrans pub ont leur propre serie d'heures).
        pub log_list_id: i32,
        /// Vrai des qu'un operateur a remplace, retire, insere ou deplace une ligne : « Generer » peut la conserver.
        pub is_manually_edited: bool,
        /// Sequence musicale qui a produit l'heure (tracabilite), null si l'horloge portait ses propres sequences.
        pub music_template_id: Option<i32>,
        pub music_template_name: Option<String>,
        /// Audit (ADR-0031) : version (1 a la generation, +1 a chaque edition ou regeneration), auteur, poste et date de la derniere modification.
        pub version: i32 = 1,
        pub edited_by: Option<String>,
        pub edited_from: Option<String>,
        pub edited_at_utc: Option<DateTime>,
        /// Heure libre (contrat 1.29, complement ADR-0011 du 2026-11-11), liste principale seulement : elle passe en entier, l'heure suivante
        /// reprend calee sur l'heure a sa fin. Pose par l'operateur, jamais par le serveur ; une generation qui recree l'heure la remet a faux.
        pub is_free: bool,
        /// Version du log que la playlist d'antenne joue (contrat 1.35, complement ADR-0011 du 2026-11-17) : `version` au chargement de l'heure, a «
        /// Régénérer la suite » et a « Recharger l'heure » ; null quand l'heure est rendue (planifiee) ou chargee avant ce suivi. Version plus
        /// grande : le log a ete modifie depuis, la playlist passe telle qu'elle etait chargee jusqu'a « Recharger l'heure ».
        pub loaded_version: Option<i32>,
        /// Lignes de playlist dont la ligne de log a ete retiree ou remplacee depuis le chargement (identifiants separes par des virgules) : «
        /// Recharger l'heure » les retire de la playlist. Sans borne. Null : aucune.
        pub dropped_entry_ids: Option<String>,
        children {
            pub entries: LogEntryRow by log_hour_id,
        }
    }
}

entity! {
    /// Ligne d'une heure de log : copie figee des champs de l'element, comme une ligne de playlist.
    pub struct LogEntryRow, table = "LogEntries", auto = (id), sync = sync_versions::note_log_entry
    {
        pub id: i64,
        pub station_id: i32,
        pub log_hour_id: i64,
        pub position: i32,
        pub media_item_id: Option<i64>,
        pub kind: ItemKind,
        pub title: String,
        pub artist: String,
        pub file_path: String,
        pub duration_ms: i32,
        pub cue_in_ms: i32,
        pub cue_out_ms: Option<i32>,
        pub segue_ms: Option<i32>,
        pub intro_end_ms: Option<i32>,
        pub outro_start_ms: Option<i32>,
        pub fade_out_ms: i32 = 3000,
        pub gain_db: f32,
        pub timing: i32,
        pub fixed_time_utc: Option<DateTime>,
        pub scheduled_at_utc: DateTime,
        pub air_length_ms: i32,
        pub clock_slot_id: Option<i32>,
        pub source_label: Option<String>,
        pub note: Option<String>,
        pub playlist_entry_id: Option<i64>,
        pub state: i32,
        /// Ligne d'un ecran integre a l'heure principale par un creneau Ecran (complement ADR-0011 du 2026-09-30) : liste d'origine et son nom
        /// (libelle du groupe, copie figee) ; null pour les autres lignes. Les lignes d'un ecran se modifient dans la liste de l'ecran.
        pub screen_list_id: Option<i32>,
        pub screen_name: Option<String>,
        // Voix posee pendant la ligne et baisse sous la voix d'une ligne VT (complement ADR-0014 du 2026-10-01) : voir IVoiceOverlayColumns.
        pub overlay_media_item_id: Option<i64>,
        pub overlay_file_path: Option<String>,
        pub overlay_title: Option<String>,
        pub overlay_duration_ms: i32,
        pub overlay_cue_in_ms: i32,
        pub overlay_cue_out_ms: i32,
        pub overlay_offset_ms: i32,
        pub overlay_duck_db: f32,
        pub overlay_duck_down_ms: i32,
        pub overlay_duck_up_ms: i32,
        pub overlay_gain_db: f32,
        pub duck_db: Option<f32>,
        pub duck_down_ms: Option<i32>,
        pub duck_up_ms: Option<i32>,
        /// Emplacement voice track prevu par l'horloge (complement ADR-0014 du 2026-11-02) : duree nominale ; null = ligne ordinaire. Vide tant que
        /// MediaItemId est null (Kind Voicetrack, chemin vide, duree nominale) ; rempli : copie figee du voice track enregistre, a la meme place.
        pub voice_slot_ms: Option<i32>,
        /// Ligne jouable precedente dont le remplissage de l'emplacement a revise les marqueurs (segue, fondu, fin d'intro), et leurs valeurs
        /// d'avant : restaurees quand l'emplacement est vide ou reenregistre. Null quand rien n'a ete revise.
        pub voice_slot_prev_entry_id: Option<i64>,
        pub voice_slot_prev_segue_ms: Option<i32>,
        pub voice_slot_prev_fade_out_ms: Option<i32>,
        pub voice_slot_prev_intro_end_ms: Option<i32>,
    }
}

entity! {
    /// Liste de log separee (ecran pub H15, H45…). La liste principale (id 0) n'a pas de ligne.
    pub struct LogList, table = "LogLists", auto = (id), sync = sync_versions::note_log_list
    {
        pub id: i32,
        pub station_id: i32,
        pub code: String,
        pub name: String,
        /// Minute de l'heure a laquelle la liste est inseree a l'antenne par l'action InsertList (information, l'evenement fait foi).
        pub insert_offset_min: Option<i32>,
        pub sort_order: i32,
        /// Duree cible d'un ecran (ms) : le remplissage et les conflits de duree se calculent dessus au lieu de l'heure (null = 60 min).
        pub target_ms: Option<i32>,
    }
}

entity! {
    /// Campagne publicitaire : un spot, une periode, une priorite, des passages reserves jour × heure × ecran.
    pub struct AdCampaign, table = "AdCampaigns", auto = (id), owner = sync_versions::own_ad_campaign, sync = sync_versions::note_ad_campaign
    {
        pub id: i32,
        pub station_id: i32,
        pub name: String,
        pub advertiser: Option<String>,
        pub media_item_id: i64,
        pub start_date: NaiveDate = DateTime::MIN.date(),
        pub end_date: NaiveDate = DateTime::MIN.date(),
        /// Plus grand = place en premier dans l'ecran.
        pub priority: i32,
        pub is_active: bool = true,
        pub notes: Option<String>,
        pub created_at_utc: DateTime = DateTime::utc_now(),
        children {
            pub slots: AdCampaignSlot by ad_campaign_id,
        }
    }
}

entity! {
    /// Passage reserve d'une campagne : jour de semaine (System.DayOfWeek), heure locale, ecran (liste de log), nombre de passages.
    pub struct AdCampaignSlot, table = "AdCampaignSlots", auto = (id), sync = sync_versions::note_ad_campaign_slot
    {
        pub id: i32,
        pub ad_campaign_id: i32,
        pub day_of_week: i32,
        pub hour: i32,
        pub log_list_id: i32,
        pub count: i32 = 1,
    }
}

impl RotationRules {
    pub fn to_dto(&self) -> RotationRulesDto {
        RotationRulesDto {
            artist_separation_min: self.artist_separation_min,
            title_separation_min: self.title_separation_min,
            album_separation_min: self.album_separation_min,
            no_consecutive_slow: self.no_consecutive_slow,
            slow_energy_max: self.slow_energy_max,
            random_window_percent: self.random_window_percent,
            hour_tolerance_sec: self.hour_tolerance_sec,
            track_separation_min: self.track_separation_min,
            max_penalty: self.max_penalty,
            track_penalty: self.track_penalty,
            title_penalty: self.title_penalty,
            artist_penalty: self.artist_penalty,
            album_penalty: self.album_penalty,
            energy_penalty: self.energy_penalty,
        }
    }

    pub fn from_dto(station_id: i32, d: &RotationRulesDto) -> Self {
        Self {
            station_id,
            artist_separation_min: d.artist_separation_min,
            title_separation_min: d.title_separation_min,
            album_separation_min: d.album_separation_min,
            no_consecutive_slow: d.no_consecutive_slow,
            slow_energy_max: d.slow_energy_max,
            random_window_percent: d.random_window_percent,
            hour_tolerance_sec: d.hour_tolerance_sec,
            track_separation_min: d.track_separation_min,
            max_penalty: d.max_penalty,
            track_penalty: d.track_penalty,
            title_penalty: d.title_penalty,
            artist_penalty: d.artist_penalty,
            album_penalty: d.album_penalty,
            energy_penalty: d.energy_penalty,
        }
    }
}

impl CategoryRule {
    pub fn is_empty(&self) -> bool {
        *self
            == Self {
                category_id: self.category_id,
                ..Self::default()
            }
    }

    pub fn to_dto(&self) -> CategoryRuleDto {
        CategoryRuleDto {
            category_id: self.category_id,
            title_separation_min: self.title_separation_min,
            artist_separation_min: self.artist_separation_min,
            max_per_hour: self.max_per_hour,
            track_separation_min: self.track_separation_min,
            album_separation_min: self.album_separation_min,
            max_penalty: self.max_penalty,
        }
    }
}
