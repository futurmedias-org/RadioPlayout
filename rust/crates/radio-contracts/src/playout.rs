//! Porté de `Playout.cs`.

use uuid::Uuid;

use crate::media::{CuePointsDto, ItemKind};
use crate::time::DateTime;
use crate::voice_tracking::{VoiceDuckDto, VoiceOverlayDto};
use crate::{record, wire_enum};

wire_enum! {
    pub enum LockHolderKind {
        None = 0,
        Server = 1,
        Client = 2,
    }
}

record! {
    /// Etat du verrou d'antenne d'une station.
    pub struct AirLockDto {
        pub station_id: i32,
        pub holder_kind: LockHolderKind,
        pub holder_id: Option<String>,
        pub holder_name: Option<String>,
        pub lease_until_utc: Option<DateTime>,
        pub forced: bool,
    }
}

impl AirLockDto {
    pub fn is_held_at(&self, utc: DateTime) -> bool {
        self.holder_kind != LockHolderKind::None && self.lease_until_utc.is_some_and(|l| l > utc)
    }

    pub fn free(station_id: i32) -> Self {
        Self {
            station_id,
            ..Default::default()
        }
    }
}

record! {
    pub struct HeartbeatRequest {
        pub station_id: i32,
        pub client_id: String,
        pub client_name: String,
        pub holds_air: bool,
        pub lock_token: Option<Uuid>,
        pub contract_major: i32,
    }
}

record! {
    pub struct HeartbeatResponse {
        pub accepted: bool,
        pub server_utc: DateTime,
        pub lock: AirLockDto,
        pub lease_renewed: bool,
        pub message: Option<String>,
    }
}

record! {
    pub struct LockResult {
        pub granted: bool,
        pub lock: AirLockDto,
        pub token: Option<Uuid>,
        pub message: Option<String>,
    }
}

record! {
    /// Ligne d'as-run. ClientKey est unique par station (deduplication des envois differes).
    pub struct AsRunDto {
        pub client_key: String,
        pub media_item_id: Option<i64>,
        pub playlist_entry_id: Option<i64>,
        pub kind: ItemKind,
        pub title: String,
        pub artist: String,
        pub started_at_utc: DateTime,
        pub ended_at_utc: Option<DateTime>,
        pub played_ms: i32,
        pub source: String,
        pub holder_name: String,
        pub note: Option<String>,
        /// Auditeurs connectes au depart et a la fin de l'element (ADR-0031) ; null = inconnu.
        pub listeners_start: Option<i32>,
        pub listeners_end: Option<i32>,
    }
}

record! {
    pub struct IncidentDto {
        pub at_utc: DateTime,
        pub kind: String,
        pub message: String,
        pub entry_id: Option<i64>,
        pub source: String,
    }
}

record! {
    /// Ligne de playlist telle qu'echangee. Timing : 0 Normal, 1 Hard, 2 Soft. Status : 0 Queued .. 5 Error.
    /// Contrat 1.4 (ajouts compatibles) : Origin (0 autre, 1 log, 2 insertion a la main, 3 bouche-trou) et LogHourUtc (heure de log d'origine).
    /// Contrat 1.5 : Screen, nom de l'ecran (liste separee) auquel la ligne appartient (« Écran pub H15 ») ; le poste groupe ses lignes sous un
    /// en-tete. Absent (serveur plus ancien) : lignes affichees sans groupe.
    /// Contrat 1.6 (complement ADR-0014 du 2026-10-01) : Overlay, voix posee pendant la ligne (aucun temps d'antenne) ; Duck, baisse de ce
    /// qui joue sous la voix d'une ligne voice track. Absents : rien de pose.
    pub struct PlaylistEntryDto {
        pub id: i64,
        pub media_item_id: Option<i64>,
        pub kind: ItemKind,
        pub title: String,
        pub artist: String,
        pub file_path: String,
        pub duration_ms: i32,
        pub cues: CuePointsDto,
        pub timing: i32,
        pub fixed_time_utc: Option<DateTime>,
        pub fade_out_ms: i32,
        pub status: i32,
        pub scheduled_at_utc: Option<DateTime>,
        pub started_at_utc: Option<DateTime>,
        pub ended_at_utc: Option<DateTime>,
        pub note: Option<String>,
        pub origin: i32,
        pub log_hour_utc: Option<DateTime>,
        pub screen: Option<String>,
        pub overlay: Option<VoiceOverlayDto>,
        pub duck: Option<VoiceDuckDto>,
    }
}

record! {
    /// Etat d'antenne d'une station vu par un client. Mode : 0 Auto, 1 Assist, 2 Live.
    pub struct StationStateDto {
        pub station_id: i32,
        pub station_code: String,
        pub server_utc: DateTime,
        pub lock: AirLockDto,
        pub mode: i32,
        pub server_on_air: bool,
        pub playlist: Vec<PlaylistEntryDto>,
        pub current_entry_id: Option<i64>,
        pub current_remaining_ms: i32,
        pub current_position_ms: i32,
        pub offset_ms: i32,
        pub conflicts: Vec<String>,
        /// Antenne en pause (players figes) ; ajout compatible du contrat 1.0.
        pub is_paused: bool,
    }
}

record! {
    /// Niveaux pousses sur le WebSocket (10 Hz) : bus antenne (crete et RMS par canal) et player a l'antenne (crete), en dBFS ; -200 = silence.
    pub struct LevelsDto {
        pub peak_left: f64,
        pub peak_right: f64,
        pub rms_left: f64,
        pub rms_right: f64,
        pub current_left: f64,
        pub current_right: f64,
        pub is_paused: bool,
    }
}

impl LevelsDto {
    pub const FLOOR: f64 = -200.0;

    pub fn clamp(db: f64) -> f64 {
        if db.is_finite() { db.max(Self::FLOOR) } else { Self::FLOOR }
    }
}
