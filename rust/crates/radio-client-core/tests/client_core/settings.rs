//! Réglages du poste (`client.json`), dossier des réglages, pilotes audio, ordre des antennes et thèmes.

use std::path::{MAIN_SEPARATOR, Path};

use radio_audio::recording::{AudioInputSettings, VoiceProcessorSettings};
use radio_audio::{AudioApi, AudioFormat};
use radio_client_core::client_config::{AudioBusConfig, ClientConfig, MicrophoneConfig, TrustedServerConfig, VoiceTrackingConfig};
use radio_client_core::{audio_api_policy, client_folders, client_themes, station_ordering};
use radio_contracts::{DateTime, ThemeColor, theme_guard};

use super::scratch::Scratch;

fn parse(json: &str) -> ClientConfig {
    ClientConfig::parse(json).unwrap()
}

fn with_server(url: &str) -> ClientConfig {
    let mut config = ClientConfig::new();
    config.server_url = url.to_owned();
    config
}

#[track_caller]
fn assert_reports(config: &ClientConfig, part: &str) {
    let errors = config.validate();
    assert!(errors.iter().any(|e| e.contains(part)), "« {part} » absent de {errors:?}");
}

#[test]
fn a_version_1_file_is_migrated_and_legacy_fields_are_not_written_back() {
    let v1 = r#"{"serverUrl":"http://s:8080","lastUser":"julie","audioDeviceId":"{wasapi-2}","audioApi":"WasapiExclusive","cacheBytes":2147483648}"#;
    let config = parse(v1);
    assert_eq!(config.config_version, 2);
    assert_eq!(config.pfl.device_id.as_deref(), Some("{wasapi-2}"));
    assert_eq!(config.pfl.api, "WasapiExclusive");
    assert_eq!(config.cartwall.device_id.as_deref(), Some("{wasapi-2}"));
    assert_eq!(config.air.device_id, None, "l'antenne reste sur le périphérique par défaut");
    assert_eq!(config.audio_device_id, None);
    let json = config.to_json().unwrap();
    assert!(!json.contains("audioDeviceId") && !json.contains("audioApi") && json.contains("\"configVersion\": 2"));
    assert_eq!(parse(&json).pfl.api, "WasapiExclusive", "la relecture d'un v2 est stable");
}

#[test]
fn validation_reports_each_problem_in_french() {
    let mut config = with_server("serveur:8080");
    config.pfl.latency_ms = 2;
    config.air.device_id = Some("asio:X".to_owned());
    config.server_path_prefix = Some("/srv".to_owned());
    config.cache_bytes = 10;
    config.voice_tracking.compressor_ratio = 50.0;
    for part in [
        "Adresse du serveur",
        "Latence PFL",
        "ASIO",
        "Correspondance de chemins",
        "Cache local",
        "ratio",
    ] {
        assert_reports(&config, part);
    }
    assert!(ClientConfig::new().validate().is_empty(), "les valeurs par défaut sont valides");
}

#[test]
fn trusted_servers_round_trip_in_json_are_validated_and_can_be_forgotten() {
    let lower: Vec<String> = (0..32).map(|i| format!("{:02x}", i * 7 % 256)).collect();
    let lower = lower.join(":");
    let canonical = lower.to_uppercase();
    let when = DateTime::utc(2026, 9, 25, 12, 0, 0);
    let mut config = with_server("https://serveur:8443");
    config.trust("Serveur", 8443, &lower, when);
    assert!(config.is_server_encrypted());
    assert!(config.trusted_server_for_current_url().is_some());

    let json = config.to_json().unwrap();
    for part in ["\"trustedServers\"", "\"fingerprintSha256\"", &canonical] {
        assert!(json.contains(part));
    }
    let mut back = parse(&json);
    assert_eq!(back.trusted_servers.len(), 1);
    let entry = &back.trusted_servers[0];
    assert_eq!((entry.host.as_str(), entry.port), ("serveur", 8443));
    assert_eq!(entry.fingerprint_sha256, canonical, "empreinte canonique, majuscules avec « : »");
    assert_eq!(entry.first_seen_utc, when);
    assert!(back.find_trusted_server("SERVEUR", 8443).is_some(), "hôte insensible à la casse");
    assert!(
        back.find_trusted_server("serveur", 8080).is_none(),
        "port différent = autre serveur"
    );
    assert!(!back.validate().iter().any(|e| e.contains("Certificat")));

    assert!(back.forget_trusted_server("serveur", 8443));
    assert!(!back.forget_trusted_server("serveur", 8443));
    assert!(back.trusted_servers.is_empty());
    assert!(back.trusted_server_for_current_url().is_none());

    assert!(
        parse(r#"{"serverUrl":"http://s:8080"}"#).trusted_servers.is_empty(),
        "un fichier antérieur n'a pas la liste"
    );
    assert!(ClientConfig::is_fingerprint(&canonical));
    assert!(!ClientConfig::is_fingerprint(&lower));
    assert_eq!(ClientConfig::normalize_fingerprint(&lower.replace(':', "")), canonical);
    let pinned = |host: &str, port, fingerprint: &str| {
        let mut config = ClientConfig::new();
        config.trusted_servers.push(TrustedServerConfig {
            host: host.to_owned(),
            port,
            fingerprint_sha256: fingerprint.to_owned(),
            ..TrustedServerConfig::default()
        });
        config
    };
    assert_reports(&pinned("serveur", 8443, "ZZ"), "Certificat épinglé pour « serveur:8443 »");
    assert_reports(&pinned("", 0, &canonical), "hôte et port");
}

#[test]
fn voice_tracking_config_maps_to_processor_settings() {
    let config = VoiceTrackingConfig {
        gate_threshold_dbfs: -50.0,
        compressor_ratio: 2.5,
        limiter_enabled: false,
        ..VoiceTrackingConfig::default()
    };
    let expected = VoiceProcessorSettings {
        gate_threshold_dbfs: -50.0,
        compressor_ratio: 2.5,
        limiter_enabled: false,
        ..VoiceProcessorSettings::default()
    };
    assert_eq!(config.to_processor_settings(), expected);
    assert_eq!(expected.high_pass_hz, 80.0);
}

/// Du test C# du même nom ; les libellés de l'écran reviennent à `radio-client-presentation`.
#[test]
fn audio_drivers_follow_the_system_and_the_settings_value_is_read_for_it() {
    // macOS : toute valeur, l'ancien défaut « WasapiShared » compris, ouvre Core Audio.
    for value in ["WasapiShared", "WasapiExclusive", "Asio", "CoreAudio", "Null", ""] {
        assert_eq!(audio_api_policy::resolve_for(value, true), AudioApi::CoreAudio, "{value}");
    }
    // Windows : la valeur telle quelle, « CoreAudio » (réglages venus d'un Mac) ou inconnue = WASAPI partagé.
    assert_eq!(audio_api_policy::resolve_for("WasapiExclusive", false), AudioApi::WasapiExclusive);
    assert_eq!(audio_api_policy::resolve_for("asio", false), AudioApi::Asio);
    for value in ["CoreAudio", "Null", "7", "Bidule", ""] {
        assert_eq!(audio_api_policy::resolve_for(value, false), AudioApi::WasapiShared, "{value}");
    }
    assert_eq!(audio_api_policy::default_for(true), AudioApi::CoreAudio);
    assert_eq!(audio_api_policy::default_for(false), AudioApi::WasapiShared);

    let pfl = |api: &str| {
        let mut config = ClientConfig::new();
        config.pfl.api = api.to_owned();
        config
    };
    assert!(pfl("CoreAudio").validate().is_empty(), "Core Audio est une API valide");
    assert_eq!(pfl("7").validate().len(), 1);
    assert_reports(&pfl("7"), "API audio PFL inconnue");
    assert_eq!(
        ClientConfig::new().pfl.api,
        "WasapiShared",
        "le défaut du fichier ne change pas : macOS le lit comme Core Audio"
    );
}

#[test]
fn the_pair_is_part_of_the_bus_settings_and_of_the_file() {
    let matrix = |channel_offset| AudioBusConfig {
        device_id: Some("{matrix}".to_owned()),
        channel_offset,
        ..AudioBusConfig::default()
    };
    assert!(!matrix(2).same_as(&matrix(0)), "changer de canaux rouvre la sortie");
    let mut config = ClientConfig::new();
    config.air.channel_offset = 6;
    config.cartwall.channel_offset = 2;
    let read = parse(&config.to_json().unwrap());
    assert_eq!(
        (read.air.channel_offset, read.cartwall.channel_offset, read.pfl.channel_offset),
        (6, 2, 0)
    );
}

// ------------------------------------------------------------------ mises à jour

fn update_url(server: &str, update: Option<&str>) -> Option<String> {
    let mut config = with_server(server);
    config.update_url = update.map(str::to_owned);
    config.effective_update_url()
}

#[test]
fn update_url_defaults_to_the_server_address_plus_updates() {
    let derived = |server| update_url(server, None);
    assert_eq!(derived("http://serveur:8080").as_deref(), Some("http://serveur:8080/updates/"));
    assert_eq!(
        derived("http://serveur:8080/").as_deref(),
        Some("http://serveur:8080/updates/"),
        "pas de double barre"
    );
    assert_eq!(
        derived("https://radio.example.org/antenne").as_deref(),
        Some("https://radio.example.org/antenne/updates/")
    );
    assert_eq!(ClientConfig::new().effective_update_url(), None, "sans serveur, pas de flux");
    assert_eq!(derived("serveur:8080"), None, "adresse sans schéma : pas de flux deviné");
}

#[test]
fn explicit_update_url_wins_and_always_ends_with_a_slash() {
    let explicit = |url| update_url("http://serveur:8080", Some(url));
    let feed = Some("http://cdn.example.org/radio/flux/".to_owned());
    assert_eq!(explicit("http://cdn.example.org/radio/flux"), feed);
    assert_eq!(explicit("  http://cdn.example.org/radio/flux/  "), feed);
    assert_eq!(
        explicit("   ").as_deref(),
        Some("http://serveur:8080/updates/"),
        "une adresse blanche vaut vide"
    );
    assert_eq!(ClientConfig::derive_update_url(None, None), None);
}

#[test]
fn update_url_is_persisted_and_validated() {
    let mut config = with_server("http://serveur:8080");
    let blank = config.to_json().unwrap();
    assert!(
        blank.contains("\"updateUrl\": null"),
        "le champ existe dans le fichier, vide = déduit du serveur"
    );
    config.update_url = Some("http://cdn.example.org/flux/".to_owned());
    let again = parse(&config.to_json().unwrap());
    assert_eq!(again.update_url, config.update_url);
    assert!(again.validate().is_empty());
    config.update_url = Some("pas-une-adresse".to_owned());
    assert_eq!(config.validate().len(), 1);
    assert_reports(&config, "mises à jour");
}

// ------------------------------------------------------------------ micro et volumes d'écoute

#[test]
fn channel_and_on_air_level_are_written_and_read_back_from_client_json() {
    let tmp = Scratch::new();
    let path = tmp.at("client.json");
    let mut config = ClientConfig::new();
    config.microphone = MicrophoneConfig {
        device_id: Some("{avio}".to_owned()),
        latency_ms: 10,
        channel_count: 1,
        channel_offset: 1,
        on_air_level_db: -4.5,
    };
    config.save(Some(&path)).unwrap();
    let json = tmp.text("client.json");
    for part in ["\"channelCount\": 1", "\"channelOffset\": 1", "\"onAirLevelDb\": -4.5"] {
        assert!(json.contains(part));
    }

    let mut back = ClientConfig::load(Some(&path));
    let mic = back.microphone.clone();
    assert_eq!((mic.channel_count, mic.channel_offset, mic.on_air_level_db), (1, 1, -4.5));
    assert_eq!(mic.channel_label(), "Canal 2");
    assert!(mic.same_as(&config.microphone));
    let input = AudioInputSettings {
        channel_offset: 1,
        channel_count: 1,
        ..AudioInputSettings::new(AudioApi::WasapiShared, Some("{avio}".to_owned()), AudioFormat::STUDIO48, 10)
    };
    assert_eq!(mic.to_input_settings(AudioApi::WasapiShared, AudioFormat::STUDIO48), input);

    let louder = MicrophoneConfig {
        on_air_level_db: 2.0,
        ..mic.clone()
    };
    assert!(!louder.same_as(&mic));
    assert!(louder.same_input_as(&mic), "le niveau ne rouvre pas l'entrée");
    let other = MicrophoneConfig {
        channel_offset: 0,
        ..mic.clone()
    };
    assert!(!other.same_input_as(&mic), "un autre canal rouvre l'entrée");

    // Ancien fichier sans ces champs : tous les canaux, 0 dB, comme avant.
    let old = parse(r#"{"configVersion":2,"microphone":{"deviceId":"x","latencyMs":20}}"#)
        .microphone
        .clone();
    assert_eq!((old.channel_count, old.channel_offset, old.on_air_level_db), (0, 0, 0.0));
    assert!(
        !old.to_input_settings(AudioApi::WasapiShared, AudioFormat::STUDIO48)
            .selects_channels()
    );

    back.microphone.on_air_level_db = 30.0;
    assert_reports(&back, "Niveau du micro à l'antenne");
}

#[test]
fn the_three_volumes_survive_a_round_trip_in_the_file() {
    let tmp = Scratch::new();
    let path = tmp.at("client.json");
    let mut config = ClientConfig::new();
    config.listen_volume.cue_percent = 80;
    config.listen_volume.mix_percent = 55;
    config.listen_volume.pfl_percent = 0;
    config.save(Some(&path)).unwrap();
    let read = ClientConfig::load(Some(&path));
    assert_eq!((read.listen_volume.cue_percent, read.listen_volume.mix_percent), (80, 55));
    assert_eq!(read.listen_volume.pfl_percent, 0, "0 % est un réglage, pas une absence");
    assert_eq!(read.draft().listen_volume, read.listen_volume);
    assert_eq!(parse(&config.to_json().unwrap()).listen_volume, config.listen_volume);
}

#[test]
fn a_file_without_the_keys_gives_full_volume_and_a_hand_edited_value_stays_in_range() {
    for (json, expected) in [
        (
            r#"{ "configVersion": 2, "serverUrl": "http://serveur:8080", "clientName": "STUDIO-1" }"#,
            (100, 100, 100),
        ),
        (r#"{ "listenVolume": null }"#, (100, 100, 100)),
        (r#"{ "listenVolume": { "mixPercent": 40 } }"#, (100, 40, 100)),
        (r#"{ "listenVolume": { "cuePercent": 400, "pflPercent": -3 } }"#, (100, 100, 0)),
    ] {
        let volume = &parse(json).listen_volume;
        assert_eq!((volume.cue_percent, volume.mix_percent, volume.pfl_percent), expected, "{json}");
    }
}

// ------------------------------------------------------------------ dossier des réglages

#[test]
fn settings_dir_option_is_read_in_both_forms() {
    let read = |args: &[&str]| client_folders::from_arguments(args);
    assert_eq!(read(&["--demo", "--settings-dir", r"D:\essai"]).as_deref(), Some(r"D:\essai"));
    assert_eq!(read(&[r#"--settings-dir="D:\essai 2""#]).as_deref(), Some(r"D:\essai 2"));
    assert_eq!(
        read(&["--settings-dir", "--demo"]),
        None,
        "une option sans valeur ne prend pas l'option suivante"
    );
    assert_eq!(read(&["--demo"]), None);
}

/// Du test C# du même nom ; les chemins des autres fichiers de réglages reviennent aux crates qui les écrivent. Un seul test touche au dossier du processus : les autres lisent des chemins
/// donnés.
#[test]
fn tests_run_with_a_redirected_settings_dir_and_every_default_path_follows_it() {
    let tmp = Scratch::new();
    client_folders::use_dir(tmp.dir());
    assert!(client_folders::is_redirected());
    assert_eq!(client_folders::settings_dir(), tmp.dir());
    assert!(!client_folders::settings_dir().starts_with(client_folders::default_dir()));
    assert_eq!(ClientConfig::default_path(), tmp.at("client.json"));
    client_folders::reset();
    assert_eq!(client_folders::settings_dir(), client_folders::default_dir());
    // Défaut du C# corrigé : sans dossier de données du système, le dossier des réglages devenait relatif, donc dépendant de l'endroit d'où le poste était lancé.
    assert!(client_folders::default_dir().is_absolute());
    assert!(
        client_folders::default_dir().ends_with(Path::new("RadioPlayout")),
        "{MAIN_SEPARATOR}"
    );
}

// ------------------------------------------------------------------ ordre des antennes, thèmes

fn owned(codes: &[&str]) -> Vec<String> {
    codes.iter().map(|c| (*c).to_owned()).collect()
}

#[test]
fn the_poste_order_comes_first_then_unknown_stations_in_server_order() {
    let server = ["DEMO", "ROCK", "JAZZ", "NEW", "KIDS"];
    let sort = |preferred: &[&str]| station_ordering::sort(server, |s| s, &owned(preferred));
    assert_eq!(sort(&["jazz", "GONE", "DEMO"]), ["JAZZ", "DEMO", "ROCK", "NEW", "KIDS"]);
    assert_eq!(sort(&[]), server);
}

#[test]
fn reordering_keeps_the_place_of_stations_absent_from_this_account() {
    assert_eq!(
        station_ordering::merge(&["ROCK", "DEMO"], &owned(&["DEMO", "OTHER", "ROCK", "rock", " "])),
        ["ROCK", "DEMO", "OTHER"]
    );
    assert_eq!(station_ordering::clean([" A ", "a", "", "B"]), ["A", "B"]);
    let many: Vec<String> = (0..300).map(|i| format!("S{i}")).collect();
    assert_eq!(station_ordering::merge(&many, &[]).len(), station_ordering::MAX_CODES);
}

#[test]
fn a_file_without_order_or_with_a_messy_one_reads_cleanly() {
    assert!(parse(r#"{"serverUrl":"https://serveur:8443"}"#).station_order.is_empty());
    assert!(parse(r#"{"stationOrder":null}"#).station_order.is_empty());
    assert_eq!(
        parse(r#"{"stationOrder":["JAZZ","jazz","","DEMO"]}"#).station_order,
        ["JAZZ", "DEMO"]
    );
}

#[test]
fn the_composer_reads_the_colors_named_in_the_description_and_always_passes_the_guard() {
    assert_eq!(client_themes::compose("les couleurs de ma radio"), None, "aucune couleur nommée");
    for description in [
        "bleu nuit avec des accents orange",
        "vert sapin et or",
        "rouge et noir",
        "tout en rose bonbon",
        "émeraude",
    ] {
        let guarded = theme_guard::repair(Some(&client_themes::compose(description).unwrap().colors));
        assert!(guarded.is_accepted(), "{description}");
        assert!(theme_guard::validate(Some(&guarded.colors)).is_empty(), "{description}");
    }
    let composed = client_themes::compose("bleu nuit avec des accents orange").unwrap();
    let hue = |token: &str| ThemeColor::parse(&composed.colors[token]).unwrap().to_hsl().0;
    assert!((200.0..=240.0).contains(&hue("Brush.Bg")), "bleu");
    assert!((15.0..=45.0).contains(&hue("Brush.Cue")), "orange");
}

// ------------------------------------------------------------------ défauts du C# corrigés

/// Le C# levait une exception (deux clés égales à la casse près) et repartait d'une configuration vide : serveur, périphériques et certificats perdus.
#[test]
fn two_shortcuts_differing_only_by_case_do_not_lose_the_whole_file() {
    let config = parse(r#"{"serverUrl":"http://s:8080","shortcuts":{"PlayNext":"F1","playnext":"F2"}}"#);
    assert_eq!(config.server_url, "http://s:8080");
    assert_eq!(config.shortcut("PLAYNEXT"), Some("F2"), "la dernière l'emporte");
}

#[test]
fn a_null_list_of_detached_screens_reads_as_none() {
    let config = parse(r#"{"serverUrl":"http://s:8080","detachedScreens":null}"#);
    assert_eq!(config.server_url, "http://s:8080");
    assert!(config.detached_screens.is_empty());
}

#[test]
fn an_unreadable_file_gives_a_new_configuration_that_still_knows_its_path() {
    let tmp = Scratch::new();
    let path = tmp.write("client.json", "{ \"serverUrl\": \"http://s");
    let config = ClientConfig::load(Some(&path));
    assert_eq!(config.server_url, ClientConfig::new().server_url);
    assert_eq!(config.storage_path.as_deref(), Some(path.as_path()));
}
