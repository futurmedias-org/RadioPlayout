//! Les encodeurs d'une station : `OutputHealthTests.cs`, le test de `RelayTests.cs` et la partie sans API d'`OutputStartOrderTests.cs` (complement ADR-0051 du
//! 2026-11-05 : retard et niveau poses avant le premier bloc du routeur, antenne jamais retenue, source connectee apres le retard).

use std::sync::Arc;
use std::time::{Duration, Instant};

use radio_automation::SystemClock;
use radio_contracts::{EncoderProfileDto, EncoderState, EncoderStatusDto};
use radio_server_core::ServerAirState;
use radio_server_core::encoders::stereo_tool_settings::{self, StereoToolValues};
use radio_server_core::encoders::{
    EncoderProfileService, StationEncoderOptions, StationEncoderRunner, StereoToolService, StereoToolServiceOptions, StereoToolStore,
};
use radio_server_data::ServerSettingsStore;
use radio_server_encoders::diagnostics::MiniIcecastServer;
use radio_server_encoders::processing::SignalRouterOptions;

use crate::common::playout::{Process, server_options, wait_until};
use crate::common::{TempDir, TestDatabase, add_station, ffmpeg};
use crate::output;

fn status(state: EncoderState, stalled_seconds: Option<f64>, restarts: i32, error: Option<&str>) -> EncoderStatusDto {
    EncoderStatusDto {
        name: "icecast".into(),
        state,
        target: "icecast://127.0.0.1:8000/live".into(),
        format: "MP3 128 kb/s".into(),
        connected_since_utc: None,
        bytes_sent: 3_074_319_360,
        reconnects: 0,
        dropped_blocks: 0,
        last_error: error.map(Into::into),
        last_metadata: None,
        next_retry_utc: None,
        current_kbps: None,
        restarts,
        stalled_seconds,
    }
}

#[test]
fn stalled_and_reconnecting_streams_are_written_as_problems() {
    use EncoderState::*;
    let problem = |state, stalled, restarts, error| StationEncoderRunner::problem(&status(state, stalled, restarts, error));
    assert_eq!(problem(Streaming, None, 0, None), None, "un flux qui avance");
    assert_eq!(problem(Connecting, None, 0, None), None, "le demarrage n'est pas une panne");
    assert_eq!(
        problem(Streaming, Some(12.4), 0, None).unwrap(),
        "icecast BLOQUÉ (aucun octet depuis 12 s)"
    );
    assert_eq!(
        problem(Retrying, Some(7.0), 2, Some("BLOQUÉ : …")).unwrap(),
        "icecast BLOQUÉ (aucun octet depuis 7 s, relance n° 2)",
        "tant que rien ne repart, le blocage l'emporte sur la reconnexion"
    );
    assert_eq!(
        problem(Retrying, None, 0, Some("le serveur a fermé la connexion source")).unwrap(),
        "icecast en reconnexion (le serveur a fermé la connexion source)"
    );
    assert_eq!(problem(Failed, None, 0, None).unwrap(), "icecast en panne");
}

/// Une station a l'antenne, son Icecast de diagnostic et ses encodeurs, pas encore demarres.
struct Bench {
    base: TestDatabase,
    station: i32,
    icecast: MiniIcecastServer,
    profiles: EncoderProfileService,
    ffmpeg: String,
}

impl Bench {
    async fn new() -> Option<Self> {
        let ffmpeg = ffmpeg()?.to_str().unwrap().to_owned();
        let base = TestDatabase::new().await;
        let station = add_station(&base.db, "RADIO").await;
        let icecast = MiniIcecastServer::new(0, "source", "hackme");
        icecast.start().unwrap();
        Some(Bench {
            profiles: EncoderProfileService::new(&base.db),
            base,
            station,
            icecast,
            ffmpeg,
        })
    }

    async fn add_output(&self, name: &str, mount: &str) -> EncoderProfileDto {
        let profile = EncoderProfileDto {
            station_id: self.station,
            port: i32::from(self.icecast.port()),
            password: "hackme".into(),
            ..output(name, "127.0.0.1", mount)
        };
        self.profiles.save(&profile).await.unwrap()
    }

    /// Station sans playlist : ses sorties n'attendent pas un son qui ne vient pas.
    fn encoders(&self, process: &Process) -> StationEncoderRunner {
        let options = StationEncoderOptions {
            router: SignalRouterOptions {
                first_sound_grace_ms: 100,
                ..Default::default()
            },
            ..Default::default()
        };
        let (service, profiles) = (Arc::clone(&process.service), EncoderProfileService::new(&self.base.db));
        StationEncoderRunner::new(service, profiles, &self.ffmpeg, &process.bus, options).unwrap()
    }

    fn process(&self) -> Process {
        Process::create(&self.base.db, self.station, "RADIO", Arc::new(SystemClock), server_options())
    }

    fn live(&self, mount: &str) -> bool {
        self.icecast.live_mounts().iter().any(|m| m == mount)
    }
}

fn names(encoders: &StationEncoderRunner) -> Vec<String> {
    let mut names: Vec<String> = encoders.statuses().into_iter().map(|s| s.name).collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_does_not_encode_a_relayed_output_and_stops_it_on_reload() {
    let Some(bench) = Bench::new().await else { return };
    let local = bench.add_output("web", "/radio").await;
    bench.add_output("externe", "/flux").await;
    let process = bench.process();
    process.service.start().await.unwrap();
    let encoders = bench.encoders(&process);
    encoders.start().await.unwrap();
    assert_eq!(names(&encoders), ["externe", "web"]);
    wait_until("la sortie externe diffuse", 30.0, || bench.live("/flux")).await;

    let relayed = bench
        .profiles
        .set_relay(bench.station, "externe", Some(&local.mount))
        .await
        .unwrap();
    assert_eq!(relayed.as_ref(), Some(&local.mount));
    encoders.reload().await.unwrap();
    assert_eq!(names(&encoders), ["web"], "le serveur la laisse au relais");
    wait_until("le montage de la cible est libere pour le relais", 30.0, || !bench.live("/flux")).await;
    wait_until("la sortie locale reste au serveur", 30.0, || bench.live("/radio")).await;

    // L'arret du service ferme les sorties des le moteur arrete, sans attendre le reste (repli d'Icecast).
    encoders.close_outputs().await;
    wait_until("plus de source connectee", 30.0, || bench.icecast.live_mounts().is_empty()).await;
    encoders.reload().await.unwrap();
    assert!(
        encoders.statuses().is_empty(),
        "une relecture tardive ne rouvre rien pendant l'arret"
    );
    encoders.dispose().await;
    process.stop().await;
}

/// Bus muet (aucune playlist), binaire de Stereo Tool absent : l'attente va jusqu'a sa borne, calculee sur le retard deja pose.
#[tokio::test(flavor = "multi_thread")]
async fn delay_and_level_are_set_before_the_first_block_and_the_output_connects_after_the_delay() {
    const DELAY_MS: i32 = 3000;
    let Some(bench) = Bench::new().await else { return };
    bench.add_output("web", "/radio").await;
    let root = TempDir::new("ordre");
    let settings = ServerSettingsStore::new(&bench.base.db);
    let absent = root.join("absent/stereo_tool_cmd");
    let values = StereoToolValues {
        command: absent.to_str(),
        web_port: Some(0),
        delay_ms: Some(DELAY_MS),
        low_latency: None,
    };
    let store = StereoToolStore::new(root.path(), "RADIO");
    stereo_tool_settings::enable(&settings, &store, "RADIO", values).await.unwrap();
    stereo_tool_settings::set_output_gain(&settings, "RADIO", -6.0).await.unwrap();

    let process = bench.process();
    process.service.start().await.unwrap();
    let encoders = bench.encoders(&process);
    let options = StereoToolServiceOptions::new(root.path());
    let router = Arc::clone(encoders.router());
    let stereo_tool = StereoToolService::new(bench.station, "RADIO", &bench.base.db, router, options, None);
    stereo_tool.start().await;
    let since = Instant::now();
    encoders.start().await.unwrap();

    assert_eq!(encoders.router().output_delay_frames(), i64::from(DELAY_MS) * 48);
    assert_eq!(encoders.router().processed_gain_db(), -6.0);
    let states: Vec<EncoderState> = encoders.statuses().iter().map(|s| s.state).collect();
    assert_eq!(states, [EncoderState::Connecting]);
    wait_until("antenne sans attendre les sorties", 10.0, || {
        process.service.state() == ServerAirState::OnAir
    })
    .await;
    wait_until("la source finit par prendre le montage", 30.0, || bench.live("/radio")).await;
    assert!(
        since.elapsed() >= Duration::from_millis(DELAY_MS as u64),
        "pas avant la fin du retard"
    );
    encoders.dispose().await;
    stereo_tool.dispose().await;
    process.stop().await;
}
