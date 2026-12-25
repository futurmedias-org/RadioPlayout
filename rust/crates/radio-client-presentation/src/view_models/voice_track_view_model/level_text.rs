//! Niveaux et reglages de son d'une voix, ecrits pour l'animateur.

use radio_contracts::{text::fixed, voice_overlay_rules};

use crate::{
    numbers::{french, french_fixed},
    view_models::time_text::MINUS,
};

const METER_FLOOR_DBFS: f64 = -60.0;
const HOT_THRESHOLD_DBFS: f64 = -6.0;
const LOW_THRESHOLD_DBFS: f64 = -30.0;

/// « +2,5 dB », « −3 dB », « 0 dB ».
pub fn gain(db: f64) -> String {
    if db.abs() < 0.05 {
        return "0 dB".to_owned();
    }
    format!("{}{} dB", if db > 0.0 { "+" } else { MINUS }, french(db.abs(), 1))
}

pub fn has_no_duck(db: f64) -> bool {
    db > -0.05
}

/// « −12 dB », « pas de baisse ».
pub fn duck(db: f64) -> String {
    if has_no_duck(db) {
        return "pas de baisse".to_owned();
    }
    format!("{MINUS}{} dB", fixed(db.abs(), 0))
}

/// Gain lineaire d'une baisse ; 1 sans baisse.
pub fn duck_gain(db: f64) -> f64 {
    if has_no_duck(db) { 1.0 } else { 10f64.powf(db / 20.0) }
}

fn is_audible(peak_dbfs: f64) -> bool {
    peak_dbfs.is_finite() && peak_dbfs > METER_FLOOR_DBFS
}

/// Crete d'entree ramenee a 0..1 sur l'echelle −60..0 dBFS.
pub fn level(peak_dbfs: f64) -> f64 {
    if peak_dbfs.is_finite() {
        ((peak_dbfs - METER_FLOOR_DBFS) / -METER_FLOOR_DBFS).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Valeur brute, pour l'infobulle du vumetre.
pub fn input(peak_dbfs: f64) -> String {
    if is_audible(peak_dbfs) {
        format!("{} dBFS", french_fixed(peak_dbfs, 1))
    } else {
        "−∞ dBFS".to_owned()
    }
}

pub fn is_hot(peak_dbfs: f64) -> bool {
    peak_dbfs > HOT_THRESHOLD_DBFS
}

/// Zone ecrite du vumetre.
pub fn zone(peak_dbfs: f64) -> &'static str {
    if !is_audible(peak_dbfs) {
        ""
    } else if is_hot(peak_dbfs) {
        "trop fort"
    } else if peak_dbfs < LOW_THRESHOLD_DBFS {
        "trop bas"
    } else {
        "bon"
    }
}

pub fn is_compressing(reduction_db: f64) -> bool {
    reduction_db >= 0.5
}

pub fn compression(reduction_db: f64) -> String {
    if reduction_db >= 0.05 {
        format!("Compression {MINUS}{} dB", french_fixed(reduction_db, 1))
    } else {
        String::new()
    }
}

/// Le gate ferme coupe le bruit de fond.
pub fn gate(is_open: bool) -> &'static str {
    if is_open { "Voix détectée" } else { "Silence" }
}

pub const MIN_DUCK_DB: f64 = voice_overlay_rules::MIN_DUCK_DB;
pub const MIN_GAIN_DB: f64 = voice_overlay_rules::MIN_GAIN_DB;
pub const MAX_GAIN_DB: f64 = voice_overlay_rules::MAX_GAIN_DB;
