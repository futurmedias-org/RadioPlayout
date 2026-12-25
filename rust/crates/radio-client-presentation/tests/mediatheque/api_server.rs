//! Un serveur HTTP fictif : une connexion, puis les reponses du test. `FakeApiServer` du C#.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use radio_client_core::{
    Result,
    api::{
        api_client::{ApiClient, ApiClientOptions},
        api_media_store::ApiMediaStore,
        transport::{HttpRequest, HttpResponse, HttpTransport},
    },
};
use radio_client_presentation::abstractions::off_thread;
use radio_contracts::{
    ApiErrorDto, DateTime, LoginResponse, ServerInfoDto, StationSummaryDto, UserDto, UserRole,
    json::{self, Wire},
};
use url::Url;

use crate::harness::wait;

/// Une requete recue : verbe, chemin et requete, corps.
#[derive(Clone, Debug)]
pub struct Ask {
    pub method: String,
    pub path: String,
    pub body: String,
}

type Reply = Box<dyn FnMut(&Ask) -> Option<HttpResponse> + Send>;

pub struct ApiServer {
    contract: String,
    pub requests: Mutex<Vec<Ask>>,
    pub respond: Mutex<Reply>,
}

pub fn ok<T: Wire + serde::Serialize>(value: &T) -> Option<HttpResponse> {
    Some(HttpResponse::json(200, json::WEB.to_string(value).unwrap()))
}

pub fn refusal(status: u16, error: &str, detail: &str) -> Option<HttpResponse> {
    let error = ApiErrorDto {
        error: error.to_owned(),
        detail: Some(detail.to_owned()),
        ..ApiErrorDto::default()
    };
    Some(HttpResponse::json(status, json::WEB.to_string(&error).unwrap()))
}

impl ApiServer {
    /// Un serveur de ce contrat ; ce que `respond` ne connait pas est une route absente, 404 sans corps.
    pub fn new(contract: &str, respond: impl FnMut(&Ask) -> Option<HttpResponse> + Send + 'static) -> Arc<Self> {
        Arc::new(Self {
            contract: contract.to_owned(),
            requests: Mutex::default(),
            respond: Mutex::new(Box::new(respond)),
        })
    }

    pub fn requests(&self) -> Vec<Ask> {
        self.requests.lock().unwrap().clone()
    }

    pub fn asked(&self, method: &str) -> Vec<Ask> {
        self.requests().into_iter().filter(|ask| ask.method == method).collect()
    }

    fn known(&self, ask: &Ask) -> Option<HttpResponse> {
        match ask.path.as_str() {
            "/api/version" => ok(&ServerInfoDto {
                version: "test".to_owned(),
                contract: self.contract.clone(),
                ..ServerInfoDto::default()
            }),
            "/api/auth/login" => ok(&LoginResponse {
                token: "jeton-essai".to_owned(),
                expires_utc: DateTime::utc_now().add_ms(12 * 3_600_000),
                user: UserDto {
                    id: 1,
                    username: "julie".to_owned(),
                    display_name: "Julie".to_owned(),
                    role: UserRole::Programmer,
                    is_enabled: true,
                    ..UserDto::default()
                },
                stations: vec![StationSummaryDto {
                    id: 1,
                    code: "RADIO".to_owned(),
                    name: "Ma radio".to_owned(),
                    is_enabled: true,
                    ..StationSummaryDto::default()
                }],
                server_contract: self.contract.clone(),
                server_version: "test".to_owned(),
                ..LoginResponse::default()
            }),
            _ => None,
        }
    }

    /// Le vrai magasin de l'API, connecte a ce serveur.
    pub fn store(self: &Arc<Self>) -> Arc<ApiMediaStore> {
        let options = ApiClientOptions {
            transport: Some(Arc::new(Wired(self.clone()))),
            ..ApiClientOptions::default()
        };
        let api = served(async move {
            let api = ApiClient::with(Url::parse("http://serveur.test/").unwrap(), options);
            api.login("julie", "secret", None, false).await.unwrap();
            api
        });
        self.requests.lock().unwrap().clear();
        Arc::new(ApiMediaStore::new(api, "RADIO"))
    }
}

/// Appelle le magasin comme l'ecran : sur les fils du client.
#[track_caller]
pub fn served<T: Send + 'static>(call: impl Future<Output = T> + Send + 'static) -> T {
    wait(async move { off_thread(call).await.unwrap() })
}

struct Wired(Arc<ApiServer>);

#[async_trait]
impl HttpTransport for Wired {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse> {
        let body = match request.body {
            Some(body) => String::from_utf8_lossy(&body.read().await?).into_owned(),
            None => String::new(),
        };
        let query = request.url.query().map(|query| format!("?{query}")).unwrap_or_default();
        let ask = Ask {
            method: request.method.as_str().to_owned(),
            path: format!("{}{query}", request.url.path()),
            body,
        };
        self.0.requests.lock().unwrap().push(ask.clone());
        let known = self.0.known(&ask);
        let answer = known.or_else(|| (self.0.respond.lock().unwrap())(&ask));
        Ok(answer.unwrap_or_else(|| HttpResponse::new(404, Default::default(), "")))
    }
}
