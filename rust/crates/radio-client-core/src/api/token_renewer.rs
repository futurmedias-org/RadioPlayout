//! Renouvellement du jeton d'API tant que le poste tourne. Porte de `TokenRenewer.cs`.

use std::fmt;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, Weak};

use futures_util::future::BoxFuture;
use radio_audio::TimeSpan;
use radio_automation::{Clock, DateTimeSpans, Subscription, SystemClock};
use radio_contracts::DateTime;
use tokio::sync::Notify;

use super::api_client::ApiClient;
use crate::client_config::SharedConfig;
use crate::error::Result;
use crate::files::lock;
use crate::runtime::{Task, spawn};

pub const MINIMUM_REMAINING: TimeSpan = TimeSpan::from_secs(30 * 60);
pub const FIRST_RETRY_DELAY: TimeSpan = TimeSpan::from_secs(30);
pub const MAX_RETRY_DELAY: TimeSpan = TimeSpan::from_secs(5 * 60);
/// Plus longue attente entre deux évaluations : une mise en veille du poste ou un saut d'horloge est rattrapé.
pub const MAX_WAIT: TimeSpan = TimeSpan::from_secs(10 * 60);
/// Plus courte attente : jamais d'évaluation en rafale.
pub const MIN_WAIT: TimeSpan = TimeSpan::from_millis(500);
/// Durée de vie supposée d'un jeton repris sans date d'émission (celle du serveur par défaut).
pub const ASSUMED_LIFETIME: TimeSpan = TimeSpan::from_secs(12 * 3600);

/// Attente entre deux évaluations (les tests l'écourtent).
pub type Delay = Arc<dyn Fn(TimeSpan) -> BoxFuture<'static, ()> + Send + Sync>;

/// Renouvellement proactif du jeton (ADR-0016). Seuil : il reste moins d'un tiers de la durée de vie ou moins de 30 minutes, le premier des deux atteint, sans jamais renouveler avant la moitié
/// de la durée de vie (jetons courts : pas de boucle). Une session reprise dont le jeton est déjà sous le seuil est renouvelée tout de suite. Échec réseau : nouvel essai avec recul (30 s, 1 min,
/// 2 min, 4 min, puis 5 min) tant que le jeton est valide. 401 : l'[`ApiClient`] déclare la session expirée et le renouvellement s'arrête jusqu'à la connexion suivante. Serveur sans l'endpoint
/// (404 / 405, contrat < 1.3) : arrêt, le jeton va jusqu'à sa fin et l'appel refusé suivant expire la session. Chaque jeton neuf (d'ici ou d'un rejeu après 401) est noté dans la configuration
/// ([`SharedConfig::remember_session_token`]).
///
/// Lâcher la valeur arrête le service ; [`close`](Self::close) attend en plus la fin de l'évaluation en cours.
pub struct TokenRenewer {
    api: Arc<ApiClient>,
    clock: Arc<dyn Clock>,
    delay: Delay,
    failures: Arc<AtomicI32>,
    restored: Arc<Notify>,
    notes: Mutex<Notes>,
    work: Mutex<Option<Task<()>>>,
    renewed: Subscription,
    session_restored: Subscription,
    me: Weak<TokenRenewer>,
}

#[derive(Default)]
struct Notes {
    renewals: i32,
    last_message: Option<String>,
}

impl fmt::Debug for TokenRenewer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenRenewer")
    }
}

impl TokenRenewer {
    /// `config` : chaque jeton neuf y est noté ; `None` = rien.
    pub fn new(api: Arc<ApiClient>, config: Option<SharedConfig>) -> Arc<Self> {
        Self::with(
            api,
            config,
            Arc::new(SystemClock),
            Arc::new(|wait| Box::pin(tokio::time::sleep(wait.to_duration()))),
        )
    }

    pub fn with(api: Arc<ApiClient>, config: Option<SharedConfig>, clock: Arc<dyn Clock>, delay: Delay) -> Arc<Self> {
        let failures = Arc::new(AtomicI32::new(0));
        let restored = Arc::new(Notify::new());
        let forgotten = failures.clone();
        let renewed = api.token_renewed().subscribe(move |renewal| {
            forgotten.store(0, Ordering::SeqCst);
            if let Some(config) = &config {
                config.remember_session_token(Some(&renewal.token));
            }
        });
        let (forgotten, wake) = (failures.clone(), restored.clone());
        let session_restored = api.session_restored().subscribe(move |()| {
            forgotten.store(0, Ordering::SeqCst);
            wake.notify_one();
        });
        Arc::new_cyclic(|me| TokenRenewer {
            api,
            clock,
            delay,
            failures,
            restored,
            notes: Mutex::default(),
            work: Mutex::default(),
            renewed,
            session_restored,
            me: me.clone(),
        })
    }

    /// Renouvellements faits par ce service (les rejeux après 401 ne comptent pas).
    pub fn renewals(&self) -> i32 {
        lock(&self.notes).renewals
    }

    /// Échecs réseau consécutifs (recul en cours).
    pub fn consecutive_failures(&self) -> i32 {
        self.failures.load(Ordering::SeqCst)
    }

    /// Dernière chose notable (renouvelé jusqu'à, échec, arrêt et pourquoi) : journal et tests.
    pub fn last_message(&self) -> Option<String> {
        lock(&self.notes).last_message.clone()
    }

    /// Reste sous lequel on renouvelle : max(durée / 3, min(30 min, durée / 2)).
    pub fn threshold(lifetime: TimeSpan) -> TimeSpan {
        let ticks = lifetime.ticks();
        if ticks <= 0 {
            return TimeSpan::ZERO;
        }
        // Durées divisées comme .NET : au 100 ns le plus proche.
        let part = |n: i64| TimeSpan::from_ticks((ticks as f64 / n as f64).round() as i64);
        part(3).max(MINIMUM_REMAINING.min(part(2)))
    }

    /// Instant du renouvellement d'un jeton : expiration moins le seuil ; sans date d'émission, [`ASSUMED_LIFETIME`].
    pub fn due_utc(issued_utc: Option<DateTime>, expires_utc: DateTime) -> DateTime {
        let known = issued_utc
            .map(|issued| expires_utc.since(issued))
            .filter(|lifetime| *lifetime > TimeSpan::ZERO);
        expires_utc.minus(Self::threshold(known.unwrap_or(ASSUMED_LIFETIME)))
    }

    /// Recul après `failures` échecs consécutifs : 30 s, 1 min, 2 min, 4 min, puis 5 min.
    pub fn retry_delay(failures: i32) -> TimeSpan {
        let doubled = FIRST_RETRY_DELAY.ticks() << (failures - 1).clamp(0, 10);
        TimeSpan::from_ticks(doubled).min(MAX_RETRY_DELAY)
    }

    /// Le jeton de `api` est à renouveler maintenant (expiration inconnue : oui, c'est le moyen de la connaître).
    pub fn is_due(api: &ApiClient, now_utc: DateTime) -> bool {
        api.is_authenticated()
            && api
                .expires_utc()
                .is_none_or(|expires| now_utc >= Self::due_utc(api.issued_utc(), expires))
    }

    /// Reprise de session (écran de connexion) : renouvelle tout de suite un jeton déjà sous le seuil. Faux seulement si le serveur refuse (401 : jeton expiré, compte désactivé) ; serveur sans
    /// l'endpoint ou injoignable : vrai, le jeton repris reste utilisable.
    pub async fn renew_if_due(api: &ApiClient, now_utc: DateTime) -> Result<bool> {
        use crate::error::Error;
        if !Self::is_due(api, now_utc) {
            return Ok(true);
        }
        match api.refresh().await {
            Ok(_) => Ok(true),
            Err(Error::Api(e)) => Ok(!e.is_unauthorized()),
            Err(e) if e.is_transport() => Ok(true),
            Err(e) => Err(e),
        }
    }

    /// Lance le service (une seule fois ; il se met en attente quand la session expire et repart à la reconnexion).
    pub fn start(&self) {
        let mut work = lock(&self.work);
        if work.is_some() {
            return;
        }
        let me = self.me.clone();
        *work = Some(spawn(async move {
            loop {
                let Some(renewer) = me.upgrade() else { return };
                let wait = renewer.step().await;
                let pause: BoxFuture<'static, ()> = match wait {
                    Some(wait) => (renewer.delay)(wait),
                    // Plus rien à faire jusqu'à une nouvelle connexion.
                    None => {
                        let restored = renewer.restored.clone();
                        Box::pin(async move { restored.notified().await })
                    }
                };
                drop(renewer);
                pause.await;
            }
        }));
    }

    /// Une évaluation : renouvelle si c'est l'heure et rend l'attente avant la suivante ; `None` = plus rien à faire tant qu'une nouvelle connexion n'a pas eu lieu (session expirée, jeton arrivé
    /// à sa fin sans renouvellement, serveur sans l'endpoint).
    pub async fn step(&self) -> Option<TimeSpan> {
        use crate::error::Error;
        if self.api.is_session_expired() {
            return self.stop("session expirée : reconnexion nécessaire");
        }
        if !self.api.is_authenticated() {
            return self.stop("aucune session ouverte");
        }
        let now = self.clock.utc_now();
        if let Some(expires) = self.api.expires_utc() {
            if now >= expires {
                return self.stop("jeton arrivé à expiration sans renouvellement : le prochain appel refusé expirera la session");
            }
            let due = Self::due_utc(self.api.issued_utc(), expires);
            if now < due {
                return Some(clamp(due.since(now)));
            }
        }
        match self.api.refresh().await {
            Ok(_) => {
                self.failures.store(0, Ordering::SeqCst);
                let expires = self.api.expires_utc();
                let message = match expires {
                    Some(e) => format!("jeton renouvelé jusqu'au {} UTC", e.naive().format("%Y-%m-%d %H:%M:%S")),
                    None => "jeton renouvelé".to_owned(),
                };
                tracing::info!("Jeton d'API renouvelé ({message})");
                let mut notes = lock(&self.notes);
                notes.renewals += 1;
                notes.last_message = Some(message);
                Some(match expires {
                    Some(next) => clamp(Self::due_utc(self.api.issued_utc(), next).since(self.clock.utc_now())),
                    None => MAX_WAIT,
                })
            }
            Err(Error::Api(e)) if e.is_unauthorized() => self.stop(&format!("renouvellement refusé ({e}) : session expirée")),
            Err(Error::Api(e)) if matches!(e.status, 404 | 405) => {
                self.stop("serveur sans renouvellement (contrat antérieur à 1.3) : le jeton ira jusqu'à son expiration")
            }
            Err(Error::Api(e)) if (400..500).contains(&e.status) => self.stop(&format!("renouvellement refusé : {e}")),
            Err(e) => {
                let backoff = Self::retry_delay(self.failures.fetch_add(1, Ordering::SeqCst) + 1);
                let message = format!(
                    "renouvellement impossible ({e}) : nouvel essai dans {:.0} s",
                    backoff.total_seconds()
                );
                tracing::warn!("Jeton d'API : {message}");
                lock(&self.notes).last_message = Some(message);
                // Tant que le jeton est valide : on n'attend pas au-delà de sa fin (l'essai suivant constatera l'expiration et s'arrêtera).
                let remaining = self.api.expires_utc().map_or(backoff, |end| end.since(self.clock.utc_now()));
                Some(clamp(backoff.min(remaining)))
            }
        }
    }

    fn stop(&self, why: &str) -> Option<TimeSpan> {
        let mut notes = lock(&self.notes);
        if notes.last_message.as_deref() != Some(why) {
            tracing::info!("Renouvellement du jeton suspendu : {why}");
        }
        notes.last_message = Some(why.to_owned());
        None
    }

    pub async fn close(&self) {
        self.detach();
        let work = lock(&self.work).take();
        if let Some(work) = work {
            work.cancel();
            let _cancelled = work.join().await;
        }
    }

    fn detach(&self) {
        self.api.token_renewed().unsubscribe(self.renewed);
        self.api.session_restored().unsubscribe(self.session_restored);
    }
}

impl Drop for TokenRenewer {
    fn drop(&mut self) {
        self.detach();
        if let Some(work) = lock(&self.work).take() {
            work.cancel();
        }
    }
}

fn clamp(wait: TimeSpan) -> TimeSpan {
    wait.clamp(MIN_WAIT, MAX_WAIT)
}
