//! Porté de `AirSafety.cs`.

use chrono::TimeDelta;
use indexmap::IndexMap;

use crate::media::ItemKind;
use crate::time::DateTime;
use crate::{record, wire_enum};

record! {
    /// Etat de la detection de silence sur un bus.
    pub struct SilenceStateDto {
        pub is_silent: bool,
        pub silent_since_utc: Option<DateTime>,
        pub level_dbfs: f64,
        pub threshold_dbfs: f64,
        pub trigger_seconds: i32,
        pub episodes: i32,
    }
}

wire_enum! {
    /// Un controle de sante nomme : OK, degrade (l'antenne tourne mais quelque chose cloche) ou en panne.
    pub enum HealthStatus {
        Ok = 0,
        Degraded = 1,
        Failed = 2,
    }
}

record! {
    pub struct HealthCheckDto {
        pub name: String,
        pub status: HealthStatus,
        pub message: String,
        pub checked_at_utc: DateTime,
    }
}

record! {
    /// Rapport de sante global (watchdog, API, barre d'etat).
    pub struct HealthReportDto {
        pub status: HealthStatus,
        pub at_utc: DateTime,
        pub checks: Vec<HealthCheckDto>,
        pub uptime: TimeDelta,
    }
    computed { is_healthy: bool }
}

impl HealthReportDto {
    pub fn is_healthy(&self) -> bool {
        self.status != HealthStatus::Failed
    }
}

record! {
    /// Etat de l'enregistreur d'antenne (audio logger). Restarts (contrat 1.8) : relances de l'enregistrement par le chien de garde ; StalledSeconds
    /// (contrat 1.8) : le fichier de l'heure n'avance plus depuis tant de secondes, null quand il avance (complement ADR-0013 du 2026-10-08).
    pub struct AudioLoggerStatusDto {
        pub is_recording: bool,
        pub current_file: Option<String>,
        pub current_file_started_utc: Option<DateTime>,
        pub bytes_written: i64,
        pub files_kept: i32,
        pub free_disk_bytes: i64,
        pub last_error: Option<String>,
        pub restarts: i32,
        pub stalled_seconds: Option<f64>,
    }
}

wire_enum! {
    /// Format d'export du journal de diffusion.
    pub enum AsRunExportFormat {
        /// CSV generique point-virgule, UTF-8 avec BOM (Excel FR).
        Csv = 0,
        /// XML du produit (schema documente dans docs/reporting.md).
        Xml = 1,
        /// Relevé SACEM (France) : colonnes date, heure, titre, interprete, auteur, compositeur, editeur, duree, ISRC, label.
        Sacem = 2,
        /// Playlist SABAM (Belgique) : memes donnees, entetes et ordre attendus par la SABAM.
        Sabam = 3,
        /// Relevé SUISA (Suisse).
        Suisa = 4,
    }
}

record! {
    /// Une ligne de journal de diffusion enrichie de la mediatheque (droits d'auteur).
    pub struct AsRunReportLineDto {
        pub started_at_utc: DateTime,
        pub started_at_local: DateTime,
        pub kind: ItemKind,
        pub title: String,
        pub artist: String,
        pub author: Option<String>,
        pub composer: Option<String>,
        pub publisher: Option<String>,
        pub label: Option<String>,
        pub isrc: Option<String>,
        pub played_ms: i32,
        pub duration_ms: i32,
        pub source: String,
        pub note: Option<String>,
        pub listeners_start: Option<i32>,
        pub listeners_end: Option<i32>,
    }
}

record! {
    /// Titre le plus diffuse d'un resume. La version C# en fait un tuple, que `System.Text.Json` ecrit `{}` : ses valeurs n'arrivent jamais.
    pub struct TopTitleDto {
        pub artist: String,
        pub title: String,
        pub plays: i32,
    }
}

record! {
    /// Artiste le plus diffuse d'un resume (meme remarque que [`TopTitleDto`]).
    pub struct TopArtistDto {
        pub artist: String,
        pub plays: i32,
    }
}

record! {
    /// Resume d'une periode : temps de musique, nombre de titres, repartition par type, titres les plus diffuses.
    pub struct ReportSummaryDto {
        pub from_utc: DateTime,
        pub to_utc: DateTime,
        pub entries: i32,
        pub music_entries: i32,
        pub music_ms: i64,
        pub total_ms: i64,
        pub by_kind: IndexMap<ItemKind, i32>,
        pub top_titles: Vec<TopTitleDto>,
        pub top_artists: Vec<TopArtistDto>,
        pub missing_rights_data: i32,
    }
}
