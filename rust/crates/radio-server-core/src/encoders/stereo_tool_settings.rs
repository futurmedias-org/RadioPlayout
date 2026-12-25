//! Porte de `Encoders/StereoToolSettings.cs` : reglages en base du traitement Stereo Tool integre d'une station (ADR-0041), ecrits ici pour la ligne de
//! commande (`stereotool enable / disable / bypass / level`), l'API et l'administration web (ADR-0044) : memes cles, memes bornes. Le serveur qui tient
//! la station les relit toutes les 2 s ([`StereoToolService`](super::StereoToolService)).

use radio_contracts::text::{fixed, is_blank};
use radio_server_data::{DbError, ServerSettingsStore};

use super::StereoToolStore;
use crate::error::Result;

pub const MIN_DELAY_MS: i32 = 100;
pub const MAX_DELAY_MS: i32 = 5000;
pub const MAX_LOW_LATENCY: i32 = 32_768;
/// Niveau des sorties « traité », brut de remplacement compris : une reduction seulement (Stereo Tool sort deja a son plafond), par pas de 0,5 dB.
pub const MIN_OUTPUT_GAIN_DB: f64 = -24.0;
pub const MAX_OUTPUT_GAIN_DB: f64 = 0.0;

/// Ce qu'une activation remplace en base ; un champ absent garde sa valeur.
#[derive(Debug, Clone, Copy, Default)]
pub struct StereoToolValues<'v> {
    /// Chemin du binaire.
    pub command: Option<&'v str>,
    /// Port de l'interface web.
    pub web_port: Option<i32>,
    /// Retard commun du traite et du brut.
    pub delay_ms: Option<i32>,
    /// `-l`.
    pub low_latency: Option<i32>,
}

/// Active le traitement integre ; les valeurs donnees remplacent celles en base, bornees comme la ligne de commande l'a toujours fait. Cree les dossiers
/// de la station (presets, licence).
pub async fn enable(
    settings: &ServerSettingsStore,
    store: &StereoToolStore,
    station_code: &str,
    values: StereoToolValues<'_>,
) -> Result<()> {
    settings
        .set(&ServerSettingsStore::stereo_tool_enabled_key(station_code), "on")
        .await?;
    if let Some(command) = values.command.filter(|c| !is_blank(Some(c))) {
        settings
            .set(&ServerSettingsStore::stereo_tool_command_key(station_code), command.trim())
            .await?;
    }
    if let Some(port) = values.web_port {
        settings
            .set_int(&ServerSettingsStore::stereo_tool_web_port_key(station_code), port.clamp(0, 65_535))
            .await?;
    }
    if let Some(delay) = values.delay_ms {
        let delay = delay.clamp(MIN_DELAY_MS, MAX_DELAY_MS);
        settings
            .set_int(&ServerSettingsStore::stereo_tool_delay_key(station_code), delay)
            .await?;
    }
    if let Some(l) = values.low_latency {
        let l = l.clamp(0, MAX_LOW_LATENCY);
        settings
            .set_int(&ServerSettingsStore::stereo_tool_low_latency_key(station_code), l)
            .await?;
    }
    store.ensure_directories()?;
    Ok(())
}

/// Desactive le traitement integre (les sorties prennent le bus, au niveau regle) ; RADIO_STEREOTOOL_CMD l'active quand meme.
pub async fn disable(settings: &ServerSettingsStore, station_code: &str) -> std::result::Result<(), DbError> {
    settings
        .set(&ServerSettingsStore::stereo_tool_enabled_key(station_code), "off")
        .await
}

/// Bypass operateur persiste : vrai = son brut aligne a l'antenne, Stereo Tool continue de tourner.
pub async fn set_bypass(settings: &ServerSettingsStore, station_code: &str, bypass: bool) -> std::result::Result<(), DbError> {
    let value = if bypass { "on" } else { "off" };
    settings
        .set(&ServerSettingsStore::stereo_tool_bypass_key(station_code), value)
        .await
}

/// Niveau borne (-24 a 0 dB) et arrondi au demi-decibel ; une valeur non finie vaut 0 (jamais -0, qui s'ecrirait « -0.0 »).
pub fn clamp_output_gain_db(db: f64) -> f64 {
    if !db.is_finite() {
        return 0.0;
    }
    let kept = (db.clamp(MIN_OUTPUT_GAIN_DB, MAX_OUTPUT_GAIN_DB) * 2.0).round() / 2.0;
    if kept == 0.0 { 0.0 } else { kept }
}

/// Valeur en base (« -3.5 ») ; absente ou illisible = 0 dB.
pub fn parse_output_gain_db(value: Option<&str>) -> f64 {
    value.and_then(|v| v.trim().parse().ok()).map_or(0.0, clamp_output_gain_db)
}

/// Niveau des sorties « traité » (reduction en dB) ; rend la valeur gardee, bornee.
pub async fn set_output_gain(settings: &ServerSettingsStore, station_code: &str, db: f64) -> std::result::Result<f64, DbError> {
    let kept = clamp_output_gain_db(db);
    settings
        .set(&ServerSettingsStore::stereo_tool_output_gain_key(station_code), &fixed(kept, 1))
        .await?;
    Ok(kept)
}
