//! Reglages serveur cle / valeur (table ServerSettings) : lecture et ecriture « upsert ». Les cles connues sont construites ici pour que l'hote (lecture
//! au demarrage) et l'API (modification a chaud) parlent du meme reglage.

use std::collections::HashMap;

use radio_contracts::{DateTime, text};

use crate::db_errors::DbError;
use crate::radio_db_context::RadioDb;
use crate::security_entities::ServerSettingRow;
use crate::{list, params};

#[derive(Clone)]
pub struct ServerSettingsStore {
    db: RadioDb,
}

macro_rules! station_keys {
    ($($(#[$doc:meta])* $name:ident = $prefix:literal;)*) => {$(
        $(#[$doc])*
        pub fn $name(station_code: &str) -> String {
            format!(concat!($prefix, ":{}"), station_code)
        }
    )*};
}

impl ServerSettingsStore {
    pub fn new(db: &RadioDb) -> Self {
        Self { db: db.clone() }
    }

    station_keys! {
        /// Retention des piges d'une station, en jours : « logger.retentionDays:RADIO ».
        logger_retention_key = "logger.retentionDays";
        /// Qualite des piges d'une station, debit MP3 en kb/s : « logger.bitrateKbps:RADIO ».
        logger_bitrate_key = "logger.bitrateKbps";
        /// Categories des bouche-trous courts (trous de moins de 60 s) d'une station, codes separes par des virgules :
        /// « filler.shortCategories:RADIO » = « COMBLAGES ». Absente = aucune (complement ADR-0011 du 2026-09-29).
        filler_short_key = "filler.shortCategories";
        /// Categories des bouche-trous longs d'une station, codes separes par des virgules ; absente = la musique de l'heure en cours.
        filler_long_key = "filler.longCategories";
        /// Categorie de secours d'une station (reprise apres silence, repli des bouche-trous) ; --emergency-category l'emporte au lancement.
        emergency_category_key = "emergencyCategory";
        /// Generation automatique de la programmation (complement ADR-0011 du 2026-09-30), lue a chaque tour par `radio-server run` :
        /// « scheduling.autoGenerate.enabled:RADIO » (on / off, defaut on), « .time » (heure locale, defaut 03:30), « .days » (jours generes d'avance,
        /// defaut 14), « .alertDays » (horizon sous lequel un incident est leve, defaut 7).
        auto_generate_enabled_key = "scheduling.autoGenerate.enabled";
        auto_generate_time_key = "scheduling.autoGenerate.time";
        auto_generate_days_key = "scheduling.autoGenerate.days";
        auto_generate_alert_days_key = "scheduling.autoGenerate.alertDays";
        /// Stereo Tool integre au serveur (ADR-0041), lus toutes les 2 s par `radio-server run` : « stereotool.enabled:RADIO » (on / off, defaut off ;
        /// RADIO_STEREOTOOL_CMD l'active aussi), « .cmd » (chemin de stereo_tool_cmd), « .webPort » (interface web, 8091 ; 0 = aucune), « .lowLatency » (-l, 0
        /// par defaut = non passe), « .delayMs » (retard commun du traite et du brut, 2000), « .bypass » (on / off : bypass operateur, persiste),
        /// « .latency » (« sha256/l0:trames », derniere latence calibree pour le preset actif et ce -l ; reprise seulement si la calibration echoue),
        /// « .outputGainDb » (niveau du traite servi aux sorties, en dB, de -24 a 0, 0 par defaut). Defauts du complement ADR-0041 du 2026-10-03 (avant :
        /// -l 2048, 750 ms).
        stereo_tool_enabled_key = "stereotool.enabled";
        stereo_tool_command_key = "stereotool.cmd";
        stereo_tool_web_port_key = "stereotool.webPort";
        stereo_tool_low_latency_key = "stereotool.lowLatency";
        stereo_tool_delay_key = "stereotool.delayMs";
        stereo_tool_bypass_key = "stereotool.bypass";
        stereo_tool_latency_key = "stereotool.latency";
        stereo_tool_output_gain_key = "stereotool.outputGainDb";
    }

    /// Dernier demarrage annonce aux alertes (ADR-0053) : « alerts.lastStart:RADIO », ou « alerts.lastStart:* » pour un serveur qui heberge plusieurs
    /// stations ; valeur « date|redemarrages non annonces depuis ».
    pub fn alerts_last_start_key(station_code: Option<&str>) -> String {
        format!("alerts.lastStart:{}", station_code.unwrap_or("*"))
    }

    /// Plusieurs cles en une requete ; les cles absentes ne figurent pas dans le resultat.
    pub async fn get_many(&self, keys: &[impl AsRef<str>]) -> Result<HashMap<String, String>, DbError> {
        let keys = list(keys.iter().map(AsRef::as_ref));
        let mut ctx = self.db.context();
        Ok(ctx
            .query::<ServerSettingRow>()
            .filter("`Key` IN ?", vec![keys])
            .columns("`Key`, `Value`")
            .await?
            .into_iter()
            .collect())
    }

    /// Supprime une cle (retour a la valeur par defaut). Faux si elle n'existait pas.
    pub async fn remove(&self, key: &str) -> Result<bool, DbError> {
        let mut ctx = self.db.context();
        let Some(row) = ctx.query::<ServerSettingRow>().filter("`Key` = ?", params![key]).first().await? else {
            return Ok(false);
        };
        ctx.remove(&row).await?;
        Ok(true)
    }

    pub async fn get(&self, key: &str) -> Result<Option<String>, DbError> {
        self.db
            .context()
            .query::<ServerSettingRow>()
            .filter("`Key` = ?", params![key])
            .column("`Value`")
            .await
    }

    /// Valeur entiere ; `None` si absente ou illisible.
    pub async fn get_int(&self, key: &str) -> Result<Option<i32>, DbError> {
        Ok(self.get(key).await?.and_then(|v| text::parse_int(&v)))
    }

    pub async fn set(&self, key: &str, value: &str) -> Result<(), DbError> {
        let mut ctx = self.db.context();
        match ctx
            .query::<ServerSettingRow>()
            .filter("`Key` = ?", params![key])
            .tracked_first()
            .await?
        {
            None => {
                ctx.add(&mut ServerSettingRow {
                    key: key.into(),
                    value: value.into(),
                    updated_at_utc: DateTime::utc_now(),
                })
                .await
            }
            Some(mut row) => {
                row.value = value.into();
                row.updated_at_utc = DateTime::utc_now();
                ctx.update(&mut row).await
            }
        }
    }

    pub async fn set_int(&self, key: &str, value: i32) -> Result<(), DbError> {
        self.set(key, &value.to_string()).await
    }
}
