//! Porte de `Airchecks/AircheckS3BoundariesTests.cs` : les frontieres du stockage S3 des piges (ADR-0057), lues dans les sources. Si l'un de ces tests
//! tombe, quelque chose vient de relier l'antenne a un service distant.

use std::path::{Path, PathBuf};

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_owned()
}

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

/// Le logger, sa pompe et tout ce qui encode l'antenne.
#[test]
fn nothing_on_the_air_path_knows_about_it() {
    let mut files = Vec::new();
    sources(&crates().join("radio-server-encoders/src"), &mut files);
    sources(&crates().join("radio-automation/src"), &mut files);
    assert!(files.iter().any(|f| f.ends_with("audio_logger.rs")));
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for word in ["AircheckArchive", "S3ObjectStore", "aws_signature"] {
            assert!(!text.contains(word), "{} : {word}", file.display());
        }
    }
}

/// Le logger n'a aucun moyen d'atteindre S3.
#[test]
fn the_encoders_project_stays_without_the_sdk() {
    let manifest = std::fs::read_to_string(crates().join("radio-server-encoders/Cargo.toml")).unwrap();
    for word in ["radio-server-core", "aws", "s3"] {
        assert!(!manifest.contains(word), "{word}");
    }
}
