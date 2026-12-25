//! Lignes de `AircheckCatalogTests` et `AircheckApiTests` sur les conventions des piges.

use chrono::NaiveDate;
use radio_contracts::{AircheckSettingsDto, AircheckSettingsUpdateDto, StreamCodec, aircheck_conventions, json};
use radio_server_core::grid_time::find_time_zone;
use radio_server_data::ServerSettingsStore;
use radio_server_encoders::AircheckCatalog;

use crate::common::TempDir;

#[test]
fn codec_drives_extension_content_type_and_download_name() {
    let root = TempDir::new("piges");
    let paris = find_time_zone(Some("Europe/Paris"));
    let day = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
    let opus = AircheckCatalog::new(root.path(), "RADIO", paris, StreamCodec::Opus, None);
    assert_eq!((opus.extension(), opus.content_type()), (".ogg", "audio/ogg"));
    assert_eq!(opus.download_name(day(2026, 9, 23), 5), "RADIO_2026-09-23_05h.ogg");
    let flac = AircheckCatalog::new(root.path(), "RADIO", paris, StreamCodec::Flac, None);
    assert_eq!(flac.extension(), ".ogg", "FLAC en conteneur Ogg, comme Opus (ADR-0040)");
    assert_eq!(flac.content_type(), "audio/ogg");
    assert_eq!(
        aircheck_conventions::file_name("AUTRE", day(2026, 1, 2), 0, "mp3"),
        "AUTRE_2026-01-02_00h.mp3"
    );
    let valid = [1, 365, 0, 366].map(aircheck_conventions::is_valid_retention);
    assert_eq!(valid, [true, true, false, false]);
}

#[test]
fn settings_without_the_quality_field_read_as_the_default_and_an_update_without_it_leaves_it_alone() {
    // Ajout compatible du contrat : un serveur ou un client anterieur ne connait pas bitrateKbps.
    let settings = r#"{"retentionDays":30,"rootDirectory":"/piges/RADIO","usedBytes":10,"freeBytes":20,"filesKept":3}"#;
    let dto: AircheckSettingsDto = json::WEB.from_str(settings).unwrap();
    assert_eq!(dto.bitrate_kbps, 128, "champ absent : la valeur par defaut du contrat");
    assert_eq!(dto.retention_days, 30);
    let update: AircheckSettingsUpdateDto = json::WEB.from_str(r#"{"retentionDays":45}"#).unwrap();
    assert_eq!(update.bitrate_kbps, None, "un client anterieur ne touche pas a la qualite");
    assert_eq!(aircheck_conventions::BITRATE_CHOICES, [64, 96, 128, 160, 192, 256, 320]);
    assert!(aircheck_conventions::is_valid_bitrate(128));
    assert!(!aircheck_conventions::is_valid_bitrate(112), "pas de valeur libre");
    assert_eq!(ServerSettingsStore::logger_bitrate_key("RADIO"), "logger.bitrateKbps:RADIO");
}
