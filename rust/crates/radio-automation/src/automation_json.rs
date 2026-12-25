//! Porte de `AutomationJson.cs`.
//!
//! Fichiers JSON de l'automation (disposition du cartwall, correspondances de la console) : options Web, indente, enumerations ecrites en toutes lettres. Les fichiers
//! existants se relisent et s'ecrivent a l'identique, cote poste comme cote serveur.

use radio_contracts::json::{FILE, Options};
use serde::Serialize;
use serde::de::DeserializeOwned;

const OPTIONS: Options = Options { named_enums: true, ..FILE };

/// Panique si un nombre n'est pas fini : le C# leve aussi une exception.
pub(crate) fn to_string<T: Serialize>(value: &T) -> String {
    let json = OPTIONS.to_string(value).expect("un nombre infini ou indefini ne s'ecrit pas");
    // .NET 8 coupe les lignes comme le systeme ; dans une chaine, un saut de ligne est toujours echappe.
    if cfg!(windows) { json.replace('\n', "\r\n") } else { json }
}

/// `None` pour un document `null`.
pub(crate) fn from_str<T: DeserializeOwned>(json: &str) -> serde_json::Result<Option<T>> {
    OPTIONS.from_str(json)
}

/// Lecture d'un fichier texte comme .NET : marque d'ordre des octets facultative, octets illisibles remplaces.
pub(crate) fn read_text(path: &std::path::Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    Ok(String::from_utf8_lossy(bytes).into_owned())
}
