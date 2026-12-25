//! Faux Discord des tests d'alertes : un vrai serveur HTTP sur la boucle locale, scripte requete par requete. Aucune adresse de vrai Discord n'est
//! jamais appelee : la validation des adresses reste celle de la production, c'est le client de test qui parle a ce serveur.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_contracts::DateTime;
use radio_server_core::alerts::DiscordWebhookClient;
use serde_json::Value;

use crate::common::http::{HttpServer, Reply, Request, Response};

/// Exemple : le jeton ne doit jamais sortir ailleurs que vers ce serveur.
pub const TOKEN: &str = "jeton-secret_DE-TEST-0123456789";

pub fn url(id: &str) -> String {
    format!("https://discord.com/api/webhooks/{id}/{TOKEN}")
}

#[derive(Clone)]
pub struct Received {
    pub path: String,
    pub original_host: String,
    pub body: String,
    pub at_utc: DateTime,
}

impl Received {
    pub fn embeds(&self) -> Vec<Value> {
        let json: Value = serde_json::from_str(&self.body).unwrap();
        json["embeds"].as_array().unwrap().clone()
    }

    pub fn titles(&self) -> Vec<String> {
        self.embeds().iter().map(|e| e["title"].as_str().unwrap().to_owned()).collect()
    }
}

type Respond = Box<dyn Fn(usize, &Request) -> Reply + Send + Sync>;

pub struct FakeDiscord {
    server: HttpServer,
    received: Arc<Mutex<Vec<Received>>>,
}

impl FakeDiscord {
    /// Repond toujours 204, comme Discord.
    pub async fn start() -> Self {
        Self::respond(|_, _| no_content()).await
    }

    /// `respond` : reponse a la requete n (a partir de 1).
    pub async fn respond(respond: impl Fn(usize, &Request) -> Reply + Send + Sync + 'static) -> Self {
        let respond: Respond = Box::new(respond);
        let received = Arc::new(Mutex::new(Vec::new()));
        let kept = received.clone();
        let server = HttpServer::start(Arc::new(move |request: Request| {
            let n = {
                let mut all = kept.lock().unwrap();
                all.push(Received {
                    path: request.path.clone(),
                    original_host: request.header("X-Original-Host").unwrap_or_default().to_owned(),
                    body: request.text(),
                    at_utc: DateTime::utc_now(),
                });
                all.len()
            };
            respond(n, &request)
        }))
        .await;
        FakeDiscord { server, received }
    }

    pub fn port(&self) -> u16 {
        self.server.port
    }

    pub fn requests(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }

    pub fn count(&self) -> usize {
        self.received.lock().unwrap().len()
    }

    pub fn client(&self, timeout: Duration) -> Arc<DiscordWebhookClient> {
        Arc::new(DiscordWebhookClient::redirected(self.port(), timeout))
    }
}

pub fn no_content() -> Reply {
    Reply::Send(Response::status(204))
}
