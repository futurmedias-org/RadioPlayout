//! Jeton d'API côté poste (ADR-0016) : expiration conservée, renouvellement qui remplace jeton, utilisateur, stations et en-têtes, rejeu unique après un 401, jamais de boucle, session expirée
//! dite une seule fois, dates lues dans un jeton repris ; puis le renouvellement proactif, sur horloge manuelle.

use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::TimeSpan;
use radio_automation::{Clock, DateTimeSpans, ManualClock, SystemClock};
use radio_client_core::api::api_client::{ApiClient, token_times};
use radio_client_core::api::token_renewer::{MAX_WAIT, TokenRenewer};
use radio_client_core::api::transport::UploadSource;
use radio_client_core::client_config::{ClientConfig, SharedConfig};
use radio_contracts::{DateTime, StationSummaryDto, UserRole, contract_version};
use tokio::sync::Semaphore;

use super::fake_api::{TokenServer, jwt};
use super::scratch::Scratch;
use super::until;

fn near(date: DateTime, expected: DateTime) -> bool {
    date.since(expected).total_seconds().abs() < 60.0
}

fn hours(n: i64) -> TimeSpan {
    TimeSpan::from_secs(n * 3600)
}

async fn stations(api: &ApiClient) -> radio_client_core::Result<Vec<StationSummaryDto>> {
    api.get("/api/stations").await
}

fn config(tmp: &Scratch) -> SharedConfig {
    let mut config = ClientConfig::new();
    config.storage_path = Some(tmp.at("client.json"));
    SharedConfig::new(config)
}

#[tokio::test]
async fn login_keeps_the_expiry_and_refresh_replaces_token_user_stations_and_every_header() {
    let server = TokenServer::new();
    let api = server.client();
    api.login("julie", "secret", None, false).await.unwrap();
    let first = api.token().unwrap();
    let now = SystemClock.utc_now();
    assert!(near(api.expires_utc().unwrap(), now.plus(hours(12))));
    assert!(near(api.issued_utc().unwrap(), now));
    server.set(|f| {
        f.role = UserRole::Programmer;
        f.stations = vec!["RADIO1", "RADIO2"];
    });
    let renewed = Arc::new(Mutex::new(Vec::new()));
    let seen = renewed.clone();
    api.token_renewed().subscribe(move |r| seen.lock().unwrap().push(r.clone()));

    let response = api.refresh().await.unwrap();

    let token = api.token().unwrap();
    assert_eq!(token, response.token);
    assert_ne!(token, first);
    assert_eq!(api.user().unwrap().role, UserRole::Programmer);
    assert_eq!(
        api.stations().iter().map(|s| s.code.as_str()).collect::<Vec<_>>(),
        ["RADIO1", "RADIO2"]
    );
    assert_eq!(api.expires_utc(), Some(response.expires_utc));
    {
        let renewed = renewed.lock().unwrap();
        assert_eq!(renewed.len(), 1);
        assert_eq!((&renewed[0].token, renewed[0].expires_utc), (&response.token, response.expires_utc));
    }
    let refresh = server
        .log
        .lock()
        .unwrap()
        .iter()
        .find(|l| l.request == "POST /api/auth/refresh")
        .cloned()
        .unwrap();
    assert_eq!(refresh.bearer, Some(first), "le renouvellement présente le jeton courant");

    // Appels ordinaires, transferts longs et WebSocket : tous prennent le jeton neuf.
    stations(&api).await.unwrap();
    let tmp = Scratch::new();
    let file = tmp.at("jour/pige.mp3");
    api.download_file("/api/files/pige", &file, None).await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), [1, 2, 3, 4]);
    let body = UploadSource::Seekable(Box::new(Cursor::new(vec![9, 8, 7])));
    assert_eq!(
        api.post_stream::<i32>("/api/stations/RADIO1/media/upload", body, 3, None, "application/octet-stream")
            .await
            .unwrap(),
        3
    );
    let log = server.log.lock().unwrap().clone();
    let after: Vec<_> = log.iter().skip_while(|l| l.request != "GET /api/stations").collect();
    assert_eq!(after.len(), 3);
    assert!(after.iter().all(|l| l.bearer.as_ref() == Some(&token)));
    assert!(
        api.web_socket_url("RADIO1")
            .unwrap()
            .query()
            .unwrap()
            .contains(&format!("access_token={token}"))
    );
}

#[tokio::test]
async fn a_401_triggers_one_refresh_and_one_replay_and_the_new_token_reaches_the_config() {
    let tmp = Scratch::new();
    let server = TokenServer::new();
    let api = server.client();
    api.login("julie", "secret", None, false).await.unwrap();
    let first = api.token().unwrap();
    let config = config(&tmp);
    // Pas démarré : il ne fait ici que réécrire la configuration.
    let _renewer = TokenRenewer::new(api.clone(), Some(config.clone()));
    assert_eq!(stations(&api).await.unwrap().len(), 1);
    assert_eq!(server.count("/api/auth/refresh"), 0, "rien à renouveler quand l'appel passe");

    // La route refuse le jeton courant (expiré en vol) mais le renouvellement l'accepte : un renouvellement, un rejeu.
    server.set(|f| f.refused_token = Some(first.clone()));
    server.log.lock().unwrap().clear();
    assert_eq!(stations(&api).await.unwrap().len(), 1);
    let log = server.log.lock().unwrap().clone();
    let seen: Vec<(&str, u16)> = log.iter().map(|l| (l.request.as_str(), l.status)).collect();
    assert_eq!(
        seen,
        [
            ("GET /api/stations", 401),
            ("POST /api/auth/refresh", 200),
            ("GET /api/stations", 200)
        ]
    );
    let token = api.token();
    assert_ne!(token.as_ref(), Some(&first));
    assert_eq!(log.last().unwrap().bearer, token, "le rejeu part avec le jeton neuf");
    assert!(!api.is_session_expired());
    assert_eq!(
        config.read(|c| c.session_token.clone()),
        token,
        "un jeton renouvelé après un 401 est conservé comme les autres"
    );
    assert!(
        !tmp.at("client.json").exists(),
        "le jeton ne s'écrit pas en clair dans les réglages"
    );
}

#[tokio::test]
async fn a_replay_refused_again_is_not_retried_no_loop() {
    let server = TokenServer::new();
    let api = server.client();
    api.login("julie", "secret", None, false).await.unwrap();
    server.set(|f| f.always_refused = Some("/api/stations"));
    server.log.lock().unwrap().clear();
    let refusal = stations(&api).await.unwrap_err();
    assert!(refusal.api().unwrap().is_unauthorized());
    assert_eq!(
        server.requests(),
        ["GET /api/stations", "POST /api/auth/refresh", "GET /api/stations"]
    );
    assert!(
        !api.is_session_expired(),
        "le renouvellement a réussi : la session n'est pas expirée"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_renewal_expires_the_session_once_and_nothing_leaves_until_the_next_login() {
    let server = TokenServer::new();
    let api = server.client();
    api.login("julie", "secret", None, false).await.unwrap();
    let counts = Arc::new((AtomicUsize::new(0), AtomicUsize::new(0)));
    let (expired, restored) = (counts.clone(), counts.clone());
    api.session_expired().subscribe(move |()| {
        expired.0.fetch_add(1, Ordering::SeqCst);
    });
    api.session_restored().subscribe(move |()| {
        restored.1.fetch_add(1, Ordering::SeqCst);
    });
    server.set(|f| f.reject_all = true);
    server.log.lock().unwrap().clear();

    // Cinq appels en même temps : un seul renouvellement tenté, un seul événement.
    let calls: Vec<_> = (0..5)
        .map(|_| {
            let api = api.clone();
            tokio::spawn(async move { stations(&api).await })
        })
        .collect();
    for call in calls {
        let refusal = call.await.unwrap().unwrap_err();
        let refusal = refusal.api().unwrap();
        assert!(refusal.is_unauthorized() && refusal.is_session_expired);
    }
    assert_eq!(counts.0.load(Ordering::SeqCst), 1);
    assert!(api.is_session_expired());
    assert_eq!(server.count("/api/auth/refresh"), 1, "un seul renouvellement, sérialisé");
    assert!(server.sent() <= 6);

    // Session expirée : plus rien ne part vers les routes authentifiées ; la santé et la version restent lisibles.
    let sent = server.sent();
    let more = api.post_only("/api/stations/RADIO1/heartbeat", &()).await.unwrap_err();
    assert!(more.api().unwrap().is_session_expired);
    assert!(api.refresh().await.unwrap_err().api().unwrap().is_session_expired);
    assert_eq!(server.sent(), sent);
    assert_eq!(api.version().await.unwrap().contract, contract_version::full());
    assert_eq!(counts.0.load(Ordering::SeqCst), 1);

    // Nouvelle connexion : la session repart, un événement de reprise.
    server.set(|f| f.reject_all = false);
    api.login("julie", "secret", None, false).await.unwrap();
    assert!(!api.is_session_expired());
    assert_eq!(counts.1.load(Ordering::SeqCst), 1);
    assert_eq!(stations(&api).await.unwrap().len(), 1);
}

#[tokio::test]
async fn authentication_routes_are_never_renewed_nor_replayed() {
    let server = TokenServer::new();
    let api = server.client();
    assert!(
        api.login("julie", "mauvais", None, false)
            .await
            .unwrap_err()
            .api()
            .unwrap()
            .is_unauthorized()
    );
    assert!(!api.resume("jeton-perime").await.unwrap());
    assert_eq!(server.requests(), ["POST /api/auth/login", "GET /api/auth/me"]);
    assert!(!api.is_session_expired());
    assert_eq!(server.log.lock().unwrap()[0].bearer, None, "la connexion ne présente aucun jeton");
}

#[tokio::test]
async fn a_server_without_the_refresh_endpoint_ends_the_session_on_the_first_refused_call() {
    let server = TokenServer::new();
    let api = server.client();
    api.login("julie", "secret", None, false).await.unwrap();
    let expired = Arc::new(AtomicUsize::new(0));
    let count = expired.clone();
    api.session_expired().subscribe(move |()| {
        count.fetch_add(1, Ordering::SeqCst);
    });
    server.set(|f| f.refresh_status = Some(404));

    // Renouvellement proactif : 404 rendu tel quel, la session continue (le jeton est encore bon).
    assert_eq!(api.refresh().await.unwrap_err().api().unwrap().status, 404);
    assert!(!api.is_session_expired());
    assert_eq!(stations(&api).await.unwrap().len(), 1);

    // Le jeton finit par expirer : 401, renouvellement impossible (404) = session expirée.
    server.set(|f| f.reject_all = true);
    assert!(stations(&api).await.unwrap_err().api().unwrap().is_session_expired);
    assert_eq!(expired.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_network_failure_of_the_renewal_keeps_the_session_and_is_not_retried_during_the_cooldown() {
    let server = TokenServer::new();
    let api = server.client();
    api.login("julie", "secret", None, false).await.unwrap();
    server.set(|f| {
        f.reject_all = true;
        f.refresh_cut = true;
    });
    server.log.lock().unwrap().clear();
    assert!(!stations(&api).await.unwrap_err().api().unwrap().is_session_expired);
    assert!(stations(&api).await.unwrap_err().api().is_some());
    assert!(!api.is_session_expired(), "on ne conclut pas sur une panne réseau");
    assert_eq!(
        server.requests(),
        ["GET /api/stations", "POST /api/auth/refresh", "GET /api/stations"]
    );
    assert_eq!(server.log.lock().unwrap()[1].status, 0, "panne réseau");
}

#[tokio::test]
async fn resume_reads_iat_and_exp_from_the_stored_token_without_checking_its_signature() {
    let issued = DateTime::utc(2026, 9, 26, 6, 0, 0);
    let expires = DateTime::utc(2026, 9, 26, 18, 0, 0);
    let token = jwt(issued, expires, 0);
    assert_eq!(token_times::read(Some(&token)), (Some(issued), Some(expires)));
    for other in [Some("pas.un.jeton"), Some("jeton-julie"), None] {
        assert_eq!(token_times::read(other), (None, None));
    }
    let server = TokenServer::new();
    let api = server.client();
    server.accept(&token);
    assert!(api.resume(&token).await.unwrap());
    assert_eq!(api.token(), Some(token));
    assert_eq!((api.issued_utc(), api.expires_utc()), (Some(issued), Some(expires)));
    assert_eq!(api.user().unwrap().username, "julie");
}

/// Défaut du C# corrigé : le jeton d'une reprise refusée restait sur les requêtes suivantes.
#[tokio::test]
async fn a_refused_resume_leaves_no_bearer_behind() {
    let server = TokenServer::new();
    let api = server.client();
    assert!(!api.resume("jeton-perime").await.unwrap());
    api.version().await.unwrap();
    assert_eq!(server.log.lock().unwrap().last().unwrap().bearer, None);
    // Session ouverte : c'est le jeton de la session qui revient.
    api.login("julie", "secret", None, false).await.unwrap();
    assert!(!api.resume("jeton-perime").await.unwrap());
    stations(&api).await.unwrap();
    assert_eq!(server.log.lock().unwrap().last().unwrap().bearer, api.token());
}

// ------------------------------------------------------------------ renouvellement proactif

const T0: (i32, u32, u32) = (2026, 9, 26);

fn t0() -> DateTime {
    DateTime::utc(T0.0, T0.1, T0.2, 8, 0, 0)
}

async fn logged_in() -> (Arc<ApiClient>, Arc<TokenServer>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new(t0()));
    let server = TokenServer::with_clock(clock.clone());
    let api = server.client();
    api.login("julie", "secret", None, false).await.unwrap();
    (api, server, clock)
}

fn renewer(api: &Arc<ApiClient>, config: Option<SharedConfig>, clock: &Arc<ManualClock>) -> Arc<TokenRenewer> {
    TokenRenewer::with(api.clone(), config, clock.clone(), Arc::new(|_| Box::pin(async {})))
}

#[test]
fn threshold_is_a_third_or_thirty_minutes_whichever_comes_first_but_never_before_half_life() {
    for (lifetime, expected) in [
        (12 * 3600, 4 * 3600),
        (3600, 30 * 60),
        (75 * 60, 30 * 60),
        (40 * 60, 20 * 60),
        (6, 3),
    ] {
        assert_eq!(
            TokenRenewer::threshold(TimeSpan::from_secs(lifetime)),
            TimeSpan::from_secs(expected),
            "{lifetime}"
        );
    }
}

#[test]
fn retry_delays_double_from_30_s_up_to_5_min() {
    let delays: Vec<f64> = (1..=7).map(|n| TokenRenewer::retry_delay(n).total_seconds()).collect();
    assert_eq!(delays, [30.0, 60.0, 120.0, 240.0, 300.0, 300.0, 300.0]);
}

#[tokio::test]
async fn waits_until_the_threshold_then_renews_and_gives_the_new_session_token_to_the_config() {
    let tmp = Scratch::new();
    let (api, server, clock) = logged_in().await;
    let config = config(&tmp);
    config.update(|c| c.session_token = api.token());
    let renewer = renewer(&api, Some(config.clone()), &clock);
    let first = api.token();

    assert_eq!(
        renewer.step().await,
        Some(MAX_WAIT),
        "8 h avant l'échéance, on repasse seulement voir"
    );
    clock.advance(TimeSpan::from_secs(7 * 3600 + 59 * 60));
    assert_eq!(
        renewer.step().await,
        Some(TimeSpan::from_secs(60)),
        "renouvellement à 4 h de la fin d'un jeton de 12 h"
    );
    assert_eq!(server.count("/api/auth/refresh"), 0);

    clock.advance(TimeSpan::from_secs(60));
    let next = renewer.step().await;
    assert_eq!(renewer.renewals(), 1);
    assert_ne!(api.token(), first);
    assert_eq!(api.expires_utc(), Some(clock.utc_now().plus(hours(12))));
    assert_eq!(next, Some(MAX_WAIT));
    assert_eq!(config.read(|c| c.session_token.clone()), api.token());
    assert!(
        !tmp.at("client.json").exists(),
        "le jeton ne s'écrit pas en clair dans les réglages"
    );
    assert!(renewer.last_message().unwrap().starts_with("jeton renouvelé jusqu'au "));
}

#[tokio::test]
async fn a_resumed_session_whose_token_is_nearly_expired_is_renewed_at_once() {
    let clock = Arc::new(ManualClock::new(t0()));
    let server = TokenServer::with_clock(clock.clone());
    let api = server.client();
    let minutes = |n: i64| t0().plus(TimeSpan::from_secs(n * 60));
    let stored = jwt(minutes(-715), minutes(5), 0);
    server.accept(&stored);
    assert!(api.resume(&stored).await.unwrap());
    assert_eq!(api.expires_utc(), Some(minutes(5)));
    assert!(TokenRenewer::is_due(&api, clock.utc_now()), "5 minutes à vivre sur 12 h");

    let renewer = renewer(&api, None, &clock);
    renewer.step().await;
    assert_eq!(renewer.renewals(), 1);
    assert_ne!(api.token(), Some(stored));
    assert_eq!(api.expires_utc(), Some(minutes(720)));

    // Un jeton repris confortable (5 h sur 12) n'est pas renouvelé.
    let comfortable = jwt(minutes(-420), minutes(300), 0);
    server.accept(&comfortable);
    let api = server.client();
    assert!(api.resume(&comfortable).await.unwrap());
    assert!(!TokenRenewer::is_due(&api, clock.utc_now()));
    assert!(TokenRenewer::renew_if_due(&api, clock.utc_now()).await.unwrap());
    assert_eq!(api.token(), Some(comfortable));
}

#[tokio::test]
async fn network_failures_back_off_from_30_s_to_5_min_while_the_token_is_valid_then_stop() {
    let (api, server, clock) = logged_in().await;
    let renewer = renewer(&api, None, &clock);
    let expires = api.expires_utc().unwrap();
    clock.set(expires.minus(hours(4)));
    server.set(|f| f.refresh_cut = true);
    let mut waits = Vec::new();
    for _ in 0..6 {
        waits.push(renewer.step().await.unwrap().total_seconds());
    }
    assert_eq!(waits, [30.0, 60.0, 120.0, 240.0, 300.0, 300.0]);
    assert_eq!(renewer.consecutive_failures(), 6);
    assert!(renewer.last_message().unwrap().contains("nouvel essai dans 300 s"));
    assert!(!api.is_session_expired());

    // Jamais d'attente au-delà de la fin du jeton : le dernier essai tombe juste avant.
    clock.set(expires.minus(TimeSpan::from_secs(20)));
    assert_eq!(renewer.step().await, Some(TimeSpan::from_secs(20)));
    // Jeton arrivé à sa fin sans renouvellement : arrêt (l'appel refusé suivant expirera la session).
    clock.set(expires.plus(TimeSpan::from_secs(1)));
    assert_eq!(renewer.step().await, None);
    assert!(renewer.last_message().unwrap().contains("expiration"));

    // Le réseau revient mais le jeton est mort : rien ne part.
    server.set(|f| f.refresh_cut = false);
    let sent = server.sent();
    assert_eq!(renewer.step().await, None);
    assert_eq!(server.sent(), sent);
}

#[tokio::test]
async fn a_401_on_renewal_raises_session_expired_and_stops_the_renewer() {
    let (api, server, clock) = logged_in().await;
    let expired = Arc::new(AtomicUsize::new(0));
    let count = expired.clone();
    api.session_expired().subscribe(move |()| {
        count.fetch_add(1, Ordering::SeqCst);
    });
    let renewer = renewer(&api, None, &clock);
    clock.advance(hours(9));
    server.set(|f| f.reject_all = true);
    assert_eq!(renewer.step().await, None);
    assert!(api.is_session_expired());
    assert_eq!(expired.load(Ordering::SeqCst), 1);
    assert!(renewer.last_message().unwrap().contains("session expirée"));
    assert_eq!(renewer.step().await, None);
    assert_eq!(
        server.count("/api/auth/refresh"),
        1,
        "pas de nouvel essai une fois la session expirée"
    );
}

#[tokio::test]
async fn a_server_without_the_endpoint_stops_the_renewer_but_keeps_the_session() {
    let (api, server, clock) = logged_in().await;
    let renewer = renewer(&api, None, &clock);
    clock.advance(hours(9));
    server.set(|f| f.refresh_status = Some(405));
    assert_eq!(renewer.step().await, None);
    assert!(!api.is_session_expired(), "le jeton ira jusqu'à sa fin");
    assert!(renewer.last_message().unwrap().contains("sans renouvellement"));
    assert_eq!(stations(&api).await.unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_renewal_loop_restarts_after_a_reconnection() {
    let (api, server, clock) = logged_in().await;
    let waits = Arc::new(Mutex::new(Vec::new()));
    let gate = Arc::new(Semaphore::new(0));
    // Attente pilotée : chaque attente est notée puis bloque jusqu'à ce que le test la libère.
    let (seen, opened) = (waits.clone(), gate.clone());
    let delay = Arc::new(move |t: TimeSpan| -> futures_util::future::BoxFuture<'static, ()> {
        seen.lock().unwrap().push(t);
        let gate = opened.clone();
        Box::pin(async move { gate.acquire().await.unwrap().forget() })
    });
    let renewer = TokenRenewer::with(api.clone(), None, clock.clone(), delay);
    renewer.start();
    let count = || waits.lock().unwrap().len();
    until(|| count() == 1).await;

    server.set(|f| f.reject_all = true);
    clock.advance(hours(9));
    gate.add_permits(1);
    until(|| api.is_session_expired()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        count(),
        1,
        "session expirée : la boucle attend une reconnexion, sans rien planifier"
    );

    server.set(|f| f.reject_all = false);
    api.login("julie", "secret", None, false).await.unwrap();
    until(|| count() == 2).await;
    assert_eq!(
        waits.lock().unwrap().last(),
        Some(&MAX_WAIT),
        "jeton neuf : on repasse voir plus tard"
    );
    assert_eq!(server.count("/api/auth/refresh"), 1);
    renewer.close().await;
}
