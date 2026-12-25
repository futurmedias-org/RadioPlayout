//! Porte de `Alerts/DiscordWebhookClient.cs`.

use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use radio_contracts::text::fixed;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue, RETRY_AFTER};
use reqwest::{Client, Response};
use serde_json::Value;

use super::DiscordWebhookUrl;
use crate::support::{HttpFailure, http_client, http_failure};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscordSendOutcome {
    Sent,
    /// 429 : ne rien renvoyer avant [`DiscordSendResult::retry_after`].
    RateLimited,
    /// Refus definitif (webhook supprime, jeton faux, message refuse, redirection) : reessayer ne servirait a rien.
    Rejected,
    /// Panne passagere (reseau, delai, 5xx) : reessayer plus tard.
    Failed,
}

/// Resultat d'un essai.
#[derive(Debug, Clone)]
pub struct DiscordSendResult {
    pub outcome: DiscordSendOutcome,
    /// Ecrite ici en francais, sans jamais l'adresse du webhook ni le corps de la reponse.
    pub reason: String,
    pub status: Option<u16>,
    pub retry_after: Option<Duration>,
    pub quiet_for: Option<Duration>,
    pub elapsed_ms: u64,
}

impl DiscordSendResult {
    pub fn success(&self) -> bool {
        self.outcome == DiscordSendOutcome::Sent
    }

    fn new(outcome: DiscordSendOutcome, reason: impl Into<String>, status: Option<u16>) -> Self {
        DiscordSendResult {
            outcome,
            reason: reason.into(),
            status,
            retry_after: None,
            quiet_for: None,
            elapsed_ms: 0,
        }
    }
}

const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(5);

static SHARED: LazyLock<Arc<DiscordWebhookClient>> =
    LazyLock::new(|| Arc::new(DiscordWebhookClient::new(DiscordWebhookClient::DEFAULT_TIMEOUT)));

/// Un essai d'envoi vers un webhook Discord (ADR-0053) : delai court, aucune redirection suivie, jamais d'erreur : un echec est un resultat.
pub struct DiscordWebhookClient {
    http: Client,
    timeout: Duration,
    /// Tests : port local appele a la place de Discord. La validation des adresses reste celle de la production.
    redirect_to: Option<u16>,
}

impl DiscordWebhookClient {
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

    /// Pas de redirection (elle menerait hors des hotes valides), pas de cookies, connexion bornee.
    pub fn new(timeout: Duration) -> Self {
        let http = http_client()
            .user_agent("RadioPlayout/1.0")
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .build()
            .expect("client HTTP");
        DiscordWebhookClient {
            http,
            timeout,
            redirect_to: None,
        }
    }

    /// Client qui parle au faux Discord de ce port local.
    #[cfg(feature = "testing")]
    pub fn redirected(port: u16, timeout: Duration) -> Self {
        DiscordWebhookClient {
            redirect_to: Some(port),
            ..Self::new(timeout)
        }
    }

    /// Client du processus (une seule reserve de connexions).
    pub fn shared() -> Arc<Self> {
        Arc::clone(&SHARED)
    }

    pub async fn send(&self, url: &DiscordWebhookUrl, json: String) -> DiscordSendResult {
        let watch = Instant::now();
        let mut result = match tokio::time::timeout(self.timeout, self.exchange(url, json)).await {
            Ok(Ok(result)) => result,
            Ok(Err(error)) => {
                let why = match http_failure(&error) {
                    HttpFailure::Timeout => self.no_answer(),
                    HttpFailure::Dns => "nom de Discord introuvable (DNS du serveur)".to_owned(),
                    HttpFailure::Connect | HttpFailure::Refused => "connexion à Discord impossible (sortie réseau du serveur ?)".to_owned(),
                    HttpFailure::Tls => "connexion chiffrée à Discord impossible".to_owned(),
                    HttpFailure::Broken => "échange avec Discord interrompu".to_owned(),
                };
                DiscordSendResult::new(DiscordSendOutcome::Failed, why, None)
            }
            Err(_) => DiscordSendResult::new(DiscordSendOutcome::Failed, self.no_answer(), None),
        };
        result.elapsed_ms = u64::try_from(watch.elapsed().as_millis()).unwrap_or(u64::MAX);
        result
    }

    fn no_answer(&self) -> String {
        format!("Discord n'a pas répondu en {} s", fixed(self.timeout.as_secs_f64(), 0))
    }

    async fn exchange(&self, url: &DiscordWebhookUrl, json: String) -> reqwest::Result<DiscordSendResult> {
        let request = match self.redirect_to {
            Some(port) => self
                .http
                .post(format!("http://127.0.0.1:{port}{}", url.path()))
                .header("X-Original-Host", url.host()),
            None => self.http.post(url.secret()),
        };
        let content_type = HeaderValue::from_static("application/json; charset=utf-8");
        let response = request.header(CONTENT_TYPE, content_type).body(json).send().await?;
        Ok(read(response).await)
    }
}

async fn read(response: Response) -> DiscordSendResult {
    use DiscordSendOutcome::{Failed, RateLimited, Rejected, Sent};

    let status = response.status().as_u16();
    let result = |outcome, reason: String| DiscordSendResult::new(outcome, reason, Some(status));
    match status {
        200..=299 => {
            // Fin du quota annoncee par Discord : attendre plutot que provoquer un 429.
            let exhausted = header(response.headers(), "X-RateLimit-Remaining") == Some("0");
            let reset = seconds(header(response.headers(), "X-RateLimit-Reset-After"));
            DiscordSendResult {
                quiet_for: reset.filter(|_| exhausted),
                ..result(Sent, "message envoyé".to_owned())
            }
        }
        429 => {
            let wait = retry_after(response).await;
            DiscordSendResult {
                retry_after: Some(wait),
                ..result(
                    RateLimited,
                    format!(
                        "Discord limite les envois : nouvel essai possible dans {} s",
                        wait.as_secs_f64().ceil()
                    ),
                )
            }
        }
        300..=399 => result(
            Rejected,
            "redirection refusée : ce n'est pas la réponse attendue de Discord".to_owned(),
        ),
        401 | 403 => result(Rejected, format!("Discord refuse ce webhook ({status}) : jeton faux ou révoqué")),
        404 => result(Rejected, "webhook introuvable (404) : supprimé côté Discord ?".to_owned()),
        400..=499 => result(Rejected, format!("Discord refuse le message ({status})")),
        _ => result(Failed, format!("Discord répond {status}")),
    }
}

/// Attente demandee par un 429 : en-tete Retry-After (secondes, decimales acceptees, ou date), sinon `retry_after` du corps, sinon 5 s.
async fn retry_after(response: Response) -> Duration {
    let asked = header(response.headers(), RETRY_AFTER.as_str());
    if let Some(wait) = seconds(asked) {
        return wait;
    }
    if let Some(date) = asked.and_then(|text| chrono::DateTime::parse_from_rfc2822(text).ok()) {
        return (date.to_utc() - chrono::Utc::now()).to_std().unwrap_or_default();
    }
    let mut body = Vec::new();
    let mut chunks = response.bytes_stream();
    while body.len() < 4096
        && let Some(Ok(chunk)) = chunks.next().await
    {
        body.extend_from_slice(&chunk);
    }
    let answer: Option<Value> = serde_json::from_slice(&body).ok();
    answer
        .and_then(|a| a.get("retry_after")?.as_f64())
        .and_then(|s| Duration::try_from_secs_f64(s).ok())
        .unwrap_or(DEFAULT_RETRY_AFTER)
}

fn header<'h>(headers: &'h HeaderMap, name: &str) -> Option<&'h str> {
    headers.get(name)?.to_str().ok().map(str::trim)
}

fn seconds(text: Option<&str>) -> Option<Duration> {
    let seconds: f64 = text?.trim().parse().ok()?;
    (0.0..=86_400.0).contains(&seconds).then(|| Duration::from_secs_f64(seconds))
}
