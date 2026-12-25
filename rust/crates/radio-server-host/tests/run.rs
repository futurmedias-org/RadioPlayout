//! `run` et `secours` : une station complete, sans carte son, vers un faux Icecast local.

mod common;

use std::os::unix::net::UnixDatagram;
use std::sync::LazyLock;
use std::time::Duration;

use common::running::{Running, free_port, get, until};
use common::{Workspace, write_wav};
use radio_server_encoders::diagnostics::MiniIcecastServer;
use tokio::runtime::Runtime;

/// Une station, trois titres dans la playlist : un court, deux longs.
fn station(name: &str) -> Workspace {
    filled(Workspace::new(name))
}

fn filled(w: Workspace) -> Workspace {
    w.ok(&["migrate"]);
    w.ok(&["station", "add", "RADIO", "Ma radio", "--tz", "Europe/Paris"]);
    for (index, (title, ms)) in [("Alpha - Un", 3_000), ("Beta - Deux", 120_000), ("Gamma - Trois", 120_000)]
        .into_iter()
        .enumerate()
    {
        let folder = format!("medias{index}");
        write_wav(&w.path(&format!("{folder}/{title}.wav")), 0, ms);
        w.ok(&["scan", "RADIO", w.path(&folder).to_str().unwrap(), "--no-analyze"]);
    }
    w.ok(&["playlist", "fill", "RADIO"]);
    w
}

struct Server {
    port: u16,
    running: Running,
}

fn start(w: &Workspace, args: &[&str]) -> Server {
    start_with(w, args, |_| {})
}

fn start_with(w: &Workspace, args: &[&str], prepare: impl FnOnce(&mut std::process::Command)) -> Server {
    let port = free_port();
    let mut command = w.command();
    command
        .arg("run")
        .args(args)
        .args(["--api-bind", "127.0.0.1", "--api-tls", "off", "--no-logger", "--no-autogenerate"]);
    command
        .args(["--api-port", &port.to_string()])
        .env("RADIO_ADMIN_PASSWORD", "motdepasse-essai-1");
    prepare(&mut command);
    Server {
        port,
        running: Running::start(&mut command),
    }
}

const STARTED: &str = "Ctrl+C pour arreter.";

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| Runtime::new().unwrap());

/// Le titre que l'auditeur lit, vu du serveur Icecast.
fn icecast(w: &Workspace) -> MiniIcecastServer {
    let icecast = MiniIcecastServer::new(0, "source", "secret");
    let _runtime = RUNTIME.enter();
    icecast.start().unwrap();
    let port = icecast.port().to_string();
    let output = [
        "encoder",
        "add",
        "RADIO",
        "principal",
        "--host",
        "127.0.0.1",
        "--port",
        &port,
        "--mount",
        "/radio",
        "--password",
        "secret",
    ];
    w.ok(&[&output[..], &["--metadata", "immediate"]].concat());
    icecast
}

#[test]
fn la_playlist_joue_et_reprend_apres_un_arret_ou_une_panne() {
    plays_and_resumes(&station("reprise"));
}

#[test]
fn la_playlist_reprend_aussi_sur_mariadb() {
    if let Some(workspace) = Workspace::maria("reprise") {
        plays_and_resumes(&filled(workspace));
    }
}

fn plays_and_resumes(w: &Workspace) {
    let icecast = icecast(w);
    let playing = |title: &str| until(title, || icecast.metadata().last().is_some_and(|last| last.contains(title)));

    let mut server = start(w, &["RADIO"]);
    server.running.wait_for(STARTED);
    playing("Beta - Deux");
    let received = icecast.bytes_received();
    until("du son", || icecast.bytes_received() > received);
    assert_eq!(server.running.stop(), Some(0), "{}", server.running.text());

    let heard = icecast.metadata().len();
    let mut server = start(w, &["RADIO"]);
    server.running.wait_for(STARTED);
    until("un titre", || icecast.metadata().len() > heard);
    assert!(icecast.metadata()[heard].contains("Beta - Deux"), "{:?}", icecast.metadata());
    server.running.signal("KILL");
    assert_eq!(server.running.wait(), None);

    // Meme serveur : le verrou d'antenne laisse par la panne est repris tout de suite.
    let heard = icecast.metadata().len();
    let mut server = start(w, &["RADIO"]);
    server.running.wait_for(STARTED);
    until("un titre", || icecast.metadata().len() > heard);
    assert!(icecast.metadata()[heard].contains("Beta - Deux"), "{:?}", icecast.metadata());
    assert_eq!(server.running.stop(), Some(0), "{}", server.running.text());
}

#[test]
fn les_sondes_repondent_et_systemd_est_prevenu() {
    let w = station("sondes");
    let socket = w.path("notify");
    let notify = UnixDatagram::bind(&socket).unwrap();
    notify.set_read_timeout(Some(Duration::from_secs(90))).unwrap();
    let (probe, metrics) = (free_port(), free_port());
    let mut server = start_with(&w, &["RADIO", "--no-encoders"], |command| {
        command.env("NOTIFY_SOCKET", &socket).env("WATCHDOG_USEC", "4000000");
        command
            .env("RADIO_PROBE_PORT", probe.to_string())
            .env("RADIO_METRICS_PORT", metrics.to_string());
    });
    let told = |text: &str| {
        let mut buffer = [0; 4096];
        loop {
            let length = notify.recv(&mut buffer).unwrap_or_else(|error| panic!("{text} : {error}"));
            if String::from_utf8_lossy(&buffer[..length]).contains(text) {
                break;
            }
        }
    };
    told("READY=1");
    told("WATCHDOG=1");
    server.running.wait_for(STARTED);
    until("pret", || get(server.port, "/healthz/ready").0 == 200);
    assert_eq!(get(probe, "/healthz/live").0, 200);
    let (status, text) = get(metrics, "/metrics");
    assert!(status == 200 && text.contains("station=\"RADIO\""), "{status} {text}");
    server.running.signal("TERM");
    told("STOPPING=1");
    assert_eq!(server.running.wait(), Some(0));
}

#[test]
fn toutes_les_stations_puis_une_de_plus() {
    let w = station("toutes");
    w.ok(&["station", "add", "AUTRE", "Autre radio"]);
    let mut server = start_with(&w, &["--no-encoders"], |command| {
        command
            .env("RADIO_STATIONS", "*")
            .env("RADIO_Logging__Directory", w.path("journal"));
    });
    server.running.wait_for("2 station(s) a l'antenne");
    w.ok(&["station", "add", "TROIS", "Troisieme"]);
    server.running.wait_for("[TROIS]");
    assert_eq!(server.running.stop(), Some(0), "{}", server.running.text());
    let text = server.running.text();
    assert!(text.contains("INF [RADIO] ") && text.contains("INF [AUTRE] "), "{text}");
    let file = std::fs::read_dir(w.path("journal")).unwrap().next().unwrap().unwrap().path();
    assert!(std::fs::read_to_string(file).unwrap().contains("[RADIO] "));
}

/// Un port deja pris : la commande echoue, et la station est rendue tout de suite.
#[test]
fn un_port_pris_rend_l_antenne() {
    let w = station("port");
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let mut command = w.command();
    command.args([
        "run",
        "RADIO",
        "--api-bind",
        "127.0.0.1",
        "--api-tls",
        "off",
        "--no-logger",
        "--api-port",
        &port,
    ]);
    let mut failed = Running::start(&mut command);
    assert_eq!(failed.wait(), Some(1), "{}", failed.text());
    let mut server = start_with(&w, &["RADIO", "--no-encoders"], |command| {
        command.env("RADIO_INSTANCE_ID", "un-autre");
    });
    server.running.wait_for(STARTED);
    assert_eq!(server.running.stop(), Some(0));
}

#[test]
fn ce_qui_ne_peut_pas_demarrer_le_dit() {
    let w = station("refus");
    let refused = |args: &[&str], text: &str| {
        let output = w.run(args);
        let said = String::from_utf8(output.stdout).unwrap();
        assert!(output.status.code() == Some(1) && said.contains(text), "{args:?} : {said}");
    };
    refused(&["run"], "Station a tenir : « run <code> »");
    refused(&["run", "ABSENTE"], "Station inconnue : ABSENTE");
    refused(&["run", "RADIO", "--api-bind", "ici"], "Adresse d'ecoute de l'API illisible : ici");
    refused(&["secours"], "Stations du secours : --stations A,B");
    refused(
        &["secours", "--stations", "RADIO", "--gain-db", "50"],
        "Gain du secours hors bornes : 50 dB",
    );
    let output = w.run_with(
        w.command()
            .env("RADIO_FFMPEG", "/absent/ffmpeg")
            .env("PATH", "")
            .args(["run", "RADIO"]),
        "",
    );
    assert_eq!(output.status.code(), Some(1));
}

/// Le secours emet en permanence sur son montage, a cote du serveur.
#[test]
fn le_secours_emet_a_cote_du_serveur() {
    let w = station("secours");
    let icecast = icecast(&w);
    let probe = free_port();
    let mut secours = Running::start(
        w.command()
            .args(["secours", "--stations", "RADIO", "--probe-port", &probe.to_string()]),
    );
    secours.wait_for("Flux de secours : stations RADIO");
    until("/radio-secours", || {
        icecast.live_mounts().iter().any(|mount| mount == "/radio-secours")
    });
    assert_eq!(get(probe, "/healthz/live").0, 200);
    assert_eq!(secours.stop(), Some(0), "{}", secours.text());
    assert!(secours.text().contains("Flux de secours : arret demande"));
    // Meme avec une seule station, comme le serveur C#.
    assert!(secours.text().contains("[RADIO] Encodeur secours connecte"), "{}", secours.text());
}

/// Plusieurs stations dans un processus : le journal dit laquelle parle, quel que soit le fil (moteur, arbitre, encodeurs, arret).
#[test]
fn chaque_ligne_d_une_station_porte_son_code_avec_run_all() {
    let w = station("prefixes");
    let icecast = icecast(&w);
    let mut server = start(&w, &["--all"]);
    server.running.wait_for("a l'antenne (Sqlite)");
    until("Beta", || {
        icecast.metadata().last().is_some_and(|last| last.contains("Beta - Deux"))
    });
    assert_eq!(server.running.stop(), Some(0), "{}", server.running.text());
    let text = server.running.text();
    let spoken = [
        "Serveur a l'antenne",
        "Mode Auto",
        "Incident reprise",
        "Routeur : premier son",
        "ON AIR Music",
        "Encodeur principal connecte",
        "Encodeur principal : titre",
        "Arret du moteur",
        "Encodeur principal : Stopped",
    ];
    for words in spoken {
        let mut lines = text.lines().filter(|line| line.contains(words)).peekable();
        assert!(lines.peek().is_some(), "« {words} » absent : {text}");
        assert!(
            lines.all(|line| line.contains(&format!("[RADIO] {words}"))),
            "« {words} » sans station : {text}"
        );
    }
}
