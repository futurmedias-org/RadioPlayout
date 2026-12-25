//! Dossier des réglages du poste (client.json, préférences des écrans, cache, prises, démonstration). Porte de `ClientFolders.cs`.
//!
//! Par défaut `%LocalAppData%\RadioPlayout` (Linux : `~/.local/share/RadioPlayout`, macOS : `~/Library/Application Support/RadioPlayout`, là où .NET 8 le met) ; redirigé par la variable
//! d'environnement RADIO_SETTINGS_DIR ou l'option de lancement `--settings-dir <dossier>` (tests, essais, postes partagés : rien n'est écrit dans le profil de l'utilisateur). Source
//! unique : chaque fichier de réglage du poste se range ici.

use std::env;
use std::path::{Path, PathBuf, absolute};
use std::sync::Mutex;

use crate::files::lock;

/// Variable d'environnement qui redirige le dossier des réglages.
pub const SETTINGS_DIR_VARIABLE: &str = "RADIO_SETTINGS_DIR";
/// Option de lancement : « --settings-dir D:\essai » ou « --settings-dir=D:\essai ».
pub const SETTINGS_DIR_OPTION: &str = "--settings-dir";

static OVERRIDE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Dossier de données de l'utilisateur, comme `SpecialFolder.LocalApplicationData`.
fn local_application_data() -> PathBuf {
    let home = || {
        env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map_or_else(|| PathBuf::from("/"), PathBuf::from)
    };
    if cfg!(windows) {
        let profile = || {
            PathBuf::from(env::var_os("USERPROFILE").unwrap_or_default())
                .join("AppData")
                .join("Local")
        };
        env::var_os("LOCALAPPDATA")
            .filter(|d| !d.is_empty())
            .map_or_else(profile, PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home().join("Library").join("Application Support")
    } else {
        env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|d| d.is_absolute())
            .unwrap_or_else(|| home().join(".local").join("share"))
    }
}

/// Dossier par défaut, dans le profil de l'utilisateur.
pub fn default_dir() -> PathBuf {
    local_application_data().join("RadioPlayout")
}

/// Dossier effectif : l'option de lancement, sinon RADIO_SETTINGS_DIR, sinon le dossier par défaut.
pub fn settings_dir() -> PathBuf {
    lock(&OVERRIDE).clone().or_else(from_environment).unwrap_or_else(default_dir)
}

/// Le dossier vient d'une redirection (option ou variable), pas du profil.
pub fn is_redirected() -> bool {
    lock(&OVERRIDE).is_some() || from_environment().is_some()
}

/// Pose le dossier pour tout le processus (option de lancement lue au démarrage).
pub fn use_dir(directory: impl AsRef<Path>) {
    *lock(&OVERRIDE) = Some(full_path(directory.as_ref()));
}

/// Revient à la variable d'environnement ou au dossier par défaut (tests).
pub fn reset() {
    *lock(&OVERRIDE) = None;
}

fn full_path(path: &Path) -> PathBuf {
    absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Valeur de RADIO_SETTINGS_DIR, `None` si absente ou vide.
pub fn from_environment() -> Option<PathBuf> {
    let dir = env::var(SETTINGS_DIR_VARIABLE).ok()?;
    let dir = dir.trim();
    (!dir.is_empty()).then(|| full_path(Path::new(dir)))
}

/// Dossier donné par `--settings-dir <dossier>` ou `--settings-dir=<dossier>` ; `None` sans option (ou option sans valeur).
pub fn from_arguments<S: AsRef<str>>(args: &[S]) -> Option<String> {
    let clean = |value: &str| {
        let value = value.trim().trim_matches('"');
        (!value.is_empty()).then(|| value.to_owned())
    };
    for (i, arg) in args.iter().enumerate() {
        let arg = arg.as_ref();
        if let Some((name, value)) = arg.split_once('=')
            && name.eq_ignore_ascii_case(SETTINGS_DIR_OPTION)
        {
            return clean(value);
        }
        if arg.eq_ignore_ascii_case(SETTINGS_DIR_OPTION)
            && let Some(value) = args.get(i + 1).map(AsRef::as_ref).filter(|v| !v.starts_with("--"))
        {
            return clean(value);
        }
    }
    None
}

/// Un fichier du dossier des réglages (« client.json », « media-browser.json »…).
pub fn path_of(name: &str) -> PathBuf {
    settings_dir().join(name)
}
