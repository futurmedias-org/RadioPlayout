use chrono::TimeDelta;
use radio_automation::{EntryStatus, PlaylistEntry};
use radio_contracts::text::eq_ignore_case;
use radio_contracts::{DateTime, DateTimeKind, LockHolderKind, LogListDto};
use radio_server_data::{
    AirLock, DbError, EncoderProfileRow, LogHourRow, NowPlayingSettingsRow, PlaylistEntryRow, RadioDb, Station, params,
};
use radio_server_encoders::NowPlayingOptions;

use super::secours_coverage::relays_of;
use super::secours_model::{SecoursLive, SecoursLogHour, SecoursPlan, SecoursStationInfo};
use crate::encoders::to_options;
use crate::grid_time::{find_time_zone, floor_hour};
use crate::playlist_store::PlaylistStore;
use crate::scheduling::log_loader::{LoadedLine, drop_empty_voice_slots, strip_free_hour_times};
use crate::scheduling::scheduling_mapping::to_hour_playlist_entry;

type Result<T> = std::result::Result<T, DbError>;

/// Lectures du secours (ADR-0051), toutes sans suivi ni verrou, sur une base en lecture seule ([`RadioDb::read_only`]) : ni `AirLockService`, ni `PlaylistStore`, ni
/// `LogLoader` ici, ils ecrivent. Une migration ajoutee par un serveur plus recent ne gene pas : seules les colonnes connues sont lues.
#[derive(Clone)]
pub struct SecoursReader {
    db: RadioDb,
}

impl SecoursReader {
    pub fn new(read_only: &RadioDb) -> Self {
        SecoursReader { db: read_only.clone() }
    }

    /// Stations couvertes : actives, et dans la liste quand il y en a une (casse ignoree). Une station desactivee est arretee par le serveur : son secours aussi.
    pub async fn read_stations(&self, codes: Option<&[String]>) -> Result<Vec<SecoursStationInfo>> {
        let mut db = self.db.context();
        let rows: Vec<(i32, String, String, String)> = db
            .query::<Station>()
            .filter("`IsEnabled` = 1", params![])
            .order_by("`Id`")
            .columns("`Id`, `Code`, `Name`, `TimeZone`")
            .await?;
        let covered = |code: &str| codes.is_none_or(|codes| codes.iter().any(|c| eq_ignore_case(c, code)));
        let info = |(id, code, name, time_zone): (i32, String, String, String)| SecoursStationInfo {
            id,
            time_zone: find_time_zone(Some(&time_zone)),
            code,
            name,
        };
        Ok(rows.into_iter().filter(|r| covered(&r.1)).map(info).collect())
    }

    pub async fn read_live(&self, station_id: i32, now_utc: DateTime) -> Result<SecoursLive> {
        let mut db = self.db.context();
        let rows = db
            .query::<PlaylistEntryRow>()
            .filter("`StationId` = ? AND `Status` < ?", params![station_id, EntryStatus::Played.value()])
            .order_by("`Sequence`, `Id`")
            .to_list()
            .await?;
        let line = |r: &PlaylistEntryRow| {
            let mut e = PlaylistStore::to_entry(r);
            if e.status == EntryStatus::Loaded {
                e.status = EntryStatus::Queued; // comme PlaylistStore : ce qui etait precharge redevient en attente
            }
            e
        };
        let profiles = db
            .query::<EncoderProfileRow>()
            .filter("`StationId` = ?", params![station_id])
            .order_by("`Id`")
            .to_list()
            .await?;
        let air_lock = db.query::<AirLock>().filter("`StationId` = ?", params![station_id]).first().await?;
        let (kind, holder, until) = air_lock
            .map(|l| (l.holder_kind, l.holder_name, l.lease_until_utc))
            .unwrap_or_default();
        Ok(SecoursLive {
            lines: rows.iter().map(line).collect(),
            relays: relays_of(&profiles),
            profiles: profiles.iter().map(EncoderProfileRow::to_dto).collect(),
            lock_kind: LockHolderKind::from_value(kind),
            lock_holder: holder,
            lock_until_utc: until.map(|t| t.with_kind(DateTimeKind::Utc)),
            read_at_utc: now_utc,
        })
    }

    pub async fn read_plan(&self, station: &SecoursStationInfo, now_utc: DateTime, hours_ahead: i32) -> Result<SecoursPlan> {
        let mut db = self.db.context();
        let settings = db
            .query::<NowPlayingSettingsRow>()
            .filter("`StationId` = ?", params![station.id])
            .first()
            .await?;
        let now_playing = settings.map_or_else(
            || NowPlayingOptions {
                default_display: Some(station.code.clone()),
                ..Default::default()
            },
            |row| to_options(&row, &station.code),
        );
        let floor = floor_hour(now_utc);
        let end = floor + TimeDelta::hours(i64::from(hours_ahead) + 1);
        // Etat 0 : pas encore chargee par le serveur. Les lignes chargees sont dans la playlist.
        let rows = db
            .query::<LogHourRow>()
            .filter(
                "`StationId` = ? AND `LogListId` = ? AND `State` = 0 AND `HourStartUtc` >= ? AND `HourStartUtc` < ?",
                params![station.id, LogListDto::MAIN_ID, floor - TimeDelta::hours(1), end],
            )
            .order_by("`HourStartUtc`")
            .include()
            .to_list()
            .await?;
        let hours = rows.into_iter().filter_map(|hour| to_log_hour(hour, station, now_utc)).collect();
        // Heures libres recentes ou a venir, chargees ou non : l'heure qui suit une heure libre reprend a sa fin, sur le secours aussi. Depuis quatre heures : une emission
        // longue peut deborder sur plusieurs heures.
        let free: Vec<DateTime> = db
            .query::<LogHourRow>()
            .filter(
                "`StationId` = ? AND `LogListId` = ? AND `IsFree` = 1 AND `HourStartUtc` >= ? AND `HourStartUtc` < ?",
                params![station.id, LogListDto::MAIN_ID, floor - TimeDelta::hours(4), end],
            )
            .columns("`HourStartUtc`")
            .await?;
        Ok(SecoursPlan {
            now_playing,
            hours,
            read_at_utc: now_utc,
            free_hours: free.into_iter().map(|h| h.with_kind(DateTimeKind::Utc)).collect(),
        })
    }
}

/// `None` : aucune ligne jouable.
fn to_log_hour(hour: LogHourRow, station: &SecoursStationInfo, now_utc: DateTime) -> Option<SecoursLogHour> {
    let start = hour.hour_start_utc.with_kind(DateTimeKind::Utc);
    let mut rows = hour.entries;
    rows.sort_by_key(|r| r.position);
    let mut lines: Vec<LoadedLine> = rows
        .iter()
        .enumerate()
        .map(|(row, r)| LoadedLine {
            row,
            entry: to_hour_playlist_entry(r, start, 0),
        })
        .collect();
    let mut rows: Vec<_> = rows.iter_mut().collect();
    if hour.is_free {
        strip_free_hour_times(&rows, &mut lines); // heure libre : son top seulement, comme au chargement
    }
    // Emplacements voice track vides : retires comme au chargement, sans incident ecrit.
    lines = drop_empty_voice_slots(&mut rows, lines, station.time_zone, now_utc, &mut Vec::new());
    let entries: Vec<PlaylistEntry> = lines.into_iter().map(|line| line.entry).collect();
    (!entries.is_empty()).then_some(SecoursLogHour {
        hour_start_utc: start,
        entries,
        is_free: hour.is_free,
    })
}
