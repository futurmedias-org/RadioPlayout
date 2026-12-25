//! Connexion, second facteur, renouvellement, coffre, certificat : le poste entre et reste sur le vrai serveur.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use radio_client_core::Error;
use radio_client_core::api::api_client::ApiClient;
use radio_client_core::api::http_station_link::HttpStationLink;
use radio_client_core::api::server_certificate_policy::ServerCertificatePolicy;
use radio_client_core::api::station_sync_feed::SyncSource;
use radio_client_core::api::web_socket::WebSocket;
use radio_client_core::client_config::{ClientConfig, SharedConfig};
use radio_client_core::session_keeper::{KeepOutcome, SessionKeeper};
use radio_client_core::station_link::StationLink;
use radio_contracts::{api_error_codes, contract_version};
use sha1::{Digest, Sha1};

use super::scratch::Scratch;
use super::server::{PASSWORD, Server};
use super::within;

fn from_base32(text: &str) -> Vec<u8> {
    let (mut bytes, mut buffer, mut bits) = (Vec::new(), 0u32, 0);
    for c in text.bytes().filter(|c| *c != b' ') {
        let value = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".iter().position(|a| *a == c).unwrap();
        buffer = (buffer << 5) | u32::try_from(value).unwrap();
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push(u8::try_from(buffer >> bits).unwrap());
            buffer &= (1 << bits) - 1;
        }
    }
    bytes
}

/// Ce que l'appli du téléphone afficherait au pas donné (RFC 6238, SHA-1, 30 s, 6 chiffres).
fn phone_code(secret: &[u8], step: u64) -> String {
    let pad = |with: u8| {
        let mut block = [with; 64];
        for (b, s) in block.iter_mut().zip(secret) {
            *b ^= s;
        }
        block
    };
    let inner = Sha1::new().chain_update(pad(0x36)).chain_update(step.to_be_bytes()).finalize();
    let mac = Sha1::new().chain_update(pad(0x5c)).chain_update(inner).finalize();
    let offset = usize::from(mac[19] & 0x0F);
    let value = u32::from_be_bytes(mac[offset..offset + 4].try_into().unwrap()) & 0x7FFF_FFFF;
    format!("{:06}", value % 1_000_000)
}

fn step_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 30
}

/// Code et message d'un refus du serveur.
fn refusal<T: std::fmt::Debug>(answer: Result<T, Error>) -> (u16, String) {
    let error = answer.unwrap_err();
    let refusal = error.api().unwrap_or_else(|| panic!("{error}"));
    (refusal.status, refusal.code().unwrap_or_default().to_owned())
}

/// Le défi que porte le refus « second facteur demandé ».
async fn challenge(api: &ApiClient) -> (String, bool) {
    let error = api.login("regie", PASSWORD, Some("essai"), false).await.unwrap_err();
    let refusal = error.api().unwrap();
    assert!(refusal.is_second_factor_required(), "{error}");
    let challenge = refusal.error.as_ref().unwrap().challenge.clone().unwrap();
    (challenge, refusal.code() == Some(api_error_codes::TOTP_ENROLLMENT_REQUIRED))
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande le serveur C#"]
async fn the_second_factor_is_enrolled_asked_and_remembered_by_the_real_server() {
    let server = Server::with_second_factor();
    let tmp = Scratch::new();
    let mut config = ClientConfig::new();
    config.storage_path = Some(tmp.at("client.json"));
    config.server_url = server.url().to_string();
    let config = SharedConfig::new(config);

    // Première connexion : la clé, un mauvais code, le bon, les codes de secours.
    let api = ApiClient::new(server.url(), None);
    let (defi, enroll) = challenge(&api).await;
    assert!(enroll && !api.is_authenticated());
    let enrollment = api.begin_totp_enrollment(&defi).await.unwrap();
    assert!(enrollment.otp_auth_uri.starts_with("otpauth://totp/"));
    assert_eq!(enrollment.qr_rows[0].len(), enrollment.qr_rows.len());
    let secret = from_base32(&enrollment.secret);
    let wrong = phone_code(&secret, step_now() + 5);
    assert_eq!(refusal(api.confirm_totp_enrollment(&defi, &wrong, None, true).await).0, 401);
    let first = step_now();
    let confirmed = api
        .confirm_totp_enrollment(&defi, &phone_code(&secret, first), Some("essai"), true)
        .await
        .unwrap();
    assert_eq!(confirmed.recovery_codes.len(), 10);
    assert!(api.is_authenticated() && api.server_has_sessions());
    assert!(
        !api.is_code_due() && api.second_factor_due_utc().is_some(),
        "le serveur redemandera le code"
    );

    // « Rester connecté » : le coffre garde la session, un autre lancement la reprend sans code.
    let keeper = SessionKeeper::new(&config);
    assert_eq!(keeper.opened(&api, &confirmed.login, true), KeepOutcome::Kept);
    drop(keeper);
    let keeper = SessionKeeper::new(&config);
    let kept = keeper.load().unwrap();
    assert!(kept.is_for(server.url().as_str()));
    let resumed = ApiClient::new(server.url(), None);
    resumed
        .resume_session(kept.renewal_token.as_deref().unwrap(), Some("essai"), None)
        .await
        .unwrap();
    assert_eq!(resumed.user().unwrap().username, "regie");
    resumed.fetch_stations().await.unwrap();

    // Connexion suivante : le même code est refusé (anti-rejeu), celui du pas suivant passe et met à jour la session ouverte.
    let second = ApiClient::new(server.url(), None);
    let (defi, enroll) = challenge(&second).await;
    assert!(!enroll);
    assert_eq!(
        refusal(second.verify_totp(&defi, &phone_code(&secret, first), None, false).await).0,
        401
    );
    second
        .verify_totp(&defi, &phone_code(&secret, step_now() + 1), None, false)
        .await
        .unwrap();
    second.fetch_stations().await.unwrap();

    // Un code de secours sert une fois ; le serveur dit ce qu'il en reste. Il confirme aussi le code d'une session ouverte.
    let third = ApiClient::new(server.url(), None);
    let (defi, _) = challenge(&third).await;
    let opened = third.verify_totp(&defi, &confirmed.recovery_codes[0], None, false).await.unwrap();
    assert_eq!(opened.recovery_codes_left, Some(9));
    let (defi, _) = challenge(&third).await;
    assert_eq!(
        refusal(third.verify_totp(&defi, &confirmed.recovery_codes[0], None, false).await).0,
        401
    );
    let accepted = Arc::new(AtomicUsize::new(0));
    let count = accepted.clone();
    resumed.code_accepted().subscribe(move |()| {
        count.fetch_add(1, Ordering::SeqCst);
    });
    resumed.confirm_session_code(&confirmed.recovery_codes[1]).await.unwrap();
    resumed.fetch_stations().await.unwrap();

    // Déconnexion : la session gardée ne se reprend plus.
    let renewal = keeper.renewal_token();
    assert!(resumed.logout(renewal.as_deref()).await);
    keeper.forget();
    let (status, _) = refusal(
        ApiClient::new(server.url(), None)
            .resume_session(&renewal.unwrap(), None, None)
            .await,
    );
    assert_eq!(status, 401);
    assert!(keeper.load().is_none());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande le serveur C#"]
async fn a_renewed_token_and_a_restarted_server_keep_the_link_alive() {
    let mut server = Server::one_station();
    let api = ApiClient::new(server.url(), None);
    assert_eq!(refusal(api.login("julie", "faux", None, false).await).0, 401);
    let info = api.version().await.unwrap();
    assert_eq!(info.contract, contract_version::full(), "même contrat des deux côtés");
    let login = api.login("julie", PASSWORD, Some("studio"), true).await.unwrap();
    assert_eq!(login.stations.iter().map(|s| s.code.as_str()).collect::<Vec<_>>(), ["RADIO"]);
    assert_eq!(login.server_contract, info.contract);
    api.health().await.unwrap();

    // Le jeton neuf ouvre le WebSocket, avec sa compression ; un jeton faux est refusé à la poignée de main.
    let before = api.token().unwrap();
    // Un jeton signé dans la même seconde serait identique.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    api.refresh().await.unwrap();
    assert_ne!(api.token().unwrap(), before);
    let link = Arc::new(HttpStationLink::new(api.clone(), "RADIO"));
    let states = Arc::new(AtomicUsize::new(0));
    let count = states.clone();
    link.state_received().unwrap().subscribe(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
    });
    link.start_web_socket();
    within(10, || link.is_web_socket_connected() && states.load(Ordering::SeqCst) > 0).await;
    let mut stale = api.web_socket_url("RADIO").unwrap();
    stale.set_query(Some(&format!("access_token=faux&contract={}", info.contract)));
    assert_eq!(WebSocket::connect(&stale, None).await.unwrap_err().status, Some(401));

    // Le serveur tombe puis revient : le socket se rouvre seul. Sa clé de signature est en base : le jeton vaut toujours.
    server.restart();
    let seen = states.load(Ordering::SeqCst);
    within(40, || link.is_web_socket_connected() && states.load(Ordering::SeqCst) > seen).await;
    link.get_state().await.unwrap();
    let kept = ApiClient::new(server.url(), None);
    kept.resume_session(login.renewal_token.as_deref().unwrap(), None, None)
        .await
        .unwrap();
    assert!(kept.resume(&api.token().unwrap()).await.unwrap());
    assert!(!kept.resume("faux.jeton.ici").await.unwrap());
    link.close().await;
    assert!(!link.is_web_socket_connected());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande le serveur C#"]
async fn real_api_client_with_tofu_policy_connects_over_https_and_a_wrong_pin_is_refused_with_the_operator_message() {
    let mut server = Server::one_station();
    let config = SharedConfig::new(ClientConfig::new());
    let policy = || {
        Arc::new(ServerCertificatePolicy::with(
            &config,
            || Ok(()),
            Arc::new(radio_automation::SystemClock),
        ))
    };
    let notices = Arc::new(Mutex::new(Vec::new()));
    let first = policy();
    let seen = notices.clone();
    first.notice().subscribe(move |n: &str| seen.lock().unwrap().push(n.to_owned()));
    let api = ApiClient::new(server.https(), Some(first.clone()));
    assert!(api.is_encrypted());
    api.login("julie", PASSWORD, None, false).await.unwrap();
    let pinned = config
        .read(|c| {
            c.find_trusted_server("127.0.0.1", server.https_port())
                .map(|t| t.fingerprint_sha256.clone())
        })
        .unwrap();
    assert!(
        server.cli(&["tls", "fingerprint"]).contains(&pinned),
        "l'empreinte donnée par le serveur"
    );
    assert_eq!(notices.lock().unwrap().len(), 1);
    let link = HttpStationLink::new(api.clone(), "RADIO");
    link.start_web_socket();
    within(10, || link.is_web_socket_connected()).await;
    link.close().await;

    // Sans politique, le certificat auto-signé est refusé.
    let strict = ApiClient::new(server.https(), None).version().await.unwrap_err();
    assert!(strict.is_http(), "{strict:?}");

    // Certificat renouvelé : refusé avec le message de l'opérateur, puis accepté une fois l'empreinte oubliée.
    server.cli(&["tls", "renew"]);
    server.restart();
    let second = policy();
    let api = ApiClient::new(server.https(), Some(second.clone()));
    let refused = api.version().await.unwrap_err();
    assert!(
        matches!(&refused, Error::CertificateRejected(m) if m.starts_with("Le certificat du serveur a changé")),
        "{refused:?}"
    );
    let socket = WebSocket::connect(&api.web_socket_url("RADIO").unwrap(), Some(second)).await;
    assert_eq!(socket.unwrap_err().status, None);
    assert!(config.update(|c| c.forget_trusted_server("127.0.0.1", server.https_port())));
    ApiClient::new(server.https(), Some(policy())).version().await.unwrap();
}
