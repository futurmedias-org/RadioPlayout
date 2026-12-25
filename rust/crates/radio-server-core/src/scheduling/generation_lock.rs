//! Porte de `GenerationLock.cs`.
//!
//! Verrou de generation par station (complement ADR-0011 du 2026-09-30) : une seule generation a la fois, qu'elle vienne d'un poste (API), de la ligne de commande
//! (autre processus) ou de la generation automatique de la nuit. Une ligne de la table des reglages serveur (« scheduling.generationLock:<id station> ») est creee
//! a la prise — la cle primaire refuse une seconde creation — et supprimee a la liberation ; un bail d'une heure libere le verrou d'un processus arrete en pleine
//! generation.

use std::time::{Duration, Instant};

use chrono::TimeDelta;
use radio_contracts::DateTime;
use radio_server_data::{DbError, RadioDb, ServerSettingRow, params};
use uuid::Uuid;

use super::dotnet;
use super::error::SchedulingError;
use crate::support::round_trip;

/// Bail : au-dela, un verrou oublie (processus arrete) est repris.
pub const LEASE: TimeDelta = TimeDelta::hours(1);

const RETRY: Duration = Duration::from_millis(250);

/// Resultat d'une tentative : le bail pris, ou qui tient le verrou (« automatique depuis 03:30:02 UTC »).
#[derive(Debug)]
pub enum LockAttempt {
    Taken(GenerationLease),
    HeldBy(String),
}

pub fn key(station_id: i32) -> String {
    format!("scheduling.generationLock:{station_id}")
}

/// Prend le verrou en attendant au plus `wait` (nouvel essai toutes les 250 ms) ; [`SchedulingError::GenerationBusy`] s'il est toujours tenu, avec qui le tient et
/// depuis quand.
pub async fn acquire(db: &RadioDb, station_id: i32, holder: &str, wait: Duration) -> Result<GenerationLease, SchedulingError> {
    let deadline = Instant::now() + wait;
    loop {
        let held = match try_acquire(db, station_id, holder, DateTime::utc_now()).await? {
            LockAttempt::Taken(lease) => return Ok(lease),
            LockAttempt::HeldBy(held) => held,
        };
        if Instant::now() >= deadline {
            return Err(SchedulingError::GenerationBusy(format!(
                "Une génération est déjà en cours pour cette station ({held}) : réessayez quand elle sera terminée."
            )));
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// Une tentative.
pub async fn try_acquire(db: &RadioDb, station_id: i32, holder: &str, now_utc: DateTime) -> Result<LockAttempt, DbError> {
    let key = key(station_id);
    let value = [
        holder.replace('|', "/"),
        round_trip(now_utc),
        round_trip(now_utc + LEASE),
        Uuid::new_v4().simple().to_string(),
    ]
    .join("|");
    for _ in 0..3 {
        let mut ctx = db.context();
        if let Some(row) = ctx
            .query::<ServerSettingRow>()
            .filter("`Key` = ?", params![key.as_str()])
            .first()
            .await?
        {
            let (who, since, until) = parse(&row.value);
            if until > now_utc {
                return Ok(LockAttempt::HeldBy(format!("{who} depuis {} UTC", dotnet::hms(since))));
            }
            // Bail expire : retire seulement s'il n'a pas change entre-temps, puis nouvel essai.
            remove(&mut ctx, &key, &row.value).await?;
            continue;
        }
        let mut row = ServerSettingRow {
            key: key.clone(),
            value: value.clone(),
            updated_at_utc: now_utc,
        };
        match ctx.add(&mut row).await {
            Ok(()) => {
                return Ok(LockAttempt::Taken(GenerationLease {
                    db: db.clone(),
                    key,
                    value: Some(value),
                }));
            }
            Err(DbError::Update(_)) => {} // creation concurrente : relire
            Err(error) => return Err(error),
        }
    }
    Ok(LockAttempt::HeldBy("une autre génération".to_owned()))
}

async fn remove(ctx: &mut radio_server_data::RadioDbContext, key: &str, value: &str) -> Result<u64, DbError> {
    ctx.query::<ServerSettingRow>()
        .filter("`Key` = ? AND `Value` = ?", params![key, value])
        .delete()
        .await
}

fn parse(value: &str) -> (&str, DateTime, DateTime) {
    let mut parts = value.split('|');
    let who = parts.next().filter(|w| !w.is_empty()).unwrap_or("génération");
    let mut at = || parts.next().and_then(DateTime::parse).unwrap_or(DateTime::MIN);
    (who, at(), at())
}

/// Verrou de generation tenu : le liberer supprime la ligne, seulement si c'est toujours la sienne. Un bail abandonne sans [`GenerationLease::release`] (tache annulee)
/// est rendu en arriere-plan.
pub struct GenerationLease {
    db: RadioDb,
    key: String,
    /// `None` une fois libere.
    value: Option<String>,
}

impl std::fmt::Debug for GenerationLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GenerationLease").field("key", &self.key).finish_non_exhaustive()
    }
}

impl GenerationLease {
    pub async fn release(mut self) {
        if let Some(value) = self.value.take() {
            release(&self.db, &self.key, &value).await;
        }
    }
}

impl Drop for GenerationLease {
    fn drop(&mut self) {
        let (Some(value), Ok(runtime)) = (self.value.take(), tokio::runtime::Handle::try_current()) else {
            return;
        };
        let (db, key) = (self.db.clone(), std::mem::take(&mut self.key));
        runtime.spawn(async move { release(&db, &key, &value).await });
    }
}

async fn release(db: &RadioDb, key: &str, value: &str) {
    if let Err(error) = remove(&mut db.context(), key, value).await {
        // Base injoignable : le bail expirera de lui-meme.
        tracing::debug!("Verrou de génération {key} non libéré : {error}");
    }
}
