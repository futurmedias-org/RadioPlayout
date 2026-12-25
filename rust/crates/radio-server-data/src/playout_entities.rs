//! Antenne : playlist, verrou, journal de diffusion, incidents, cartwall.

use radio_contracts::{DateTime, ItemKind};
use uuid::Uuid;

entity! {
    /// Ligne de la playlist (log) d'une station. L'identifiant est celui de la playlist en memoire (pas d'auto-increment) : propre a la station, la
    /// cle est (station, identifiant).
    pub struct PlaylistEntryRow, table = "PlaylistEntries", key = (station_id, id)
    {
        pub id: i64,
        pub station_id: i32,
        pub sequence: i32,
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
        /// 0 Normal, 1 Hard, 2 Soft (Radio.Automation.EntryTiming).
        pub timing: i32,
        pub fixed_time_utc: Option<DateTime>,
        /// 0 Queued, 1 Loaded, 2 Playing, 3 Played, 4 Skipped, 5 Error (Radio.Automation.EntryStatus).
        pub status: i32,
        pub scheduled_at_utc: Option<DateTime>,
        pub started_at_utc: Option<DateTime>,
        pub ended_at_utc: Option<DateTime>,
        pub note: Option<String>,
        /// 0 autre, 1 log, 2 insertion a la main, 3 bouche-trou (Radio.Automation.EntryOrigin).
        pub origin: i32,
        /// Debut (UTC) de l'heure de log principale dont vient la ligne ; null hors log.
        pub log_hour_utc: Option<DateTime>,
        /// Nom de l'ecran (liste separee) auquel la ligne appartient, « Écran pub H15 » ; null hors ecran (complement ADR-0011 du 2026-09-30).
        pub screen: Option<String>,
        /// Reprise apres redemarrage (complement ADR-0008 du 2026-10-03) : instant UTC ou le cue-in de la ligne a l'antenne aurait ete entendu
        /// (position = maintenant - ancre), ecrit a chaque transition ; null hors antenne ou ligne ecrite par un serveur plus ancien (repli :
        /// StartedAtUtc).
        pub air_anchor_utc: Option<DateTime>,
        /// Instant de l'arret propre du serveur pendant que la ligne etait a l'antenne ; null sinon (arret brutal : bail du verrou).
        pub air_stopped_at_utc: Option<DateTime>,
        pub updated_at_utc: DateTime = DateTime::utc_now(),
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
    }
}

entity! {
    /// Verrou de diffusion par station : un seul detenteur, bail renouvele par heartbeat.
    pub struct AirLock, table = "AirLocks", auto = (station_id), concurrency = row_version
    {
        pub station_id: i32,
        /// 0 aucun, 1 serveur, 2 client (Radio.Contracts.LockHolderKind).
        pub holder_kind: i32,
        pub holder_id: Option<String>,
        pub holder_name: Option<String>,
        pub token: Uuid,
        pub acquired_at_utc: Option<DateTime>,
        pub lease_until_utc: Option<DateTime>,
        pub forced: bool,
        /// Jeton de concurrence incremente a chaque ecriture (portable MariaDB / SQLite).
        pub row_version: i64,
    }
}

entity! {
    /// Journal d'antenne (as-run). ClientKey deduplique les envois differes des clients.
    pub struct AsRunEntry, table = "AsRun", auto = (id)
    {
        pub id: i64,
        pub station_id: i32,
        pub media_item_id: Option<i64>,
        pub playlist_entry_id: Option<i64>,
        pub kind: ItemKind,
        pub title: String,
        pub artist: String,
        pub started_at_utc: DateTime,
        pub ended_at_utc: Option<DateTime>,
        pub played_ms: i32,
        /// "server" ou "client".
        pub source: String = "server".into(),
        pub holder_name: String,
        pub client_key: String,
        pub note: Option<String>,
        pub received_at_utc: DateTime = DateTime::utc_now(),
        /// Auditeurs connectes au depart et a la fin de l'element (ADR-0031) ; null = inconnu.
        pub listeners_start: Option<i32>,
        pub listeners_end: Option<i32>,
        // Droits et duree de l'element, recopies quand il est supprime de la mediatheque (complement ADR-0035 du 2026-11-07) : les releves SACEM, SABAM et SUISA
        // les gardent apres la suppression. Null tant que la fiche existe : les releves la lisent alors directement.
        pub author: Option<String>,
        pub composer: Option<String>,
        pub publisher: Option<String>,
        pub label: Option<String>,
        pub isrc: Option<String>,
        pub item_duration_ms: Option<i32>,
    }
}

entity! {
    pub struct IncidentRow, table = "Incidents", auto = (id)
    {
        pub id: i64,
        pub station_id: i32,
        pub at_utc: DateTime,
        pub kind: String,
        pub message: String,
        pub entry_id: Option<i64>,
        pub source: String = "server".into(),
    }
}

entity! {
    /// Disposition du cartwall d'une station (JSON versionne, voir Radio.Automation.Cartwall.CartwallLayout).
    pub struct CartwallLayoutRow, table = "CartwallLayouts", auto = (station_id)
    {
        pub station_id: i32,
        pub json: String = "{}".into(),
        pub updated_at_utc: DateTime = DateTime::utc_now(),
        pub updated_by: Option<String>,
    }
}
