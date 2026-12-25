//! Fichiers, reglages et service du traitement Stereo Tool d'une station (ADR-0041) : la partie sans API de `StereoToolApiTests`.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::AudioFormat;
use radio_contracts::ProcessingState;
use radio_server_core::encoders::{LicenceInfo, StereoToolService, StereoToolServiceOptions, stereo_tool_settings as settings_rules};
use radio_server_data::ServerSettingsStore;
use radio_server_encoders::PcmSource;
use radio_server_encoders::processing::{SignalRouter, SignalRouterOptions};

use crate::common::http::eventually;
use crate::common::log::ThreadLines;
use crate::common::{TempDir, TestDatabase, add_station, invalid};

struct Silence;

impl PcmSource for Silence {
    fn format(&self) -> AudioFormat {
        AudioFormat::new(48_000, 2)
    }

    fn read(&self, _: &mut [f32]) -> usize {
        0
    }

    fn is_live(&self) -> bool {
        true
    }
}

struct Bench {
    root: TempDir,
    _base: TestDatabase,
    settings: ServerSettingsStore,
    service: StereoToolService,
}

impl Bench {
    async fn new() -> Self {
        let base = TestDatabase::new().await;
        let station = add_station(&base.db, "RADIO").await;
        let root = TempDir::new("stereotool");
        let options = StereoToolServiceOptions {
            poll_every: Duration::from_millis(100),
            default_command: root.join("absent").to_str().unwrap().to_owned(),
            ..StereoToolServiceOptions::new(root.join("etat"))
        };
        let router = Arc::new(SignalRouter::new(Arc::new(Silence), SignalRouterOptions::default()));
        Bench {
            settings: ServerSettingsStore::new(&base.db),
            service: StereoToolService::new(station, "RADIO", &base.db, router, options, None),
            _base: base,
            root,
        }
    }

    async fn stored(&self, key: String) -> Option<String> {
        self.settings.get(&key).await.unwrap()
    }
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn status_is_off_until_enabled_and_the_bypass_and_level_survive_a_restart() {
    let b = Bench::new().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    b.service.on_status_changed(move |s| sink.lock().unwrap().push(s.bypass_requested));
    b.service.start().await;
    let status = b.service.status();
    assert_eq!(status.state, ProcessingState::Off);
    assert_eq!(status.state_label, "DÉSACTIVÉ");
    assert_eq!(status.licence_text, "Licence non enregistrée (Stereo Tool ajoute son annonce)");
    assert_eq!(b.service.status_line(), "", "rien au journal quand le traitement est desactive");

    b.service.set_bypass(true).await.unwrap();
    assert!(b.service.status().bypass_requested);
    let key = ServerSettingsStore::stereo_tool_bypass_key("RADIO");
    assert_eq!(b.stored(key).await.as_deref(), Some("on"), "le bypass survit au redemarrage");
    b.service.set_bypass(false).await.unwrap();
    assert!(!b.service.status().bypass_requested);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[seen.len() - 2..], [true, false]);

    assert_eq!(b.service.set_output_gain(-3.3).await.unwrap(), -3.5, "au demi-decibel");
    let key = ServerSettingsStore::stereo_tool_output_gain_key("RADIO");
    assert_eq!(b.stored(key.clone()).await.as_deref(), Some("-3.5"));
    b.settings.set(&key, "-90").await.unwrap();
    b.service.reload().await.unwrap();
    assert_eq!(b.service.output_gain_db(), -24.0, "borne a la lecture aussi");

    // Active sans binaire : le brut, et la raison en clair.
    b.service.set_enabled(true).await.unwrap();
    eventually("binaire absent signale", || {
        b.service.status().state == ProcessingState::Failsafe || !b.service.status().binary_found
    })
    .await;
    assert!(b.service.status().enabled && b.service.ui_port().is_none());
    b.service.set_enabled(false).await.unwrap();
    assert!(!b.service.status().enabled);
    b.service.dispose().await;
}

#[test]
fn output_gain_is_bounded_and_never_minus_zero() {
    for (db, kept) in [(0.0, 0.0), (-0.1, 0.0), (3.0, 0.0), (-6.25, -6.5), (-50.0, -24.0), (f64::NAN, 0.0)] {
        let got = settings_rules::clamp_output_gain_db(db);
        assert_eq!((got, got.is_sign_negative()), (kept, kept < 0.0), "{db}");
    }
    assert_eq!(settings_rules::parse_output_gain_db(Some("abc")), 0.0);
}

/// Sans les lignes sur l'API et l'audit.
#[tokio::test]
async fn licence_is_write_only_never_returned_never_audited_and_stored_for_the_server_only() {
    let journal = ThreadLines::start();
    let b = Bench::new().await;
    b.service.start().await;
    let key = "<ABCD-EFGH-IJKL-MNOP-9876>";
    b.service.set_licence(&format!(" {key}\n")).await.unwrap();
    let status = b.service.status();
    assert!(status.licence_registered);
    assert_eq!(status.licence_suffix.as_deref(), Some("9876"));
    assert_eq!(status.licence_text, "Licence enregistrée (se termine par …9876)");
    assert!(!format!("{status:?}").contains("ABCD"), "la licence n'est jamais relue");
    let store = b.service.store();
    let file = store.licence_path();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        key,
        "seul le serveur la lit, pour la passer a stereo_tool_cmd"
    );
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(store.station_directory()), 0o700);
    let written = std::fs::read_to_string(store.status_path()).unwrap();
    assert!(
        written.contains("9876") && !written.contains("ABCD"),
        "status.json (lu par la ligne de commande) non plus"
    );

    assert!(invalid(b.service.set_licence("pas une cle").await).contains("chevrons"));
    assert!(invalid(b.service.set_licence(" ").await).contains("Clé vide"));
    assert!(invalid(b.service.set_licence("<AB\nCD-EFGH>").await).contains("une seule ligne"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), key, "un refus ne change rien");
    assert!(b.service.clear_licence().await.unwrap());
    assert!(!b.service.clear_licence().await.unwrap());
    assert!(!file.exists());
    assert_eq!(store.licence_info(), LicenceInfo::default());
    b.service.dispose().await;
    assert!(!journal.joined().contains("ABCD"));
}

/// Sans les lignes sur l'API et l'audit.
#[tokio::test]
async fn sts_upload_is_checked_kept_in_a_history_of_ten_and_the_active_one_downloads() {
    let b = Bench::new().await;
    let upload = async |name: &str, content: &[u8], length: Option<i64>| b.service.upload_sts(content, name, length, Some("admin")).await;
    let elf = [&b"\x7FELF\x02\x01\x01"[..], &[0; 13]].concat();
    assert!(invalid(upload("stereo_tool_cmd.sts", &elf, None).await).contains("programme Linux"));

    let preset = b"[Stereo Tool Configuration]\nVersion=11.05\n[Multiband]\nEnabled=1\n";
    let cut = invalid(upload("preset principal 2024.sts", preset, Some(5000)).await);
    assert!(cut.contains("Envoi incomplet") && cut.contains("5000"), "{cut}");
    let sent = upload(r"C:\presets\preset principal 2024.sts", preset, Some(preset.len() as i64))
        .await
        .unwrap();
    assert_eq!(sent.sts.name, "preset principal 2024.sts");
    assert!(sent.warnings.is_empty() && sent.message.contains("enregistré"));
    assert!(sent.sts.file_name.ends_with("-preset-principal-2024.sts"), "{}", sent.sts.file_name);
    let store = b.service.store();
    assert_eq!(b.service.status().active_sts, Some(sent.sts));
    assert_eq!(std::fs::read(store.active_file_path().unwrap()).unwrap(), preset);

    for i in 0..11 {
        let content = format!("[Stereo Tool]\nEssai={i}\n");
        upload(&format!("essai {i}.sts"), content.as_bytes(), None).await.unwrap();
    }
    let history = store.history();
    assert_eq!(history.len(), 10, "les 10 derniers presets sont gardes");
    assert_eq!((history[0].name.as_str(), history[0].is_active), ("essai 10.sts", true));
    assert_eq!(std::fs::read_dir(store.sts_directory()).unwrap().count(), 10);
    b.service.activate_sts(&history[3].file_name).await.unwrap();
    assert_eq!(
        b.service.status().active_sts.unwrap().name,
        history[3].name,
        "retour arriere sur un preset garde"
    );
    assert!(invalid(b.service.activate_sts("../ailleurs.sts").await).contains("Preset inconnu"));

    // Index perdu : les fichiers presents le reconstituent.
    std::fs::remove_file(store.index_path()).unwrap();
    assert_eq!(store.history().len(), 10);
}

/// Un script qui recopie son entree tient lieu de stereo_tool_cmd.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_preset_sent_through_the_api_restarts_stereo_tool_with_it_and_with_the_licence() {
    use std::os::unix::fs::PermissionsExt;
    let b = Bench::new().await;
    let exe = b.root.write("stereo_tool_cmd", "#!/bin/sh\nexec cat\n");
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Licence d'abord (traitement encore desactive), puis activation : le premier demarrage la recoit deja.
    b.service.set_licence("<ABCD-EFGH-IJKL-4321>").await.unwrap();
    let command = ServerSettingsStore::stereo_tool_command_key("RADIO");
    b.settings.set(&command, exe.to_str().unwrap()).await.unwrap();
    let port = ServerSettingsStore::stereo_tool_web_port_key("RADIO");
    b.settings.set_int(&port, 0).await.unwrap();
    b.service.start().await;
    // Pose par un autre processus (ligne de commande) : vu a la relecture.
    let enabled = ServerSettingsStore::stereo_tool_enabled_key("RADIO");
    b.settings.set(&enabled, "on").await.unwrap();

    let engine = b.service.engine();
    eventually("le faux stereo_tool_cmd tourne", || engine.status().running).await;
    let first = engine.status();
    let shown = first.command.unwrap();
    assert!(shown.contains("-k <…4321>") && !shown.contains("ABCD"), "{shown}");

    let sent = b
        .service
        .upload_sts(&b"[Stereo Tool]\nPreset=nouveau\n"[..], "nouveau.sts", None, None);
    let sent = sent.await.unwrap();
    assert!(sent.message.contains("redémarre"));
    eventually("Stereo Tool relance avec le preset", || {
        let s = engine.status();
        s.running && s.process_id != first.process_id && s.command.is_some_and(|c| c.contains(&sent.sts.file_name))
    })
    .await;
    let second = engine.status();
    let shown = second.command.unwrap();
    assert!(
        shown.contains("-s ") && shown.contains("-k <…4321>"),
        "la licence est repassee a chaque demarrage : {shown}"
    );
    assert_eq!(second.restarts, 0, "un changement de preset n'est pas une panne");
    assert_ne!(b.service.status().state, ProcessingState::Off);

    b.settings.set(&enabled, "off").await.unwrap();
    eventually("arrete", || !engine.status().running).await;
    b.service.dispose().await;
}
