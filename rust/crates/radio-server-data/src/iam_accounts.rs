//! Passage des comptes aux regles (ADR-0059). Chaque compte recoit des regles qui donnent exactement les droits de son ancien role sur ses stations ; un
//! ancien administrateur sans restriction de station devient super administrateur. Rien n'est efface : les colonnes Role et AllowedStations restent, un
//! retour arriere de l'image et le flux de secours les relisent.
//!
//! L'empreinte [`UserRow::iam_stamp`] dit si les regles sont a jour des colonnes historiques. Absente ou differente : une image plus ancienne a cree ou
//! modifie ce compte depuis, et c'est elle qui a raison ; ses regles sont refaites. Identique : les regles sont gardees telles quelles, un refus pose a la
//! main compris. L'operation est idempotente et s'execute a chaque demarrage.

use std::collections::HashMap;

use radio_contracts::{AccountAccess, PermissionRuleDto, UserRole, legacy_roles};
use sha2::{Digest, Sha256};

use crate::db_errors::DbError;
use crate::params;
use crate::radio_db_context::{RadioDb, RadioDbContext, hex};
use crate::security_entities::{AuditRow, UserPermissionRow, UserRow};
use crate::transaction;

/// Compte inscrit au journal comme auteur de la migration.
pub const SYSTEM_ACTOR: &str = "système";
pub const AUDIT_ACTION: &str = "iam.migration";

/// Empreinte des deux colonnes historiques.
pub fn stamp(role: UserRole, allowed_stations: Option<&str>) -> String {
    let digest = hex(&Sha256::digest(format!(
        "{}|{}",
        role.value(),
        allowed_stations.unwrap_or_default()
    )));
    digest[..32].to_lowercase()
}

pub fn is_current(user: &UserRow) -> bool {
    user.iam_stamp.as_deref() == Some(stamp(user.role, Some(&user.allowed_stations)).as_str())
}

pub fn stations(csv: Option<&str>) -> Vec<String> {
    csv.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn to_dto(row: &UserPermissionRow) -> PermissionRuleDto {
    PermissionRuleDto {
        pattern: row.pattern.clone(),
        station: Some(row.station.clone()).filter(|s| !s.is_empty()),
        deny: row.deny,
    }
}

pub fn to_row(user_id: i32, rule: &PermissionRuleDto) -> UserPermissionRow {
    UserPermissionRow {
        id: 0,
        user_id,
        pattern: rule.pattern.clone(),
        station: rule.station.clone().unwrap_or_default(),
        deny: rule.deny,
    }
}

/// Les droits d'un compte, a partir de sa ligne et de ses regles. Compte absent : aucun droit.
pub fn access(user: Option<&UserRow>, rows: &[UserPermissionRow]) -> AccountAccess {
    user.map_or(AccountAccess::NONE, |u| {
        AccountAccess::new(u.is_enabled, u.is_super_admin, rows.iter().map(to_dto).collect())
    })
}

/// Lit les regles d'un compte (une requete sur un index).
pub async fn rules(ctx: &mut RadioDbContext, user_id: i32) -> Result<Vec<UserPermissionRow>, DbError> {
    ctx.query()
        .filter("`UserId` = ?", params![user_id])
        .order_by("`Id`")
        .to_list()
        .await
}

/// Les regles de tous les comptes, par compte.
pub async fn all_rules(ctx: &mut RadioDbContext) -> Result<HashMap<i32, Vec<UserPermissionRow>>, DbError> {
    let mut result: HashMap<i32, Vec<UserPermissionRow>> = HashMap::new();
    for row in ctx.query::<UserPermissionRow>().order_by("`Id`").to_list().await? {
        result.entry(row.user_id).or_default().push(row);
    }
    Ok(result)
}

/// Migre les comptes dont les regles ne sont pas a jour des colonnes historiques ; rend leur nombre. Sans effet sur les autres.
pub async fn migrate(db: &RadioDb) -> Result<usize, DbError> {
    let stale: Vec<i32> = db
        .context()
        .query::<UserRow>()
        .to_list()
        .await?
        .iter()
        .filter(|u| !is_current(u))
        .map(|u| u.id)
        .collect();
    let mut done = 0;
    for id in &stale {
        done += usize::from(migrate_one(db, *id).await?);
    }
    if done > 0 {
        tracing::info!("Droits par compte : {done} compte(s) repris de leur ancien role");
    }
    if !stale.is_empty()
        && !db
            .context()
            .query::<UserRow>()
            .filter("`IsSuperAdmin` AND `IsEnabled`", vec![])
            .any()
            .await?
    {
        tracing::warn!(
            "Droits par compte : aucun super administrateur actif sur ce serveur. Pour en designer un : radio-server user set <compte> --super"
        );
    }
    Ok(done)
}

/// Refait les regles d'un compte depuis ses colonnes historiques, en une transaction. Vrai si le compte a ete repris ; deux processus en meme temps : un
/// seul ecrit, l'autre voit l'empreinte a jour.
pub async fn migrate_one(db: &RadioDb, user_id: i32) -> Result<bool, DbError> {
    let mut ctx = db.context();
    let result = transaction!(ctx, {
        let Some(mut user) = ctx.query::<UserRow>().filter("`Id` = ?", params![user_id]).tracked_first().await? else {
            return Ok(false);
        };
        if is_current(&user) {
            return Ok(false);
        }
        let stations = stations(Some(&user.allowed_stations));
        let is_super = legacy_roles::is_super_admin(user.role, Some(&stations));
        let rules = if is_super {
            Vec::new()
        } else {
            legacy_roles::rules(user.role, Some(&stations))
        };
        ctx.query::<UserPermissionRow>()
            .filter("`UserId` = ?", params![user_id])
            .delete()
            .await?;
        user.is_super_admin = is_super;
        user.iam_stamp = Some(stamp(user.role, Some(&user.allowed_stations)));
        let role = user.role.name().map_or_else(|| user.role.value().to_string(), str::to_owned);
        let names = if stations.is_empty() {
            "toutes".to_owned()
        } else {
            stations.join(",")
        };
        let rights = if is_super {
            "super administrateur".to_owned()
        } else {
            format!("{} règle(s)", rules.len())
        };
        let mut audit = AuditRow {
            user: SYSTEM_ACTOR.into(),
            action: AUDIT_ACTION.into(),
            details: Some(format!("{} : ancien rôle {role}, stations {names} → {rights}", user.username)),
            ..Default::default()
        };
        let mut rows: Vec<_> = rules.iter().map(|r| to_row(user_id, r)).collect();
        let mut save = ctx.save();
        save.add_range(&mut rows).update(&mut user).add(&mut audit);
        save.commit().await?;
        Ok(true)
    });
    match result {
        Err(error @ (DbError::Update(_) | DbError::Concurrency)) => {
            // Un autre processus vient de reprendre ce compte (index unique) : il le relira a jour.
            tracing::debug!("Droits par compte : reprise du compte {user_id} deja faite ailleurs ({error})");
            Ok(false)
        }
        result => result,
    }
}
