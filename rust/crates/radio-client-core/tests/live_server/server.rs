//! Le serveur (C#, ou Rust) d'un essai : sa base, ses fichiers, son processus.

use std::env;
use std::ffi::OsString;
use std::fs::{self, File};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use url::Url;

use super::scratch::Scratch;

pub const PASSWORD: &str = "motdepasse-factice";

/// Base prête à l'emploi (stations, comptes, titres, horloge), préparée une fois puis copiée par chaque essai.
fn template() -> &'static Template {
    static TEMPLATE: OnceLock<Template> = OnceLock::new();
    TEMPLATE.get_or_init(Template::prepare)
}

struct Template {
    /// Garde les titres, que la base désigne par leur chemin. Reste dans le dossier temporaire après les essais (2 Mo).
    _dir: Scratch,
    database: Vec<u8>,
}

impl Template {
    fn prepare() -> Self {
        let dir = Scratch::new();
        let media = dir.at("media");
        fs::create_dir(&media).unwrap();
        for i in 1..=8 {
            let title = media.join(format!("titre {i} é.mp3"));
            let status = Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("sine=frequency={}:duration=20", 200 * i),
                ])
                .args([
                    "-metadata",
                    &format!("title=Titre {i}"),
                    "-metadata",
                    &format!("artist=Artiste {i}"),
                ])
                .arg(&title)
                .status()
                .expect("ffmpeg");
            assert!(status.success());
        }
        let run = |args: &[&str]| cli(&dir, args);
        run(&["migrate"]);
        run(&["station", "add", "RADIO", "Ma radio"]);
        run(&["station", "add", "TEST", "Radio d'essai"]);
        run(&["category", "add", "RADIO", "MUSIC", "Musique"]);
        run(&["category", "add", "RADIO", "JINGLES", "Jingles", "--kind", "Jingle"]);
        run(&["root", "add", "RADIO", media.to_str().unwrap(), "--category", "MUSIC"]);
        run(&["scan", "RADIO"]);
        run(&["program", "demo", "RADIO"]);
        run(&["playlist", "fill", "RADIO", "--count", "8"]);
        run(&["user", "add", "regie", "--password", PASSWORD, "--super"]);
        run(&[
            "user",
            "add",
            "julie",
            "--password",
            PASSWORD,
            "--role",
            "host",
            "--stations",
            "RADIO",
        ]);
        // Le journal de SQLite est vide une fois la dernière commande sortie : le fichier seul suffit.
        let database = fs::read(dir.at("radio.db")).unwrap();
        Template { _dir: dir, database }
    }
}

/// Le programme Rust, s'il est choisi (`RADIO_RUST_SERVER`) ; sinon le serveur C# publié.
fn rust_server() -> Option<OsString> {
    env::var_os("RADIO_RUST_SERVER")
}

fn server(dir: &Scratch) -> Command {
    let mut command = if let Some(program) = rust_server() {
        Command::new(program)
    } else {
        let dll = env::var_os("RADIO_CSHARP_SERVER").expect("RADIO_CSHARP_SERVER : chemin de radio-server.dll publié");
        let mut command = Command::new("dotnet");
        command.arg(dll);
        command
    };
    command.current_dir(dir.dir());
    command.env("RADIO_DB_PROVIDER", "sqlite");
    command.env("RADIO_DB", format!("Data Source={}", dir.at("radio.db").display()));
    for (name, folder) in [
        ("RADIO_VT_ROOT", "vt"),
        ("RADIO_TLS_DIR", "tls"),
        ("RADIO_LOGGER_ROOT", "airlog"),
        ("RADIO_UPDATES_ROOT", "updates"),
        ("RADIO_STEREOTOOL_DIR", "stereotool"),
    ] {
        command.env(name, dir.at(folder));
    }
    command.env("RADIO_Logging__Directory", "off");
    command.env("RADIO_API_BIND", "127.0.0.1");
    command.env("RADIO_ALERTS", "off");
    command.env("RADIO_AIRCHECK_S3", "off");
    command
}

/// Une commande du serveur sur la base de ce dossier.
fn cli(dir: &Scratch, args: &[&str]) -> String {
    let output = server(dir).args(args).output().expect("serveur");
    let text = String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}\n{text}");
    text
}

pub struct Server {
    process: Child,
    dir: Scratch,
    http: u16,
    https: u16,
    run: Vec<String>,
    totp: &'static str,
}

impl Server {
    /// `run RADIO`, sans second facteur.
    pub fn one_station() -> Self {
        Self::start(&["run", "RADIO"], "off")
    }

    pub fn all_stations() -> Self {
        Self::start(&["run", "--all"], "off")
    }

    pub fn with_second_factor() -> Self {
        Self::start(&["run", "RADIO"], "on")
    }

    fn start(run: &[&str], totp: &'static str) -> Self {
        let template = template();
        let dir = Scratch::new();
        dir.write("radio.db", &template.database);
        let run: Vec<String> = run.iter().map(|s| (*s).to_owned()).collect();
        let (http, https) = (free_port(), free_port());
        let process = launch(&dir, &run, totp, http, https);
        let mut server = Server {
            process,
            dir,
            http,
            https,
            run,
            totp,
        };
        server.ready();
        server
    }

    /// Le processus tué puis relancé sur la même base et le même port.
    pub fn restart(&mut self) {
        self.kill();
        self.process = launch(&self.dir, &self.run, self.totp, self.http, self.https);
        self.ready();
    }

    pub fn kill(&mut self) {
        // Déjà sorti : rien à tuer.
        let _ = self.process.kill();
        self.process.wait().unwrap();
    }

    fn ready(&mut self) {
        let start = Instant::now();
        while std::net::TcpStream::connect(("127.0.0.1", self.https)).is_err() {
            let exited = self.process.try_wait().unwrap();
            assert!(
                exited.is_none() && start.elapsed() < Duration::from_secs(120),
                "serveur absent\n{}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn log(&self) -> String {
        self.dir.text("serveur.log")
    }

    /// Un fichier du dossier de données du serveur.
    pub fn at(&self, name: &str) -> PathBuf {
        self.dir.at(name)
    }

    pub fn cli(&self, args: &[&str]) -> String {
        cli(&self.dir, args)
    }

    pub fn url(&self) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}/", self.http)).unwrap()
    }

    pub fn https(&self) -> Url {
        Url::parse(&format!("https://127.0.0.1:{}/", self.https)).unwrap()
    }

    pub fn port(&self) -> u16 {
        self.http
    }

    pub fn https_port(&self) -> u16 {
        self.https
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.kill();
        if std::thread::panicking() {
            eprintln!("---- serveur\n{}", self.log());
        }
    }
}

fn launch(dir: &Scratch, run: &[String], totp: &str, http: u16, https: u16) -> Child {
    let log = File::options().create(true).append(true).open(dir.at("serveur.log")).unwrap();
    let mut command = server(dir);
    command.args(run);
    if rust_server().is_none() {
        // Sans la génération automatique du démarrage : sa longue écriture tient SQLite et retient les heartbeats (une base MariaDB n'a pas ce verrou).
        command.arg("--no-autogenerate");
    }
    command
        .env("RADIO_TOTP", totp)
        .env("RADIO_API_PORT", http.to_string())
        .env("RADIO_API_TLS_PORT", https.to_string())
        .stdin(Stdio::null())
        .stderr(log.try_clone().unwrap())
        .stdout(log)
        .spawn()
        .expect("serveur")
}

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}
