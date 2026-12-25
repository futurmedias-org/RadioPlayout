//! Ce que les scenarios ne montrent pas : defauts du C# corriges, journal, commandes qui durent.

mod common;

use std::time::{Duration, Instant};

use common::running::{Running, free_port, until};
use common::{Workspace, write_wav};

fn radio(name: &str) -> Workspace {
    let workspace = Workspace::new(name);
    workspace.ok(&["migrate"]);
    workspace.ok(&["station", "add", "RADIO", "Ma radio", "--tz", "Europe/Paris"]);
    workspace
}

/// La version C# prenait la valeur pour un argument : `off` activait la generation, l'heure etait refusee.
#[test]
fn les_reglages_de_generation_sont_lus() {
    let w = radio("auto");
    let said = w.ok(&[
        "station",
        "set",
        "RADIO",
        "--auto-generate",
        "off",
        "--auto-generate-at",
        "04:45",
        "--auto-generate-days",
        "9",
    ]);
    assert!(said.contains("scheduling.autoGenerate.enabled:RADIO = off"), "{said}");
    assert!(said.contains("scheduling.autoGenerate.time:RADIO = 04:45"), "{said}");
    let said = w.ok(&["station", "set", "RADIO", "--auto-generate", "on", "--auto-generate-alert", "3"]);
    assert!(
        said.contains("chaque nuit à 04:45 (heure de la station), 9 jours d'avance, alerte sous 3 jours"),
        "{said}"
    );
}

/// L'aide et le guide ecrivent le verbe avant la station ; la version C# ne lisait que l'ordre inverse.
#[test]
fn le_verbe_se_lit_avant_ou_apres_la_station() {
    let w = radio("ordre");
    w.ok(&["category", "add", "RADIO", "HIT", "Hits"]);
    w.ok(&["program", "sequence", "set", "RADIO", "JOUR", "--b1", "HIT,HIT"]);
    w.ok(&["program", "sequence", "RADIO", "set", "NUIT", "--b1", "HIT"]);
    let said = w.ok(&["program", "sequences", "RADIO"]);
    assert!(said.contains("JOUR") && said.contains("NUIT"), "{said}");
    w.ok(&["program", "list", "add", "RADIO", "ECRAN15", "--minute", "15"]);
    w.ok(&["program", "list", "remove", "RADIO", "ECRAN15"]);
    w.ok(&["program", "category-rule", "RADIO", "HIT", "--title", "5"]);
    let said = w.ok(&["program", "category-rules", "RADIO"]);
    assert!(said.contains("HIT            titre    5"), "{said}");
    write_wav(&w.path("pub/spot.wav"), 0, 500);
    w.ok(&["scan", "RADIO", w.path("pub").to_str().unwrap(), "--no-analyze"]);
    w.ok(&[
        "program",
        "campaign",
        "add",
        "RADIO",
        "Garage",
        "--media",
        "1",
        "--from",
        "2031-01-01",
        "--to",
        "2031-02-01",
    ]);
    let said = w.ok(&["program", "campaign", "book", "RADIO", "Garage", "lun", "6-9"]);
    assert!(said.contains("4 case(s) reservee(s)"), "{said}");
}

#[test]
fn journal_en_json_et_en_fichiers() {
    let w = radio("journal");
    let mut command = w.command();
    command
        .env("RADIO_Logging__Directory", w.path("journal"))
        .env("RADIO_LOG_FORMAT", "json");
    let output = w.run_with(command.args(["station", "show", "ABSENTE"]), "");
    assert_eq!(output.status.code(), Some(1));
    let line: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        (line["Level"].as_str(), line["RenderedMessage"].as_str()),
        (Some("Fatal"), Some("Commande en echec"))
    );
    assert!(line["Exception"].as_str().unwrap().contains("Station inconnue : ABSENTE"), "{line}");

    let files: Vec<_> = std::fs::read_dir(w.path("journal")).unwrap().map(|file| file.unwrap()).collect();
    let [file] = &files[..] else { panic!("{files:?}") };
    let name = file.file_name().into_string().unwrap();
    assert!(
        name.len() == "radio-server-20260101.log".len() && name.starts_with("radio-server-20") && name.ends_with(".log"),
        "{name}"
    );
    assert!(std::fs::read_to_string(file.path()).unwrap().contains("Station inconnue : ABSENTE"));

    let output = w.run_with(
        w.command()
            .env("RADIO_LOG_LEVEL", "Warning")
            .args(["station", "add", "RADIO", "x", "--if-missing"]),
        "",
    );
    assert_eq!((output.status.code(), output.stdout.len()), (Some(0), 0));
}

/// La base absente est attendue, puis l'erreur dite ; son mot de passe, jamais.
#[test]
fn la_base_est_attendue_et_son_mot_de_passe_tu() {
    let w = Workspace::new("attente");
    let mut command = w.command();
    let database = format!(
        "Server=127.0.0.1;Port={};Database=radio;User=radio;Password=tres secret;",
        free_port()
    );
    command
        .env("RADIO_DB_PROVIDER", "mysql")
        .env("RADIO_DB", database)
        .env("RADIO_DB_WAIT", "8");
    let start = Instant::now();
    let output = w.run_with(command.arg("migrate"), "");
    let said = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(1), "{said}");
    assert!(start.elapsed() >= Duration::from_secs(8));
    assert!(
        said.contains("En attente de la base (") && said.contains("Base injoignable apres 8 s d'attente"),
        "{said}"
    );
    assert!(said.contains("Password=***") && !said.contains("secret"), "{said}");
}

#[test]
fn certificat_du_serveur() {
    let w = Workspace::new("tls");
    let fingerprint = |args: &[&str]| {
        let said = w.ok(args);
        said.lines()
            .find(|line| line.starts_with("Empreinte SHA-256 : "))
            .unwrap()
            .to_owned()
    };
    let first = fingerprint(&["tls", "fingerprint"]);
    assert_eq!(fingerprint(&["tls", "fingerprint"]), first);
    assert_ne!(fingerprint(&["tls", "renew"]), first);
    let other = w.path("ailleurs");
    w.ok(&["tls", "fingerprint", "--dir", other.to_str().unwrap()]);
    assert!(other.is_dir());
}

/// Un encodeur verifie sans Icecast : `encoder listen` d'un cote, `encoder test` de l'autre.
#[test]
fn un_encodeur_se_verifie_contre_le_mini_serveur() {
    let w = radio("encodeur");
    let mut listen = Running::start(w.command().args([
        "encoder",
        "listen",
        "--port",
        "0",
        "--password",
        "secret",
        "--strict",
        "--source-timeout",
        "30",
    ]));
    let line = listen.wait_for("a l'ecoute sur");
    let port = line.split("127.0.0.1:").nth(1).unwrap().split(' ').next().unwrap().to_owned();
    let add = [
        "encoder",
        "add",
        "RADIO",
        "essai",
        "--host",
        "127.0.0.1",
        "--port",
        &port,
        "--mount",
        "/essai",
        "--metadata",
        "immediate",
    ];
    w.ok(&[&add[..], &["--password", "faux"]].concat());
    let refused = w.run(&["encoder", "test", "RADIO", "essai", "--seconds", "1"]);
    assert_eq!(refused.status.code(), Some(1));
    w.ok(&[&add[..], &["--password", "secret"]].concat());
    let said = w.ok(&["encoder", "test", "RADIO", "essai", "--seconds", "8"]);
    assert!(said.contains("Test termine : Streaming"), "{said}");
    listen.wait_for("dernier titre : Test RADIO - sinus 1 kHz");
    listen.signal("INT");
    assert_eq!(listen.wait(), Some(0), "{}", listen.text());
}

#[test]
fn un_dossier_surveille_prend_les_nouveaux_fichiers() {
    let w = radio("surveille");
    std::fs::create_dir_all(w.path("medias")).unwrap();
    let mut scan = Running::start(
        w.command()
            .args(["scan", "RADIO", w.path("medias").to_str().unwrap(), "--no-analyze", "--watch"]),
    );
    scan.wait_for("Surveillance active sur 1 racine(s)");
    write_wav(&w.path("medias/Alpha - Nouveau.wav"), 0, 1000);
    scan.wait_for("Alpha - Nouveau.wav -> Alpha - Nouveau");
    std::fs::remove_file(w.path("medias/Alpha - Nouveau.wav")).unwrap();
    scan.wait_for("Alpha - Nouveau.wav -> supprime");
    assert_eq!(scan.stop(), Some(0));
}

/// `… | head -1` : le tube ferme n'est ni une panne ni une panique.
#[test]
fn un_tube_ferme_n_est_pas_une_panne() {
    let w = Workspace::new("tube");
    let mut child = w
        .command()
        .arg("--help")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let mut code = None;
    until("fin", || {
        code = child.try_wait().unwrap().map(|status| status.code());
        code.is_some()
    });
    assert_eq!(code, Some(Some(2)));
    let mut errors = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut errors).unwrap();
    assert_eq!(errors, "");
}
