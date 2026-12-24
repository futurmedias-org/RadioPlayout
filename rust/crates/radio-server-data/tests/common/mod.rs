//! Bases jetables des tests : un fichier SQLite par test, et une base MariaDB par test quand `RADIO_TEST_MARIADB` donne un serveur.
#![allow(dead_code)]

use std::path::PathBuf;

use radio_server_data::{Category, DbProvider, MediaItem, RadioDb, Station, hash_path, normalize_search_text, params};
use uuid::Uuid;

/// Base SQLite d'un test (`TestDatabase` du C#), effacee a la fin.
pub struct TestDatabase {
    file: PathBuf,
    pub connection_string: String,
    pub db: RadioDb,
}

impl TestDatabase {
    /// Base vide, sans schema.
    pub fn empty() -> Self {
        let file = std::env::temp_dir().join(format!("radio-test-db-{}.db", Uuid::new_v4().simple()));
        let connection_string = format!("Data Source={}", file.display());
        let db = RadioDb::open(DbProvider::Sqlite, &connection_string).unwrap();
        Self {
            file,
            connection_string,
            db,
        }
    }

    pub async fn new() -> Self {
        let database = Self::empty();
        database.db.initialize_schema().await.unwrap();
        database
    }
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let mut file = self.file.clone().into_os_string();
            file.push(suffix);
            let _ = std::fs::remove_file(file);
        }
    }
}

/// Base MariaDB propre a un test ; elle reste si le test echoue.
pub struct MariaDatabase {
    name: String,
    pub db: RadioDb,
}

/// `None` sans `RADIO_TEST_MARIADB` (chaine de connexion du C#) : le test s'arrete la.
pub fn maria() -> Option<MariaDatabase> {
    let Some(server) = std::env::var("RADIO_TEST_MARIADB").ok().filter(|s| !s.is_empty()) else {
        eprintln!("test MariaDB ignore : RADIO_TEST_MARIADB est absente (chaine de connexion d'un serveur jetable)");
        return None;
    };
    let name = format!("radio_rust_{}", Uuid::new_v4().simple());
    let db = RadioDb::open(DbProvider::MariaDb, &format!("{server};Database={name}")).unwrap();
    Some(MariaDatabase { name, db })
}

impl MariaDatabase {
    pub async fn drop(self) {
        self.db
            .context()
            .execute(&format!("DROP DATABASE `{}`", self.name), &[])
            .await
            .unwrap();
    }
}

pub async fn add_station(db: &RadioDb, code: &str) -> i32 {
    let mut station = Station {
        code: code.into(),
        name: code.into(),
        ..Default::default()
    };
    db.context().add(&mut station).await.unwrap();
    station.id
}

pub async fn add_category(db: &RadioDb, station_id: i32, code: &str) -> i32 {
    let mut category = Category {
        station_id,
        code: code.into(),
        name: code.into(),
        ..Default::default()
    };
    db.context().add(&mut category).await.unwrap();
    category.id
}

pub fn item(station_id: i32, artist: &str, title: &str, path: &str) -> MediaItem {
    MediaItem {
        station_id,
        artist: artist.into(),
        title: title.into(),
        file_path: path.into(),
        file_path_hash: hash_path(path),
        duration_ms: 180_000,
        search_text: normalize_search_text(&[Some(artist), Some(title)]),
        ..Default::default()
    }
}

/// Execute une instruction sans parametre.
pub async fn sql(db: &RadioDb, sql: &str) {
    db.context().execute(sql, &params![]).await.unwrap();
}
