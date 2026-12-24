//! Entités de la médiathèque.

use radio_contracts::{CuePointsDto, DateTime, ItemKind, cue_none_rules};

use crate::sync_versions;

entity! {
    /// Une antenne. Toutes les donnees metier sont rattachees a une station.
    pub struct Station, table = "Stations", auto = (id), owner = sync_versions::own_station, sync = sync_versions::note_station
    {
        pub id: i32,
        pub code: String,
        pub name: String,
        pub time_zone: String = "Europe/Paris".into(),
        pub created_at: DateTime = DateTime::utc_now(),
        pub is_enabled: bool = true,
    }
}

entity! {
    /// Categorie (Classiques, Nouveautes, Jingles, Pub...) ; arbre a un niveau de sous-categories.
    pub struct Category, table = "Categories", auto = (id), owner = sync_versions::own_category, sync = sync_versions::note_category
    {
        pub id: i32,
        pub station_id: i32,
        pub parent_id: Option<i32>,
        pub code: String,
        pub name: String,
        pub kind: ItemKind = ItemKind::Music,
        pub color: Option<String>,
        pub sort_order: i32,
    }
}

entity! {
    /// Dossier virtuel : arbre independant du disque, base de la programmation musicale.
    pub struct VirtualFolder, table = "VirtualFolders", auto = (id), owner = sync_versions::own_virtual_folder, sync = sync_versions::note_virtual_folder
    {
        pub id: i32,
        pub station_id: i32,
        pub parent_id: Option<i32>,
        pub name: String,
        /// Chemin materialise "/Musique/Classiques/Annees 80" pour les requetes de sous-arbre.
        pub path: String = "/".into(),
        pub sort_order: i32,
    }
}

entity! {
    pub struct VirtualFolderItem, table = "VirtualFolderItems", key = (virtual_folder_id, media_item_id), sync = sync_versions::note_virtual_folder_item
    {
        pub virtual_folder_id: i32,
        pub media_item_id: i64,
        pub added_at: DateTime = DateTime::utc_now(),
        pub sort_order: i32,
    }
}

entity! {
    /// Appartenance d'un element a une categorie secondaire (complement ADR-0006 du 2026-11-17) : la categorie peut tirer le titre, qui reste range
    /// dans sa categorie principale (`MediaItem::category_id`). Une ligne par couple, jamais la categorie principale.
    pub struct MediaItemCategory, table = "MediaItemCategories", key = (media_item_id, category_id)
    {
        pub media_item_id: i64,
        pub category_id: i32,
        pub added_at: DateTime = DateTime::utc_now(),
    }
}

entity! {
    /// Racine de scan (dossier physique surveille) pour une station.
    pub struct ScanRoot, table = "ScanRoots", auto = (id)
    {
        pub id: i32,
        pub station_id: i32,
        pub path: String,
        pub recursive: bool = true,
        pub is_enabled: bool = true,
        pub watch: bool = true,
        /// Categorie attribuee par defaut aux nouveaux fichiers de cette racine.
        pub default_category_id: Option<i32>,
        pub default_kind: ItemKind = ItemKind::Music,
        pub last_scan_at: Option<DateTime>,
    }
}

entity! {
    /// Un element de mediatheque. Les marqueurs viennent de la base, jamais des tags du fichier.
    pub struct MediaItem, table = "MediaItems", auto = (id), sync = sync_versions::note_media_item
    {
        pub id: i64,
        pub station_id: i32,
        pub category_id: Option<i32>,
        pub kind: ItemKind = ItemKind::Music,
        // --- Fichier ---
        pub file_path: String,
        /// SHA-256 hex du chemin normalise : cle d'unicite indexable (le chemin lui-meme est trop long pour un index MariaDB).
        pub file_path_hash: String,
        pub file_size: i64,
        pub file_modified_at: DateTime,
        /// Empreinte du contenu (taille + debut + fin) pour le dedoublonnage.
        pub content_hash: Option<String>,
        pub duplicate_of_id: Option<i64>,
        pub is_missing: bool,
        pub is_enabled: bool = true,
        // --- Tags ---
        pub title: String,
        pub artist: String,
        pub album: Option<String>,
        pub album_artist: Option<String>,
        pub year: Option<i32>,
        pub genre: Option<String>,
        pub label: Option<String>,
        pub publisher: Option<String>,
        /// Auteur(s) des paroles, pour les declarations de droits (SACEM / SABAM / SUISA).
        pub author: Option<String>,
        /// Compositeur(s), pour les declarations de droits.
        pub composer: Option<String>,
        pub isrc: Option<String>,
        pub language: Option<String>,
        pub bpm: Option<i32>,
        pub musical_key: Option<String>,
        pub mood: Option<String>,
        /// Energie 0..10.
        pub energy: Option<i32>,
        pub comment: Option<String>,
        /// artiste + titre + album normalises (minuscules, sans accents) pour la recherche instantanee.
        pub search_text: String,
        // --- Format ---
        pub duration_ms: i32,
        pub sample_rate: Option<i32>,
        pub channels: Option<i32>,
        pub bitrate_kbps: Option<i32>,
        pub codec: Option<String>,
        // --- Analyse (valeurs automatiques) ---
        pub loudness_lufs: Option<f64>,
        pub loudness_range_lu: Option<f64>,
        pub true_peak_dbtp: Option<f64>,
        pub replay_gain_db: Option<f64>,
        pub analyzed_at: Option<DateTime>,
        /// Forme d'onde compacte (un pic 0..255 par colonne de WaveformMsPerColumn ms), calculee au scan.
        pub waveform_peaks: Option<Vec<u8>>,
        pub waveform_ms_per_column: i32 = 20,
        pub auto_cue_in_ms: Option<i32>,
        pub auto_cue_out_ms: Option<i32>,
        pub auto_segue_ms: Option<i32>,
        pub auto_outro_start_ms: Option<i32>,
        pub auto_fade_in_ms: Option<i32>,
        // --- Marqueurs manuels (prioritaires) ---
        pub cue_in_ms: Option<i32>,
        pub cue_out_ms: Option<i32>,
        pub intro_end_ms: Option<i32>,
        pub outro_start_ms: Option<i32>,
        pub segue_ms: Option<i32>,
        pub fade_in_ms: Option<i32>,
        pub fade_out_ms: Option<i32>,
        pub gain_override_db: Option<f64>,
        // Marqueurs etendus (contrat 1.1) : manuels, et detection automatique du hook.
        pub intro2_ms: Option<i32>,
        pub intro3_ms: Option<i32>,
        pub hook_in_ms: Option<i32>,
        pub hook_fade_ms: Option<i32>,
        pub hook_out_ms: Option<i32>,
        pub loop_in_ms: Option<i32>,
        pub loop_out_ms: Option<i32>,
        pub anchor_ms: Option<i32>,
        /// « Aucun » (contrat 1.37) : fin d'intro, debut d'outro, enchainement absents meme quand l'analyse en propose un. Jamais vrai avec une
        /// valeur manuelle du meme marqueur (elle l'emporte et l'efface). Colonnes non nulles, defaut 0 : une image plus ancienne cree encore des
        /// elements et, en retour arriere, lit l'automatique.
        pub no_intro: bool,
        pub no_outro: bool,
        pub no_segue: bool,
        pub auto_hook_in_ms: Option<i32>,
        pub auto_hook_out_ms: Option<i32>,
        // --- Exploitation ---
        pub added_at: DateTime = DateTime::utc_now(),
        pub updated_at: DateTime = DateTime::utc_now(),
        pub last_played_at: Option<DateTime>,
        pub play_count: i32,
        pub start_date: Option<DateTime>,
        pub end_date: Option<DateTime>,
        /// Dayparting : bit h (0..23) = diffusable a l'heure locale h ; 0 = toutes les heures.
        pub daypart_hours_mask: i32,
        /// Dayparting : bit d (System.DayOfWeek, 0 dimanche) = diffusable ce jour ; 0 = tous les jours.
        pub daypart_days_mask: i32,
        /// Masque de diffusion de 168 h (ADR-0028, WeekMasks) ; null = aucune restriction, les deux masques ci-dessus s'appliquent alors.
        pub week_mask: Option<String>,
    }
}

entity! {
    /// Journal d'un passage de scan.
    pub struct ScanRun, table = "ScanRuns", auto = (id)
    {
        pub id: i64,
        pub station_id: i32,
        pub scan_root_id: Option<i32>,
        pub started_at: DateTime = DateTime::utc_now(),
        pub finished_at: Option<DateTime>,
        pub files_seen: i32,
        pub added: i32,
        pub updated: i32,
        pub missing: i32,
        pub duplicates: i32,
        pub errors: i32,
        pub notes: Option<String>,
    }
}

impl MediaItem {
    /// Marqueurs effectifs : manuel, sinon automatique, sinon defaut ; « aucun » (contrat 1.37) : absent.
    pub fn effective_cues(&self) -> CuePointsDto {
        let hook_in_ms = self.hook_in_ms.or(self.auto_hook_in_ms);
        CuePointsDto {
            cue_in_ms: self.cue_in_ms.or(self.auto_cue_in_ms).unwrap_or(0),
            cue_out_ms: self
                .cue_out_ms
                .or(self.auto_cue_out_ms)
                .or((self.duration_ms > 0).then_some(self.duration_ms)),
            intro_end_ms: cue_none_rules::resolve(self.intro_end_ms, Some(self.no_intro), None),
            outro_start_ms: cue_none_rules::resolve(self.outro_start_ms, Some(self.no_outro), self.auto_outro_start_ms),
            segue_ms: cue_none_rules::resolve(self.segue_ms, Some(self.no_segue), self.auto_segue_ms),
            fade_in_ms: self.fade_in_ms.or(self.auto_fade_in_ms),
            fade_out_ms: self.fade_out_ms,
            gain_db: self.gain_override_db.or(self.replay_gain_db).unwrap_or(0.0) as f32,
            intro2_ms: self.intro2_ms,
            intro3_ms: self.intro3_ms,
            hook_in_ms,
            hook_fade_ms: self.hook_fade_ms.or(hook_in_ms.map(|_| 1500)),
            hook_out_ms: self.hook_out_ms.or(self.auto_hook_out_ms),
            loop_in_ms: self.loop_in_ms,
            loop_out_ms: self.loop_out_ms,
            anchor_ms: self.anchor_ms,
        }
    }
}
