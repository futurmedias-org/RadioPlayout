//! Passage des comptes aux regles : la partie base de `Security/IamMigrationTests.cs`.

mod common;

use std::collections::HashMap;

use common::{TestDatabase, add_station, maria, sql};
use radio_contracts::{AccountAccess, DateTime, PermissionRuleDto, UserRole, legacy_roles, perm, permission_catalog};
use radio_server_data::*;

/// Un compte tel que l'ecrit une image d'avant : aucune des colonnes nouvelles.
async fn insert_old_account(db: &RadioDb, name: &str, role: UserRole, stations: &str, enabled: bool) {
    let insert = "INSERT INTO `Users` (`Username`, `DisplayName`, `PasswordHash`, `Role`, `IsEnabled`, `AllowedStations`, `CreatedAtUtc`) VALUES (?, ?, 'x', ?, ?, ?, ?)";
    db.context()
        .execute(
            insert,
            &params![name, name, role, enabled, stations, DateTime::utc(2026, 1, 1, 0, 0, 0)],
        )
        .await
        .unwrap();
}

async fn accounts(db: &RadioDb) -> HashMap<String, (UserRow, AccountAccess)> {
    let mut ctx = db.context();
    let rules = iam_accounts::all_rules(&mut ctx).await.unwrap();
    let users = ctx.query::<UserRow>().to_list().await.unwrap();
    users
        .into_iter()
        .map(|u| {
            (
                u.username.clone(),
                (iam_accounts::access(Some(&u), rules.get(&u.id).map_or(&[], Vec::as_slice)), u),
            )
        })
        .map(|(name, (access, user))| (name, (user, access)))
        .collect()
}

fn codes(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

async fn database() -> TestDatabase {
    let database = TestDatabase::new().await;
    add_station(&database.db, "RADIO").await;
    add_station(&database.db, "DEUX").await;
    database
}

#[tokio::test]
async fn an_old_database_gets_the_exact_rights_of_each_account_and_loses_nothing() {
    let database = database().await;
    let db = &database.db;
    insert_old_account(db, "chef", UserRole::Admin, "", true).await;
    insert_old_account(db, "regie", UserRole::Admin, "RADIO", true).await;
    insert_old_account(db, "prog", UserRole::Programmer, "", true).await;
    insert_old_account(db, "julie", UserRole::Host, "RADIO,DEUX", true).await;
    insert_old_account(db, "visiteur", UserRole::Observer, "", true).await;
    insert_old_account(db, "parti", UserRole::Admin, "", false).await;
    assert_eq!(iam_accounts::migrate(db).await.unwrap(), 6);

    let all = accounts(db).await;
    assert!(
        all["chef"].0.is_super_admin,
        "un ancien administrateur sans restriction de station devient super administrateur"
    );
    assert!(iam_accounts::rules(&mut db.context(), all["chef"].0.id).await.unwrap().is_empty());
    assert!(!all["regie"].0.is_super_admin);
    assert!(all["parti"].0.is_super_admin);
    assert!(!all["parti"].1.can_anywhere(perm::ANTENNE_VOIR), "toujours désactivé");
    for (name, role, stations) in [
        ("regie", UserRole::Admin, codes(&["RADIO"])),
        ("prog", UserRole::Programmer, codes(&[])),
        ("julie", UserRole::Host, codes(&["RADIO", "DEUX"])),
        ("visiteur", UserRole::Observer, codes(&[])),
    ] {
        let rules = legacy_roles::rules(role, Some(&stations));
        let rows = iam_accounts::rules(&mut db.context(), all[name].0.id).await.unwrap();
        let mut read: Vec<PermissionRuleDto> = rows.iter().map(iam_accounts::to_dto).collect();
        let mut wanted = rules.clone();
        for list in [&mut read, &mut wanted] {
            list.sort_by_key(|r| (r.pattern.clone(), r.station.clone()));
        }
        assert_eq!(read, wanted, "{name}");
        let expected = AccountAccess::new(true, false, rules);
        for p in permission_catalog::all() {
            for station in [None, Some("RADIO"), Some("DEUX")] {
                assert_eq!(
                    all[name].1.can(&p.code, station),
                    expected.can(&p.code, station),
                    "{name} {} {station:?}",
                    p.code
                );
            }
        }
    }
    // Rien d'efface : les colonnes historiques n'ont pas bouge, et chaque reprise est au journal.
    assert_eq!(
        (all["regie"].0.role, all["regie"].0.allowed_stations.as_str()),
        (UserRole::Admin, "RADIO")
    );
    assert_eq!(
        (all["julie"].0.role, all["julie"].0.allowed_stations.as_str()),
        (UserRole::Host, "RADIO,DEUX")
    );
    assert!(!all["parti"].0.is_enabled);
    assert_eq!(all["chef"].0.password_hash, "x");
    let audit = db
        .context()
        .query::<AuditRow>()
        .filter("`Action` = ?", params![iam_accounts::AUDIT_ACTION])
        .count()
        .await
        .unwrap();
    assert_eq!(audit, 6);
}

#[tokio::test]
async fn migrating_again_changes_nothing_and_keeps_a_refusal_set_by_hand() {
    let database = database().await;
    let db = &database.db;
    insert_old_account(db, "julie", UserRole::Host, "RADIO", true).await;
    assert_eq!(iam_accounts::migrate(db).await.unwrap(), 1);
    assert_eq!(
        iam_accounts::migrate(db).await.unwrap(),
        0,
        "idempotente : elle s'exécute à chaque démarrage"
    );
    let julie = accounts(db).await.remove("julie").unwrap().0;
    let refused = db
        .context()
        .query::<UserPermissionRow>()
        .filter("`UserId` = ? AND `Pattern` = ?", params![julie.id, perm::PIGES_TELECHARGER])
        .update("`Deny` = ?", params![true])
        .await;
    assert_eq!(refused.unwrap(), 1);
    assert_eq!(iam_accounts::migrate(db).await.unwrap(), 0);
    assert!(
        !accounts(db).await["julie"].1.can(perm::PIGES_TELECHARGER, Some("RADIO")),
        "le refus posé à la main reste"
    );

    // Le role change par une image d'avant : ses regles sont refaites.
    sql(db, "UPDATE `Users` SET `Role` = 0").await;
    assert!(!iam_accounts::is_current(&accounts(db).await["julie"].0));
    assert_eq!(iam_accounts::migrate(db).await.unwrap(), 1);
}

#[tokio::test]
async fn an_old_sqlite_file_is_completed_by_migrate() {
    let database = database().await;
    let db = &database.db;
    for old in [
        "DROP TABLE `UserPermissions`",
        "ALTER TABLE `Users` DROP COLUMN `IamStamp`",
        "ALTER TABLE `Users` DROP COLUMN `IsSuperAdmin`",
    ] {
        sql(db, old).await;
    }
    insert_old_account(db, "chef", UserRole::Admin, "", true).await;
    db.initialize_schema().await.unwrap();
    assert_eq!(iam_accounts::migrate(db).await.unwrap(), 1);
    assert!(accounts(db).await["chef"].0.is_super_admin);
}

/// Un droit de l'assistant retire, reste en base, ferait refuser toute modification du compte : l'initialisation l'efface, et lui seul.
#[tokio::test]
async fn rights_of_the_removed_assistant_are_erased_from_an_old_sqlite_file() {
    let database = database().await;
    let db = &database.db;
    insert_old_account(db, "chef", UserRole::Admin, "", true).await;
    let user_id = accounts(db).await["chef"].0.id;
    let row = |pattern: &str| UserPermissionRow {
        user_id,
        pattern: pattern.into(),
        ..Default::default()
    };
    db.context()
        .add_range(&mut [row("assistant.converser"), row(perm::ANTENNE_VOIR)])
        .await
        .unwrap();
    db.initialize_schema().await.unwrap();
    let left = db
        .context()
        .query::<UserPermissionRow>()
        .columns::<String>("`Pattern`")
        .await
        .unwrap();
    assert_eq!(left, [perm::ANTENNE_VOIR]);
}

#[tokio::test]
async fn the_migration_runs_and_an_old_account_gets_its_rules() {
    let Some(maria) = maria() else { return };
    let db = &maria.db;
    db.initialize_schema().await.unwrap();
    insert_old_account(db, "chef", UserRole::Admin, "", true).await;
    insert_old_account(db, "julie", UserRole::Host, "RADIO", true).await;
    assert_eq!(iam_accounts::migrate(db).await.unwrap(), 2);
    let users = accounts(db).await;
    assert!(users["chef"].0.is_super_admin && !users["julie"].0.is_super_admin);
    assert!(users["julie"].1.can(perm::ANTENNE_PILOTER, Some("RADIO")));
    assert!(!users["julie"].1.can(perm::ANTENNE_PILOTER, Some("DEUX")));
    assert_eq!(iam_accounts::migrate(db).await.unwrap(), 0);
    // Une ligne supprimee emporte ses regles, cascade de la base.
    let mut ctx = db.context();
    assert_eq!(
        ctx.query::<UserRow>()
            .filter("`Username` = ?", params!["julie"])
            .delete()
            .await
            .unwrap(),
        1
    );
    assert!(!ctx.query::<UserPermissionRow>().any().await.unwrap());
    maria.drop().await;
}
