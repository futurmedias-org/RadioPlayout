//! Scenarios joues sur le programme, compares a ce qu'a donne la version C#.
//!
//! `tests/scenarios/<nom>.txt`, une ligne par pas :
//! - `$ station add RADIO "Ma radio"` : une commande ; `{DIR}` est le dossier de travail ;
//! - `< texte` : l'entree standard de la commande suivante ;
//! - `@ fichier.csv` : ecrit un fichier, dont le texte suit jusqu'a la premiere ligne vide ;
//! - `~ medias/Artiste - Titre.wav 200 3000` : un WAV, silence et son en millisecondes ;
//! - `& fichier` : montre un fichier ;
//! - `? Tables` : montre une table entiere, ou le resultat d'un `SELECT`.
//!
//! `tests/golden/<nom>.txt` porte la reponse du C# ; `rust/tools/reference-server-host/record.sh` la reecrit.

use std::fmt::Write;
use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;
use sqlx::sqlite::{SqliteColumn, SqliteConnectOptions, SqliteRow};
use sqlx::{AssertSqlSafe, Column, ConnectOptions, Row, TypeInfo, ValueRef};

use super::{Workspace, write_wav};

const HELP: &str = include_str!("../../src/usage.txt");

pub fn check(name: &str) {
    let scenario = read_scenario(name);
    let golden = folder().join("golden").join(format!("{name}.txt"));
    let seen = play(&Workspace::new(name), &scenario);
    if std::env::var_os("RADIO_RECORD").is_some() {
        std::fs::write(golden, seen).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&golden).unwrap();
    if seen != expected {
        let actual = std::env::temp_dir().join(format!("radio-host-{name}.txt"));
        std::fs::write(&actual, &seen).unwrap();
        let line = expected
            .lines()
            .zip(seen.lines())
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| expected.lines().count().min(seen.lines().count()));
        let around = |text: &str| text.lines().skip(line.saturating_sub(3)).take(8).collect::<Vec<_>>().join("\n");
        panic!(
            "{name}, ligne {}\n--- C#\n{}\n--- Rust\n{}\ndiff {} {}",
            line + 1,
            around(&expected),
            around(&seen),
            golden.display(),
            actual.display()
        );
    }
}

/// Les memes commandes sur MariaDB ; ce que contient la base n'est compare que sur SQLite.
/// Une reference propre a MariaDB (`golden/maria`) n'existe que si le C# y repond autrement (noms compares sans la casse).
pub fn check_on_maria(name: &str) {
    let Some(workspace) = Workspace::maria(name) else { return };
    let seen = commands(&play(&workspace, &read_scenario(name)));
    let golden = folder().join("golden").join(format!("{name}.txt"));
    let own = folder().join("golden/maria").join(format!("{name}.txt"));
    let shared = std::fs::read_to_string(golden)
        .unwrap()
        .replace("no such table: Stations", "Unknown database '{DB}'");
    if std::env::var_os("RADIO_RECORD").is_some() {
        if seen == commands(&shared) {
            _ = std::fs::remove_file(own);
        } else {
            std::fs::create_dir_all(own.parent().unwrap()).unwrap();
            std::fs::write(own, seen.join("\n\n") + "\n").unwrap();
        }
        return;
    }
    let expected = commands(&std::fs::read_to_string(own).unwrap_or(shared));
    for (seen, expected) in seen.iter().zip(&expected) {
        assert_eq!(seen, expected, "{name}");
    }
    assert_eq!(seen.len(), expected.len(), "{name}");
}

/// Les commandes et leurs reponses, sans les tables.
fn commands(text: &str) -> Vec<String> {
    let steps = text.split("\n\n").map(str::trim);
    steps
        .filter(|step| !step.is_empty() && !step.starts_with("? "))
        .map(str::to_owned)
        .collect()
}

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn read_scenario(name: &str) -> String {
    std::fs::read_to_string(folder().join("scenarios").join(format!("{name}.txt"))).unwrap()
}

fn play(workspace: &Workspace, scenario: &str) -> String {
    let place = workspace.directory.to_str().unwrap();
    let mut seen = String::new();
    let mut input = String::new();
    let mut lines = scenario.lines();
    while let Some(line) = lines.next() {
        let Some((step, rest)) = line.split_once(' ') else { continue };
        let text = rest.replace("{DIR}", place);
        match step {
            "$" => {
                let words = split(&text);
                let output = workspace.run_with(workspace.command().args(&words), &std::mem::take(&mut input));
                writeln!(seen, "\n{line}").unwrap();
                for (mark, bytes) in [("", &output.stdout), ("(erreurs)\n", &output.stderr)] {
                    if !bytes.is_empty() {
                        seen += mark;
                        let said = normalize(&String::from_utf8_lossy(bytes), place);
                        // L'aide n'est montree entiere que si on la demande.
                        seen += &if rest == "--help" { said } else { said.replace(HELP, "{AIDE}\n") };
                    }
                }
                writeln!(seen, "= {}", output.status.code().unwrap()).unwrap();
            }
            "<" => input = text + "\n",
            "@" => {
                let content: Vec<_> = lines
                    .by_ref()
                    .take_while(|line| !line.is_empty())
                    .map(|line| line.replace("{DIR}", place))
                    .collect();
                std::fs::write(workspace.path(&text), content.join("\n") + "\n").unwrap();
            }
            "~" => {
                let mut words = text.rsplitn(3, ' ');
                let (sound, silence) = (words.next().unwrap(), words.next().unwrap());
                write_wav(
                    &workspace.path(words.next().unwrap()),
                    silence.parse().unwrap(),
                    sound.parse().unwrap(),
                );
            }
            "&" => {
                let content = String::from_utf8(std::fs::read(workspace.path(&text)).unwrap()).unwrap();
                write!(seen, "\n{line}\n{}", normalize(&content, place)).unwrap();
            }
            "?" if workspace.is_maria() => {}
            "?" => write!(seen, "\n{line}\n{}", normalize(&rows(workspace, &text), place)).unwrap(),
            _ => assert_eq!(step, "#", "{line}"),
        }
    }
    seen
}

/// Mots separes par des espaces ; `"…"` en garde un entier.
fn split(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    for (index, part) in line.split('"').enumerate() {
        if index % 2 == 1 {
            words.push(part.to_owned());
        } else {
            words.extend(part.split_whitespace().map(str::to_owned));
        }
    }
    words
}

/// Ce qui change d'une fois a l'autre : heures, durees, dossier de travail, mots de passe.
fn normalize(text: &str, place: &str) -> String {
    static VARIABLE: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
            (r"(?m)^\d\d:\d\d:\d\d (\w{3}) ", "$1 "),
            // Pile d'appels du C#.
            (r"(?m)^   at .*\n", ""),
            (r"(?m)^--- End of .*\n", ""),
            (r"\d{4}-\d\d-\d\d[ T]\d\d:\d\d:\d\d\.\d{3,7}Z?", "{DATE}"),
            (r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\dZ", "{DATE}"),
            (r"le \d\d/\d\d/\d{4} \d\d:\d\d", "le {DATE}"),
            (r"le \d\d/\d\d à \d\d:\d\d", "le {DATE}"),
            // Deux voix de la meme seconde : la suivante prend un numero.
            (r"\d{4}/\d\d/\d{8}-\d{6}-(\w+)(?:-\d)?\.wav", "{DATE}-$1.wav"),
            (r"(?m)^( +\d+) \d\d:\d\d:\d\d   Queued", "$1 {HEURE}   Queued"),
            // Nature technique d'une panne : seul le texte compte.
            (r"(?m)^[A-Z][\w.]+Exception(?: \(0x\w+\))?: ", "Panne : "),
            (r"(?m)^Base de donnees: ", "Panne : "),
            (r"(?m)^File name: .*\n", ""),
            (r"SQLite Error \d+: '(.*)'\.", "$1"),
            (r"valid Date(Only|Time)", "valid Date"),
            (r"(?m)^(ERR Scan en echec : \S+)(?: : |\nPanne : )\S+$", "$1"),
            (r"Unknown database '\w+'", "Unknown database '{DB}'"),
            (r"Fournisseur \w+, base .*", "Fournisseur {BASE}"),
            (r"en \d+[.,]\d+ s", "en {DUREE}"),
            (r"en \d+ ms", "en {DUREE}"),
            (r"· \d+[.,]\d+ s", "· {DUREE}"),
            (r"(Mot de passe genere pour \w+ : )\S+", "$1{SECRET}"),
            (r"'(pbkdf2|PBKDF2|\$)[^']*'", "'{EMPREINTE}'"),
        ]
        .map(|(pattern, by)| (Regex::new(pattern).unwrap(), by))
        .into()
    });
    let machine = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let mut text = text.replace("\r\n", "\n").replace(place, "{DIR}");
    if !machine.trim().is_empty() {
        text = text.replace(machine.trim(), "{MACHINE}");
    }
    // Les references ont ete ecrites par root.
    static USER: LazyLock<Regex> = LazyLock::new(|| {
        let id = std::process::Command::new("id").arg("-un").output().unwrap();
        Regex::new(&format!(r"\b{}\b", regex::escape(String::from_utf8(id.stdout).unwrap().trim()))).unwrap()
    });
    let text = USER.replace_all(&text, "root").into_owned();
    VARIABLE
        .iter()
        .fold(text, |text, (pattern, by)| pattern.replace_all(&text, *by).into_owned())
}

fn rows(workspace: &Workspace, wanted: &str) -> String {
    let sql = if wanted.contains(' ') {
        wanted.to_owned()
    } else {
        format!("SELECT * FROM \"{wanted}\" ORDER BY 1, 2")
    };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let rows = runtime.block_on(async {
        let mut db = SqliteConnectOptions::new()
            .filename(workspace.database())
            .read_only(true)
            .connect()
            .await
            .unwrap();
        sqlx::query(AssertSqlSafe(sql)).fetch_all(&mut db).await.unwrap()
    });
    rows.iter()
        .map(|row| row.columns().iter().map(|column| value(row, column)).collect::<Vec<_>>().join(" ") + "\n")
        .collect()
}

fn value(row: &SqliteRow, column: &SqliteColumn) -> String {
    let index = column.ordinal();
    let raw = row.try_get_raw(index).unwrap();
    let text = match raw.type_info().name() {
        _ if raw.is_null() => "NULL".to_owned(),
        "INTEGER" => row.get_unchecked::<i64, _>(index).to_string(),
        "REAL" => row.get_unchecked::<f64, _>(index).to_string(),
        _ => format!("'{}'", row.get_unchecked::<String, _>(index)),
    };
    format!("{}={text}", column.name())
}
