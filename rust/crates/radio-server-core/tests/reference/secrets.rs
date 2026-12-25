//! Secrets chiffres en base : chaque version relit ce que l'autre ecrit, avec la meme cle (variable ou fichier).

use radio_server_core::security::{KEY_FILE_NAME, ServerSecretBox};

use crate::common::{TempDir, golden};

const KEY: &str = "une-cle-de-test-de-plus-de-32-caracteres-é";

#[test]
fn secrets_written_by_the_reference_are_read_and_the_reverse() {
    let configured = ServerSecretBox::from_configuration(Some(&format!(" {KEY}  ")), None);
    let dir = TempDir::new("secrets");
    let in_file = |content: &str| {
        dir.write(KEY_FILE_NAME, content);
        ServerSecretBox::from_configuration(None, Some(dir.path()))
    };
    let mut file = None;
    let mut read = 0;
    for (key, value) in golden("secrets.txt") {
        let value = value.unwrap();
        let (what, argument) = key.split_once(' ').unwrap_or((&key, ""));
        match (what, argument) {
            ("cle", text) => {
                assert_eq!(configured.unprotect(Some(&value), "essai").as_deref(), Some(text));
                assert_eq!(configured.unprotect(Some(&value), "autre but"), None);
                read += 1;
            }
            ("fichier", _) => file = Some(value),
            ("droits", _) => assert_eq!(value, "600"),
            ("depuis", _) => {
                let secrets = in_file(file.as_ref().unwrap());
                assert_eq!(secrets.unprotect(Some(&value), "essai").as_deref(), Some("secret-de-test"));
            }
            ("probleme", case) => {
                let secrets = match case {
                    "illisible" => in_file("pas du base64 !"),
                    "court" => in_file("YWJj"),
                    "trop courte" => ServerSecretBox::from_configuration(Some("court"), Some(dir.path())),
                    "rien" => ServerSecretBox::from_configuration(None, None),
                    other => panic!("{other}"),
                };
                assert_eq!(secrets.problem(), Some(value.as_str()));
            }
            ("rust", stored) => {
                assert_eq!(value, "écrit par Rust 🎵", "la version C# relit ce que Rust a ecrit");
                assert_eq!(configured.unprotect(Some(stored), "essai"), Some(value));
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(read, 4);
}

/// Ecrit une valeur a copier dans le programme de reference.
#[test]
#[ignore = "a lancer a la main avec --nocapture"]
fn write_a_secret_for_the_reference() {
    let secrets = ServerSecretBox::from_configuration(Some(KEY), None);
    println!("{}", secrets.protect("écrit par Rust 🎵", "essai").unwrap());
}

#[cfg(unix)]
#[test]
fn a_new_key_file_is_private_and_kept() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("secrets");
    let first = ServerSecretBox::from_configuration(None, Some(&dir.join("neuf")));
    let path = dir.join("neuf").join(KEY_FILE_NAME);
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content.len(), 44, "32 octets en base64, sans retour a la ligne");
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    let stored = first.protect("secret-de-test", "essai").unwrap();
    let second = ServerSecretBox::from_configuration(None, Some(&dir.join("neuf")));
    assert_eq!(second.unprotect(Some(&stored), "essai").as_deref(), Some("secret-de-test"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
}
