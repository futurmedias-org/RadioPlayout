//! `SettingsTests.cs` : le brouillon de « Ce poste ». Les reglages eux-memes sont verifies dans `radio-client-core`.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use async_trait::async_trait;
use radio_audio::{AudioApi, AudioDeviceInfo, recording::AudioInputDeviceInfo};
use radio_automation::{SystemClock, remote::ConsoleMapping};
use radio_client_core::{
    Progress, SharedConfig,
    client_config::{AudioBusConfig, ClientConfig, MicrophoneConfig},
    settings::{AudioDeviceCatalog, BusKind, SettingsApplyResult},
};
use radio_client_presentation::{
    abstractions::Answer,
    services::{AppUpdateService, StubDialogService, UpdateCandidate, UpdateChannel, answered, wording},
    settings::{PosteSettingsApplier, SettingsApplier, reserved},
    shortcuts::{ShortcutScope, shortcut_catalog},
    view_models::{
        ConsoleSettingsOptions, ConsoleSettingsViewModel, cue_editor_view_model,
        settings_view_model::{
            AudioApiOption, AudioDevices, BusSettingsViewModel, DeviceOption, SettingsOptions, SettingsViewModel, ShortcutRowViewModel,
        },
    },
};
use radio_contracts::{DateTime, DateTimeKind};

use crate::{
    harness::{Scratch, wait},
    support::{finish, run},
};

pub struct FakeCatalog;

fn output(id: &str, name: &str, api: AudioApi, is_default: bool, channels: usize) -> AudioDeviceInfo {
    AudioDeviceInfo {
        id: id.to_owned(),
        name: name.to_owned(),
        api,
        is_default,
        channels,
    }
}

impl AudioDeviceCatalog for FakeCatalog {
    fn outputs(&self) -> Vec<AudioDeviceInfo> {
        vec![
            output("{wasapi-1}", "Haut-parleurs (Realtek)", AudioApi::WasapiShared, true, 2),
            output("{wasapi-1}", "Haut-parleurs (Realtek)", AudioApi::WasapiExclusive, true, 2),
            output("{wasapi-2}", "Casque USB", AudioApi::WasapiShared, false, 8),
            output("asio:Focusrite USB", "Focusrite USB", AudioApi::Asio, false, 0),
        ]
    }

    fn inputs(&self) -> Vec<AudioInputDeviceInfo> {
        vec![AudioInputDeviceInfo {
            id: "{mic-1}".to_owned(),
            name: "Micro USB".to_owned(),
            api: AudioApi::WasapiShared,
            is_default: true,
            channels: 2,
            sample_rate: 48000,
        }]
    }
}

#[derive(Default)]
struct RecordingApplier {
    air_held: bool,
    applied: RefCell<Vec<(ClientConfig, ClientConfig)>>,
    tested: RefCell<Vec<(BusKind, AudioBusConfig)>>,
    restart_required: Cell<bool>,
}

impl SettingsApplier for RecordingApplier {
    fn is_air_held(&self) -> bool {
        self.air_held
    }

    fn apply(&self, previous: ClientConfig, next: ClientConfig) -> Answer<SettingsApplyResult> {
        self.applied.borrow_mut().push((previous, next));
        answered(SettingsApplyResult {
            restart_required: self.restart_required.get(),
            ..SettingsApplyResult::success(["PFL : sortie rouverte"])
        })
    }

    fn test_bus(&self, bus: BusKind, settings: AudioBusConfig) -> Answer<Option<String>> {
        self.tested.borrow_mut().push((bus, settings));
        answered(None)
    }
}

struct Bench {
    config: SharedConfig,
    applier: Rc<RecordingApplier>,
    vm: Rc<SettingsViewModel>,
    _scratch: Scratch,
}

fn create_with(setup: impl FnOnce(&mut ClientConfig), air_held: bool) -> Bench {
    create_on(Arc::new(FakeCatalog), None, setup, air_held)
}

fn create_on(
    catalog: Arc<dyn AudioDeviceCatalog + Send + Sync>,
    updates: Option<Rc<AppUpdateService>>,
    setup: impl FnOnce(&mut ClientConfig),
    air_held: bool,
) -> Bench {
    let scratch = Scratch::new();
    let config = scratch.config();
    config.update(|config| {
        config.server_url = "http://serveur:8080".to_owned();
        setup(config);
    });
    let applier = Rc::new(RecordingApplier {
        air_held,
        ..RecordingApplier::default()
    });
    let dialogs = Rc::new(StubDialogService::default());
    let mapping = ConsoleMapping {
        storage_path: Some(scratch.dir().join("console.json")),
        ..ConsoleMapping::default()
    };
    let console = ConsoleSettingsOptions {
        service: None,
        dialogs: dialogs.clone(),
        clipboard: None,
        can_edit: true,
        clock: Arc::new(SystemClock),
    };
    let vm = SettingsViewModel::new(
        SettingsOptions {
            config: config.clone(),
            devices: AudioDevices::of(&*catalog),
            catalog,
            applier: applier.clone(),
            dialogs,
            updates,
            console_service: None,
            reserved,
        },
        ConsoleSettingsViewModel::new(mapping, console),
    );
    Bench {
        config,
        applier,
        vm,
        _scratch: scratch,
    }
}

fn create() -> Bench {
    create_with(|_| {}, false)
}

impl Bench {
    fn bus(&self, kind: BusKind) -> Rc<BusSettingsViewModel> {
        self.vm.buses.iter().find(|bus| bus.kind == kind).unwrap().clone()
    }

    fn output(&self, id: &str) -> Rc<DeviceOption> {
        let devices = self.vm.output_devices.iter();
        devices.into_iter().find(|device| device.id.as_deref() == Some(id)).unwrap().clone()
    }

    fn shortcut(&self, key: &str) -> Rc<ShortcutRowViewModel> {
        self.vm.shortcuts.iter().find(|row| row.definition.key == key).unwrap().clone()
    }

    fn save(&self) {
        finish(&self.vm.apply_command);
    }

    fn file(&self) -> ClientConfig {
        ClientConfig::load(Some(&self.config.storage_path()))
    }

    #[track_caller]
    fn assert_saved(&self) {
        assert!(!self.vm.has_error.get(), "{}", self.vm.status.get());
        assert!(self.vm.status.get().starts_with("Paramètres enregistrés"));
    }
}

#[test]
fn settings_shows_the_pinned_certificate_and_forgets_it_immediately() {
    let fingerprint = (0..32).map(|i| format!("{:02X}", 255 - i)).collect::<Vec<_>>().join(":");
    let when = DateTime::new(
        chrono::NaiveDate::from_ymd_opt(2026, 9, 25).unwrap().and_hms_opt(8, 15, 0).unwrap(),
        DateTimeKind::Utc,
    );
    let bench = create_with(
        |config| {
            config.server_url = "https://serveur:8443".to_owned();
            config.trust("serveur", 8443, &fingerprint, when);
        },
        false,
    );
    let vm = &bench.vm;
    let trusted = || bench.config.read(|config| config.trusted_servers.len());
    assert!(vm.has_trusted_fingerprint());
    let local = radio_client_presentation::local_time::to_local(when).format("%d/%m/%Y %H:%M");
    assert_eq!(
        vm.server_certificate_text(),
        format!("Certificat du serveur : empreinte SHA-256 {fingerprint}, auto-signé, enregistré le {local}.")
    );
    assert_eq!(vm.effective_update_url_text(), "Flux utilisé : https://serveur:8443/updates/");

    vm.server_url.set("http://serveur:8080");
    assert!(!vm.has_trusted_fingerprint());
    assert!(vm.server_certificate_text().starts_with("Connexion non chiffrée (http)"));
    finish(&vm.forget_fingerprint_command);
    assert!(vm.has_error.get());
    assert!(vm.status.get().contains("n'est pas en https"));
    assert_eq!(trusted(), 1, "rien n'a ete oublie");

    vm.server_url.set("https://serveur:8443");
    finish(&vm.forget_fingerprint_command);
    assert!(!vm.has_error.get(), "{}", vm.status.get());
    assert_eq!(
        vm.status.get(),
        "Empreinte oubliée : le prochain contact avec serveur:8443 enregistrera le certificat présenté."
    );
    assert_eq!(trusted(), 0);
    assert!(bench.config.storage_path().is_file(), "ecrit tout de suite, sans Enregistrer");
    assert!(bench.file().trusted_servers.is_empty());
    assert!(!vm.has_trusted_fingerprint());
    assert!(
        vm.server_certificate_text()
            .starts_with("Certificat du serveur : aucune empreinte enregistrée")
    );
    finish(&vm.forget_fingerprint_command);
    assert_eq!(vm.status.get(), "Aucune empreinte enregistrée pour serveur:8443.");
}

#[test]
fn devices_are_listed_once_with_a_default_entry_and_missing_ones_are_flagged() {
    let gone = "{disparu-1234567890}";
    let bench = create_with(|config| config.pfl.device_id = Some(gone.to_owned()), false);
    let devices = &bench.vm.output_devices;
    assert_eq!(devices[0].id, None);
    let count = |id: &str| devices.iter().filter(|device| device.id.as_deref() == Some(id)).count();
    assert_eq!(count("{wasapi-1}"), 1, "WASAPI partage et exclusif sont le meme peripherique");
    assert!(bench.output("asio:Focusrite USB").name.contains("ASIO"));
    let missing = bench.output(gone);
    assert!(!missing.present);
    assert!(missing.label().ends_with("(absent)"));
    assert!(
        Rc::ptr_eq(&bench.bus(BusKind::Pfl).device.get(), &missing),
        "le reglage actuel reste visible"
    );
    assert_eq!(bench.vm.input_devices.len(), 2);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn choosing_an_asio_driver_switches_the_api_and_back() {
    let bench = create();
    let pfl = bench.bus(BusKind::Pfl);
    pfl.device.set(bench.output("asio:Focusrite USB"));
    assert_eq!(pfl.api.get(), AudioApi::Asio);
    pfl.device.set(bench.output("{wasapi-2}"));
    assert_eq!(pfl.api.get(), AudioApi::WasapiShared);
}

#[test]
fn another_device_offers_its_own_channels_and_a_pair_it_does_not_have_falls_back_to_the_first() {
    let bench = create();
    let pfl = bench.bus(BusKind::Pfl);
    pfl.device.set(bench.output("{wasapi-2}"));
    let pairs = pfl.channel_options();
    assert_eq!(pairs.len(), 7, "toutes les paires consecutives");
    pfl.set_selected_channel_option(Some(pairs[6].clone()));
    assert_eq!(pfl.to_config().channel_offset, 6);
    pfl.device.set(bench.output("{wasapi-1}"));
    assert_eq!(pfl.to_config().channel_offset, 0);

    let kept = create_with(|config| config.pfl.channel_offset = 4, false);
    let pfl = kept.bus(BusKind::Pfl);
    assert_eq!(
        pfl.selected_channel_option().unwrap().offset,
        4,
        "un reglage hors du peripherique est montre tel quel"
    );
    assert!(!kept.vm.is_dirty());
}

#[test]
fn save_validates_applies_persists_and_closes() {
    let bench = create();
    let vm = &bench.vm;
    let pfl = bench.bus(BusKind::Pfl);
    pfl.device.set(bench.output("{wasapi-2}"));
    pfl.latency_ms.set(30);
    vm.cache_mb.set(512);
    bench.shortcut("PlayNext").gesture.set("Ctrl+Space");
    bench.save();

    bench.assert_saved();
    let applied = bench.applier.applied.borrow();
    let [(previous, next)] = &applied[..] else { panic!() };
    assert_eq!(next.pfl.device_id.as_deref(), Some("{wasapi-2}"));
    assert_eq!(next.pfl.latency_ms, 30);
    assert_eq!(previous.pfl.device_id, None);
    bench.config.read(|config| {
        assert_eq!(config.pfl.device_id.as_deref(), Some("{wasapi-2}"));
        assert_eq!(config.cache_bytes, 512 * 1024 * 1024);
        assert_eq!(config.shortcuts["PlayNext"], "Ctrl+Space");
        assert!(!config.shortcuts.contains_key("Fade"), "les valeurs par defaut ne sont pas ecrites");
    });
    assert_eq!(bench.file().pfl.latency_ms, 30);
    assert!(vm.status.get().contains("PFL : sortie rouverte"));
}

#[test]
fn invalid_draft_is_refused_before_anything_is_applied_or_written() {
    let bench = create();
    bench.bus(BusKind::Cartwall).latency_ms.set(1000);
    bench.shortcut("Fade").gesture.set("Ctrl+Return"); // doublon avec ON
    bench.shortcut("Stop").gesture.set("N'importe quoi");
    bench.save();
    let status = bench.vm.status.get();
    assert!(bench.vm.has_error.get() && bench.vm.footer_is_error());
    for problem in ["Latence cartwall", "partagent", "illisible"] {
        assert!(status.contains(problem), "{status}");
    }
    assert!(bench.applier.applied.borrow().is_empty());
    assert!(!bench.config.storage_path().exists());
}

#[test]
fn air_output_cannot_change_while_this_desk_holds_the_air() {
    let bench = create_with(|_| {}, true);
    let air = bench.bus(BusKind::Air);
    assert!(bench.vm.is_air_locked && air.is_locked);
    air.device.set(bench.output("{wasapi-2}"));
    bench.save();
    assert!(bench.vm.has_error.get());
    assert!(bench.vm.status.get().contains("tient l'antenne"));
    assert!(bench.applier.applied.borrow().is_empty());
}

#[test]
fn restart_required_keeps_the_window_open_and_says_so() {
    let bench = create();
    bench.applier.restart_required.set(true);
    bench.bus(BusKind::Cartwall).device.set(bench.output("{wasapi-2}"));
    bench.save();
    bench.assert_saved();
    assert!(bench.vm.status.get().contains("prochain lancement"));
}

#[test]
fn bus_test_goes_through_the_applier_with_the_on_screen_settings() {
    let bench = create();
    let pfl = bench.bus(BusKind::Pfl);
    pfl.latency_ms.set(40);
    finish(&pfl.test_command);
    let tested = bench.applier.tested.borrow();
    assert_eq!(tested.len(), 1);
    assert_eq!((tested[0].0, tested[0].1.latency_ms), (BusKind::Pfl, 40));
    assert!(pfl.test_status.get().starts_with("OK"));
}

#[test]
fn shortcuts_export_and_import_round_trip_and_reset() {
    let bench = create();
    let recycle = bench.shortcut("Recycle");
    recycle.gesture.set("Ctrl+Shift+R");
    let json = bench.vm.export_shortcuts_json();
    run(&bench.vm.reset_shortcuts_command);
    assert!(recycle.is_default());
    assert_eq!(bench.vm.import_shortcuts_json(&json), Ok(shortcut_catalog::ALL.len()));
    assert_eq!(recycle.gesture.get(), "Ctrl+Shift+R");
    assert!(bench.vm.import_shortcuts_json("{").is_err());

    finish(&bench.vm.export_shortcuts_command);
    let file = bench.config.storage_path().with_file_name("raccourcis.json");
    assert_eq!(bench.vm.status.get(), format!("Raccourcis exportés dans {}", file.display()));
    assert_eq!(std::fs::read_to_string(file).unwrap(), json);
}

#[test]
fn player_b_follows_player_a_by_default_and_can_get_its_own_output() {
    let bench = create();
    let player_b = bench.bus(BusKind::AirB);
    assert_eq!(
        player_b.device.get(),
        DeviceOption::same_as_player_a(),
        "sans carte dediee, le player B sort avec le player A"
    );
    assert_eq!(player_b.devices[0], DeviceOption::same_as_player_a());
    assert_eq!(player_b.devices.len(), bench.vm.output_devices.len() + 1);

    player_b.device.set(bench.output("{wasapi-2}"));
    player_b.latency_ms.set(15);
    bench.save();
    {
        let applied = bench.applier.applied.borrow();
        let (previous, next) = &applied[0];
        let next = next.air_b.as_ref().unwrap();
        assert_eq!((next.device_id.as_deref(), next.latency_ms), (Some("{wasapi-2}"), 15));
        assert!(previous.air_b.is_none());
    }
    assert_eq!(bench.file().air_b.clone().unwrap().device_id.as_deref(), Some("{wasapi-2}"));

    let dedicated = |id: &str| {
        let id = Some(id.to_owned());
        move |config: &mut ClientConfig| {
            config.air_b = Some(AudioBusConfig {
                device_id: id,
                latency_ms: 15,
                ..AudioBusConfig::default()
            });
        }
    };
    let bench = create_with(dedicated("{wasapi-2}"), false);
    let player_b = bench.bus(BusKind::AirB);
    assert_eq!(player_b.device.get().id.as_deref(), Some("{wasapi-2}"), "la carte dediee est relue");
    player_b.device.set(DeviceOption::same_as_player_a());
    bench.save();
    assert!(
        bench.applier.applied.borrow()[0].1.air_b.is_none(),
        "« comme le player A » : plus de bus dedie"
    );
}

/// Le C# ne listait pas une carte dediee debranchee : enregistrer autre chose l'effacait des reglages.
#[test]
fn an_unplugged_player_b_card_survives_a_save() {
    let bench = create_with(
        |config| {
            config.air_b = Some(AudioBusConfig {
                device_id: Some("{absente}".to_owned()),
                ..AudioBusConfig::default()
            });
        },
        false,
    );
    assert!(bench.bus(BusKind::AirB).device.get().label().ends_with("(absent)"));
    assert!(!bench.vm.is_dirty());
    bench.vm.cache_mb.set(512);
    bench.save();
    bench.assert_saved();
    assert_eq!(bench.file().air_b.clone().unwrap().device_id.as_deref(), Some("{absente}"));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn audio_drivers_and_log_levels_are_written_in_french() {
    let bench = create();
    let labels = |options: &[Rc<AudioApiOption>]| options.iter().map(|option| option.label.to_owned()).collect::<Vec<_>>();
    let options = AudioApiOption::all();
    assert_eq!(labels(&options), ["WASAPI partagé", "WASAPI exclusif", "ASIO"]);
    let pfl = bench.bus(BusKind::Pfl);
    assert_eq!(pfl.selected_api_option().unwrap().label, "WASAPI partagé");
    pfl.set_selected_api_option(Some(options[1].clone()));
    assert_eq!(pfl.api.get(), AudioApi::WasapiExclusive);
    assert_eq!(pfl.to_config().api, "WasapiExclusive");
    let vm = &bench.vm;
    assert!(vm.selected_log_level().label.starts_with("Normal"));
    vm.set_selected_log_level(vm.log_level_options().into_iter().find(|option| option.value == "Debug"));
    assert_eq!(vm.log_level.get(), "Debug");
    assert!(vm.buses.iter().all(|bus| bus.label != bus.label.to_uppercase()), "casse de phrase");
}

#[test]
fn audio_drivers_follow_the_system_and_the_settings_value_is_read_for_it() {
    let labels = |macos| {
        let options = AudioApiOption::list(macos);
        options.iter().map(|option| option.label.to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(labels(false), ["WASAPI partagé", "WASAPI exclusif", "ASIO"]);
    assert_eq!(labels(true), ["Core Audio"]);
}

#[test]
fn saving_makes_the_draft_clean_again() {
    let bench = create();
    assert!(!bench.vm.is_dirty(), "rien n'a change a l'ouverture");
    bench.vm.cache_mb.set(512);
    assert!(bench.vm.is_dirty());
    bench.save();
    bench.assert_saved();
    assert_eq!(bench.applier.applied.borrow().len(), 1);
    assert!(!bench.vm.is_dirty(), "le brouillon enregistre devient la reference");
}

/// Le C# comparait tous les reglages : un volume ou une station enregistres par un autre ecran s'affichaient « non enregistré » ici.
#[test]
fn what_other_screens_save_is_not_a_pending_change() {
    let bench = create();
    bench.config.update(|config| config.last_user = Some("julie".to_owned()));
    assert!(!bench.vm.is_dirty());
    bench.vm.cache_mb.set(512);
    bench.save();
    assert_eq!(bench.file().last_user.as_deref(), Some("julie"));
}

#[test]
fn shortcut_rows_show_french_gestures_groups_and_conflicts() {
    let bench = create();
    let vm = &bench.vm;
    let titles: Vec<_> = vm.shortcut_groups.iter().map(|group| group.title).collect();
    assert_eq!(titles, ["Antenne", "Modes", "Ligne de la playlist", "Fenêtres et outils"]);
    let rows: usize = vm.shortcut_groups.iter().map(|group| group.rows.len()).sum();
    assert_eq!(rows, shortcut_catalog::ALL.len());
    let auto = bench.shortcut("ModeAuto");
    assert_eq!(auto.display(), shortcut_catalog::display("Ctrl+1"));
    assert!(auto.is_default());
    auto.gesture.set("Ctrl+1"); // le meme geste que « Ctrl+D1 »
    assert!(auto.is_default(), "la capture ne cree pas de surcharge pour le geste par defaut");

    let recycle = bench.shortcut("Recycle");
    recycle.gesture.set("Ctrl+Return");
    assert!(recycle.is_blocking.get());
    assert_eq!(
        recycle.conflict.get(),
        "Même touche que « ON (jouer maintenant) » : choisissez-en une autre"
    );
    assert_eq!(vm.shortcut_conflict_count(), 2, "les deux lignes en double le disent");

    recycle.gesture.set("Ctrl+S");
    assert!(!recycle.is_blocking.get());
    let warning = format!(
        "Ailleurs dans le poste, {} veut dire : Enregistrer",
        shortcut_catalog::display("Ctrl+S")
    );
    assert!(recycle.conflict.get().starts_with(&warning), "{}", recycle.conflict.get());
    assert_eq!(
        recycle.default_text(),
        format!("par défaut : {}", shortcut_catalog::display("Ctrl+R"))
    );
    run(&recycle.restore_default_command);
    assert_eq!(recycle.conflict.get(), "");
    assert_eq!(recycle.default_text(), "");
    assert_eq!(vm.shortcut_conflict_count(), 0);
}

#[test]
fn clearing_the_cache_asks_first_and_says_what_was_freed() {
    let bench = create();
    let cache = bench.config.storage_path().with_file_name("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("a.mp3"), vec![0; 3 << 20]).unwrap();
    std::fs::write(cache.join("b.mp3"), "b").unwrap();
    finish(&bench.vm.clear_cache_command);
    assert_eq!(bench.vm.status.get(), "Cache vidé : 2 fichiers, 3 Mo.");
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
    finish(&bench.vm.refresh_devices_command);
    assert_eq!(
        bench.vm.status.get(),
        "3 sorties et 1 entrée détectées ; rouvrez la fenêtre pour actualiser les listes."
    );
}

// ---- canal du micro

/// Un boitier a deux canaux et une matrice virtuelle a huit.
struct TwoInputs;

impl AudioDeviceCatalog for TwoInputs {
    fn outputs(&self) -> Vec<AudioDeviceInfo> {
        Vec::new()
    }

    fn inputs(&self) -> Vec<AudioInputDeviceInfo> {
        let input = |id: &str, name: &str, is_default, channels| AudioInputDeviceInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            api: AudioApi::WasapiShared,
            is_default,
            channels,
            sample_rate: 48000,
        };
        vec![
            input("{avio}", "Dante AVIO", true, 2),
            input("{matrix}", "Matrice virtuelle", false, 8),
        ]
    }
}

fn with_microphone(microphone: MicrophoneConfig) -> Bench {
    create_on(Arc::new(TwoInputs), None, |config| config.microphone = microphone, false)
}

impl Bench {
    fn choose_channel(&self, label: &str) {
        let options = self.vm.microphone_channel_options();
        let option = options.into_iter().find(|option| option.label == label);
        assert!(option.is_some(), "pas de canal « {label} »");
        self.vm.set_selected_microphone_channel(option);
    }

    fn choose_input(&self, id: &str) {
        let device = self.vm.input_devices.iter().find(|device| device.id.as_deref() == Some(id));
        self.vm.microphone.set(device.unwrap().clone());
    }
}

#[test]
fn settings_offer_each_channel_and_pair_and_keep_the_choice_in_the_draft() {
    let bench = with_microphone(MicrophoneConfig {
        device_id: Some("{avio}".to_owned()),
        channel_count: 1,
        channel_offset: 1,
        on_air_level_db: -2.0,
        ..MicrophoneConfig::default()
    });
    let vm = &bench.vm;
    let labels: Vec<_> = vm.microphone_channel_options().iter().map(|option| option.label.clone()).collect();
    assert_eq!(
        labels,
        ["Tous les canaux (conversion du pilote)", "Canal 1", "Canal 2", "1-2 (stéréo)"]
    );
    assert_eq!(vm.selected_microphone_channel().unwrap().label, "Canal 2");
    assert_eq!(vm.microphone_on_air_level_db.get(), -2.0);

    bench.choose_channel("1-2 (stéréo)");
    vm.microphone_on_air_level_db.set(3.5);
    let draft = vm.build_draft();
    let draft = &draft.microphone;
    assert_eq!((draft.channel_count, draft.channel_offset, draft.on_air_level_db), (2, 0, 3.5));
    assert!(vm.is_dirty());

    bench.choose_input("{matrix}");
    assert_eq!(
        vm.microphone_channel_options().len(),
        1 + 8 + 7,
        "chaque canal et chaque paire consecutive"
    );
    bench.choose_channel("Canal 7");
    assert_eq!(vm.build_draft().microphone.channel_offset, 6);

    // Le canal 7 n'existe pas sur le boitier.
    bench.choose_input("{avio}");
    assert_eq!(vm.selected_microphone_channel().unwrap().count, 0);
    assert_eq!(vm.build_draft().microphone.channel_count, 0);
}

#[test]
fn a_saved_channel_beyond_the_device_is_kept_and_shown_as_such() {
    let bench = with_microphone(MicrophoneConfig {
        device_id: Some("{avio}".to_owned()),
        channel_count: 1,
        channel_offset: 5,
        ..MicrophoneConfig::default()
    });
    let channel = bench.vm.selected_microphone_channel().unwrap();
    assert_eq!(channel.label, "Canal 6 (hors du périphérique)");
    assert_eq!(
        bench.vm.build_draft().microphone.channel_offset,
        5,
        "rien n'est perdu tant qu'on ne choisit pas autre chose"
    );
    assert!(!bench.vm.is_dirty());
}

#[test]
fn the_applier_hands_mic_changes_to_the_live_mic_or_says_when_they_apply() {
    let previous = ClientConfig::default();
    let mut next = previous.clone();
    next.microphone.on_air_level_db = 5.0;
    let seen: Rc<Cell<f64>> = Rc::default();
    let level = seen.clone();
    let mut with_mic = PosteSettingsApplier::new(|| true);
    with_mic.live_mic_changed = Rc::new(move |config| {
        level.set(config.microphone.on_air_level_db);
        answered(Some("Micro à l'antenne : niveau appliqué tout de suite".to_owned()))
    });
    let result = wait(with_mic.apply(previous.clone(), next.clone()));
    assert!(result.ok, "le niveau du micro se change meme quand ce poste tient l'antenne");
    let says = |result: &SettingsApplyResult, text: &str| result.messages.iter().any(|message| message == text);
    assert!(
        says(&result, "Micro à l'antenne : niveau appliqué tout de suite"),
        "{:?}",
        result.messages
    );
    assert_eq!(seen.get(), 5.0);

    let result = wait(PosteSettingsApplier::new(|| false).apply(previous, next));
    assert!(says(
        &result,
        "Micro à l'antenne : pris en compte à la prochaine ouverture du studio local"
    ));
}

// ---- raccourcis

#[test]
fn shortcut_catalog_resolves_overrides_validates_gestures_and_detects_conflicts() {
    let gestures = |pairs: &[(&str, &str)]| {
        let overrides = pairs
            .iter()
            .map(|(key, gesture)| ((*key).to_owned(), (*gesture).to_owned()))
            .collect();
        shortcut_catalog::resolve(Some(&overrides))
    };
    let resolved = gestures(&[("PlayNext", "Ctrl+Space"), ("Inconnu", "F5"), ("Fade", " ")]);
    assert_eq!(resolved["PlayNext"], "Ctrl+Space");
    assert_eq!(resolved["Fade"], "F10", "un geste vide garde le defaut");
    assert!(!resolved.contains_key("Inconnu"));
    for (gesture, is_valid) in [("Ctrl+Return", true), ("F10", true), ("Bidule", false), ("", false)] {
        assert_eq!(shortcut_catalog::is_valid_gesture(gesture), is_valid, "{gesture}");
    }
    assert_eq!(shortcut_catalog::display("Ctrl+Return"), "Ctrl+Entrée");
    assert_eq!(shortcut_catalog::display("Space"), "Espace");
    let conflicts = shortcut_catalog::conflicts(&gestures(&[("Fade", "ctrl+return")]));
    assert_eq!(conflicts.len(), 1);
    assert!(conflicts[0].contains("ON") && conflicts[0].contains("FADE"), "{conflicts:?}");
    assert!(shortcut_catalog::conflicts(&shortcut_catalog::resolve(None)).is_empty());
}

/// Fleches et chiffres 1 a 9 : une seule ligne de l'inventaire.
fn family(gesture: &str) -> String {
    let written = shortcut_catalog::canonical(gesture).unwrap_or_else(|| gesture.to_owned());
    let at = written.rfind('+').map_or(0, |at| at + 1);
    let (modifiers, key) = written.split_at(at);
    let key = match key.as_bytes() {
        b"Up" | b"Down" | b"Left" | b"Right" => "Arrow",
        [b'D', b'1'..=b'9'] => "Digit",
        _ => key,
    };
    format!("{modifiers}{key}")
}

#[test]
fn every_cue_editor_gesture_is_in_the_inventory_of_its_window() {
    let uses = shortcut_catalog::uses_in(ShortcutScope::CueEditor);
    let known: Vec<_> = uses.iter().map(|known| family(known.gesture)).collect();
    for key in cue_editor_view_model::shortcuts() {
        assert!(known.contains(&family(key.gesture)), "{} n'est pas dans l'aide", key.gesture);
        assert!(wording::find_banned(&key.description).is_empty(), "{}", key.description);
        assert!(
            !key.description.contains("cue-in") && !key.description.contains("segue"),
            "{}",
            key.description
        );
    }
}

// ---- adresse des mises a jour

/// Flux sans version nouvelle, qui note ou il a ete lu.
#[derive(Default)]
struct UpToDate {
    feeds: std::sync::Mutex<Vec<String>>,
}

#[async_trait]
impl UpdateChannel for UpToDate {
    fn is_installed(&self) -> bool {
        true
    }

    fn current_version(&self) -> String {
        "0.2.0".to_owned()
    }

    async fn check(&self, feed_url: &str) -> Result<Option<UpdateCandidate>, String> {
        self.feeds.lock().unwrap().push(feed_url.to_owned());
        Ok(None)
    }

    async fn download(&self, _candidate: &UpdateCandidate, _progress: Progress<i32>) -> Result<(), String> {
        Ok(())
    }

    fn apply_after_exit(&self, _candidate: &UpdateCandidate, _restart: bool) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn settings_window_edits_the_update_address_and_checks_on_the_typed_address() {
    let channel = Arc::new(UpToDate::default());
    let feed = || Some("http://serveur:8080/updates/".to_owned());
    let now = || DateTime::utc(2026, 9, 24, 12, 5, 0);
    let updates = AppUpdateService::with_clock(channel.clone(), Rc::new(feed), None, Rc::new(now), None);
    let bench = create_on(Arc::new(TwoInputs), Some(updates.clone()), |_| {}, false);
    let vm = &bench.vm;
    assert_eq!(vm.update_url.get(), "");
    assert_eq!(vm.effective_update_url_text(), "Flux utilisé : http://serveur:8080/updates/");
    vm.update_url.set("http://cdn.example.org/flux");
    assert_eq!(vm.effective_update_url_text(), "Flux utilisé : http://cdn.example.org/flux/");
    let typed = Some("http://cdn.example.org/flux");
    assert_eq!(vm.build_draft().update_url.as_deref(), typed);

    finish(&vm.check_updates_command);
    assert_eq!(*channel.feeds.lock().unwrap(), ["http://cdn.example.org/flux/"]);
    assert!(updates.settings_line().contains("poste à jour"), "{}", updates.settings_line());

    bench.save();
    assert_eq!(bench.config.read(|config| config.update_url.clone()).as_deref(), typed);
    assert_eq!(bench.file().update_url.as_deref(), typed);
    vm.update_url.set("");
    assert_eq!(vm.build_draft().update_url, None, "vide = deduit du serveur");
}
