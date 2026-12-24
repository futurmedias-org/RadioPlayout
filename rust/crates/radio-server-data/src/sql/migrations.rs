//! Creation et mise a jour du schema.
//!
//! **MariaDB** : les migrations sont celles du C#, une par fichier dans `migrations/mariadb/`, telles qu'EF les ecrit (`dotnet ef migrations script`).
//! Chacune s'inscrit dans `__EFMigrationsHistory` sous le meme identifiant et la meme version de produit : une base suit indifferemment l'un ou l'autre
//! serveur. Comme en C#, celles qui manquent s'appliquent dans l'ordre, la premiere erreur arrete tout, et un identifiant inconnu (serveur plus
//! recent) est ignore. EF Core 8 ne pose aucun verrou entre deux serveurs qui migrent en meme temps : ici non plus, un seul doit migrer a la fois.
//!
//! Pour ajouter une migration : l'ajouter au C#, exporter `dotnet ef migrations script <precedente> <nouvelle>` dans un fichier, et la nommer dans
//! [`MARIADB`]. `migrations/sqlite.sql` est le resultat de `GenerateCreateScript()`.
//!
//! **SQLite** : creation directe du schema quand la base est vide, puis complements pour une base d'une version precedente (la creation ne complete
//! pas un schema existant).

use super::connection::Session;
use crate::db_errors::DbError;
use crate::radio_db_context::{DbProvider, RadioDb};
use crate::sql::connection_string::BackendSettings;
use crate::sync_versions;

macro_rules! mariadb {
    ($($id:literal)*) => {
        /// Migrations MariaDB, dans l'ordre : identifiant et texte.
        pub(crate) const MARIADB: &[(&str, &str)] = &[$( ($id, include_str!(concat!("../../migrations/mariadb/", $id, ".sql"))) ),*];
    };
}

mariadb! {
    "20260920215843_Initial"
    "20260920222350_Playout"
    "20260920230031_Waveform"
    "20260920232429_Cartwall"
    "20260921101743_Scheduling"
    "20260921110158_Events"
    "20260921112632_Encoders"
    "20260921131146_Reporting"
    "20260921134623_Api"
    "20260921162550_CuesExtended"
    "20260921171959_GridRotationLists"
    "20260922154851_MusicSequences"
    "20260922161923_AdCampaigns"
    "20260922163257_RotationPenalties"
    "20260922164900_WeekMask"
    "20260922171819_HourAuditListeners"
    "20260925093728_MetadataMount"
    "20260927144023_PlaylistOrigin"
    "20260929232109_HourScreens"
    "20260930155307_ScreenSlots"
    "20261001181113_VoiceOverlay"
    "20261003180255_AirResume"
    "20261003181631_EncoderSignalSource"
    "20261031163638_Assistant"
    "20261031192039_AssistantConversations"
    "20261102125224_VoiceSlots"
    "20261103154523_SyncVersions"
    "20261105164816_AlertWebhooks"
    "20261105174015_RelayFromMount"
    "20261105203511_PlaylistEntryStationKey"
    "20261106173052_AircheckArchive"
    "20261106193753_UserTotp"
    "20261106202458_Iam"
    "20261107152753_ApiSessions"
    "20261107185554_AsRunRightsSnapshot"
    "20261111143313_LogHourFree"
    "20261112140902_ClockSlotBranches"
    "20261117175303_MediaItemCategories"
    "20261117222902_LogHourLoadedVersion"
    "20261201001754_MediaItemNoMarkers"
    "20261201141225_TrendProposals"
    "20261224204228_RemoveAssistant"
}

/// Schema SQLite d'une base neuve.
pub(crate) const SQLITE_SCHEMA: &str = include_str!("../../migrations/sqlite.sql");

/// Table des webhooks d'alerte sur une base SQLite anterieure a ADR-0053.
const SQLITE_CREATE_ALERT_WEBHOOKS: &str = "CREATE TABLE IF NOT EXISTS \"AlertWebhooks\" (\"Id\" INTEGER NOT NULL CONSTRAINT \"PK_AlertWebhooks\" PRIMARY KEY AUTOINCREMENT, \"Name\" TEXT NOT NULL, \"Url\" TEXT NOT NULL, \
    \"IsEnabled\" INTEGER NOT NULL, \"Stations\" TEXT NOT NULL, \"Events\" TEXT NOT NULL, \"MinSeverity\" INTEGER NOT NULL, \"GroupSeconds\" INTEGER NOT NULL, \
    \"CreatedAtUtc\" TEXT NOT NULL, \"UpdatedAtUtc\" TEXT NOT NULL)";

/// Piges connues du stockage S3 sur une base SQLite anterieure a ADR-0057.
const SQLITE_CREATE_AIRCHECK_ARCHIVE: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS \"AircheckArchive\" (\"Id\" INTEGER NOT NULL CONSTRAINT \"PK_AircheckArchive\" PRIMARY KEY AUTOINCREMENT, \"StationCode\" TEXT NOT NULL, \"LocalDate\" TEXT NOT NULL, \
     \"Hour\" INTEGER NOT NULL, \"SizeBytes\" INTEGER NOT NULL, \"ETag\" TEXT NULL, \"Sha256\" TEXT NULL, \"SourceLastWriteUtc\" TEXT NULL, \"VerifiedAtUtc\" TEXT NULL, \
     \"LocalDeletedAtUtc\" TEXT NULL, \"MissingSinceUtc\" TEXT NULL, \"UpdatedAtUtc\" TEXT NOT NULL)",
    "CREATE UNIQUE INDEX IF NOT EXISTS \"IX_AircheckArchive_StationCode_LocalDate_Hour\" ON \"AircheckArchive\" (\"StationCode\", \"LocalDate\", \"Hour\")",
];

/// Tables de la double authentification sur une base SQLite anterieure a ADR-0056.
const SQLITE_CREATE_TOTP: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS \"UserTotp\" (\"UserId\" INTEGER NOT NULL CONSTRAINT \"PK_UserTotp\" PRIMARY KEY, \"SecretProtected\" TEXT NOT NULL, \"ConfirmedAtUtc\" TEXT NULL, \
     \"LastStep\" INTEGER NOT NULL, \"EnrollNonce\" TEXT NULL, \"CreatedAtUtc\" TEXT NOT NULL, CONSTRAINT \"FK_UserTotp_Users_UserId\" FOREIGN KEY (\"UserId\") REFERENCES \"Users\" (\"Id\") ON DELETE CASCADE)",
    "CREATE TABLE IF NOT EXISTS \"UserRecoveryCodes\" (\"Id\" INTEGER NOT NULL CONSTRAINT \"PK_UserRecoveryCodes\" PRIMARY KEY AUTOINCREMENT, \"UserId\" INTEGER NOT NULL, \"CodeHash\" TEXT NOT NULL, \
     \"UsedAtUtc\" TEXT NULL, CONSTRAINT \"FK_UserRecoveryCodes_Users_UserId\" FOREIGN KEY (\"UserId\") REFERENCES \"Users\" (\"Id\") ON DELETE CASCADE)",
    "CREATE INDEX IF NOT EXISTS \"IX_UserRecoveryCodes_UserId\" ON \"UserRecoveryCodes\" (\"UserId\")",
];

/// Sessions des postes sur une base SQLite anterieure au contrat 1.23.
const SQLITE_CREATE_SESSIONS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS \"ApiSessions\" (\"Id\" TEXT NOT NULL CONSTRAINT \"PK_ApiSessions\" PRIMARY KEY, \"UserId\" INTEGER NOT NULL, \"ClientName\" TEXT NULL, \"CreatedAtUtc\" TEXT NOT NULL, \
     \"LastSeenUtc\" TEXT NOT NULL, \"SecondFactorAtUtc\" TEXT NULL, \"RenewalHash\" TEXT NULL, \"RenewalExpiresUtc\" TEXT NULL, \"PasswordStamp\" TEXT NOT NULL, \"EndedAtUtc\" TEXT NULL, \
     CONSTRAINT \"FK_ApiSessions_Users_UserId\" FOREIGN KEY (\"UserId\") REFERENCES \"Users\" (\"Id\") ON DELETE CASCADE)",
    "CREATE INDEX IF NOT EXISTS \"IX_ApiSessions_UserId\" ON \"ApiSessions\" (\"UserId\")",
];

/// Regles des comptes sur une base SQLite anterieure a ADR-0059.
const SQLITE_CREATE_IAM: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS \"UserPermissions\" (\"Id\" INTEGER NOT NULL CONSTRAINT \"PK_UserPermissions\" PRIMARY KEY AUTOINCREMENT, \"UserId\" INTEGER NOT NULL, \"Pattern\" TEXT NOT NULL, \"Station\" TEXT NOT NULL, \
     \"Deny\" INTEGER NOT NULL, CONSTRAINT \"FK_UserPermissions_Users_UserId\" FOREIGN KEY (\"UserId\") REFERENCES \"Users\" (\"Id\") ON DELETE CASCADE)",
    "CREATE UNIQUE INDEX IF NOT EXISTS \"IX_UserPermissions_UserId_Pattern_Station\" ON \"UserPermissions\" (\"UserId\", \"Pattern\", \"Station\")",
];

/// Cas des creneaux Condition sur une base SQLite anterieure au contrat 1.30 (pendant de la migration ClockSlotBranches).
const SQLITE_CREATE_CLOCK_SLOT_BRANCHES: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS \"ClockSlotBranches\" (\"Id\" INTEGER NOT NULL CONSTRAINT \"PK_ClockSlotBranches\" PRIMARY KEY AUTOINCREMENT, \"ClockSlotId\" INTEGER NOT NULL, \"Position\" INTEGER NOT NULL, \
     \"Label\" TEXT NULL, \"DaysMask\" INTEGER NOT NULL, \"FromMinute\" INTEGER NOT NULL, \"ToMinute\" INTEGER NOT NULL, \"Kind\" INTEGER NULL, \"MediaItemId\" INTEGER NULL, \
     \"Source_CategoryId\" INTEGER NULL, \"Source_VirtualFolderId\" INTEGER NULL, \"Source_YearFrom\" INTEGER NULL, \"Source_YearTo\" INTEGER NULL, \"Source_EnergyMin\" INTEGER NULL, \
     \"Source_EnergyMax\" INTEGER NULL, \"Source_Genre\" TEXT NULL, \"Source_Mood\" TEXT NULL, \
     CONSTRAINT \"FK_ClockSlotBranches_ClockSlots_ClockSlotId\" FOREIGN KEY (\"ClockSlotId\") REFERENCES \"ClockSlots\" (\"Id\") ON DELETE CASCADE)",
    "CREATE INDEX IF NOT EXISTS \"IX_ClockSlotBranches_ClockSlotId_Position\" ON \"ClockSlotBranches\" (\"ClockSlotId\", \"Position\")",
];

/// Categories secondaires sur une base SQLite anterieure au contrat 1.33 (pendant de la migration MediaItemCategories).
const SQLITE_CREATE_MEDIA_ITEM_CATEGORIES: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS \"MediaItemCategories\" (\"MediaItemId\" INTEGER NOT NULL, \"CategoryId\" INTEGER NOT NULL, \"AddedAt\" TEXT NOT NULL, \
     CONSTRAINT \"PK_MediaItemCategories\" PRIMARY KEY (\"MediaItemId\", \"CategoryId\"), \
     CONSTRAINT \"FK_MediaItemCategories_Categories_CategoryId\" FOREIGN KEY (\"CategoryId\") REFERENCES \"Categories\" (\"Id\") ON DELETE CASCADE, \
     CONSTRAINT \"FK_MediaItemCategories_MediaItems_MediaItemId\" FOREIGN KEY (\"MediaItemId\") REFERENCES \"MediaItems\" (\"Id\") ON DELETE CASCADE)",
    "CREATE INDEX IF NOT EXISTS \"IX_MediaItemCategories_CategoryId\" ON \"MediaItemCategories\" (\"CategoryId\")",
];

/// Colonnes facultatives ajoutees depuis la premiere version : table, colonne, definition.
const SQLITE_ADDED_COLUMNS: &[(&str, &str, &str)] = &[
    ("Users", "IsSuperAdmin", "INTEGER NOT NULL DEFAULT 0"),
    ("Users", "IamStamp", "TEXT NULL"),
    ("EncoderProfiles", "RelayFromMount", "TEXT NULL"),
    ("AsRun", "Author", "TEXT NULL"),
    ("AsRun", "Composer", "TEXT NULL"),
    ("AsRun", "Publisher", "TEXT NULL"),
    ("AsRun", "Label", "TEXT NULL"),
    ("AsRun", "Isrc", "TEXT NULL"),
    ("AsRun", "ItemDurationMs", "INTEGER NULL"),
    // Migration LogHourFree (heure libre).
    ("LogHours", "IsFree", "INTEGER NOT NULL DEFAULT 0"),
    // Migration LogHourLoadedVersion (recharger l'heure).
    ("LogHours", "LoadedVersion", "INTEGER NULL"),
    ("LogHours", "DroppedEntryIds", "TEXT NULL"),
    // Migration MediaItemNoMarkers (marqueur « aucun »).
    ("MediaItems", "NoIntro", "INTEGER NOT NULL DEFAULT 0"),
    ("MediaItems", "NoOutro", "INTEGER NOT NULL DEFAULT 0"),
    ("MediaItems", "NoSegue", "INTEGER NOT NULL DEFAULT 0"),
];

/// Cree le schema : migrations sur MariaDB, creation directe et complements sur SQLite.
pub(crate) async fn initialize_schema(db: &RadioDb) -> Result<(), DbError> {
    if db.is_guarded() {
        return Err(DbError::ReadOnly("schema".into()));
    }
    match db.provider() {
        DbProvider::MariaDb => migrate(db).await,
        DbProvider::Sqlite => initialize_sqlite(&mut *db.pool().acquire().await?).await,
    }
}

// ------------------------------------------------------------------ MariaDB

/// Identifiants connus de ce serveur, dans l'ordre.
pub fn known_migrations() -> impl Iterator<Item = &'static str> {
    MARIADB.iter().map(|(id, _)| *id)
}

/// Migrations inscrites dans la base ; aucune sur une base neuve, pas encore creee ou SQLite.
pub async fn applied_migrations(db: &RadioDb) -> Result<Vec<String>, DbError> {
    match db.pool().acquire().await {
        Ok(mut session) => applied(&mut session).await,
        Err(error) if error.mysql_code() == Some(UNKNOWN_DATABASE) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Migrations de ce serveur que la base n'a pas encore.
pub async fn pending_migrations(db: &RadioDb) -> Result<Vec<&'static str>, DbError> {
    let applied = applied_migrations(db).await?;
    Ok(known_migrations().filter(|id| !applied.iter().any(|a| a == id)).collect())
}

async fn applied(session: &mut Session) -> Result<Vec<String>, DbError> {
    if !session.is_mysql() {
        return Ok(Vec::new());
    }
    let exists = "SELECT 1 FROM information_schema.tables WHERE table_schema = DATABASE() AND table_name = '__EFMigrationsHistory'";
    if session.fetch(exists, &[]).await?.is_empty() {
        return Ok(Vec::new());
    }
    let rows = session
        .fetch("SELECT `MigrationId` FROM `__EFMigrationsHistory` ORDER BY `MigrationId`", &[])
        .await?;
    rows.iter().map(|r| r.get(0)).collect()
}

/// `Unknown database`.
const UNKNOWN_DATABASE: u16 = 1049;

async fn migrate(db: &RadioDb) -> Result<(), DbError> {
    let mut session = match db.pool().acquire().await {
        Err(error) if error.mysql_code() == Some(UNKNOWN_DATABASE) => {
            create_database(db).await?;
            db.pool().acquire().await?
        }
        session => session?,
    };
    // Sans effet si elle existe : la premiere migration la cree aussi, une base sans migration la recoit comme en C#.
    session
        .raw("CREATE TABLE IF NOT EXISTS `__EFMigrationsHistory` (`MigrationId` varchar(150) CHARACTER SET utf8mb4 NOT NULL, `ProductVersion` varchar(32) CHARACTER SET utf8mb4 NOT NULL, CONSTRAINT `PK___EFMigrationsHistory` PRIMARY KEY (`MigrationId`)) CHARACTER SET=utf8mb4")
        .await?;
    let applied = applied(&mut session).await?;
    for (id, script) in MARIADB.iter().filter(|(id, _)| !applied.iter().any(|a| a == id)) {
        tracing::info!("Base : migration {id}");
        // Une erreur laisse la transaction de la migration ouverte : la connexion ne doit pas resservir.
        session.in_transaction = true;
        for statement in statements(script) {
            session.raw(statement).await?;
        }
        session.in_transaction = false;
    }
    Ok(())
}

async fn create_database(db: &RadioDb) -> Result<(), DbError> {
    let settings = &db.pool().settings;
    let BackendSettings::MySql { database, .. } = &settings.backend else {
        return Ok(());
    };
    let mut session = Session::open(settings, None, false).await?;
    session.raw(&format!("CREATE DATABASE `{}`", database.replace('`', "``"))).await
}

/// Instructions d'un script, avec les changements de delimiteur du client `mariadb` (`DELIMITER //`), que le serveur ne connait pas.
fn statements(script: &str) -> Vec<&str> {
    let (mut result, mut delimiter, mut start, mut position) = (Vec::new(), ";", 0, 0);
    for line in script.split_inclusive('\n') {
        let end = position + line.len();
        let text = line.trim_end();
        if let Some(new) = text.strip_prefix("DELIMITER ") {
            delimiter = new.trim();
            start = end;
        } else if text.ends_with(delimiter) {
            let statement = script[start..position + text.len() - delimiter.len()].trim();
            if !statement.is_empty() {
                result.push(statement);
            }
            start = end;
        }
        position = end;
    }
    let rest = script[start..].trim();
    if !rest.is_empty() {
        result.push(rest);
    }
    result
}

// ------------------------------------------------------------------ SQLite

async fn initialize_sqlite(session: &mut Session) -> Result<(), DbError> {
    let tables: i64 = scalar(
        session,
        "SELECT COUNT(*) FROM \"sqlite_master\" WHERE \"type\" = 'table' AND \"rootpage\" IS NOT NULL",
    )
    .await?;
    if tables == 0 {
        in_transaction(session, &statements(SQLITE_SCHEMA)).await?;
    }
    session.raw(sync_versions::SQLITE_CREATE_TABLE).await?;
    session.raw(SQLITE_CREATE_ALERT_WEBHOOKS).await?;
    for statement in [SQLITE_CREATE_AIRCHECK_ARCHIVE, SQLITE_CREATE_TOTP, SQLITE_CREATE_IAM].concat() {
        session.raw(statement).await?;
    }
    // Migration RemoveAssistant.
    session
        .raw("DELETE FROM \"UserPermissions\" WHERE \"Pattern\" LIKE 'assistant.%'")
        .await?;
    for statement in [
        SQLITE_CREATE_SESSIONS,
        SQLITE_CREATE_CLOCK_SLOT_BRANCHES,
        SQLITE_CREATE_MEDIA_ITEM_CATEGORIES,
    ]
    .concat()
    {
        session.raw(statement).await?;
    }
    for (table, column, definition) in SQLITE_ADDED_COLUMNS {
        let present: i64 = scalar(
            session,
            &format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = '{column}'"),
        )
        .await?;
        if present == 0 {
            session
                .raw(&format!("ALTER TABLE \"{table}\" ADD COLUMN \"{column}\" {definition}"))
                .await?;
        }
    }
    rekey_sqlite_playlist(session).await
}

/// Pendant SQLite de la migration PlaylistEntryStationKey : SQLite ne change pas la cle d'une table, elle se recopie, lignes et index compris, sous la
/// forme qu'aurait une base neuve. Sans effet sur une table deja a jour.
async fn rekey_sqlite_playlist(session: &mut Session) -> Result<(), DbError> {
    const TABLE: &str = "PlaylistEntries";
    let key: i64 = scalar(session, &format!("SELECT COUNT(*) FROM pragma_table_info('{TABLE}') WHERE pk > 0")).await?;
    if key != 1 {
        return Ok(());
    }
    let columns: Vec<String> = session
        .fetch(&format!("SELECT name FROM pragma_table_info('{TABLE}')"), &[])
        .await?
        .iter()
        .map(|r| r.get::<String>(0).map(|name| format!("\"{name}\"")))
        .collect::<Result<_, _>>()?;
    let columns = columns.join(", ");
    let schema = statements(SQLITE_SCHEMA);
    let create = schema.iter().filter(|s| s.contains(&format!("CREATE TABLE \"{TABLE}\""))).copied();
    // Les index gardent leur nom sur l'ancienne table jusqu'a sa suppression : ils se recreent apres.
    let indexes = schema.iter().filter(|s| s.contains(&format!("ON \"{TABLE}\""))).copied();
    let rename = format!("ALTER TABLE \"{TABLE}\" RENAME TO \"{TABLE}_ancienne\"");
    let copy = format!("INSERT INTO \"{TABLE}\" ({columns}) SELECT {columns} FROM \"{TABLE}_ancienne\"");
    let drop = format!("DROP TABLE \"{TABLE}_ancienne\"");
    let steps: Vec<&str> = [rename.as_str()]
        .into_iter()
        .chain(create)
        .chain([copy.as_str(), drop.as_str()])
        .chain(indexes)
        .collect();
    in_transaction(session, &steps).await
}

async fn in_transaction(session: &mut Session, statements: &[&str]) -> Result<(), DbError> {
    session.begin().await?;
    for statement in statements {
        if let Err(error) = session.raw(statement).await {
            session.rollback().await;
            return Err(error);
        }
    }
    session.commit().await
}

async fn scalar(session: &mut Session, sql: &str) -> Result<i64, DbError> {
    session.fetch(sql, &[]).await?.first().map_or(Ok(0), |r| r.get(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_migration_file_is_listed_and_registers_itself() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/migrations/mariadb");
        let mut files: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap().replace(".sql", ""))
            .collect();
        files.sort();
        assert_eq!(files, known_migrations().collect::<Vec<_>>());
        for (id, script) in MARIADB {
            let steps = statements(script);
            assert_eq!(steps.last(), Some(&"COMMIT"), "{id}");
            assert!(steps.iter().any(|s| s.contains(&format!("VALUES ('{id}', '8.0.33')"))), "{id}");
        }
    }

    #[test]
    fn a_stored_procedure_stays_whole() {
        let script =
            "START TRANSACTION;\n\nDELIMITER //\nCREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND //\nDELIMITER ;\n\nCALL p();\nCOMMIT;\n";
        assert_eq!(
            statements(script),
            [
                "START TRANSACTION",
                "CREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND",
                "CALL p()",
                "COMMIT"
            ]
        );
    }
}
