//! « Rester connecté » (contrat 1.23, ADR-0016) : ce que le poste garde à l'ouverture d'une session, et ce qu'il en reprend.

use std::fs;
use std::sync::{Arc, Mutex};

use radio_client_core::api::api_client::ApiClient;
use radio_client_core::client_config::{ClientConfig, SharedConfig};
use radio_client_core::session_keeper::{KeepOutcome, SessionKeeper};
use radio_client_core::session_vault::{RememberedSession, SecretProtector, SessionVault};
use radio_contracts::json;
use radio_contracts::{
    ApiErrorDto, DateTime, LoginRequest, LoginResponse, SessionResumeRequest, TotpVerifyRequest, UserRole, api_error_codes,
    contract_version,
};

use super::fake_api::{FakeApi, bare, error, ok, user, with_status};
use super::scratch::Scratch;

const RENEWAL: &str = "rs1.s1.c2VjcmV0LWRlLXRlc3Q";
const ADDRESS: &str = "http://serveur.test";

/// Serveur à sessions (1.23), ou plus ancien ; `refuses` : il ne permet pas de rester connecté.
fn server(contract: &'static str, refuses: bool) -> Arc<FakeApi> {
    let sessions = contract != "1.20";
    let serial = Mutex::new(0);
    let session = move |remember: bool| {
        let mut serial = serial.lock().unwrap();
        *serial += 1;
        LoginResponse {
            token: format!("jeton-{serial}"),
            expires_utc: DateTime::utc(2099, 1, 1, 0, 0, 0),
            user: user(UserRole::Host),
            server_contract: contract.to_owned(),
            renewal_token: (sessions && remember && !refuses).then(|| RENEWAL.to_owned()),
            ..LoginResponse::default()
        }
    };
    FakeApi::new(move |_, path, body| match path {
        "/api/auth/login" => {
            let request: LoginRequest = json::WEB.from_str(body).unwrap();
            ok(&session(request.remember == Some(true)))
        }
        "/api/auth/totp/verify" => {
            let request: TotpVerifyRequest = json::WEB.from_str(body).unwrap();
            ok(&session(request.remember == Some(true)))
        }
        "/api/auth/resume" if sessions => {
            let request: SessionResumeRequest = json::WEB.from_str(body).unwrap();
            if request.renewal_token == RENEWAL {
                return ok(&session(false));
            }
            with_status(
                401,
                &ApiErrorDto {
                    error: "session terminée".to_owned(),
                    code: Some(api_error_codes::SESSION_ENDED.to_owned()),
                    ..ApiErrorDto::default()
                },
            )
        }
        "/api/auth/refresh" => ok(&session(false)),
        "/api/auth/logout" => bare(204),
        "/api/auth/me" => ok(&LoginResponse {
            user: user(UserRole::Host),
            ..LoginResponse::default()
        }),
        _ => error(404, "inconnu", path),
    })
}

struct Post {
    config: SharedConfig,
    keeper: SessionKeeper,
}

/// Le même dossier deux fois : le poste qui redémarre.
fn post(tmp: &Scratch) -> Post {
    let mut config = ClientConfig::load(Some(&tmp.at("client.json")));
    config.server_url = ADDRESS.to_owned();
    let config = SharedConfig::new(config);
    let keeper = SessionKeeper::new(&config);
    Post { config, keeper }
}

async fn sign_in(post: &Post, api: &ApiClient, stay: bool) -> KeepOutcome {
    let response = api.login("julie", "secret", None, stay).await.unwrap();
    let outcome = post.keeper.opened(api, &response, stay);
    post.config.remember_session_token(Some(&response.token));
    post.config.save().unwrap();
    outcome
}

#[tokio::test]
async fn stay_signed_in_keeps_the_renewal_token_protected_and_the_next_start_opens_without_the_password() {
    let tmp = Scratch::new();
    let server = server(contract_version::full().leak(), false);
    let api = server.client(None);
    let first = post(&tmp);
    assert!(first.keeper.load().is_none());
    assert_eq!(sign_in(&first, &api, true).await, KeepOutcome::Kept);
    assert!(first.keeper.vault().exists(), "la session est gardée à côté de client.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(first.keeper.vault().path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    #[cfg(windows)]
    {
        let sealed = String::from_utf8_lossy(&fs::read(first.keeper.vault().path()).unwrap()).into_owned();
        assert!(
            !sealed.contains(RENEWAL) && !sealed.contains("julie"),
            "chiffré pour le compte Windows (DPAPI)"
        );
    }
    let json = tmp.text("client.json");
    assert!(
        !json.contains(RENEWAL) && !json.contains("sessionToken") && !json.contains("jeton-"),
        "aucun jeton en clair"
    );
    assert!(json.contains("\"staySignedIn\": true"), "la case reprend ce choix");
    drop(first);

    let second = post(&tmp);
    let kept = second.keeper.load().unwrap();
    assert_eq!((kept.username.as_str(), kept.server_url.as_str()), ("julie", ADDRESS));
    let api = server.client(None);
    api.resume_session(kept.renewal_token.as_deref().unwrap(), None, None)
        .await
        .unwrap();
    assert_eq!(api.user().unwrap().username, "julie");
    assert_eq!(
        server.seen("POST", "/api/auth/login").len(),
        1,
        "le mot de passe n'a servi qu'une fois"
    );
    assert_eq!(
        second.keeper.renewal_token().as_deref(),
        Some(RENEWAL),
        "le même jeton reste gardé, pour la déconnexion"
    );

    // « Se déconnecter » : plus rien de gardé.
    second.keeper.forget();
    assert!(!second.keeper.vault().exists());
    assert!(second.keeper.load().is_none());
}

#[tokio::test]
async fn unchecked_keeps_nothing_and_the_next_start_asks_for_the_password() {
    let tmp = Scratch::new();
    let api = server(contract_version::full().leak(), false).client(None);
    let first = post(&tmp);
    assert_eq!(sign_in(&first, &api, true).await, KeepOutcome::Kept);
    assert_eq!(sign_in(&first, &api, false).await, KeepOutcome::NotAsked);
    assert!(!first.keeper.vault().exists(), "la case décochée efface ce qui était gardé");
    assert!(post(&tmp).keeper.load().is_none());
}

#[tokio::test]
async fn a_server_that_refuses_remember_me_says_so_and_nothing_is_kept() {
    let tmp = Scratch::new();
    let api = server(contract_version::full().leak(), true).client(None);
    let post = post(&tmp);
    assert_eq!(sign_in(&post, &api, true).await, KeepOutcome::RefusedByServer);
    assert!(!post.keeper.vault().exists());
}

#[tokio::test]
async fn against_an_older_server_only_the_bearer_of_the_session_is_kept_and_it_follows_the_renewals() {
    let tmp = Scratch::new();
    let server = server("1.20", false);
    let api = server.client(None);
    let first = post(&tmp);
    assert_eq!(sign_in(&first, &api, true).await, KeepOutcome::KeptUntilTokenEnds);
    let kept = first.keeper.vault().load().unwrap();
    assert_eq!((kept.bearer_token, kept.renewal_token), (api.token(), None));
    let renewed = api.refresh().await.unwrap();
    first.config.remember_session_token(Some(&renewed.token));
    assert_eq!(
        post(&tmp).keeper.load().unwrap().bearer_token,
        api.token(),
        "un redémarrage reprend avec le dernier"
    );
}

#[test]
fn a_token_left_in_clear_by_an_older_post_moves_into_the_vault_and_leaves_the_settings_file() {
    let tmp = Scratch::new();
    tmp.write(
        "client.json",
        format!(r#"{{"configVersion":2,"serverUrl":"{ADDRESS}","lastUser":"julie","sessionToken":"ancien-jeton"}}"#),
    );
    let post = post(&tmp);
    let kept = post.keeper.load().unwrap();
    assert_eq!(
        (kept.username.as_str(), kept.bearer_token.as_deref()),
        ("julie", Some("ancien-jeton"))
    );
    let json = tmp.text("client.json");
    assert!(!json.contains("ancien-jeton") && json.contains("\"staySignedIn\": true"));
    assert_eq!(post.keeper.vault().load().unwrap().bearer_token.as_deref(), Some("ancien-jeton"));
}

#[test]
fn a_session_of_another_server_is_forgotten() {
    let tmp = Scratch::new();
    let post = post(&tmp);
    let other = RememberedSession {
        server_url: "http://autre.test".to_owned(),
        username: "julie".to_owned(),
        renewal_token: Some(RENEWAL.to_owned()),
        ..RememberedSession::default()
    };
    assert!(post.keeper.vault().save(&other));
    assert!(post.keeper.load().is_none());
    assert!(!post.keeper.vault().exists());
}

/// Coffre du système en panne.
struct NoProtection;

impl SecretProtector for NoProtection {
    fn description(&self) -> &str {
        "aucune"
    }
    fn protect(&self, _clear: &[u8]) -> Option<Vec<u8>> {
        None
    }
    fn unprotect(&self, _protected: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

/// Défaut du C# corrigé : le jeton était retiré de client.json même quand le coffre n'avait pas pu s'écrire. La session était perdue sans un mot.
#[test]
fn a_token_that_cannot_reach_the_vault_stays_in_the_settings_file() {
    let tmp = Scratch::new();
    tmp.write(
        "client.json",
        format!(r#"{{"configVersion":2,"serverUrl":"{ADDRESS}","lastUser":"julie","sessionToken":"ancien-jeton"}}"#),
    );
    let config = SharedConfig::load(Some(&tmp.at("client.json")));
    let vault = SessionVault::with_protector(tmp.at("session.dat"), Arc::new(NoProtection));
    let keeper = SessionKeeper::with(&config, vault, Arc::new(radio_automation::SystemClock));
    assert_eq!(
        keeper.load().unwrap().bearer_token.as_deref(),
        Some("ancien-jeton"),
        "cette session s'ouvre quand même"
    );
    assert!(
        tmp.text("client.json").contains("ancien-jeton"),
        "seule trace de la session, jusqu'au prochain essai"
    );
}

/// Défaut du C# corrigé : un `session.dat.tmp` laissé par une coupure, lisible de tous, gardait ses droits et les donnait au coffre.
#[cfg(unix)]
#[test]
fn a_leftover_temporary_file_does_not_lend_its_rights_to_the_vault() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = Scratch::new();
    let leftover = tmp.write("session.dat.tmp", "reste");
    fs::set_permissions(&leftover, fs::Permissions::from_mode(0o644)).unwrap();
    let vault = SessionVault::new(tmp.at("session.dat"));
    assert!(vault.save(&RememberedSession::default()));
    assert_eq!(fs::metadata(vault.path()).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!leftover.exists());
}

#[tokio::test]
async fn a_refresh_keeps_working_on_a_session_opened_with_a_code() {
    let server = server(contract_version::full().leak(), false);
    let api = server.client(None);
    let opened = api.verify_totp("jeton-court", "123456", None, true).await.unwrap();
    assert_eq!(opened.renewal_token.as_deref(), Some(RENEWAL));
    let other = server.client(None);
    assert!(other.resume(&opened.token).await.unwrap());
    assert!(other.refresh().await.unwrap().token.starts_with("jeton-"));
}

/// Le coffre passe du client C# au crate et retour, sous la protection du système de ce poste (DPAPI sous Windows). `RADIO_REFERENCE_CLIENT` : `reference-client-core.dll` construit depuis
/// `tools/reference-client-core`.
#[test]
#[ignore = "demande le programme de référence"]
fn a_vault_crosses_from_the_reference_client_and_back() {
    let dll = std::env::var_os("RADIO_REFERENCE_CLIENT").expect("RADIO_REFERENCE_CLIENT");
    let reference = |verb: &str, file: &std::path::Path| {
        let output = std::process::Command::new("dotnet")
            .arg(&dll)
            .args(["coffre", verb])
            .arg(file)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        output.stdout
    };
    let expected = RememberedSession {
        server_url: "https://studio.example:8443/".to_owned(),
        username: "élodie".to_owned(),
        renewal_token: Some("renouvellement-factice".to_owned()),
        bearer_token: Some("porteur-factice".to_owned()),
        saved_utc: DateTime::utc(2026, 12, 24, 18, 0, 0),
    };
    let tmp = Scratch::new();
    let (theirs, ours) = (tmp.at("csharp.dat"), tmp.at("rust.dat"));
    reference("ecrire", &theirs);
    assert_eq!(SessionVault::new(&theirs).load().as_ref(), Some(&expected));
    assert!(SessionVault::new(&ours).save(&expected));
    let read: RememberedSession = serde_json::from_slice(&reference("lire", &ours)).unwrap();
    assert_eq!(read, expected);
}
