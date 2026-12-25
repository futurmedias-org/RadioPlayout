//! Serveurs simules dont l'etat change pendant le test, avec tout ce qu'une requete porte (adresse, jeton, contrat, corps).

use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use futures_util::StreamExt;
use radio_client_core::{
    SharedConfig,
    api::{
        api_client::{ApiClient, ApiClientOptions},
        server_certificate_policy::ServerCertificatePolicy,
        transport::{HttpRequest, HttpTransport},
    },
    session_vault::{RememberedSession, SessionVault},
};
use radio_client_presentation::{
    abstractions::background,
    view_models::{ConnectOptions, ConnectViewModel},
};
use radio_contracts::{
    ApiErrorDto, DateTime,
    json::{self, Wire},
};
use radio_ui::{model::Command, value::Value};
use serde::de::DeserializeOwned;
use url::Url;

use super::{
    fake_api::{Answer, bare, with_status},
    harness::{wait, wait_until},
};

/// Une requete recue.
#[derive(Debug, Clone)]
pub struct Ask {
    pub url: Url,
    pub bearer: Option<String>,
    pub contract: Option<String>,
    pub body: String,
}

impl Ask {
    pub fn path(&self) -> &str {
        self.url.path()
    }

    /// Adresse du serveur demande, sans chemin.
    pub fn server(&self) -> String {
        self.url.origin().ascii_serialization()
    }

    pub fn read<T: DeserializeOwned>(&self) -> T {
        json::WEB.from_str(&self.body).unwrap()
    }
}

/// Un serveur : sans reponse, 404 sans corps.
pub trait Site: Send + 'static {
    fn answer(&mut self, ask: &Ask) -> Option<Answer>;
}

pub struct Server<S> {
    site: Mutex<S>,
    asks: Mutex<Vec<Ask>>,
}

pub fn refusal(status: u16, error: &str, detail: Option<&str>, code: Option<&str>) -> Option<Answer> {
    let refusal = ApiErrorDto {
        error: error.to_owned(),
        detail: detail.map(str::to_owned),
        code: code.map(str::to_owned),
        ..ApiErrorDto::default()
    };
    with_status(status, &refusal)
}

/// `json::WEB` d'une valeur, pour une reponse sans DTO public.
pub fn web<T: Wire + serde::Serialize>(value: &T) -> String {
    json::WEB.to_string(value).unwrap()
}

impl<S: Site> Server<S> {
    pub fn new(site: S) -> Arc<Self> {
        Arc::new(Self {
            site: Mutex::new(site),
            asks: Mutex::default(),
        })
    }

    /// L'etat du serveur, pour le lire ou le changer.
    pub fn site(&self) -> MutexGuard<'_, S> {
        self.site.lock().unwrap()
    }

    pub fn asks(&self) -> Vec<Ask> {
        self.asks.lock().unwrap().clone()
    }

    pub fn paths(&self) -> Vec<String> {
        self.asks.lock().unwrap().iter().map(|ask| ask.path().to_owned()).collect()
    }

    pub fn count(&self, ends_with: &str) -> usize {
        self.asks
            .lock()
            .unwrap()
            .iter()
            .filter(|ask| ask.path().ends_with(ends_with))
            .count()
    }

    pub fn respond(&self, ask: Ask) -> Answer {
        let answer = self.site().answer(&ask);
        self.asks.lock().unwrap().push(ask);
        answer.unwrap_or_else(|| bare(404).unwrap())
    }

    pub fn client(self: &Arc<Self>, address: Url, certificates: Option<Arc<ServerCertificatePolicy>>) -> Arc<ApiClient> {
        let options = ApiClientOptions {
            transport: Some(self.clone()),
            certificates,
            ..ApiClientOptions::default()
        };
        ApiClient::with(address, options)
    }

    /// L'ecran de connexion d'un poste relie a ce serveur.
    pub fn screen(
        self: &Arc<Self>,
        config: &SharedConfig,
        certificates: Option<Arc<ServerCertificatePolicy>>,
    ) -> std::rc::Rc<ConnectViewModel> {
        let (server, policy) = (self.clone(), certificates.clone());
        let options = ConnectOptions {
            api_factory: Some(std::rc::Rc::new(move |address| server.client(address, policy.clone()))),
            certificates,
            keeper: None,
        };
        ConnectViewModel::new(config, options)
    }
}

#[async_trait]
impl<S: Site> HttpTransport for Server<S> {
    async fn send(&self, request: HttpRequest) -> Answer {
        let mut body = Vec::new();
        if let Some(content) = &request.body {
            let mut chunks = content.open();
            while let Some(chunk) = chunks.next().await {
                body.extend_from_slice(&chunk.unwrap());
            }
        }
        let header = |name: &str| request.headers.get(name).map(|value| value.to_str().unwrap().to_owned());
        self.respond(Ask {
            url: request.url,
            bearer: header("Authorization").map(|value| value.trim_start_matches("Bearer ").to_owned()),
            contract: header("X-Radio-Contract"),
            body: String::from_utf8(body).unwrap(),
        })
    }
}

/// Execute une commande qui attend le serveur, jusqu'a sa fin.
#[track_caller]
pub fn run(command: &Command) {
    assert!(command.execute(&Value::Null), "la commande est grisee");
    wait_until("la fin d'une commande", || !command.is_running());
}

pub fn press(command: &Command) {
    assert!(command.execute(&Value::Null), "la commande est grisee");
}

pub fn enabled(command: &Command) -> bool {
    command.can_execute(&Value::Null)
}

pub fn token(config: &SharedConfig) -> Option<String> {
    config.read(|c| c.session_token.clone())
}

/// « Rester connecté » face a un serveur anterieur a 1.23 : le jeton porteur dans le coffre, a cote de client.json.
pub fn keep(config: &SharedConfig, bearer: &str) {
    let vault = config.update(|c| {
        c.stay_signed_in = true;
        SessionVault::for_config(c)
    });
    let session = RememberedSession {
        server_url: config.read(|c| c.server_url.clone()),
        username: "julie".to_owned(),
        renewal_token: None,
        bearer_token: Some(bearer.to_owned()),
        saved_utc: DateTime::utc_now(),
    };
    assert!(vault.save(&session), "le coffre s'ecrit dans le dossier du test");
}

/// Un appel au serveur, attendu en faisant tourner l'interface.
#[track_caller]
pub fn call<T: Send + 'static>(
    future: impl Future<Output = radio_client_core::Result<T>> + Send + 'static,
) -> radio_client_core::Result<T> {
    wait(background(future))
}
