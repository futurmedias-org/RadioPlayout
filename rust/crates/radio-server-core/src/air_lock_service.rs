//! Porte de `AirLockService.cs`.

use std::sync::Arc;
use std::time::Duration;

use radio_contracts::{AirLockDto, DateTime, LockHolderKind, LockResult};
use radio_server_data::{AirLock, DbError, RadioDb, Tracked, params};
use radio_server_encoders::UtcNow;
use uuid::Uuid;

/// Verrou de diffusion par station, en base, avec bail. Un seul detenteur a la fois : le serveur ou un client en studio local. Les ecritures sont
/// protegees par un jeton de concurrence (RowVersion) : deux pretendants simultanes ne peuvent pas gagner tous les deux.
#[derive(Clone)]
pub struct AirLockService {
    db: RadioDb,
    now: UtcNow,
}

/// Une demande de prise d'antenne.
#[derive(Debug, Clone)]
pub struct LockRequest<'a> {
    pub station_id: i32,
    pub holder_id: &'a str,
    pub holder_name: &'a str,
    pub kind: LockHolderKind,
    pub lease: Duration,
    /// Prise forcee (admin, auditee).
    pub force: bool,
}

impl AirLockService {
    pub fn new(db: &RadioDb) -> Self {
        Self::with_clock(db, Arc::new(DateTime::utc_now))
    }

    pub fn with_clock(db: &RadioDb, now: UtcNow) -> Self {
        AirLockService { db: db.clone(), now }
    }

    fn until(&self, lease: Duration) -> DateTime {
        (self.now)().add_ms(lease.as_millis() as i64)
    }

    pub async fn get(&self, station_id: i32) -> Result<AirLockDto, DbError> {
        let row = self
            .db
            .context()
            .query::<AirLock>()
            .filter("`StationId` = ?", params![station_id])
            .first()
            .await?;
        Ok(to_dto(station_id, row.as_ref()))
    }

    /// Tente de prendre le verrou. Refuse si un autre detenteur a un bail valide, sauf prise forcee (admin, auditee).
    pub async fn try_acquire(&self, request: &LockRequest<'_>) -> Result<LockResult, DbError> {
        let station_id = request.station_id;
        let now = (self.now)();
        for attempt in 0..3u64 {
            let mut db = self.db.context();
            let found = db
                .query::<AirLock>()
                .filter("`StationId` = ?", params![station_id])
                .tracked_first()
                .await?;
            let existed = found.is_some();
            let mut row = found.unwrap_or_else(|| {
                Tracked::new(AirLock {
                    station_id,
                    ..Default::default()
                })
            });
            let held_by_other = row.holder_kind != 0
                && row.holder_id.as_deref() != Some(request.holder_id)
                && row.lease_until_utc.is_some_and(|until| until > now);
            // Le serveur est le detenteur par defaut : un studio peut toujours lui prendre l'antenne (il passe en veille chaude).
            // Prendre l'antenne a un AUTRE studio exige la prise forcee (admin, auditee).
            let server_yields =
                held_by_other && row.holder_kind == LockHolderKind::Server.value() && request.kind == LockHolderKind::Client;
            let taken_from_other = held_by_other && !server_yields;
            let previous = row.holder_name.clone().unwrap_or_default();
            if taken_from_other && !request.force {
                let until = row
                    .lease_until_utc
                    .map(|t| t.naive().format("%H:%M:%S").to_string())
                    .unwrap_or_default();
                return Ok(LockResult {
                    granted: false,
                    lock: to_dto(station_id, Some(&row)),
                    token: None,
                    message: Some(format!("Antenne tenue par {previous} jusqu'à {until} UTC")),
                });
            }
            if taken_from_other {
                tracing::warn!(
                    "Prise forcee de l'antenne {station_id} par {} (detenteur precedent : {previous})",
                    request.holder_name
                );
            }

            let same_holder = row.holder_id.as_deref() == Some(request.holder_id) && row.holder_kind == request.kind.value();
            row.holder_kind = request.kind.value();
            row.holder_id = Some(request.holder_id.to_owned());
            row.holder_name = Some(request.holder_name.to_owned());
            if !same_holder || row.token.is_nil() {
                row.token = Uuid::new_v4();
            }
            row.acquired_at_utc = row.acquired_at_utc.filter(|_| same_holder).or(Some(now));
            row.lease_until_utc = Some(now.add_ms(request.lease.as_millis() as i64));
            row.forced = taken_from_other;
            row.row_version += 1;
            let saved = if existed {
                db.update(&mut row).await
            } else {
                db.add(&mut *row).await
            };
            match saved {
                Ok(()) => {
                    return Ok(LockResult {
                        granted: true,
                        lock: to_dto(station_id, Some(&row)),
                        token: Some(row.token),
                        message: None,
                    });
                }
                // Quelqu'un d'autre a ecrit entre temps : on relit et on retente.
                Err(DbError::Concurrency) => tokio::time::sleep(Duration::from_millis(50 * (attempt + 1))).await,
                // Insertion concurrente de la ligne.
                Err(DbError::Update(_)) if attempt == 0 => tokio::time::sleep(Duration::from_millis(50)).await,
                Err(error) => return Err(error),
            }
        }
        Ok(LockResult {
            granted: false,
            lock: self.get(station_id).await?,
            token: None,
            message: Some("Conflit d'écriture répété sur le verrou".to_owned()),
        })
    }

    /// Renouvelle le bail. Echoue si le verrou a change de main : detenteur et jeton verifies par la base dans l'ecriture, sans lecture avant.
    pub async fn renew(&self, station_id: i32, holder_id: &str, token: Uuid, lease: Duration) -> Result<bool, DbError> {
        let updated = self
            .db
            .context()
            .query::<AirLock>()
            .filter(
                "`StationId` = ? AND `HolderId` = ? AND `Token` = ?",
                params![station_id, holder_id, token],
            )
            .update("`LeaseUntilUtc` = ?, `RowVersion` = `RowVersion` + 1", params![self.until(lease)])
            .await?;
        Ok(updated == 1)
    }

    /// Ce poste tient-il encore ce bail, avec ce jeton ? Lecture seule : un poste a l'antenne dont le droit vient d'etre retire reste servi tant qu'il la
    /// tient (ADR-0059).
    pub async fn is_held_by(&self, station_id: i32, holder_id: &str, token: Uuid) -> Result<bool, DbError> {
        self.db
            .context()
            .query::<AirLock>()
            .filter(
                "`StationId` = ? AND `HolderId` = ? AND `Token` = ? AND `LeaseUntilUtc` > ?",
                params![station_id, holder_id, token, (self.now)()],
            )
            .any()
            .await
    }

    pub async fn release(&self, station_id: i32, holder_id: &str, token: Uuid) -> Result<bool, DbError> {
        let mut db = self.db.context();
        let row = db
            .query::<AirLock>()
            .filter("`StationId` = ?", params![station_id])
            .tracked_first()
            .await?;
        let Some(mut row) = row.filter(|r| r.holder_id.as_deref() == Some(holder_id) && r.token == token) else {
            return Ok(false);
        };
        row.holder_kind = 0;
        row.holder_id = None;
        row.holder_name = None;
        row.lease_until_utc = None;
        row.forced = false;
        row.token = Uuid::nil();
        row.row_version += 1;
        match db.update(&mut row).await {
            Ok(()) => Ok(true),
            Err(DbError::Concurrency) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

fn to_dto(station_id: i32, row: Option<&AirLock>) -> AirLockDto {
    match row {
        Some(row) if row.holder_kind != 0 => AirLockDto {
            station_id,
            holder_kind: LockHolderKind::from_value(row.holder_kind),
            holder_id: row.holder_id.clone(),
            holder_name: row.holder_name.clone(),
            lease_until_utc: row.lease_until_utc,
            forced: row.forced,
        },
        _ => AirLockDto::free(station_id),
    }
}
