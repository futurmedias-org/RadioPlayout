//! Porte de `Security/AuditService.cs`.

use radio_contracts::{AuditEntryDto, DateTime, text};
use radio_server_data::{AuditRow, DbError, RadioDb, params};

use crate::support::one_line;

/// Largeur de la colonne `Audit.User` : un nom saisi plus long ferait perdre la ligne entiere sur MariaDB.
const MAX_USER_LENGTH: usize = 64;
const MAX_DETAILS_LENGTH: usize = 2048;

/// Filtres du journal (page de l'administration web) : compte exact, prefixe de l'action (« stereotool » couvre « stereotool.licence »), station, issue.
#[derive(Default, Clone, Debug)]
pub struct AuditFilter<'a> {
    pub user: Option<&'a str>,
    pub action_prefix: Option<&'a str>,
    pub station_id: Option<i32>,
    pub success: Option<bool>,
}

/// Journal d'audit des actions sensibles : ecrit tout de suite (une action d'administration merite une ligne), jamais bloquant pour l'appelant.
#[derive(Clone)]
pub struct AuditService {
    db: RadioDb,
}

impl AuditService {
    pub fn new(db: &RadioDb) -> Self {
        Self { db: db.clone() }
    }

    /// Une action reussie.
    pub async fn log(&self, user: &str, action: &str, station_id: Option<i32>, details: Option<&str>, remote: Option<&str>) {
        self.write(user, action, station_id, details, remote, true).await;
    }

    /// Une action refusee.
    pub async fn refused(&self, user: &str, action: &str, station_id: Option<i32>, details: Option<&str>, remote: Option<&str>) {
        self.write(user, action, station_id, details, remote, false).await;
    }

    pub async fn write(
        &self,
        user: &str,
        action: &str,
        station_id: Option<i32>,
        details: Option<&str>,
        remote: Option<&str>,
        success: bool,
    ) {
        tracing::info!(
            "Audit {} {action} station {} {} : {}",
            one_line(user),
            station_id.map_or(String::new(), |s| s.to_string()),
            if success { "ok" } else { "REFUSE" },
            one_line(details.unwrap_or_default())
        );
        let mut row = AuditRow {
            user: text::truncate(user, MAX_USER_LENGTH).to_owned(),
            action: action.to_owned(),
            station_id,
            details: details.map(|d| text::truncate(d, MAX_DETAILS_LENGTH).to_owned()),
            remote_address: remote.map(str::to_owned),
            success,
            ..Default::default()
        };
        if let Err(error) = self.db.context().add(&mut row).await {
            tracing::warn!("Audit non ecrit ({action}) : {error}");
        }
    }

    /// Lignes de la periode, les plus recentes d'abord.
    pub async fn query(
        &self,
        from_utc: DateTime,
        to_utc: DateTime,
        filter: &AuditFilter<'_>,
        take: i32,
    ) -> Result<Vec<AuditEntryDto>, DbError> {
        let user = filter.user.unwrap_or_default();
        let prefix = filter.action_prefix.unwrap_or_default();
        let rows = self
            .db
            .context()
            .query::<AuditRow>()
            .filter("`AtUtc` >= ? AND `AtUtc` < ?", params![from_utc, to_utc])
            .filter_if(!user.is_empty(), "`User` = ?", params![user])
            .filter_if(!prefix.is_empty(), "`Action` LIKE ? ESCAPE '!'", params![starts_with(prefix)])
            .filter_if(filter.station_id.is_some(), "`StationId` = ?", params![filter.station_id])
            .filter_if(filter.success.is_some(), "`Success` = ?", params![filter.success])
            .order_by("`AtUtc` DESC, `Id` DESC")
            .take(take.clamp(1, 5000).into())
            .to_list()
            .await?;
        Ok(rows
            .into_iter()
            .map(|a| AuditEntryDto {
                id: a.id,
                at_utc: a.at_utc,
                user: a.user,
                action: a.action,
                station_id: a.station_id,
                details: a.details,
                remote_address: a.remote_address,
                success: a.success,
            })
            .collect())
    }

    /// Actions presentes dans le journal (liste du filtre), triees.
    pub async fn actions(&self) -> Result<Vec<String>, DbError> {
        self.db
            .context()
            .rows("SELECT DISTINCT `Action` FROM `Audit` ORDER BY `Action` LIMIT 500", &[])
            .await
    }
}

/// Motif LIKE d'un prefixe pris a la lettre.
fn starts_with(prefix: &str) -> String {
    let mut pattern = String::with_capacity(prefix.len() + 1);
    for c in prefix.chars() {
        if matches!(c, '!' | '%' | '_') {
            pattern.push('!');
        }
        pattern.push(c);
    }
    pattern.push('%');
    pattern
}
