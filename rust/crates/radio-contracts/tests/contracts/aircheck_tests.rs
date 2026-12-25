//! Piges : la partie contrat de `AircheckApiTests` et de `AircheckCatalogTests`. La clé du réglage en base et le catalogue des fichiers se testent avec leurs crates.

use chrono::NaiveDate;
use radio_contracts::aircheck_conventions::*;
use radio_contracts::{AircheckSettingsDto, AircheckSettingsUpdateDto, json};

#[test]
fn settings_without_the_quality_field_read_as_the_default_and_an_update_without_it_leaves_it_alone() {
    // Ajout compatible du contrat : un serveur ou un client anterieur ne connait pas bitrateKbps.
    let dto: AircheckSettingsDto =
        json::from_str(r#"{"retentionDays":30,"rootDirectory":"/piges/RADIO","usedBytes":10,"freeBytes":20,"filesKept":3}"#).unwrap();
    assert_eq!(dto.bitrate_kbps, 128, "champ absent : la valeur par defaut du contrat");
    assert_eq!(dto.retention_days, 30);
    let update: AircheckSettingsUpdateDto = json::from_str(r#"{"retentionDays":45}"#).unwrap();
    assert_eq!(update.bitrate_kbps, None, "un client anterieur ne touche pas a la qualite");
    assert_eq!(BITRATE_CHOICES, [64, 96, 128, 160, 192, 256, 320]);
    assert!(is_valid_bitrate(128));
    assert!(!is_valid_bitrate(112), "pas de valeur libre");
}

#[test]
fn codec_drives_extension_content_type_and_download_name() {
    let day = NaiveDate::from_ymd_opt(2026, 1, 2).unwrap();
    assert_eq!(file_name("AUTRE", day, 0, "mp3"), "AUTRE_2026-01-02_00h.mp3");
    assert_eq!([1, 365, 0, 366].map(is_valid_retention), [true, true, false, false]);
}
