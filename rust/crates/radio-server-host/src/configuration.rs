//! Configuration : variables d'environnement `RADIO_*` seulement (docs/configuration.md).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock};

use radio_audio::FfmpegDecoderFactory;
use radio_audio::analysis::AudioAnalyzer;
use radio_contracts::text::parse_int;
use radio_server_core::encoders::StereoToolStore;
use radio_server_data::{DbError, DbProvider, RadioDb};
use regex::Regex;

/// `RADIO_DB` se lit `DB`, `RADIO_Logging__Directory` se lit `Logging:Directory` ; la casse ne compte pas.
pub struct Configuration(HashMap<String, String>);

impl Configuration {
    pub fn from_environment() -> Self {
        Self::from_variables(
            std::env::vars_os().filter_map(|(name, value)| Some((name.into_string().ok()?, value.to_string_lossy().into_owned()))),
        )
    }

    fn from_variables(variables: impl IntoIterator<Item = (String, String)>) -> Self {
        let named = variables
            .into_iter()
            .filter(|(name, _)| name.get(..6).is_some_and(|prefix| prefix.eq_ignore_ascii_case("RADIO_")))
            .map(|(name, value)| (name[6..].replace("__", ":").to_lowercase(), value));
        Configuration(named.collect())
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(&key.to_lowercase()).map(String::as_str)
    }

    pub fn owned(&self, key: &str) -> Option<String> {
        self.get(key).map(str::to_owned)
    }

    pub fn int(&self, key: &str) -> Option<i32> {
        self.get(key).and_then(parse_int)
    }

    /// Valeur sans ses espaces ; `None` si elle est vide.
    pub fn trimmed(&self, key: &str) -> Option<String> {
        self.get(key).map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned)
    }
}

/// Dossier du programme : les dossiers de donnees y sont par defaut.
pub fn base_directory() -> PathBuf {
    let program = std::env::current_exe().ok();
    program
        .as_deref()
        .and_then(Path::parent)
        .map_or_else(|| PathBuf::from("."), Path::to_owned)
}

/// Reglages communs a toutes les commandes.
pub struct Settings {
    pub config: Configuration,
    pub provider: DbProvider,
    pub connection_string: String,
    /// Identite du serveur dans le verrou d'antenne (ADR-0008) : RADIO_INSTANCE_ID pour un conteneur, dont le nom change a chaque pod.
    pub instance_id: String,
    pub db_wait_seconds: i32,
    pub ffmpeg: Option<String>,
    pub voice_track_root: PathBuf,
    pub updates_root: PathBuf,
    pub tls_directory: PathBuf,
    pub stereo_tool_root: PathBuf,
    pub media_root: Option<PathBuf>,
    pub stereo_tool_ui_url: Option<String>,
    db: OnceLock<RadioDb>,
}

impl Settings {
    pub fn read(config: Configuration) -> Result<Self, DbError> {
        let base = base_directory();
        let directory = |key: &str, name: &str| config.get(key).map_or_else(|| base.join(name), PathBuf::from);
        let provider = DbProvider::parse(config.get("DB_PROVIDER"))?;
        let default_connection = match provider {
            DbProvider::Sqlite => "Data Source=radio.db",
            DbProvider::MariaDb => "Server=localhost;Port=3306;Database=radio;User=radio;Password=radio",
        };
        Ok(Settings {
            provider,
            connection_string: config.owned("DB").unwrap_or_else(|| default_connection.to_owned()),
            instance_id: config.trimmed("INSTANCE_ID").unwrap_or_else(machine_name),
            db_wait_seconds: config.int("DB_WAIT").unwrap_or(0).max(0),
            ffmpeg: config
                .owned("FFMPEG")
                .filter(|path| !path.is_empty())
                .or_else(|| FfmpegDecoderFactory::locate().map(|path| path.to_string_lossy().into_owned())),
            voice_track_root: directory("VT_ROOT", "voicetracks"),
            updates_root: directory("UPDATES_ROOT", "updates"),
            tls_directory: directory("TLS_DIR", "tls"),
            stereo_tool_root: StereoToolStore::default_root(config.get("STEREOTOOL_DIR"), &base),
            media_root: config.trimmed("MEDIA_ROOT").map(PathBuf::from),
            stereo_tool_ui_url: config.trimmed("STEREOTOOL_UI_URL"),
            db: OnceLock::new(),
            config,
        })
    }

    /// La base, ouverte a la premiere demande.
    pub fn db(&self) -> Result<&RadioDb, DbError> {
        if let Some(db) = self.db.get() {
            return Ok(db);
        }
        let db = RadioDb::open(self.provider, &self.connection_string)?;
        Ok(self.db.get_or_init(|| db))
    }

    pub fn opened_db(&self) -> Option<&RadioDb> {
        self.db.get()
    }

    pub fn analyzer(&self) -> Option<Arc<AudioAnalyzer>> {
        let ffmpeg = self.ffmpeg.as_ref()?;
        Some(Arc::new(AudioAnalyzer::new(Arc::new(FfmpegDecoderFactory::new(ffmpeg)))))
    }

    /// Chaine de connexion sans son mot de passe, pour le journal.
    pub fn masked_connection(&self) -> String {
        mask(&self.connection_string)
    }
}

pub fn machine_name() -> String {
    hostname::get().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn mask(connection_string: &str) -> String {
    static SECRET: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)(password|pwd)\s*=\s*("[^"]*"|'[^']*'|[^;]*)"#).expect("expression valide"));
    SECRET.replace_all(connection_string, "$1=***").into_owned()
}

/// Version affichee : celle du programme, commune au serveur, au poste et a l'image.
pub fn server_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
