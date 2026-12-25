//! Sessions et droits des postes : portage de `Api/SessionApiTests.cs`, `Api/TokenRefreshApiTests.cs` et de la partie sans antenne de
//! `Security/SessionWithdrawalTests.cs`. Les tests d'antenne et de WebSocket viendront avec leurs routes.

mod common;

use chrono::TimeDelta;
use common::phone::{World, refusal, text};
use common::{TestClock, TestDatabase, account, audit, sql, user};
use futures_util::future::join_all;
use radio_contracts::{DateTime, PermissionRuleDto, UserRole, UserUpsertRequest, api_error_codes as codes, perm};
use radio_server_api::ApiOptions;
use radio_server_api::security::{AccessService, ResumeOutcome, SessionService, SessionState, TokenService, claim_types};
use radio_server_data::{ApiSessionRow, params};
use serde_json::{Value, json};

const REVERIFY: TimeDelta = TimeDelta::hours(2);
const CATEGORIES: &str = "/api/stations/RADIO/categories";

/// Une categorie a creer.
fn category(code: &str) -> Value {
    json!({ "code": code, "name": code })
}

/// Code redemande toutes les deux heures, a partir de maintenant : un jeton sans session se date avec l'horloge du systeme.
async fn world() -> World {
    let mut world = World::new(TestDatabase::new().await, &DateTime::utc_now().to_string()).await;
    world.restart(with_reverify(&world), world.context()).await;
    world
}

fn with_reverify(world: &World) -> ApiOptions {
    ApiOptions {
        totp_reverify: Some(REVERIFY),
        access_cache_ttl: Some(TimeDelta::milliseconds(200)),
        ..world.options()
    }
}

async fn sessions(world: &World) -> Vec<ApiSessionRow> {
    world.base.db.context().query().to_list().await.unwrap()
}

async fn resume(world: &World, renewal: &str, code: Option<&str>) -> common::wire::Answer {
    let body = json!({ "renewalToken": renewal, "clientName": "poste-test", "code": code });
    world.http().post("/api/auth/resume", body).await
}

fn rights(name: &str, rules: &[(&str, Option<&str>)], enabled: bool) -> UserUpsertRequest {
    let rule = |(pattern, station): &(&str, Option<&str>)| PermissionRuleDto {
        pattern: (*pattern).into(),
        station: station.map(Into::into),
        deny: false,
    };
    UserUpsertRequest {
        is_enabled: enabled,
        is_super_admin: Some(false),
        rules: Some(rules.iter().map(rule).collect()),
        ..account(name, None, UserRole::Observer, &[])
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_renewal_token_is_kept_only_as_its_hash_and_resuming_needs_no_password() {
    let world = world().await;
    let login = world.enroll("julie", "motdepasse1", true).await.login;
    let renewal = text(&login, "renewalToken");
    assert!(renewal.starts_with("rs1."));
    assert_eq!(login["secondFactorMinutes"], 120);
    let rows = sessions(&world).await;
    let hash = rows[0].renewal_hash.as_deref().unwrap();
    assert!(hash.len() == 64 && !hash.contains(renewal.rsplit('.').next().unwrap()));

    // Le poste redemarre dans les deux heures : ni mot de passe ni code, la meme session.
    world.clock.advance(TimeDelta::minutes(40));
    let resumed = resume(&world, renewal, None).await;
    assert_eq!(resumed.status, 200, "{}", resumed.text());
    let resumed = resumed.json();
    assert_eq!(resumed["renewalToken"], Value::Null, "rendu une seule fois");
    assert_eq!(
        resumed["secondFactorDueUtc"], login["secondFactorDueUtc"],
        "la reprise ne repousse pas le code"
    );
    assert_eq!(world.http().bearer(text(&resumed, "token")).get(CATEGORIES).await.status, 200);
    assert_eq!(sessions(&world).await.len(), 1);
    for forged in [
        "rs1.x.y",
        &format!("{}AAAA", &renewal[..renewal.len() - 4]),
        "n'importe quoi",
        "",
        &"a".repeat(5000),
    ] {
        assert_eq!(
            refusal(&resume(&world, forged, None).await),
            (401, codes::SESSION_ENDED.into()),
            "{forged:.40}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_whose_code_is_due_reads_and_renews_but_changes_nothing_until_the_code() {
    let world = world().await;
    let enrolled = world.enroll("admin", "motdepasse2", false).await;
    assert_eq!(enrolled.login["renewalToken"], Value::Null);
    let http = world.http().bearer(text(&enrolled.login, "token"));
    assert_eq!(http.post(CATEGORIES, category("C1")).await.status, 200);

    world.clock.advance(REVERIFY + TimeDelta::seconds(1));
    assert_eq!(http.get(CATEGORIES).await.status, 200, "regarder reste possible");
    let refused = http.post(CATEGORIES, category("C2")).await;
    assert_eq!(refusal(&refused), (403, codes::TOTP_SESSION_REQUIRED.into()));
    assert_eq!(text(&refused.json(), "permission"), perm::MEDIATHEQUE_CLASSER);
    assert_eq!(refusal(&http.get("/api/users").await), (403, codes::TOTP_SESSION_REQUIRED.into()));
    let lines = audit(&world.base.db, "session.code_due").await;
    assert_eq!(lines.len(), 1, "une ligne au plus par session toutes les cinq minutes");
    let details = lines[0].details.as_deref().unwrap();
    assert!(
        details.contains("code du téléphone attendu") && details.contains(&format!("POST {CATEGORIES}")),
        "{details}"
    );

    // Le renouvellement continue, et un jeton neuf ne vaut pas un code.
    let renewed = http.post("/api/auth/refresh", Value::Null).await.json();
    let http = world.http().bearer(text(&renewed, "token"));
    assert_eq!(http.post(CATEGORIES, category("C3")).await.status, 403);
    let wrong = http
        .post("/api/auth/totp/session", json!({ "code": world.wrong_code(&enrolled.secret) }))
        .await;
    assert_eq!(refusal(&wrong), (401, codes::TOTP_INVALID.into()));
    let code = world.code(&enrolled.secret, 0);
    assert_eq!(http.post("/api/auth/totp/session", json!({ "code": code })).await.status, 200);
    assert_eq!(
        http.post(CATEGORIES, category("C4")).await.status,
        200,
        "dans ce processus, tout de suite"
    );
    assert_eq!(sessions(&world).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_the_reverify_off_or_the_second_factor_off_nothing_is_asked_again() {
    let mut world = world().await;
    world.restart(world.options(), world.context()).await;
    let login = world.enroll("admin", "motdepasse2", true).await.login;
    assert_eq!(
        (&login["secondFactorDueUtc"], &login["secondFactorMinutes"]),
        (&Value::Null, &Value::Null)
    );
    world.clock.advance(TimeDelta::hours(5));
    let http = |world: &World| world.http().bearer(text(&login, "token"));
    assert_eq!(http(&world).post(CATEGORIES, category("C5")).await.status, 200);
    let options = ApiOptions {
        totp: false,
        ..with_reverify(&world)
    };
    world.restart(options, world.context()).await;
    assert_eq!(http(&world).post(CATEGORIES, category("C6")).await.status, 200);
    let resumed = resume(&world, text(&login, "renewalToken"), None).await.json();
    assert_eq!(resumed["secondFactorDueUtc"], Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_from_before_the_update_counts_its_code_from_its_issue() {
    let world = world().await;
    let admin = user(&world.base.db, "admin").await;
    // Jeton porteur sans session : celui d'un serveur 1.22.
    let (legacy, _) = world.api.as_ref().unwrap().services().tokens.issue(&admin, None);
    let http = world.http().bearer(&legacy);
    assert_eq!(http.post(CATEGORIES, category("C7")).await.status, 200);
    let renewed = http.post("/api/auth/refresh", Value::Null).await.json();
    let due = DateTime::parse(text(&renewed, "secondFactorDueUtc")).unwrap();
    assert!((due - DateTime::utc_now() - REVERIFY).num_seconds().abs() < 60, "{due}");
    world.clock.advance(REVERIFY + TimeDelta::minutes(1));
    for token in [&legacy, text(&renewed, "token")] {
        let refused = world.http().bearer(token).post(CATEGORIES, category("C8")).await;
        assert_eq!(refusal(&refused), (403, codes::TOTP_SESSION_REQUIRED.into()));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_password_a_disabled_account_or_remember_me_turned_off_end_the_renewal() {
    let mut world = world().await;
    let enrolled = world.enroll("julie", "motdepasse1", true).await;
    let users = world.users();
    let id = user(&world.base.db, "julie").await.id;
    users.change_password(id, "motdepasse1", "nouveaumotdepasse").await.unwrap();
    let detail = |answer: common::wire::Answer| text(&answer.json(), "detail").to_owned();
    let refused = detail(resume(&world, text(&enrolled.login, "renewalToken"), None).await);
    assert!(refused.contains("mot de passe changé"), "{refused}");

    let login = async |world: &World| {
        let challenge = world.challenge(codes::TOTP_REQUIRED, "julie", "nouveaumotdepasse").await;
        let body = json!({ "challenge": challenge, "code": world.code(&enrolled.secret, 0), "remember": true });
        let answer = world.http().post("/api/auth/totp/verify", body).await;
        assert_eq!(answer.status, 200, "{}", answer.text());
        world.next_step();
        answer.json()
    };
    let again = login(&world).await;
    let enable = |is_enabled| UserUpsertRequest {
        is_enabled,
        ..account("julie", None, UserRole::Host, &["RADIO"])
    };
    users.upsert(&enable(false), None).await.unwrap();
    let refused = detail(resume(&world, text(&again, "renewalToken"), None).await);
    assert!(refused.contains("compte désactivé"), "{refused}");
    users.upsert(&enable(true), None).await.unwrap();

    let kept = login(&world).await;
    let options = ApiOptions {
        session_remember: None,
        ..with_reverify(&world)
    };
    world.restart(options, world.context()).await;
    let refused = resume(&world, text(&kept, "renewalToken"), None).await;
    assert_eq!(
        refusal(&refused),
        (401, codes::SESSION_ENDED.into()),
        "les jetons existants ne valent plus"
    );
    assert_eq!(login(&world).await["renewalToken"], Value::Null);
}

/// Le compte qui tient l'antenne d'une station garde ce dont son son depend : code du telephone du, droits retires, compte desactive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_post_on_air_keeps_its_reads_while_its_code_is_due_or_its_rights_are_gone() {
    let world = world().await;
    let enrolled = world.enroll("julie", "motdepasse1", true).await;
    let services = world.api.as_ref().unwrap().services();
    let http = world.http().bearer(text(&enrolled.login, "token"));
    services.access.holders.note("radio", "Julie");
    world.clock.advance(REVERIFY + TimeDelta::minutes(5));
    let principal = services.tokens.validate(text(&enrolled.login, "token")).unwrap();
    let kept = async || {
        services
            .access
            .is_allowed(&principal, perm::MEDIATHEQUE_ECOUTER, Some("RADIO"))
            .await
            .unwrap()
    };
    assert!(kept().await);
    world.users().change(&rights("julie", &[], false), None).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(kept().await, "un changement de droits ne coupe pas l'antenne");
    let command = services
        .access
        .is_allowed(&principal, perm::ANTENNE_PILOTER, Some("RADIO"))
        .await
        .unwrap();
    assert!(!command, "les commandes, elles, sont refusees");
    assert_eq!(http.post(CATEGORIES, category("C9")).await.status, 403);
    services.access.holders.forget("RADIO");
    assert!(!kept().await, "une fois l'antenne rendue, plus rien");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_or_foreign_token_is_never_renewed() {
    let world = world().await;
    let julie = user(&world.base.db, "julie").await;
    let issue = async |secret: &str, lifetime| {
        let tokens = TokenService::create(&world.base.db, Some(secret), Some(lifetime)).await.unwrap();
        tokens.issue(&julie, None).0
    };
    let expired = issue(common::JWT_SECRET, TimeDelta::seconds(-30)).await;
    let foreign = issue("le secret d'un tout autre serveur", TimeDelta::hours(1)).await;
    let valid = issue(common::JWT_SECRET, TimeDelta::hours(1)).await;
    let (body, signature) = valid.rsplit_once('.').unwrap();
    let unsigned = format!("eyJhbGciOiJub25lIiwidHlwIjoiSldUIn0.{}.", body.split_once('.').unwrap().1);
    let cut = format!("{body}.{}", &signature[..signature.len() - 1]);
    let refused = [expired, foreign, unsigned, cut, format!("{body}."), String::new()];
    for token in &refused {
        let answer = world.http().bearer(token).post("/api/auth/refresh", Value::Null).await;
        assert_eq!((answer.status, text(&answer.json(), "error")), (401, "non authentifié"), "{token}");
    }
    assert_eq!(world.http().bearer(&valid).post("/api/auth/refresh", Value::Null).await.status, 200);
    assert_eq!(
        audit(&world.base.db, "refresh").await.len(),
        1,
        "un jeton refuse n'atteint pas la route"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_right_withdrawn_elsewhere_applies_to_an_open_session_without_closing_it() {
    let mut world = world().await;
    let options = ApiOptions {
        totp: false,
        ..with_reverify(&world)
    };
    world.restart(options, world.context()).await;
    let token = text(&world.http().login("julie", "motdepasse1").await.json(), "token").to_owned();
    let http = world.http().bearer(&token);
    assert_eq!(http.get(CATEGORIES).await.status, 200);
    let eventually_refused = async || {
        for _ in 0..200 {
            if http.get(CATEGORIES).await.status == 403 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("un droit retire d'un autre processus n'est pas relu");
    };
    // Un autre service : aucun signal vers celui du serveur, seulement la base.
    world.users().change(&rights("julie", &[], true), None).await.unwrap();
    eventually_refused().await;
    let refused = http.get(CATEGORIES).await;
    assert_eq!(refusal(&refused), (403, codes::PERMISSION_DENIED.into()));
    assert_eq!(http.get("/api/auth/me").await.status, 200);
    assert_eq!(http.post("/api/auth/refresh", Value::Null).await.status, 200);
    assert_eq!(
        http.get("/api/stations").await.json(),
        json!([]),
        "la station n'existe plus pour ce compte"
    );

    // Par ce serveur : tout de suite.
    let admin = text(&world.http().login("admin", "motdepasse2").await.json(), "token").to_owned();
    let give = async |rules: Value| {
        let body =
            json!({ "username": "julie", "displayName": "Julie", "role": 0, "isEnabled": true, "isSuperAdmin": false, "rules": rules });
        assert_eq!(world.http().bearer(&admin).put("/api/users", body).await.status, 200);
    };
    give(json!([{ "pattern": perm::MEDIATHEQUE_VOIR, "station": "RADIO" }])).await;
    assert_eq!(http.get(CATEGORIES).await.status, 200);
    give(json!([])).await;
    assert_eq!(http.get(CATEGORIES).await.status, 403);
    // Compte supprime : la meme chose, et plus de jeton neuf.
    assert_eq!(world.http().bearer(&admin).delete("/api/users/julie").await.status, 200);
    assert_eq!(http.get(CATEGORIES).await.status, 403);
    assert_eq!(http.post("/api/auth/refresh", Value::Null).await.status, 401);
}

#[tokio::test]
async fn rights_are_read_once_per_period_and_the_last_reading_stays_valid_without_the_database() {
    let world = World::new(TestDatabase::new().await, "2026-11-06T12:00:00Z").await;
    let db = &world.base.db;
    let clock = world.clock.clock();
    let access = AccessService::new(db, Some(TimeDelta::seconds(30)), Some(clock), None);
    let id = user(db, "julie").await.id;
    let sees = async || access.for_user(id).await.unwrap().can(perm::ANTENNE_VOIR, Some("RADIO"));
    assert!(sees().await);
    world.users().change(&rights("julie", &[], true), None).await.unwrap();
    assert!(sees().await, "mille battements, une lecture");
    world.clock.advance(TimeDelta::seconds(31));
    assert!(!sees().await);
    let voir = [(perm::ANTENNE_VOIR, Some("RADIO"))];
    world.users().change(&rights("julie", &voir, true), None).await.unwrap();
    world.clock.advance(TimeDelta::seconds(31));
    assert!(sees().await);

    sql(db, "ALTER TABLE `Users` RENAME TO `Ailleurs`").await;
    world.clock.advance(TimeDelta::minutes(5));
    assert!(sees().await, "l'antenne ne depend pas de la base");
    assert!(access.for_user(id + 1000).await.is_err(), "jamais lu : on ne devine pas");
    assert!(AccessService::DEFAULT_TTL < TimeDelta::minutes(1));
}

/// Faute du C# : une reprise commencee avant la deconnexion rouvrait la session que celle-ci venait de fermer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_logout_wins_over_a_resume_already_started() {
    for base in [Some(TestDatabase::new().await), TestDatabase::maria().await].into_iter().flatten() {
        let world = World::new(base, "2026-11-06T12:00:00Z").await;
        let db = &world.base.db;
        let service = SessionService::new(db, false, None, Some(TimeDelta::days(30)), world.clock.clock());
        let (session, renewal) = service.open(&user(db, "julie").await, Some("poste"), false, true).await.unwrap();
        let check = service.check_renewal(renewal.as_deref().unwrap()).await.unwrap();
        assert_eq!(check.outcome, ResumeOutcome::Resumed);
        assert!(service.end(&session.id).await.unwrap());
        assert!(service.resumed(&session.id, Some("poste"), false).await.unwrap().is_none());
        assert!(sessions(&world).await[0].ended_at_utc.is_some());
        world.base.drop().await;
    }
}

/// Etat d'une session lu par un autre processus, au plus vieux de trente secondes ; sans la base, une session inconnue vit.
#[tokio::test]
async fn a_session_ended_elsewhere_is_seen_within_its_period() {
    let world = World::new(TestDatabase::new().await, "2026-11-06T12:00:00Z").await;
    let db = &world.base.db;
    let of = |clock: &TestClock| SessionService::new(db, true, Some(REVERIFY), None, clock.clock());
    let (here, elsewhere) = (of(&world.clock), of(&world.clock));
    let julie = user(db, "julie").await;
    let (session, renewal) = here.open(&julie, None, true, true).await.unwrap();
    assert_eq!(renewal, None, "« Rester connecté » refuse sur ce serveur");
    let tokens = TokenService::new(common::JWT_SECRET.as_bytes(), None).unwrap();
    let principal = tokens.validate(&tokens.issue(&julie, Some(&session.id)).0).unwrap();
    assert_eq!(principal.claim(claim_types::NAME), Some("julie"));
    assert_eq!(elsewhere.state(&principal).await, SessionState::Active);
    here.end(&session.id).await.unwrap();
    assert_eq!(here.state(&principal).await, SessionState::Ended);
    assert_eq!(elsewhere.state(&principal).await, SessionState::Active);
    world.clock.advance(SessionService::CACHE_TTL + TimeDelta::seconds(1));
    assert_eq!(elsewhere.state(&principal).await, SessionState::Ended);
    sql(db, "ALTER TABLE `ApiSessions` RENAME TO `Ailleurs`").await;
    assert_eq!(
        of(&world.clock).state(&principal).await,
        SessionState::Active,
        "la base ne coupe personne"
    );
}

/// Des sessions ouvertes ensemble restent distinctes, et les anciennes quittent la base.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_are_distinct_and_old_ones_leave_the_database() {
    let world = World::new(TestDatabase::new().await, "2026-11-06T12:00:00Z").await;
    let db = &world.base.db;
    let service = SessionService::new(db, false, None, Some(TimeDelta::days(3)), world.clock.clock());
    let julie = user(db, "julie").await;
    let opened = join_all((0..8).map(|_| service.open(&julie, None, false, true))).await;
    let mut ids: Vec<_> = opened.into_iter().map(|o| o.unwrap().0.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 8);
    world.clock.advance(SessionService::RETENTION + TimeDelta::days(4));
    service.open(&julie, None, false, false).await.unwrap();
    let mut ctx = db.context();
    let left = ctx
        .query::<ApiSessionRow>()
        .filter("`UserId` = ?", params![julie.id])
        .count()
        .await
        .unwrap();
    assert_eq!(left, 1);
}
