//! La base du serveur C# et celle du serveur Rust sont la meme : schema, lignes ecrites par l'un et relues par l'autre.
//!
//! References, dans `golden/`, produites par le C# (EF Core, sur SQLite et sur MariaDB 11.8) : `*_schema.txt` (schema cree par ses migrations ou par
//! `EnsureCreated`), `*_data.sql` (trois lignes par table ecrites par ses entites : valeurs par defaut, tout rempli, valeurs limites) et `*_rows.txt` (ces
//! lignes relues par EF, en texte). Les deux premiers se refont avec `regenerate_references`.

mod common;

use std::fmt::Write;

use common::{TestDatabase, maria};
use radio_server_data::*;

/// Toutes les entites, les parents avant leurs lignes filles.
macro_rules! entities {
    ($visit:ident) => {
        $visit!(
            Station UserRow UserTotpRow UserRecoveryCodeRow UserPermissionRow ApiSessionRow Category CategoryRule VirtualFolder ScanRoot ScanRun
            MediaItem VirtualFolderItem MediaItemCategory AdCampaign AdCampaignSlot Clock ClockSlot ClockSlotBranch GridAssignment GridException
            MusicTemplate MusicTemplateSlot LogHourRow LogEntryRow LogList RotationRules PlaylistEntryRow AsRunEntry AirLock IncidentRow AuditRow
            CartwallLayoutRow EncoderProfileRow NowPlayingSettingsRow EventRow ActionListRow TriggerBindingRow ServerSettingRow AlertWebhookRow
            AircheckArchiveRow SyncVersionRow
        )
    };
}

fn real(v: f64) -> String {
    // Le format « R » de .NET : exposant sur deux chiffres au moins.
    let text = format!("{v:e}");
    let (mantissa, exponent) = text.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    if v != 0.0 && !(-5..15).contains(&exponent) {
        format!("{mantissa}E{}{:02}", if exponent < 0 { '-' } else { '+' }, exponent.abs())
    } else {
        format!("{v}")
    }
}

/// Une valeur, dans l'ecriture des fichiers `*_rows.txt`.
fn text(value: &Value, mysql: bool) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(v) => v.to_string(),
        Value::Int(v) => v.to_string(),
        // Le protocole texte de MariaDB, celui du C#, ne donne que six chiffres d'un `float` ; le Rust lit la valeur exacte. La reference est celle du C#.
        Value::Float(v) if mysql => real(f64::from(format!("{v:.5e}").parse::<f32>().unwrap())),
        Value::Float(v) => real(f64::from(*v)),
        Value::Double(v) => real(*v),
        Value::Text(v) => format!("\"{v}\""),
        Value::Bytes(v) => format!("x{}", v.iter().map(|b| format!("{b:02X}")).collect::<String>()),
        Value::DateTime(v) => {
            let ticks = v.ticks() % 10_000_000;
            format!("{}.{ticks:07}", v.naive().format("%Y-%m-%dT%H:%M:%S"))
        }
        Value::Date(v) => v.format("%Y-%m-%d").to_string(),
        Value::Guid(v) => v.hyphenated().to_string(),
        Value::List(_) => unreachable!(),
    }
}

async fn describe<T: Entity>(db: &RadioDb) -> (String, String) {
    let mut lines: Vec<String> = Vec::new();
    for row in db.context().query::<T>().to_list().await.unwrap() {
        let mut columns: Vec<(&str, String)> = T::columns()
            .iter()
            .copied()
            .zip(row.values().iter().map(|v| text(v, db.is_mysql())))
            .collect();
        columns.sort();
        lines.push(columns.iter().map(|(c, v)| format!("  {c} = {v}\n")).collect());
    }
    lines.sort();
    let mut out = format!("[{}] cle={}\n", T::TABLE, T::KEY.join(","));
    for line in lines {
        writeln!(out, "{line}  --").unwrap();
    }
    (T::TABLE.to_owned(), out)
}

async fn read_all(db: &RadioDb) -> String {
    let mut tables = Vec::new();
    macro_rules! visit {
        ($($entity:ident)*) => { $( tables.push(describe::<$entity>(db).await); )* };
    }
    entities!(visit);
    tables.sort();
    tables.into_iter().map(|(_, text)| text).collect()
}

/// Relit chaque table et la reecrit dans une autre base, comme le ferait le serveur.
async fn copy_all(from: &RadioDb, to: &RadioDb) {
    macro_rules! visit {
        ($($entity:ident)*) => { $(
            let mut rows = from.context().query::<$entity>().to_list().await.unwrap();
            without_children(&mut rows);
            to.context().add_range(&mut rows).await.unwrap();
        )* };
    }
    entities!(visit);
    // Versions incrementees par la copie elle-meme.
    to.context()
        .query::<SyncVersionRow>()
        .filter("`Domain` NOT LIKE 'cle-%'", params![])
        .delete()
        .await
        .unwrap();
}

/// Les cas d'un creneau sont toujours lus avec lui ; ici, leur table se copie a part.
fn without_children<T: Entity>(rows: &mut [T]) {
    for row in rows {
        if let Some(slot) = (row as &mut dyn std::any::Any).downcast_mut::<ClockSlot>() {
            slot.branches.clear();
        }
    }
}

// ------------------------------------------------------------------ textes de reference

async fn schema(db: &RadioDb) -> String {
    let mut ctx = db.context();
    if !db.is_mysql() {
        let sql = "SELECT type || ' ' || name || ' sur ' || tbl_name || char(10) || COALESCE(sql, '') || char(10) FROM sqlite_master ORDER BY type, name";
        return ctx.rows::<String>(sql, &[]).await.unwrap().concat();
    }
    // Le classement par defaut (collation) est celui du serveur, il n'est pas compare ; les cles etrangeres et les index sont lus ligne a ligne.
    let sections = [
        "SELECT CONCAT_WS(' ', 'table', TABLE_NAME, ENGINE) FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() ORDER BY BINARY TABLE_NAME",
        "SELECT CONCAT_WS(' ', 'colonne', TABLE_NAME, ORDINAL_POSITION, COLUMN_NAME, COLUMN_TYPE, IF(IS_NULLABLE = 'YES', 'NULL', 'NOT NULL'), \
         CONCAT('defaut=', COALESCE(COLUMN_DEFAULT, 'aucun')), CONCAT('extra=', EXTRA), CONCAT('jeu=', COALESCE(CHARACTER_SET_NAME, '-'))) \
         FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = DATABASE() ORDER BY BINARY TABLE_NAME, ORDINAL_POSITION",
        "SELECT CONCAT_WS(' ', 'index', TABLE_NAME, INDEX_NAME, IF(NON_UNIQUE, 'multiple', 'unique'), SEQ_IN_INDEX, COLUMN_NAME, INDEX_TYPE, COALESCE(SUB_PART, 'entier')) \
         FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = DATABASE() ORDER BY BINARY TABLE_NAME, BINARY INDEX_NAME, SEQ_IN_INDEX",
        "SELECT CONCAT_WS(' ', 'cle', k.TABLE_NAME, k.CONSTRAINT_NAME, k.ORDINAL_POSITION, k.COLUMN_NAME, k.REFERENCED_TABLE_NAME, k.REFERENCED_COLUMN_NAME, \
         'UPDATE', r.UPDATE_RULE, 'DELETE', r.DELETE_RULE) FROM information_schema.KEY_COLUMN_USAGE k JOIN information_schema.REFERENTIAL_CONSTRAINTS r \
         ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME AND r.TABLE_NAME = k.TABLE_NAME \
         WHERE k.TABLE_SCHEMA = DATABASE() ORDER BY BINARY k.TABLE_NAME, BINARY k.CONSTRAINT_NAME, k.ORDINAL_POSITION",
        "SELECT CONCAT_WS(' ', 'migration', MigrationId, ProductVersion) FROM `__EFMigrationsHistory` ORDER BY MigrationId",
        "SELECT CONCAT_WS(' ', 'procedure', ROUTINE_NAME) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = DATABASE() ORDER BY ROUTINE_NAME",
    ];
    let mut out = String::new();
    for sql in sections {
        for line in ctx.rows::<String>(sql, &[]).await.unwrap() {
            writeln!(out, "{line}").unwrap();
        }
    }
    out
}

/// Contenu de la base tel que stocke, une instruction INSERT par ligne : c'est la base, et non l'application, qui ecrit les valeurs.
async fn data(db: &RadioDb) -> String {
    let mut ctx = db.context();
    let tables: Vec<String> = if db.is_mysql() {
        ctx.rows("SELECT TABLE_NAME FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME <> '__EFMigrationsHistory' ORDER BY BINARY TABLE_NAME", &[]).await
    } else {
        ctx.rows("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name", &[]).await
    }
    .unwrap();
    let mut out = String::new();
    for table in tables {
        let columns: Vec<(String, String)> = if db.is_mysql() {
            let sql = "SELECT COLUMN_NAME, DATA_TYPE FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION";
            ctx.rows(sql, &params![&table]).await.unwrap()
        } else {
            ctx.rows("SELECT name, type FROM pragma_table_info(?)", &params![&table])
                .await
                .unwrap()
        };
        let quoted = columns.iter().map(|(name, kind)| match kind.as_str() {
            _ if !db.is_mysql() => format!("quote(`{name}`)"),
            "float" => format!("COALESCE(CAST(CAST(`{name}` AS DOUBLE) AS CHAR), 'NULL')"),
            "longblob" => format!("COALESCE(CONCAT('x''', HEX(`{name}`), ''''), 'NULL')"),
            "int" | "bigint" | "tinyint" | "double" => format!("COALESCE(CAST(`{name}` AS CHAR), 'NULL')"),
            _ => format!("QUOTE(CAST(`{name}` AS CHAR))"),
        });
        let quoted: Vec<String> = quoted.collect();
        let row = if db.is_mysql() {
            format!("CONCAT_WS(', ', {})", quoted.join(", "))
        } else {
            quoted.join(" || ', ' || ")
        };
        let names = columns.iter().map(|(name, _)| format!("`{name}`")).collect::<Vec<_>>().join(", ");
        for values in ctx
            .rows::<String>(&format!("SELECT {row} FROM `{table}` ORDER BY 1"), &[])
            .await
            .unwrap()
        {
            writeln!(out, "INSERT INTO `{table}` ({names}) VALUES ({values});").unwrap();
        }
    }
    out
}

/// Rejoue un fichier `*_data.sql`.
async fn load(db: &RadioDb, script: &str) {
    let mut ctx = db.context();
    transaction!(ctx, {
        ctx.execute(
            if ctx.is_mysql() {
                "SET FOREIGN_KEY_CHECKS = 0"
            } else {
                "PRAGMA defer_foreign_keys = ON"
            },
            &[],
        )
        .await?;
        for statement in script.lines() {
            ctx.execute(statement.trim_end_matches(';'), &[]).await?;
        }
        if ctx.is_mysql() {
            ctx.execute("SET FOREIGN_KEY_CHECKS = 1", &[]).await?;
        }
        Ok::<_, DbError>(())
    })
    .unwrap();
}

/// La premiere ligne qui differe, plutot que deux fichiers entiers.
#[track_caller]
fn assert_same(read: &str, reference: &str, what: &str) {
    for (i, (a, b)) in read.lines().zip(reference.lines()).enumerate() {
        assert_eq!(a, b, "{what}, ligne {}", i + 1);
    }
    assert_eq!(read.lines().count(), reference.lines().count(), "{what} : nombre de lignes");
}

// ------------------------------------------------------------------ tests

const SQLITE_SCHEMA: &str = include_str!("golden/sqlite_schema.txt");
const SQLITE_DATA: &str = include_str!("golden/sqlite_data.sql");
const SQLITE_ROWS: &str = include_str!("golden/sqlite_rows.txt");
const MARIADB_SCHEMA: &str = include_str!("golden/mariadb_schema.txt");
const MARIADB_DATA: &str = include_str!("golden/mariadb_data.sql");
const MARIADB_ROWS: &str = include_str!("golden/mariadb_rows.txt");

#[tokio::test]
async fn the_sqlite_schema_is_the_one_the_csharp_creates() {
    let database = TestDatabase::new().await;
    assert_same(&schema(&database.db).await, SQLITE_SCHEMA, "schema SQLite");
    // Idempotent.
    database.db.initialize_schema().await.unwrap();
    assert_same(&schema(&database.db).await, SQLITE_SCHEMA, "schema SQLite");
}

async fn round_trip(source: &RadioDb, copy: &RadioDb, data_file: &str, rows_file: &str) {
    load(source, data_file).await;
    assert_same(&data(source).await, data_file, "donnees rejouees");
    // Ecrit par le C#, lu par le Rust.
    assert_same(&read_all(source).await, rows_file, "lignes lues");
    // Ecrit par le Rust : la base contient exactement ce que le C# y avait mis.
    copy_all(source, copy).await;
    assert_same(&data(copy).await, data_file, "lignes ecrites");
}

#[tokio::test]
async fn rows_written_by_the_csharp_are_read_and_written_back_identically_on_sqlite() {
    let (source, copy) = (TestDatabase::new().await, TestDatabase::new().await);
    round_trip(&source.db, &copy.db, SQLITE_DATA, SQLITE_ROWS).await;
}

#[tokio::test]
async fn schema_matches_the_model_after_migration() {
    let Some(database) = maria() else { return };
    database.db.initialize_schema().await.unwrap();
    assert_same(&schema(&database.db).await, MARIADB_SCHEMA, "schema MariaDB");
    database.drop().await;
}

#[tokio::test]
async fn rows_written_by_the_csharp_are_read_and_written_back_identically_on_mariadb() {
    let (Some(source), Some(copy)) = (maria(), maria()) else { return };
    source.db.initialize_schema().await.unwrap();
    copy.db.initialize_schema().await.unwrap();
    round_trip(&source.db, &copy.db, MARIADB_DATA, MARIADB_ROWS).await;
    source.drop().await;
    copy.drop().await;
}

/// Refait `*_schema.txt` et `*_data.sql` depuis des bases creees et remplies par le C#, donnees par leurs chaines de connexion.
#[tokio::test]
#[ignore = "demande des bases du serveur C# : RADIO_GOLDEN_SQLITE, RADIO_GOLDEN_MARIADB"]
async fn regenerate_references() {
    for (variable, provider, name) in [
        ("RADIO_GOLDEN_SQLITE", DbProvider::Sqlite, "sqlite"),
        ("RADIO_GOLDEN_MARIADB", DbProvider::MariaDb, "mariadb"),
    ] {
        let db = RadioDb::open(provider, &std::env::var(variable).expect(variable)).unwrap();
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");
        std::fs::write(format!("{folder}/{name}_schema.txt"), schema(&db).await).unwrap();
        std::fs::write(format!("{folder}/{name}_data.sql"), data(&db).await).unwrap();
    }
}

/// Ecrit une base par le Rust, a relire par le C# : `RADIO_WRITE_SQLITE` ou `RADIO_WRITE_MARIADB` donne la base, vide.
#[tokio::test]
#[ignore = "ecrit une base que le serveur C# doit relire : RADIO_WRITE_SQLITE, RADIO_WRITE_MARIADB"]
async fn write_databases_for_the_csharp() {
    let source = TestDatabase::new().await;
    load(&source.db, SQLITE_DATA).await;
    for (variable, provider) in [
        ("RADIO_WRITE_SQLITE", DbProvider::Sqlite),
        ("RADIO_WRITE_MARIADB", DbProvider::MariaDb),
    ] {
        let db = RadioDb::open(provider, &std::env::var(variable).expect(variable)).unwrap();
        db.initialize_schema().await.unwrap();
        copy_all(&source.db, &db).await;
        db.close().await;
    }
}
