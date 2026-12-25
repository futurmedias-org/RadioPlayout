//! Les frontieres du stockage S3 des piges (ADR-0057), lues dans les sources, pour ce que `radio-server-core` ne voit pas : seul « run » cree le service, l'hote de station,
//! le service d'antenne et le flux de secours n'en savent rien. Si l'un de ces tests tombe, quelque chose vient de relier l'antenne a un service distant.

use std::path::{Path, PathBuf};

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_owned()
}

fn sources(at: &Path) -> Vec<(PathBuf, String)> {
    if at.is_file() {
        return vec![(at.to_owned(), std::fs::read_to_string(at).unwrap())];
    }
    let entries = std::fs::read_dir(at).unwrap_or_else(|e| panic!("{} : {e}", at.display()));
    let found = entries.map(|e| e.unwrap().path());
    let found = found.filter(|p| p.is_dir() || p.extension().is_some_and(|e| e == "rs"));
    found.flat_map(|p| sources(&p)).collect()
}

#[track_caller]
fn ignore_it(at: &str) {
    let files = sources(&crates().join(at));
    assert!(!files.is_empty());
    for (path, text) in files {
        for word in ["airchecks::Aircheck", "AircheckArchive", "S3ObjectStore", "S3"] {
            assert!(!text.contains(word), "{} : {word}", path.display());
        }
    }
}

#[test]
fn only_the_run_command_creates_the_service() {
    let host = crates().join("radio-server-host/src");
    let creations: Vec<_> = sources(&host)
        .into_iter()
        .flat_map(|(path, text)| vec![path; text.matches("AircheckArchiveService::new(").count()])
        .collect();
    let [only] = &creations[..] else {
        panic!("une seule creation attendue : {creations:?}")
    };
    assert!(
        only.starts_with(host.join("run")),
        "ni une commande ponctuelle, ni le flux de secours : {}",
        only.display()
    );
}

#[test]
fn nothing_on_the_air_path_knows_about_it() {
    ignore_it("radio-server-api/src/hosting/station_host.rs");
    let core = crates().join("radio-server-core/src");
    let service = ["station_playout_service.rs", "station_playout_service"].map(|name| core.join(name));
    let service = service.iter().find(|p| p.exists()).expect("service d'antenne absent");
    ignore_it(service.to_str().unwrap());
}

#[test]
fn the_fallback_stream_does_not_know_about_it() {
    ignore_it("radio-server-core/src/secours");
    ignore_it("radio-server-host/src/secours.rs");
}
