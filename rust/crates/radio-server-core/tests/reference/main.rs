//! Ce que la version C# rend (`rust/tools/reference-server-core`), relu ici : chaque cle dit quoi appeler et avec quoi, la valeur est la reponse du C#.

#[path = "../common/mod.rs"]
mod common;

mod alerts;
mod playout;
mod reports;
#[cfg(unix)]
mod scenario;
mod secrets;
mod texts;

use radio_server_core::CoreError;
use serde_json::Value;

/// Un booleen comme le C# l'ecrit.
fn flag(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

/// Ce qui est absent s'ecrit vide.
fn or_empty<T: ToString>(value: Option<T>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

/// Un service qui ne rend rien.
fn or_null(value: Option<String>) -> String {
    value.unwrap_or_else(|| "(null)".to_owned())
}

/// Un refus, avec son texte ; une panne fait echouer le test.
#[track_caller]
fn refusal(error: CoreError) -> String {
    match error {
        CoreError::Argument(text) | CoreError::Format(text) | CoreError::InvalidOperation(text) | CoreError::NotFound(text) => {
            format!("ERREUR {text}")
        }
        CoreError::Io(error) => panic!("{error}"),
        CoreError::Db(error) => panic!("{error}"),
    }
}

fn text<'v>(value: &'v Value, key: &str) -> Option<&'v str> {
    value.get(key).and_then(Value::as_str)
}
