//! Un dossier de travail et une base SQLite par essai ; le programme se lance comme en exploitation, regle par son environnement.
#![allow(dead_code)]

pub mod running;
pub mod scenario;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use radio_server_data::{DbProvider, RadioDb};

pub struct Workspace {
    pub directory: PathBuf,
    /// Serveur MariaDB et nom de la base jetable ; sans elle, une base SQLite.
    maria: Option<(String, String)>,
}

impl Workspace {
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let unique = format!("radio-host-{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let directory = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&directory).unwrap();
        Workspace { directory, maria: None }
    }

    /// Sur une base MariaDB jetable ; `None` sans `RADIO_TEST_MARIADB` (chaine de connexion d'un serveur d'essai) : le test s'arrete la.
    pub fn maria(name: &str) -> Option<Self> {
        let server = std::env::var("RADIO_TEST_MARIADB").ok().filter(|server| !server.is_empty());
        let Some(server) = server else {
            eprintln!("test MariaDB ignore : RADIO_TEST_MARIADB est absente (chaine de connexion d'un serveur jetable)");
            return None;
        };
        let mut workspace = Workspace::new(name);
        let database = workspace.directory.file_name().unwrap().to_str().unwrap().replace('-', "_");
        workspace.maria = Some((server.trim_end_matches(';').to_owned(), database));
        Some(workspace)
    }

    pub fn is_maria(&self) -> bool {
        self.maria.is_some()
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }

    pub fn database(&self) -> PathBuf {
        self.path("radio.db")
    }

    /// Le programme en Rust, ou un autre (`RADIO_SERVER_PROGRAM=dotnet /chemin/radio-server.dll`), dans un environnement connu.
    pub fn command(&self) -> Command {
        let given = std::env::var("RADIO_SERVER_PROGRAM").unwrap_or_else(|_| env!("CARGO_BIN_EXE_radio-server").to_owned());
        let mut words = given.split(' ');
        let mut command = Command::new(words.next().unwrap());
        command.args(words).current_dir(&self.directory);
        for (key, _) in std::env::vars().filter(|(key, _)| key.starts_with("RADIO_")) {
            command.env_remove(key);
        }
        let (provider, connection) = match &self.maria {
            Some((server, database)) => ("mysql", format!("{server};Database={database}")),
            None => ("sqlite", format!("Data Source={}", self.database().display())),
        };
        command
            .env("TZ", "Europe/Paris")
            .env("RADIO_DB_PROVIDER", provider)
            .env("RADIO_DB", connection);
        command.env("RADIO_Logging__Directory", "off");
        for (key, directory) in [
            ("RADIO_VT_ROOT", "voix"),
            ("RADIO_UPDATES_ROOT", "versions"),
            ("RADIO_TLS_DIR", "tls"),
            ("RADIO_STEREOTOOL_DIR", "stereotool"),
            ("RADIO_LOGGER_ROOT", "piges"),
        ] {
            command.env(key, self.path(directory));
        }
        command
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.run_with(self.command().args(args), "")
    }

    pub fn run_with(&self, command: &mut Command, input: &str) -> Output {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Une commande qui ne lit rien ferme son entree avant.
        _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        child.wait_with_output().unwrap()
    }

    /// Lance, exige le succes, rend la sortie.
    pub fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(output.status.success(), "{args:?} : {text}");
        text
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if let Some((server, database)) = &self.maria {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async {
                let db = RadioDb::open(DbProvider::MariaDb, &format!("{server};Database={database}")).unwrap();
                _ = db.context().execute(&format!("DROP DATABASE IF EXISTS `{database}`"), &[]).await;
            });
        }
        if !std::thread::panicking() {
            _ = std::fs::remove_dir_all(&self.directory);
        }
    }
}

/// Un WAV mono de 8 kHz, 16 bits : silence, sinus, silence.
pub fn write_wav(path: &Path, silence_ms: u32, sound_ms: u32) {
    const RATE: u32 = 8000;
    let total = (2 * silence_ms + sound_ms) * RATE / 1000;
    let sound = (silence_ms * RATE / 1000)..((silence_ms + sound_ms) * RATE / 1000);
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend((36 + total * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(RATE.to_le_bytes());
    wav.extend((RATE * 2).to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend((total * 2).to_le_bytes());
    for i in 0..total {
        let phase = f64::from(i) * 440.0 * std::f64::consts::TAU / f64::from(RATE);
        let value = if sound.contains(&i) { (phase.sin() * 8000.0) as i16 } else { 0 };
        wav.extend(value.to_le_bytes());
    }
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, wav).unwrap();
}
