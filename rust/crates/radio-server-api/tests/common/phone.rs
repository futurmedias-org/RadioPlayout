//! Un serveur qui exige le code du telephone, et ceux qui s'y connectent.

use std::sync::Arc;

use radio_contracts::{UserRole, api_error_codes as codes, perm};
use radio_server_api::http::{Ctx, Routes, empty};
use radio_server_api::security::{LoginThrottleOptions, RouteDecision, UserService, totp};
use radio_server_api::{ApiContext, ApiOptions, ApiServer};
use radio_server_core::security::ServerSecretBox;
use serde_json::{Value, json};

use super::wire::Answer;
use super::{Http, TestClock, TestDatabase, account, add_station, context, options};

pub struct World {
    pub base: TestDatabase,
    pub clock: TestClock,
    pub api: Option<ApiServer>,
}

pub struct Enrolled {
    pub secret: Vec<u8>,
    pub recovery: Vec<String>,
    pub login: Value,
}

pub fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_else(|| panic!("{name} absent : {value}"))
}

/// Une lecture et une ecriture de station, a la place des routes a venir.
pub fn station_routes(routes: &mut Routes) {
    let read = RouteDecision::OnStation(&[perm::MEDIATHEQUE_VOIR]);
    routes.get("/api/stations/{code}/categories", read, async |_: Ctx| {
        Ok(empty(axum::http::StatusCode::NO_CONTENT))
    });
    let write = RouteDecision::OnStation(&[perm::MEDIATHEQUE_CLASSER]);
    routes.post("/api/stations/{code}/categories", write, async |_: Ctx| {
        Ok(empty(axum::http::StatusCode::NO_CONTENT))
    });
}

impl World {
    /// « julie » (animatrice sur RADIO) et « admin ».
    pub async fn new(base: TestDatabase, at: &str) -> Self {
        add_station(&base.db, "RADIO", "Ma radio").await;
        let users = UserService::new(&base.db);
        let julie = account("julie", Some("motdepasse1"), UserRole::Host, &["RADIO"]);
        users.upsert(&julie, None).await.unwrap();
        users
            .upsert(&account("admin", Some("motdepasse2"), UserRole::Admin, &[]), None)
            .await
            .unwrap();
        let clock = TestClock::at(at);
        Self { base, clock, api: None }
    }

    pub fn options(&self) -> ApiOptions {
        ApiOptions {
            totp: true,
            clock: Some(self.clock.clock()),
            login_throttle: LoginThrottleOptions {
                max_failures_per_account: 5,
                max_failures_per_address: 50,
                ..Default::default()
            },
            ..options()
        }
    }

    pub fn context(&self) -> ApiContext {
        context(&self.base.db)
    }

    pub fn context_with(&self, secrets: ServerSecretBox) -> ApiContext {
        let mut context = self.context();
        context.secrets = Some(Arc::new(secrets));
        context
    }

    /// Arrete le serveur s'il tourne, puis en demarre un autre sur la meme base.
    pub async fn restart(&mut self, options: ApiOptions, context: ApiContext) {
        if let Some(api) = self.api.take() {
            api.stop().await;
        }
        self.api = Some(ApiServer::start_with(options, context, station_routes).await.unwrap());
    }

    pub fn http(&self) -> Http {
        Http::new(self.api.as_ref().unwrap())
    }

    pub fn users(&self) -> UserService {
        UserService::new(&self.base.db)
    }

    /// Le pas de 30 secondes suivant : un code ne sert qu'une fois.
    pub fn next_step(&self) {
        self.clock.advance(chrono::TimeDelta::seconds(30));
    }

    pub fn code(&self, secret: &[u8], offset: i64) -> String {
        totp::code(secret, totp::step_at(self.clock.now()) + offset)
    }

    pub fn wrong_code(&self, secret: &[u8]) -> &'static str {
        let near: Vec<String> = (-1..=1).map(|i| self.code(secret, i)).collect();
        ["111111", "222222", "333333", "444444"]
            .into_iter()
            .find(|c| !near.iter().any(|n| n == c))
            .unwrap()
    }

    /// Mot de passe : le jeton de deuxieme etape attendu.
    pub async fn challenge(&self, code: &str, user: &str, password: &str) -> String {
        let answer = self.http().login(user, password).await;
        assert_eq!((answer.status, text(&answer.json(), "code")), (403, code), "{}", answer.text());
        text(&answer.json(), "challenge").to_owned()
    }

    pub async fn required(&self) -> String {
        self.challenge(codes::TOTP_REQUIRED, "julie", "motdepasse1").await
    }

    pub async fn begin(&self, challenge: &str) -> Value {
        let answer = self.http().post("/api/auth/totp/enroll", json!({ "challenge": challenge })).await;
        assert_eq!(answer.status, 200, "{}", answer.text());
        answer.json()
    }

    pub async fn confirm(&self, challenge: &str, code: &str, remember: bool) -> Answer {
        let body = json!({ "challenge": challenge, "code": code, "clientName": "poste-test", "remember": remember });
        self.http().post("/api/auth/totp/enroll/confirm", body).await
    }

    pub async fn verify(&self, challenge: &str, code: &str) -> Answer {
        let body = json!({ "challenge": challenge, "code": code, "clientName": "poste-test" });
        self.http().post("/api/auth/totp/verify", body).await
    }

    pub async fn enroll(&self, user: &str, password: &str, remember: bool) -> Enrolled {
        let challenge = self.challenge(codes::TOTP_ENROLLMENT_REQUIRED, user, password).await;
        let secret = totp::from_base32(text(&self.begin(&challenge).await, "secret")).unwrap();
        let answer = self.confirm(&challenge, &self.code(&secret, 0), remember).await;
        assert_eq!(answer.status, 200, "{}", answer.text());
        self.next_step();
        let body = answer.json();
        Enrolled {
            secret,
            recovery: serde_json::from_value(body["recoveryCodes"].clone()).unwrap(),
            login: body["login"].clone(),
        }
    }

    pub async fn enroll_julie(&self) -> Enrolled {
        self.enroll("julie", "motdepasse1", false).await
    }
}

/// Statut et code d'un refus.
pub fn refusal(answer: &Answer) -> (u16, String) {
    (answer.status, answer.json()["code"].as_str().unwrap_or_default().to_owned())
}
