//! Double authentification : portage de `Api/TotpApiTests.cs`, `Api/TotpAlgorithmTests.cs` et `TotpMariaDbTests.cs`. Les reponses elles-memes sont comparees a
//! celles du C# par `scenario.rs` ; ici, ce qui demande deux serveurs, des demandes simultanees ou le journal.

mod common;

use chrono::TimeDelta;
use common::phone::{World, refusal, text};
use common::{Http, TestDatabase, audit, logs, sql, user};
use futures_util::future::join_all;
use radio_contracts::{UserRole, api_error_codes as codes, contract_version, totp_guide};
use radio_server_api::security::totp::{self, recovery_codes};
use radio_server_api::security::{TotpOutcome, TotpService, TotpStep};
use radio_server_api::{ApiError, ApiOptions, ApiServer};
use radio_server_core::security::ServerSecretBox;
use radio_server_data::{UserRecoveryCodeRow, UserTotpRow, params};
use serde_json::{Value, json};

const RFC_SECRET: &[u8] = b"12345678901234567890";

async fn world() -> World {
    logs::capture();
    started(TestDatabase::new().await).await
}

async fn started(base: TestDatabase) -> World {
    let mut world = World::new(base, "2026-11-06T12:00:10Z").await;
    world.restart(world.options(), world.context()).await;
    world
}

fn other_key() -> ServerSecretBox {
    ServerSecretBox::from_key(&[7; 32])
}

async fn totp_row(world: &World, name: &str) -> UserTotpRow {
    let id = user(&world.base.db, name).await.id;
    let mut ctx = world.base.db.context();
    ctx.query()
        .filter("`UserId` = ?", params![id])
        .first()
        .await
        .unwrap()
        .expect("second facteur")
}

#[test]
fn the_rfc_vectors_match() {
    // RFC 6238, annexe B, lignes SHA-1 (8 chiffres), puis RFC 4226, annexe D.
    for (unix, expected) in [
        (59, "94287082"),
        (1_111_111_109, "07081804"),
        (1_111_111_111, "14050471"),
        (1_234_567_890, "89005924"),
        (2_000_000_000, "69279037"),
        (20_000_000_000, "65353130"),
    ] {
        let step = totp::step_at(chrono::DateTime::from_timestamp(unix, 0).unwrap().into());
        assert_eq!(totp::code_of(RFC_SECRET, step, 8), expected);
        assert_eq!(totp::code(RFC_SECRET, step), expected[2..]);
    }
    for (counter, expected) in [(0, "755224"), (1, "287082"), (9, "520489")] {
        assert_eq!(totp::code(RFC_SECRET, counter), expected);
    }
}

#[test]
fn a_code_is_accepted_one_step_each_side_and_no_further() {
    let now = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap().into();
    let step = totp::step_at(now);
    for offset in -3..=3 {
        let found = totp::match_step(RFC_SECRET, &totp::code(RFC_SECRET, step + offset), now);
        assert_eq!(found, (offset.abs() <= 1).then_some(step + offset));
    }
    // Chiffres arabes-indiens : des chiffres, mais pas ceux d'un code.
    for wrong in ["", "12345", "1234567", "12345a", "١٢٣٤٥٦"] {
        assert_eq!(totp::match_step(RFC_SECRET, wrong, now), None, "{wrong}");
    }
}

#[test]
fn a_new_key_and_new_recovery_codes_read_back_however_they_were_typed() {
    let secret = totp::new_secret();
    let key = totp::to_base32(&secret);
    assert_eq!(totp::from_base32(&key).unwrap(), secret);
    assert_eq!(totp::from_base32(&totp::group_key(&key).to_lowercase()).unwrap(), secret);
    assert_ne!(totp::new_secret(), secret);

    let mut codes = recovery_codes::new();
    assert!(codes.iter().all(|c| c.len() == 19 && c.matches('-').count() == 3), "{codes:?}");
    let canonical = recovery_codes::normalize(&codes[0]);
    assert!(recovery_codes::looks_like_recovery_code(&canonical));
    assert_eq!(recovery_codes::normalize(&codes[0].to_lowercase().replace('-', " ")), canonical);
    // Le papier ne distingue pas 0 et O, 1 et I ou L.
    assert_eq!(recovery_codes::normalize("O1IL"), "0111");
    let hash = recovery_codes::hash(1, &canonical);
    assert!(hash != recovery_codes::hash(2, &canonical) && !hash.contains(&canonical));
    codes.sort();
    codes.dedup();
    assert_eq!(codes.len(), recovery_codes::COUNT);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_login_opens_nothing_until_the_first_code() {
    let world = world().await;
    let challenge = world.challenge(codes::TOTP_ENROLLMENT_REQUIRED, "julie", "motdepasse1").await;
    // Le jeton de cette etape ne vaut rien ailleurs.
    let bearer = world.http().bearer(&challenge);
    for path in ["/api/auth/me", "/api/stations"] {
        assert_eq!(bearer.get(path).await.status, 401);
    }
    assert_eq!(bearer.post("/api/auth/refresh", Value::Null).await.status, 401);
    let first = world.begin(&challenge).await;
    assert_eq!((text(&first, "issuer"), text(&first, "account")), (totp_guide::ISSUER, "julie"));
    assert!(text(&first, "otpAuthUri").contains(&format!("secret={}", text(&first, "secret"))));

    // En cours d'enrolement : une nouvelle connexion redemande l'enrolement, avec un autre secret ; le meme jeton rend le meme.
    let fresh = world.challenge(codes::TOTP_ENROLLMENT_REQUIRED, "julie", "motdepasse1").await;
    assert_eq!(
        user(&world.base.db, "julie").await.last_login_utc,
        None,
        "le mot de passe seul n'est pas une connexion"
    );
    let second = world.begin(&fresh).await;
    assert_ne!(second["secret"], first["secret"]);
    assert_eq!(world.begin(&fresh).await["secret"], second["secret"]);
    // Le premier jeton ne confirme plus rien, meme avec le bon code de son secret : qui connaitrait le mot de passe ne garde pas la main.
    let code = world.code(&totp::from_base32(text(&first, "secret")).unwrap(), 0);
    let stale = world.confirm(&challenge, &code, false).await;
    assert_eq!(refusal(&stale), (401, codes::TOTP_CHALLENGE_EXPIRED.into()));
    let code = world.code(&totp::from_base32(text(&second, "secret")).unwrap(), 0);
    assert_eq!(world.confirm(&fresh, &code, false).await.status, 200);
    assert!(user(&world.base.db, "julie").await.last_login_utc.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_secret_is_encrypted_at_rest_and_never_comes_back() {
    let world = world().await;
    let enrolled = world.enroll_julie().await;
    let row = totp_row(&world, "julie").await;
    let key = totp::to_base32(&enrolled.secret);
    let secrets = ServerSecretBox::from_key(&common::SECRETS_KEY);
    assert_eq!(
        secrets.unprotect(Some(&row.secret_protected), &format!("totp|{}", row.user_id)),
        Some(key)
    );
    assert_eq!(
        secrets.unprotect(Some(&row.secret_protected), &format!("totp|{}", row.user_id + 1)),
        None
    );
    assert_eq!(row.enroll_nonce, None);
    let codes_kept: Vec<UserRecoveryCodeRow> = world.base.db.context().query().to_list().await.unwrap();
    let hashes: Vec<_> = codes_kept.iter().map(|c| c.code_hash.clone()).collect();
    assert_eq!(hashes.len(), recovery_codes::COUNT);
    for code in &enrolled.recovery {
        assert!(hashes.contains(&recovery_codes::hash(row.user_id, &recovery_codes::normalize(code))));
    }
    // Compte confirme : aucune route ne rend la cle.
    let verify = world.required().await;
    let again = world.http().post("/api/auth/totp/enroll", json!({ "challenge": verify })).await;
    assert_eq!(again.status, 401);
    assert_eq!(world.confirm(&verify, &world.code(&enrolled.secret, 0), false).await.status, 401);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_code_already_used_is_refused_even_the_one_of_the_enrollment() {
    let world = world().await;
    let challenge = world.challenge(codes::TOTP_ENROLLMENT_REQUIRED, "julie", "motdepasse1").await;
    let secret = totp::from_base32(text(&world.begin(&challenge).await, "secret")).unwrap();
    let code = world.code(&secret, 0);
    assert_eq!(world.confirm(&challenge, &code, false).await.status, 200);
    let replayed = (401, codes::TOTP_REPLAYED.to_owned());
    assert_eq!(refusal(&world.verify(&world.required().await, &code).await), replayed);
    world.next_step();
    // Le precedent est encore dans la fenetre, mais deja passe.
    assert_eq!(
        refusal(&world.verify(&world.required().await, &world.code(&secret, -1)).await),
        replayed
    );
    assert_eq!(world.verify(&world.required().await, &world.code(&secret, 0)).await.status, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simultaneous_requests_with_the_same_code_open_one_session_only() {
    let world = world().await;
    let enrolled = world.enroll_julie().await;
    for code in [world.code(&enrolled.secret, 0), enrolled.recovery[0].clone()] {
        let mut challenges = Vec::new();
        for _ in 0..4 {
            challenges.push(world.required().await);
        }
        let answers = join_all(challenges.iter().map(|c| world.verify(c, &code))).await;
        assert_eq!(answers.iter().filter(|a| a.status == 200).count(), 1);
        world.next_step();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn code_failures_go_through_the_login_throttle_and_the_right_password_does_not_clear_them() {
    let world = world().await;
    let enrolled = world.enroll_julie().await;
    let wrong = world.wrong_code(&enrolled.secret);
    // Le mot de passe est bon a chaque tour : s'il remettait le compteur a zero, un voleur de mot de passe essaierait des codes sans limite.
    for _ in 0..4 {
        assert_eq!(world.verify(&world.required().await, wrong).await.status, 401);
    }
    assert_eq!(
        world.verify(&world.required().await, &world.code(&enrolled.secret, 0)).await.status,
        200,
        "un succes les efface"
    );
    world.next_step();
    let mut last = String::new();
    for _ in 0..5 {
        last = world.required().await;
        assert_eq!(world.verify(&last, wrong).await.status, 401);
    }
    let blocked = world.verify(&last, &world.code(&enrolled.secret, 0)).await;
    assert_eq!(blocked.status, 429, "meme le bon code attend");
    assert!(blocked.header("retry-after").is_some());
    assert_eq!(
        world.http().login("julie", "motdepasse1").await.status,
        429,
        "le mot de passe aussi : un seul limiteur"
    );
    let lines = audit(&world.base.db, "login.totp").await;
    assert!(
        lines
            .iter()
            .all(|l| !l.success && !l.details.as_deref().unwrap_or_default().contains(wrong))
    );
    assert!(
        lines
            .iter()
            .any(|l| l.details.as_deref().unwrap_or_default().contains("trop d'échecs"))
    );
}

/// Faute du C# : des essais envoyes ensemble etaient tous verifies avant que le premier echec soit compte ; mille demandes simultanees passaient la limite de cinq.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attempts_sent_together_do_not_pass_the_limit() {
    let world = world().await;
    let enrolled = world.enroll_julie().await;
    let challenge = world.required().await;
    let wrong = world.wrong_code(&enrolled.secret);
    let codes = join_all((0..12).map(|_| world.verify(&challenge, wrong))).await;
    assert_eq!(codes.iter().filter(|a| a.status == 401).count(), 5);
    assert_eq!(codes.iter().filter(|a| a.status == 429).count(), 7);

    let mut options = world.options();
    options.totp = false;
    let mut world = world;
    world.restart(options, world.context()).await;
    let http = world.http();
    let passwords = join_all((0..12).map(|_| http.login("admin", "faux"))).await;
    assert_eq!(passwords.iter().filter(|a| a.status == 401).count(), 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_challenge_expires_and_dies_with_the_password_or_the_account() {
    let world = world().await;
    let enrolled = world.enroll_julie().await;
    let expired = (401, codes::TOTP_CHALLENGE_EXPIRED.to_owned());
    let challenge = world.required().await;
    world.clock.advance(TotpService::VERIFY_LIFETIME + TimeDelta::seconds(1));
    assert_eq!(refusal(&world.verify(&challenge, &world.code(&enrolled.secret, 0)).await), expired);

    let challenge = world.required().await;
    let users = world.users();
    let id = user(&world.base.db, "julie").await.id;
    users.change_password(id, "motdepasse1", "motdepasse-neuf").await.unwrap();
    assert_eq!(refusal(&world.verify(&challenge, &world.code(&enrolled.secret, 0)).await), expired);

    let challenge = world.challenge(codes::TOTP_REQUIRED, "julie", "motdepasse-neuf").await;
    let mut off = common::account("julie", None, UserRole::Host, &["RADIO"]);
    off.is_enabled = false;
    users.upsert(&off, None).await.unwrap();
    assert_eq!(refusal(&world.verify(&challenge, &world.code(&enrolled.secret, 0)).await), expired);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_enrollment_lives_long_enough_to_install_an_app_then_expires() {
    let world = world().await;
    let begin = async || {
        let challenge = world.challenge(codes::TOTP_ENROLLMENT_REQUIRED, "julie", "motdepasse1").await;
        let secret = totp::from_base32(text(&world.begin(&challenge).await, "secret")).unwrap();
        (challenge, secret)
    };
    let (challenge, secret) = begin().await;
    world.clock.advance(TotpService::ENROLL_LIFETIME - TimeDelta::seconds(30));
    assert_eq!(world.confirm(&challenge, &world.code(&secret, 0), false).await.status, 200);
    assert!(world.users().reset_totp("julie").await.unwrap());
    let (challenge, secret) = begin().await;
    world.clock.advance(TotpService::ENROLL_LIFETIME + TimeDelta::seconds(1));
    let late = world.confirm(&challenge, &world.code(&secret, 0), false).await;
    assert_eq!(refusal(&late), (401, codes::TOTP_CHALLENGE_EXPIRED.into()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forged_challenge_or_a_session_token_is_not_a_challenge() {
    let world = world().await;
    let enrolled = world.enroll_julie().await;
    let real = world.required().await;
    let (payload, signature) = real.split_once('.').unwrap();
    let changed = format!("{payload}.{}", signature.chars().rev().collect::<String>());
    let token = text(&enrolled.login, "token");
    for forged in ["", "n-importe-quoi", "eyJwIjoidmVyaWZ5In0.AAAA", token, payload, &changed] {
        let answer = world.verify(forged, &world.code(&enrolled.secret, 0)).await;
        assert_eq!(refusal(&answer), (401, codes::TOTP_CHALLENGE_EXPIRED.into()), "{forged}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn existing_sessions_keep_working_without_any_code() {
    // Le poste a ouvert sa session avant que le serveur n'exige la double authentification.
    let mut world = world().await;
    let without = |world: &World| ApiOptions {
        totp: false,
        ..world.options()
    };
    world.restart(without(&world), world.context()).await;
    let old = world.http().with("X-Radio-Contract", "1.19").login("julie", "motdepasse1").await;
    assert_eq!(old.status, 200, "un poste ancien entre tant que rien n'est exige");
    let mut token = text(&old.json(), "token").to_owned();
    world.restart(world.options(), world.context()).await;
    for event in ["exigence", "enrolement", "reinitialisation"] {
        match event {
            "enrolement" => _ = world.enroll_julie().await,
            "reinitialisation" => _ = world.users().reset_totp("julie").await.unwrap(),
            _ => {}
        }
        let renewed = world.http().bearer(&token).post("/api/auth/refresh", Value::Null).await;
        assert_eq!(renewed.status, 200, "{event}");
        token = text(&renewed.json(), "token").to_owned();
        assert_eq!(world.http().bearer(&token).get("/api/auth/me").await.status, 200);
    }
    // RADIO_TOTP=off : le mot de passe suffit de nouveau, meme pour un compte relie, et l'enrolement est garde.
    let enrolled = world.enroll_julie().await;
    world.restart(without(&world), world.context()).await;
    assert_eq!(world.http().login("julie", "motdepasse1").await.status, 200);
    world.restart(world.options(), world.context()).await;
    assert_eq!(
        world.verify(&world.required().await, &world.code(&enrolled.secret, 0)).await.status,
        200
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_api_secret_leaves_the_phones_alone() {
    let mut world = world().await;
    let enrolled = world.enroll_julie().await;
    let before = world.required().await;
    let options = ApiOptions {
        jwt_secret: Some("un-autre-secret-de-test-assez-long-lui-aussi".into()),
        ..world.options()
    };
    world.restart(options, world.context()).await;
    let code = world.code(&enrolled.secret, 0);
    assert_eq!(
        refusal(&world.verify(&before, &code).await),
        (401, codes::TOTP_CHALLENGE_EXPIRED.into())
    );
    assert_eq!(world.verify(&world.required().await, &code).await.status, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_key_makes_codes_unreadable_recovery_still_works_and_reset_repairs() {
    let mut world = world().await;
    let enrolled = world.enroll_julie().await;
    world.restart(world.options(), world.context_with(other_key())).await;
    let challenge = world.required().await;
    let code = world.code(&enrolled.secret, 0);
    assert_eq!(
        refusal(&world.verify(&challenge, &code).await),
        (409, codes::TOTP_UNREADABLE.into())
    );
    let lines = audit(&world.base.db, "login.totp").await;
    assert!(!lines[0].success && lines[0].details.as_deref().unwrap().contains("illisible"));
    assert!(logs::text().contains("illisible"));
    assert_eq!(world.verify(&challenge, &enrolled.recovery[0]).await.status, 200);
    // Reinitialisation, sans la cle : le compte relie de nouveau son telephone, sous la nouvelle.
    assert!(world.users().reset_totp("julie").await.unwrap());
    world.enroll_julie().await;
    let row = totp_row(&world, "julie").await;
    assert!(
        other_key()
            .unprotect(Some(&row.secret_protected), &format!("totp|{}", row.user_id))
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_processes_on_one_base_need_the_same_key() {
    let world = world().await;
    let enrolled = world.enroll_julie().await;
    let challenge = world.required().await;
    let body = json!({ "challenge": challenge, "code": world.code(&enrolled.secret, 0) });
    for (context, expected) in [(world.context_with(other_key()), 409), (world.context(), 200)] {
        let other = ApiServer::start(world.options(), context).await.unwrap();
        let answer = Http::new(&other).post("/api/auth/totp/verify", body.clone()).await;
        assert_eq!(answer.status, expected, "{}", answer.text());
        other.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_any_key_nothing_is_written_in_clear_and_everyone_is_told() {
    let mut world = world().await;
    let enrolled = world.enroll_julie().await;
    let no_key = || ServerSecretBox::unavailable("Aucune clé de chiffrement : définissez RADIO_SECRETS_KEY.");
    world.restart(world.options(), world.context_with(no_key())).await;
    let journal = logs::text();
    assert!(journal.contains("aucune cle de chiffrement") && journal.contains("RADIO_TOTP=off"));

    let challenge = world.challenge(codes::TOTP_ENROLLMENT_REQUIRED, "admin", "motdepasse2").await;
    let refused = world.http().post("/api/auth/totp/enroll", json!({ "challenge": challenge })).await;
    assert_eq!(refusal(&refused), (503, codes::TOTP_KEY_UNAVAILABLE.into()));
    assert_eq!(text(&refused.json(), "detail"), totp_guide::KEY_UNAVAILABLE);
    let rows: Vec<UserTotpRow> = world.base.db.context().query().to_list().await.unwrap();
    assert_eq!(rows.len(), 1, "celle de julie");
    let lines = audit(&world.base.db, "totp.enroll").await;
    assert!(
        lines
            .iter()
            .any(|l| !l.success && l.details.as_deref().unwrap_or_default().contains("clé de chiffrement"))
    );

    let code = world.code(&enrolled.secret, 0);
    assert_eq!(
        refusal(&world.verify(&world.required().await, &code).await),
        (409, codes::TOTP_UNREADABLE.into())
    );
    assert_eq!(world.verify(&world.required().await, &enrolled.recovery[0]).await.status, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_copied_onto_another_account_does_not_decrypt() {
    let world = world().await;
    let julie = world.enroll_julie().await;
    world.enroll("admin", "motdepasse2", false).await;
    let from = totp_row(&world, "julie").await;
    let to = totp_row(&world, "admin").await.user_id;
    let copy = format!(
        "UPDATE `UserTotp` SET `SecretProtected` = '{}' WHERE `UserId` = {to}",
        from.secret_protected
    );
    sql(&world.base.db, &copy).await;
    let challenge = world.challenge(codes::TOTP_REQUIRED, "admin", "motdepasse2").await;
    let answer = world.verify(&challenge, &world.code(&julie.secret, 0)).await;
    assert_eq!(refusal(&answer), (409, codes::TOTP_UNREADABLE.into()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_sends_back_to_enrollment_and_deleting_the_account_removes_everything() {
    let world = world().await;
    let enrolled = world.enroll_julie().await;
    let users = world.users();
    assert!(users.reset_totp("julie").await.unwrap());
    assert!(!users.reset_totp("julie").await.unwrap(), "plus rien a effacer");
    let again = world.enroll_julie().await;
    assert_ne!(again.secret, enrolled.secret);
    let unknown = users.reset_totp("personne").await;
    assert!(
        matches!(&unknown, Err(ApiError::Core(e)) if e.to_string().contains("personne")),
        "{unknown:?}"
    );
    assert!(users.delete("julie", None).await.unwrap());
    let mut ctx = world.base.db.context();
    assert_eq!(ctx.query::<UserTotpRow>().count().await.unwrap(), 0);
    assert_eq!(ctx.query::<UserRecoveryCodeRow>().count().await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_client_gets_an_upgrade_required_after_the_right_password_only() {
    let world = world().await;
    for enrolled in [false, true] {
        if enrolled {
            world.enroll_julie().await;
        }
        for contract in ["1.19", "1"] {
            let http = world.http().with("X-Radio-Contract", contract);
            let refused = http.login("julie", "motdepasse1").await;
            assert_eq!(
                refused.status, 426,
                "le statut que les postes anciens lisent comme une version a mettre a jour"
            );
            assert!(text(&refused.json(), "detail").contains("mettez à jour") && !refused.text().contains("\"token\""));
            assert_eq!(http.login("julie", "faux").await.status, 401);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_secret_code_challenge_or_recovery_code_reaches_the_logs_the_audit_or_the_error_replies() {
    let mut world = world().await;
    let options = ApiOptions {
        totp_reverify: Some(TimeDelta::hours(2)),
        ..world.options()
    };
    world.restart(options, world.context()).await;
    let first = world.challenge(codes::TOTP_ENROLLMENT_REQUIRED, "julie", "motdepasse1").await;
    let enrollment = world.begin(&first).await;
    let secret = totp::from_base32(text(&enrollment, "secret")).unwrap();
    let mut codes_used = vec![world.code(&secret, 0)];
    let wrong = world.confirm(&first, world.wrong_code(&secret), true).await;
    let opened = world.confirm(&first, &codes_used[0], true).await.json();
    let recovery: Vec<String> = serde_json::from_value(opened["recoveryCodes"].clone()).unwrap();
    let renewal = text(&opened["login"], "renewalToken").to_owned();
    let token = text(&opened["login"], "token").to_owned();
    world.next_step();
    let second = world.required().await;
    codes_used.push(world.code(&secret, 0));
    assert_eq!(world.verify(&second, &codes_used[1]).await.status, 200);
    assert_eq!(world.verify(&world.required().await, &recovery[0]).await.status, 200);
    world.clock.advance(TimeDelta::hours(3));
    let resume = json!({ "renewalToken": renewal, "code": recovery[1], "clientName": "poste" });
    assert_eq!(world.http().post("/api/auth/resume", resume).await.status, 200);
    assert_eq!(
        world
            .http()
            .post("/api/auth/resume", json!({ "renewalToken": format!("{renewal}x") }))
            .await
            .status,
        401
    );
    // Des demandes que rien ne lit : ni leur corps ni leurs en-tetes ne vont au journal.
    let http = world.http().bearer(&token);
    http.send("POST", "/api/auth/login", "application/json", "{\"password\":\"motdepasse1")
        .await;
    http.get(&format!("/api/absent?access_token={token}")).await;

    let secret_part = renewal.rsplit('.').next().unwrap().to_owned();
    let mut forbidden = vec![
        text(&enrollment, "secret").to_owned(),
        totp::group_key(text(&enrollment, "secret")),
        first,
        second,
        renewal,
        secret_part,
        token,
        "motdepasse1".into(),
    ];
    forbidden.extend(recovery.iter().map(|code| recovery_codes::normalize(code)));
    forbidden.extend(recovery);
    let lines: Vec<radio_server_data::AuditRow> = world.base.db.context().query().to_list().await.unwrap();
    let details: Vec<_> = lines.into_iter().filter_map(|l| l.details).collect();
    assert!(!details.is_empty() && !logs::text().is_empty());
    for (place, content) in [("journal", logs::text()), ("audit", details.join("\n")), ("refus", wrong.text())] {
        for secret in &forbidden {
            assert!(!content.contains(secret), "{place} : {secret}");
        }
    }
    // Les codes a six chiffres sont trop courts pour etre cherches dans le journal de tous les tests.
    for code in codes_used {
        assert!(!details.iter().any(|d| d.contains(&code)), "{code}");
    }
}

/// Le parcours entier sur une base, puis deux services comme deux serveurs : un code et un code de secours ne passent qu'une fois.
async fn two_services_accept_a_code_once(base: TestDatabase) {
    let world = started(base).await;
    let api = world.api.as_ref().unwrap();
    let services: Vec<TotpService> = (0..2)
        .map(|_| {
            let throttle = radio_server_api::security::LoginThrottleOptions {
                max_failures_per_account: 100,
                max_failures_per_address: 1000,
                ..Default::default()
            };
            TotpService::new(
                &world.base.db,
                &api.services().tokens,
                Some(ServerSecretBox::from_key(&common::SECRETS_KEY).into()),
                true,
                radio_server_api::security::LoginThrottle::new(throttle).into(),
                api.services().audit.clone(),
                world.clock.clock(),
            )
        })
        .collect();
    let julie = user(&world.base.db, "julie").await;
    assert_eq!(services[0].next_step(&julie).await.unwrap(), TotpStep::Enroll);
    let enrolled = world.enroll_julie().await;
    assert_eq!(services[0].next_step(&julie).await.unwrap(), TotpStep::Verify);
    let state = &world.users().totp_states().await.unwrap()[&julie.id];
    assert!(state.confirmed && state.recovery_codes_left == 10);

    let code = world.code(&enrolled.secret, 0);
    let attempts = async |code: &str| -> Vec<TotpOutcome> {
        let all = (0..8).map(|i| services[i % 2].verify(&julie, code, Some("test"), None));
        join_all(all).await.into_iter().map(|r| r.unwrap()).collect()
    };
    let outcomes = attempts(&code).await;
    assert_eq!(outcomes.iter().filter(|o| o.ok()).count(), 1, "{outcomes:?}");
    assert_eq!(outcomes.iter().filter(|o| **o == TotpOutcome::Replayed).count(), 7, "{outcomes:?}");
    let outcomes = attempts(&enrolled.recovery[0]).await;
    assert_eq!(outcomes.iter().filter(|o| o.ok()).count(), 1, "{outcomes:?}");
    let mut ctx = world.base.db.context();
    let used = ctx
        .query::<UserRecoveryCodeRow>()
        .filter("`UsedAtUtc` IS NOT NULL", params![])
        .count();
    assert_eq!(used.await.unwrap(), 1);
    assert!(world.users().delete("julie", None).await.unwrap());
    assert_eq!(ctx.query::<UserTotpRow>().count().await.unwrap(), 0, "la suppression emporte tout");
    drop(ctx);
    let World { base, api, .. } = world;
    api.unwrap().stop().await;
    base.drop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_servers_accept_a_code_and_a_recovery_code_once() {
    two_services_accept_a_code_once(TestDatabase::new().await).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_servers_accept_a_code_and_a_recovery_code_once_on_maria_db() {
    let Some(base) = TestDatabase::maria().await else { return };
    two_services_accept_a_code_once(base).await;
}

#[test]
fn the_contract_is_the_one_of_the_ported_version() {
    assert_eq!(contract_version::full(), "1.39");
}
