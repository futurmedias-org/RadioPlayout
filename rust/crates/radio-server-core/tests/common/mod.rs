//! Bases, dossiers et faux services jetables des tests.
#![allow(dead_code)]

pub mod fake_s3;
pub mod http;
pub mod log;
pub mod playout;

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use chrono::TimeDelta;
use radio_contracts::DateTime;
use radio_server_core::CoreError;
use radio_server_core::security::ServerSecretBox;
use radio_server_data::{Category, DbProvider, MediaItem, RadioDb, Station, hash_path, normalize_search_text, params};
use uuid::Uuid;

/// Dossier efface a la fin du test.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("radio-{name}-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join(&self, name: impl AsRef<Path>) -> PathBuf {
        self.0.join(name)
    }

    pub fn text(&self) -> String {
        self.0.to_str().unwrap().to_owned()
    }

    /// Cree le fichier et ses dossiers.
    pub fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    /// Noms des fichiers du dossier, tries.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Base SQLite d'un test (`TestDatabase` du C#), effacee a la fin.
pub struct TestDatabase {
    _dir: TempDir,
    pub db: RadioDb,
}

impl TestDatabase {
    pub async fn new() -> Self {
        let dir = TempDir::new("test-db");
        let db = RadioDb::open(DbProvider::Sqlite, &format!("Data Source={}", dir.join("radio.db").display())).unwrap();
        db.initialize_schema().await.unwrap();
        TestDatabase { _dir: dir, db }
    }
}

/// Base MariaDB propre a un test ; elle reste si le test echoue.
pub struct MariaDatabase {
    name: String,
    pub connection_string: String,
    pub db: RadioDb,
}

/// `None` sans `RADIO_TEST_MARIADB` (chaine de connexion du C#) : le test s'arrete la.
pub async fn maria() -> Option<MariaDatabase> {
    let Some(server) = std::env::var("RADIO_TEST_MARIADB").ok().filter(|s| !s.is_empty()) else {
        eprintln!("test MariaDB ignore : RADIO_TEST_MARIADB est absente (chaine de connexion d'un serveur jetable)");
        return None;
    };
    let name = format!("radio_core_{}", Uuid::new_v4().simple());
    let connection_string = format!("{server};Database={name}");
    let db = RadioDb::open(DbProvider::MariaDb, &connection_string).unwrap();
    db.initialize_schema().await.unwrap();
    Some(MariaDatabase {
        name,
        connection_string,
        db,
    })
}

impl MariaDatabase {
    pub async fn drop(self) {
        sql(&self.db, &format!("DROP DATABASE `{}`", self.name)).await;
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

/// Horloge que le test avance.
#[derive(Clone)]
pub struct Clock(Arc<Mutex<DateTime>>);

impl Clock {
    pub fn at(now: DateTime) -> Self {
        Clock(Arc::new(Mutex::new(now)))
    }

    pub fn now(&self) -> DateTime {
        *self.0.lock().unwrap()
    }

    pub fn advance(&self, by: TimeDelta) {
        let mut now = self.0.lock().unwrap();
        *now = *now + by;
    }

    pub fn reader(&self) -> Arc<dyn Fn() -> DateTime + Send + Sync> {
        let clock = self.clone();
        Arc::new(move || clock.now())
    }
}

/// Cle de chiffrement au hasard.
pub fn secret_box() -> Arc<ServerSecretBox> {
    let key = [*Uuid::new_v4().as_bytes(), *Uuid::new_v4().as_bytes()].concat();
    secret_box_from(&key)
}

pub fn secret_box_from(key: &[u8]) -> Arc<ServerSecretBox> {
    Arc::new(ServerSecretBox::from_key(key))
}

/// Date de modification d'un fichier.
pub fn touch(path: &Path, at: DateTime) {
    let at = std::time::SystemTime::from(at.to_utc());
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(at).unwrap();
}

/// Un fichier de reference ecrit par la version C# (`rust/tools/reference-server-core`) : « clé = valeur » par ligne ; `None` : « <null> ».
pub fn golden(file: &str) -> Vec<(String, Option<String>)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(file);
    let text = std::fs::read_to_string(path).unwrap();
    let line = |line: &str| {
        let (key, value) = line.split_once(" = ").unwrap_or_else(|| (line.strip_suffix(" =").unwrap(), ""));
        (unescape(key), (value != "<null>").then(|| unescape(value)))
    };
    text.lines().map(line).collect()
}

/// L'echappement du programme de reference.
fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next().unwrap() {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'x' => {
                    let code: String = chars.by_ref().take(2).collect();
                    char::from(u8::from_str_radix(&code, 16).unwrap())
                }
                other => other,
            },
            c => c,
        });
    }
    out
}

/// Compare ce qu'on obtient aux lignes de reference, et montre toutes les differences.
#[track_caller]
pub fn assert_golden(expected: &[(String, Option<String>)], got: &[(String, Option<String>)]) {
    let mut differences = String::new();
    for i in 0..expected.len().max(got.len()) {
        if expected.get(i) != got.get(i) {
            differences += &format!("ligne {}\n  C#   : {:?}\n  Rust : {:?}\n", i + 1, expected.get(i), got.get(i));
        }
    }
    assert!(differences.is_empty(), "{differences}");
}

/// Toutes les tables, une ligne par enregistrement, comme SQLite les ecrit (`quote`) et comme le programme de reference les note.
pub async fn dump(db: &RadioDb, clean: impl Fn(&str) -> String) -> Vec<(String, Option<String>)> {
    let mut db = db.context();
    let mut lines = Vec::new();
    let tables = r"SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite%' AND name NOT LIKE '\_\_EF%' ESCAPE '\' ORDER BY name";
    let tables: Vec<String> = db.rows(tables, &params![]).await.unwrap();
    for table in tables {
        let columns = format!("SELECT name FROM pragma_table_info('{table}') ORDER BY name");
        let columns: Vec<String> = db.rows(&columns, &params![]).await.unwrap();
        let row: Vec<_> = columns.iter().map(|c| format!("'{c}=' || quote(\"{c}\")")).collect();
        let sql = format!("SELECT {} FROM \"{table}\" ORDER BY rowid", row.join(" || ', ' || "));
        let rows: Vec<String> = db.rows(&sql, &params![]).await.unwrap();
        lines.push((format!("table {table}"), Some(rows.len().to_string())));
        let numbered = rows.iter().enumerate();
        lines.extend(numbered.map(|(i, row)| (format!("table {table} {}", i + 1), Some(clean(row)))));
    }
    lines
}

/// L'instant de l'execution, a une heure pres, devient « <maintenant> » ; les autres dates restent.
pub fn clean_now(text: &str) -> String {
    static INSTANTS: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(\d{4}-\d\d-\d\d)[T ](\d\d:\d\d:\d\d)(\.\d+)?Z?").unwrap());
    let now = DateTime::utc_now().naive();
    let clean = |found: &regex::Captures<'_>| {
        let at = chrono::NaiveDateTime::parse_from_str(&format!("{} {}", &found[1], &found[2]), "%Y-%m-%d %H:%M:%S").unwrap();
        match (at - now).num_minutes().abs() < 60 {
            true => "<maintenant>".to_owned(),
            false => found[0].to_owned(),
        }
    };
    INSTANTS.replace_all(text, clean).into_owned()
}

/// `Awaiting(…).Should().ThrowAsync<InvalidOperationException>()` : le texte du refus.
#[track_caller]
pub fn refused<T>(result: radio_server_core::Result<T>) -> String {
    match result {
        Err(CoreError::InvalidOperation(text)) => text,
        Err(other) => panic!("InvalidOperation attendue, recu {other:?}"),
        Ok(_) => panic!("InvalidOperation attendue"),
    }
}

/// `Awaiting(…).Should().ThrowAsync<ArgumentException>()` : le texte du refus.
#[track_caller]
pub fn invalid<T>(result: radio_server_core::Result<T>) -> String {
    match result {
        Err(CoreError::Argument(text)) => text,
        Err(other) => panic!("Argument attendue, recu {other:?}"),
        Ok(_) => panic!("Argument attendue"),
    }
}

/// `Awaiting(…).Should().ThrowAsync<FormatException>()` : le texte du refus.
#[track_caller]
pub fn malformed<T>(result: radio_server_core::Result<T>) -> String {
    match result {
        Err(CoreError::Format(text)) => text,
        Err(other) => panic!("Format attendue, recu {other:?}"),
        Ok(_) => panic!("Format attendue"),
    }
}

/// Fichier WAV 16 bits stereo a 48 kHz : une sinusoide (`TestAudio.WriteWav` du C#).
pub fn write_wav(path: &Path, seconds: f64, amplitude: f32, frequency: f64) {
    let frames = (seconds * 48_000.0) as u32;
    let size = frames * 4;
    let mut bytes = Vec::with_capacity(44 + size as usize);
    bytes.extend(b"RIFF");
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    for value in [1u16, 2] {
        bytes.extend(value.to_le_bytes());
    }
    for value in [48_000u32, 192_000] {
        bytes.extend(value.to_le_bytes());
    }
    for value in [4u16, 16] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    for i in 0..frames {
        let phase = std::f64::consts::TAU * frequency * f64::from(i) / 48_000.0;
        let sample = (phase.sin() * f64::from(amplitude) * 32767.0) as i16;
        bytes.extend(sample.to_le_bytes());
        bytes.extend(sample.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

/// FFmpeg de la machine ; un test qui en a besoin s'arrete sans lui.
pub fn ffmpeg() -> Option<PathBuf> {
    let found = radio_audio::decoding::FfmpegDecoderFactory::locate();
    if found.is_none() {
        eprintln!("test ignore : ffmpeg introuvable");
    }
    found
}
