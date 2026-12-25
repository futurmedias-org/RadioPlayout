//! Session du poste sur une liaison en mémoire : prise et rendu d'antenne, heartbeat, coupures. Moteur réel à sortie logicielle.

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use async_trait::async_trait;
use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{
    AudioApi, AudioDecoder, AudioDecoderFactory, AudioEngine, AudioEngineOptions, AudioError, AudioFormat, AudioOutputSettings, MixBus,
    NullAudioBackend,
};
use radio_automation::{Clock, SystemClock};
use radio_client_core::api::http_station_link::HttpStationLink;
use radio_client_core::client_session::{AirOutput, ClientAirMode, ClientSession, ClientSessionOptions, LinkState};
use radio_client_core::station_link::StationLink;
use radio_client_core::{Error, Result};
use radio_contracts::{
    AirLockDto, AsRunDto, CuePointsDto, HeartbeatRequest, HeartbeatResponse, ItemKind, LockResult, PlaylistEntryDto, StationStateDto,
};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::fake_api::TokenServer;
use super::scratch::Scratch;
use super::until;

/// Serveur en mémoire : un verrou, son bail, l'historique reçu. Pannes pilotables.
#[derive(Default)]
struct FakeLink {
    down: AtomicBool,
    /// L'état ne se lit pas (le verrou, lui, est accordé).
    state_down: AtomicBool,
    holder: Mutex<Option<(String, Uuid)>>,
    /// Le serveur a repris l'antenne : le bail n'est plus renouvelé.
    taken_back: AtomicBool,
    /// Fichier de chaque titre : l'automation saute ceux qui n'existent pas.
    file: String,
    as_run: Mutex<Vec<AsRunDto>>,
    beats: Mutex<Vec<(bool, Option<Uuid>)>>,
    releases: AtomicUsize,
    /// Une place par réponse de heartbeat, quand il est retenu.
    held: Mutex<Option<Arc<Semaphore>>>,
}

impl FakeLink {
    fn check(&self) -> Result<()> {
        if self.down.load(Ordering::SeqCst) {
            return Err(Error::Http("liaison coupée".to_owned()));
        }
        Ok(())
    }

    fn holder(&self) -> Option<Uuid> {
        self.holder.lock().unwrap().as_ref().map(|h| h.1)
    }

    fn beats(&self) -> Vec<(bool, Option<Uuid>)> {
        self.beats.lock().unwrap().clone()
    }

    fn beaten(&self) -> usize {
        self.beats.lock().unwrap().len()
    }
}

fn entry(id: i64, path: &str, duration_ms: i32) -> PlaylistEntryDto {
    PlaylistEntryDto {
        id,
        kind: ItemKind::Music,
        title: format!("Titre {id}"),
        artist: "Artiste".to_owned(),
        file_path: path.to_owned(),
        duration_ms,
        cues: CuePointsDto {
            cue_out_ms: Some(duration_ms),
            segue_ms: Some(duration_ms),
            ..CuePointsDto::default()
        },
        ..PlaylistEntryDto::default()
    }
}

#[async_trait]
impl StationLink for FakeLink {
    async fn get_state(&self) -> Result<StationStateDto> {
        self.check()?;
        if self.state_down.load(Ordering::SeqCst) {
            return Err(Error::Http("état illisible".to_owned()));
        }
        Ok(StationStateDto {
            station_id: 1,
            station_code: "RADIO".to_owned(),
            lock: AirLockDto::free(1),
            playlist: (1..=60).map(|i| entry(i, &self.file, 600)).collect(),
            ..StationStateDto::default()
        })
    }

    async fn heartbeat(&self, request: &HeartbeatRequest) -> Result<HeartbeatResponse> {
        self.beats.lock().unwrap().push((request.holds_air, request.lock_token));
        self.check()?;
        let renewed = request.lock_token.is_some() && request.lock_token == self.holder() && !self.taken_back.load(Ordering::SeqCst);
        let held = self.held.lock().unwrap().clone();
        if let Some(held) = held {
            held.acquire().await.unwrap().forget();
        }
        Ok(HeartbeatResponse {
            accepted: true,
            lock: AirLockDto::free(1),
            lease_renewed: renewed,
            ..HeartbeatResponse::default()
        })
    }

    async fn request_control(&self, client_id: &str, _client_name: &str, force: bool) -> Result<LockResult> {
        self.check()?;
        let mut holder = self.holder.lock().unwrap();
        let refused = holder.as_ref().is_some_and(|h| h.0 != client_id) && !force;
        if refused {
            return Ok(LockResult {
                message: Some("Antenne tenue par un autre poste".to_owned()),
                ..LockResult::default()
            });
        }
        let token = Uuid::new_v4();
        *holder = Some((client_id.to_owned(), token));
        Ok(LockResult {
            granted: true,
            token: Some(token),
            ..LockResult::default()
        })
    }

    async fn release_control(&self, _client_id: &str, token: Uuid) -> Result<bool> {
        self.check()?;
        self.releases.fetch_add(1, Ordering::SeqCst);
        let mut holder = self.holder.lock().unwrap();
        let held = holder.as_ref().is_some_and(|h| h.1 == token);
        if held {
            *holder = None;
        }
        Ok(held)
    }

    async fn push_as_run(&self, items: &[AsRunDto]) -> Result<i32> {
        self.check()?;
        self.as_run.lock().unwrap().extend_from_slice(items);
        Ok(items.len() as i32)
    }
}

/// Tout fichier est un son continu de 0,6 s.
struct ShortTitles;

impl AudioDecoderFactory for ShortTitles {
    fn supports(&self, _path: &str) -> bool {
        true
    }

    fn open(&self, _path: &str, target: AudioFormat) -> std::result::Result<Box<dyn AudioDecoder>, AudioError> {
        SyntheticDecoderFactory.open("const:0.2:4800", target)
    }
}

struct Studio {
    tmp: Scratch,
    link: Arc<FakeLink>,
    output: AirOutput,
}

impl Studio {
    fn new() -> Self {
        let decoders = Arc::new(ShortTitles);
        let options = AudioEngineOptions {
            max_players_per_bus: 16,
            player_ring_seconds: 2,
            ..AudioEngineOptions::default()
        };
        let audio = AudioEngine::new(AudioFormat::new(8000, 2), Arc::new(NullAudioBackend::new()), decoders, options).unwrap();
        let audio = Arc::new(audio);
        let bus: Arc<MixBus> = audio.create_bus("AIR").unwrap();
        audio
            .open_output(&bus, &AudioOutputSettings::new(AudioApi::Null, None, audio.format(), 10))
            .unwrap();
        let tmp = Scratch::new();
        let link = FakeLink {
            file: tmp.write("titre.wav", "").to_string_lossy().into_owned(),
            ..FakeLink::default()
        };
        Studio {
            tmp,
            link: Arc::new(link),
            output: AirOutput {
                audio,
                bus,
                player_buses: Vec::new(),
            },
        }
    }

    fn options(&self, id: &str) -> ClientSessionOptions {
        let mut options = ClientSessionOptions::new(
            id,
            format!("Studio {id}"),
            1,
            self.tmp.at(id),
            self.tmp.at(&format!("{id}-asrun.jsonl")),
        );
        options.heartbeat = Duration::from_millis(40);
        options.prefetch_count = 0;
        options
    }

    fn client(&self, id: &str) -> Arc<ClientSession> {
        Arc::new(ClientSession::new(self.link.clone(), self.options(id), Some(self.output.clone())).unwrap())
    }
}

/// Avance un futur d'un pas.
async fn step<F: Future + Unpin>(future: &mut F) -> Poll<F::Output> {
    poll_fn(|cx| Poll::Ready(Pin::new(&mut *future).poll(cx))).await
}

fn plays(session: &ClientSession) -> bool {
    session.local_engine().is_some_and(|e| e.current().is_some())
}

/// Du scénario 1 de `ResilienceTests` ; le vrai serveur et ses fichiers sont dans `live_server`.
#[tokio::test(flavor = "multi_thread")]
async fn scenario1_client_in_studio_local_keeps_broadcasting_when_the_server_link_drops_then_resyncs() {
    let studio = Studio::new();
    let client = studio.client("poste-A");
    client.start().await.unwrap();
    assert!(client.take_air(false).await.unwrap().granted);
    assert_eq!(client.air_mode(), ClientAirMode::StudioLocal);
    until(|| plays(&client)).await;

    studio.link.down.store(true, Ordering::SeqCst);
    until(|| client.link() == LinkState::Degraded).await;
    until(|| client.offline_queue().count() >= 2).await; // le studio continue, l'historique est journalisé
    assert!(plays(&client));
    assert!(studio.link.as_run.lock().unwrap().is_empty());

    // Pendant la coupure le serveur a repris l'antenne ; au retour, l'historique part et le poste repasse en télécommande.
    studio.link.taken_back.store(true, Ordering::SeqCst);
    studio.link.down.store(false, Ordering::SeqCst);
    until(|| client.link() == LinkState::Connected && client.offline_queue().count() == 0).await;
    until(|| client.air_mode() == ClientAirMode::Remote).await;
    let as_run = studio.link.as_run.lock().unwrap().clone();
    assert!(as_run.len() >= 2 && as_run.iter().all(|a| a.source == "client" && a.holder_name == "Studio poste-A"));
    client.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn handover_client_takes_air_then_gives_it_back_without_silence() {
    let studio = Studio::new();
    let client = studio.client("poste-C");
    client.start().await.unwrap();
    assert_eq!(client.can_close(), Ok(()));
    assert!(client.take_air(false).await.unwrap().granted);
    assert!(client.can_close().unwrap_err().contains("studio local"));
    until(|| plays(&client)).await;

    // Un second poste ne peut pas prendre l'antenne sans forcer.
    let other = studio.client("poste-D");
    other.start().await.unwrap();
    let refused = other.take_air(false).await.unwrap();
    assert!(!refused.granted && !other.holds_air());

    client.release_air().await;
    assert_eq!(client.air_mode(), ClientAirMode::Remote);
    assert_eq!(client.can_close(), Ok(()));
    assert_eq!(studio.link.holder(), None);
    let engine = client.local_engine().unwrap();
    until(|| !engine.is_running()).await; // après le fondu
}

/// Un poste sans sortie son, ou dont la session ferme, ne garde jamais l'antenne.
#[tokio::test(flavor = "multi_thread")]
async fn a_post_without_a_sound_output_stays_a_remote_control() {
    let studio = Studio::new();
    let client = ClientSession::new(studio.link.clone(), studio.options("poste"), None).unwrap();
    client.start().await.unwrap();
    let refused = client.take_air(false).await.unwrap();
    assert!(!refused.granted);
    assert_eq!(studio.link.holder(), None, "le verrou n'est même pas demandé");
    assert_eq!(client.mirror().snapshot().len(), 60, "la télécommande voit la playlist du serveur");
}

// ------------------------------------------------------------------ défauts du C# corrigés

/// Le C# gardait le verrou accordé quand la suite échouait : plus personne ne jouait et le bail, renouvelé par le heartbeat, ne tombait jamais.
#[tokio::test(flavor = "multi_thread")]
async fn a_take_that_fails_after_the_grant_gives_the_lock_back() {
    let studio = Studio::new();
    studio.link.state_down.store(true, Ordering::SeqCst);
    let client = studio.client("poste-A");
    assert!(client.start().await.is_err());
    assert!(client.take_air(false).await.is_err());
    until(|| studio.link.holder().is_none()).await;
    assert_eq!(client.air_mode(), ClientAirMode::Remote);
    assert!(!client.holds_air());
    let sent = studio.link.beaten();
    until(|| studio.link.beaten() > sent + 1).await;
    assert_eq!(
        studio.link.beats().last(),
        Some(&(false, None)),
        "le heartbeat ne réclame plus l'antenne"
    );
}

/// Même défaut, par abandon : l'écran fermé pendant la mise en cache.
#[tokio::test(flavor = "multi_thread")]
async fn a_take_abandoned_during_the_preparation_gives_the_lock_back() {
    let studio = Studio::new();
    let client = studio.client("poste-A");
    client.start().await.unwrap();
    {
        let mut take = Box::pin(client.take_air(false));
        // Un seul pas : le verrou est accordé, la préparation n'est pas finie.
        assert!(step(&mut take).await.is_pending());
        assert!(studio.link.holder().is_some());
    }
    until(|| studio.link.holder().is_none()).await;
    assert!(!client.holds_air());
}

/// Le C# ne disait « je tiens l'antenne » qu'une fois le premier élément lancé : une mise en cache plus longue que le bail (5 s) faisait reprendre l'antenne par le serveur, pendant que le
/// poste se lançait. Le heartbeat le dit ici dès l'accord.
#[tokio::test(flavor = "multi_thread")]
async fn the_lease_is_renewed_while_the_first_items_are_being_prepared() {
    let studio = Studio::new();
    let client = studio.client("poste-A");
    client.start().await.unwrap();
    let mut take = Box::pin(client.take_air(false));
    assert!(step(&mut take).await.is_pending());
    let token = studio.link.holder();
    until(|| studio.link.beats().contains(&(true, token))).await;
    assert!(take.await.unwrap().granted);
}

/// Le C# lisait la réponse d'un heartbeat parti avant la prise d'antenne comme une reprise par le serveur, et coupait le studio qui venait de démarrer.
#[tokio::test(flavor = "multi_thread")]
async fn a_heartbeat_sent_before_the_take_does_not_cut_the_studio() {
    let studio = Studio::new();
    let client = studio.client("poste-A");
    client.start().await.unwrap();
    let gate = Arc::new(Semaphore::new(0));
    *studio.link.held.lock().unwrap() = Some(gate.clone());
    let sent = studio.link.beaten();
    until(|| studio.link.beaten() > sent).await; // en route, sans jeton
    assert!(client.take_air(false).await.unwrap().granted);
    gate.add_permits(1);
    until(|| studio.link.beaten() > sent + 1).await;
    assert_eq!(
        client.air_mode(),
        ClientAirMode::StudioLocal,
        "ce heartbeat ne parlait pas de cette prise"
    );
    gate.add_permits(1000);
    until(|| plays(&client)).await;
}

/// Antenne reprise par le serveur : le C# baissait le son du studio sans arrêter son automation, qui continuait à enchaîner et à jouer par-dessus le serveur.
#[tokio::test(flavor = "multi_thread")]
async fn an_air_taken_back_by_the_server_stops_the_local_engine() {
    let studio = Studio::new();
    let client = studio.client("poste-A");
    client.start().await.unwrap();
    let said = Arc::new(Mutex::new(Vec::new()));
    let heard = said.clone();
    client.notice().subscribe(move |n: &str| heard.lock().unwrap().push(n.to_owned()));
    assert!(client.take_air(false).await.unwrap().granted);
    until(|| plays(&client)).await;
    let engine = client.local_engine().unwrap();
    studio.link.taken_back.store(true, Ordering::SeqCst);
    until(|| client.air_mode() == ClientAirMode::Remote).await;
    assert!(said.lock().unwrap().iter().any(|n| n.starts_with("L'antenne a ete reprise par")));
    until(|| !engine.is_running()).await;
}

/// Antenne rendue puis reprise dans les deux secondes : l'arrêt différé du C# visait « le moteur en cours », donc le nouveau.
#[tokio::test(flavor = "multi_thread")]
async fn taking_the_air_again_right_after_giving_it_back_keeps_the_new_engine() {
    let studio = Studio::new();
    let client = studio.client("poste-A");
    client.start().await.unwrap();
    assert!(client.take_air(false).await.unwrap().granted);
    until(|| plays(&client)).await;
    client.release_air().await;
    assert!(client.take_air(false).await.unwrap().granted);
    until(|| plays(&client)).await;
    tokio::time::sleep(Duration::from_millis(3_000)).await; // au-delà du fondu et de l'arrêt différé
    assert!(client.holds_air());
    assert!(client.local_engine().unwrap().is_running() && plays(&client));
}

// ------------------------------------------------------------------ session expirée

/// Du test C# du même nom, sans la fenêtre : heartbeat et relecture s'arrêtent net, puis repartent à la reconnexion.
#[tokio::test(flavor = "multi_thread")]
async fn after_expiry_heartbeat_and_polling_stop_the_window_says_so_and_reconnecting_restarts_them() {
    let studio = Studio::new();
    let server = TokenServer::new();
    let api = server.client();
    api.login("julie", "secret", None, false).await.unwrap();
    let link = Arc::new(HttpStationLink::new(api.clone(), "RADIO1"));
    let session = Arc::new(ClientSession::new(link, studio.options("poste-test"), None).unwrap());
    let (weak, resumed) = (Arc::downgrade(&session), Arc::downgrade(&session));
    api.session_expired()
        .subscribe(move |()| weak.upgrade().unwrap().suspend_server_link());
    api.session_restored()
        .subscribe(move |()| resumed.upgrade().unwrap().resume_server_link());
    session.start().await.unwrap();
    until(|| server.count("/heartbeat") >= 3).await;

    server.set(|f| f.reject_all = true);
    until(|| session.is_server_link_suspended()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let settled = server.sent();
    tokio::time::sleep(Duration::from_millis(400)).await; // dix périodes de heartbeat
    assert_eq!(server.sent(), settled, "plus aucune requête ne part");
    assert_eq!(server.count("/api/auth/refresh"), 1);
    assert_eq!(session.link(), LinkState::Degraded);

    server.set(|f| f.reject_all = false);
    api.login("julie", "secret", None, false).await.unwrap();
    assert!(!session.is_server_link_suspended());
    let before = server.count("/heartbeat");
    until(|| server.count("/heartbeat") > before + 2).await;
    until(|| session.link() == LinkState::Connected).await;
    assert!(session.last_contact_utc() <= SystemClock.utc_now());
}
