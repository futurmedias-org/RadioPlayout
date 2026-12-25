//! « Rester connecté » (contrat 1.23, ADR-0016) : ce que le poste garde à chaque ouverture de session. Porte de `SessionKeeper.cs`.

use std::sync::{Arc, Mutex};

use radio_automation::{Clock, Subscription, SystemClock};
use radio_contracts::LoginResponse;

use crate::api::api_client::ApiClient;
use crate::client_config::SharedConfig;
use crate::files::lock;
use crate::session_vault::{RememberedSession, SessionVault};

/// Ce que « Rester connecté » a pu garder à l'ouverture d'une session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepOutcome {
    /// Case décochée : rien n'est gardé, le prochain démarrage redemande le mot de passe.
    NotAsked,
    /// Jeton de renouvellement gardé (serveur 1.23) : le poste se rouvrira sans mot de passe.
    Kept,
    /// Serveur antérieur à 1.23 : seul le jeton porteur est gardé, jusqu'à sa fin (12 h sans renouvellement).
    KeptUntilTokenEnds,
    /// Le serveur refuse « Rester connecté » (RADIO_SESSION_REMEMBER=off) : rien n'est gardé.
    RefusedByServer,
    /// Le fichier n'a pas pu s'écrire : la session reste ouverte, elle ne survivra pas au redémarrage.
    NotWritten,
}

/// Décide ce que le poste garde à chaque ouverture de session, le garde dans le coffre ([`SessionVault`]), le suit quand un jeton porteur gardé se renouvelle, et l'oublie à la déconnexion. Le
/// mot de passe n'y passe jamais.
pub struct SessionKeeper {
    config: SharedConfig,
    state: Arc<State>,
    renewed: Subscription,
}

struct State {
    vault: SessionVault,
    clock: Arc<dyn Clock>,
    kept: Mutex<Option<RememberedSession>>,
}

impl SessionKeeper {
    pub fn new(config: &SharedConfig) -> Self {
        let vault = config.read(SessionVault::for_config);
        Self::with(config, vault, Arc::new(SystemClock))
    }

    pub fn with(config: &SharedConfig, vault: SessionVault, clock: Arc<dyn Clock>) -> Self {
        let state = Arc::new(State {
            vault,
            clock,
            kept: Mutex::new(None),
        });
        let follower = state.clone();
        SessionKeeper {
            config: config.clone(),
            state,
            renewed: config.session_token_renewed().subscribe(move |token| follower.follow(token)),
        }
    }

    pub fn vault(&self) -> &SessionVault {
        &self.state.vault
    }

    /// La session gardée pour le serveur configuré ; une session d'un autre serveur est oubliée. Un jeton laissé en clair par un poste antérieur passe d'abord dans le coffre.
    pub fn load(&self) -> Option<RememberedSession> {
        let (legacy, server, user) = self.config.update(|c| {
            (
                c.take_legacy_session_token(),
                c.has_server().then(|| c.server_url.clone()),
                c.last_user.clone(),
            )
        });
        let mut unsaved = None;
        if let Some(token) = legacy {
            // Poste antérieur : son jeton était en clair dans client.json et se reprenait au démarrage. Il passe dans le coffre, la case reste cochée, et le fichier se réécrit sans lui.
            if let (Some(server_url), Some(username)) = (server, user.filter(|u| !u.is_empty())) {
                let session = RememberedSession {
                    server_url,
                    username,
                    renewal_token: None,
                    bearer_token: Some(token),
                    saved_utc: self.state.clock.utc_now(),
                };
                self.config.update(|c| c.stay_signed_in = true);
                if !self.state.vault.save(&session) {
                    unsaved = Some(session);
                }
            }
            // Coffre impossible à écrire : le fichier garde son jeton, seule trace de la session, jusqu'au prochain essai.
            if unsaved.is_none()
                && let Err(e) = self.config.save()
            {
                tracing::warn!("Réglages non enregistrés : {e}");
            }
        }
        let mut session = unsaved.or_else(|| self.state.vault.load());
        if session.as_ref().is_some_and(|s| self.config.read(|c| !s.is_for(&c.server_url))) {
            self.state.vault.clear();
            session = None;
        }
        *lock(&self.state.kept) = session.clone();
        session
    }

    /// Le jeton de renouvellement gardé, pour la déconnexion ; `None` sans session gardée par lui.
    pub fn renewal_token(&self) -> Option<String> {
        lock(&self.state.kept).as_ref()?.renewal_token.clone()
    }

    /// Une session vient de s'ouvrir par le mot de passe (et le code) : garde ce que la case demande. Serveur 1.23 : le jeton de renouvellement de la réponse ; serveur plus ancien : le jeton
    /// porteur, suivi à chaque renouvellement. La case est retenue pour la prochaine fois.
    pub fn opened(&self, api: &ApiClient, response: &LoginResponse, stay_signed_in: bool) -> KeepOutcome {
        self.config.update(|c| c.stay_signed_in = stay_signed_in);
        if !stay_signed_in {
            self.forget();
            return KeepOutcome::NotAsked;
        }
        let renewal = response.renewal_token.clone().filter(|t| !t.is_empty());
        let outcome = match renewal {
            Some(_) => KeepOutcome::Kept,
            None if !api.server_has_sessions() => KeepOutcome::KeptUntilTokenEnds,
            None => {
                self.forget();
                return KeepOutcome::RefusedByServer;
            }
        };
        let session = RememberedSession {
            server_url: api.base_address().as_str().trim_end_matches('/').to_owned(),
            username: response.user.username.clone(),
            bearer_token: renewal.is_none().then(|| response.token.clone()),
            renewal_token: renewal,
            saved_utc: self.state.clock.utc_now(),
        };
        let saved = self.state.vault.save(&session);
        *lock(&self.state.kept) = saved.then_some(session);
        if saved { outcome } else { KeepOutcome::NotWritten }
    }

    /// « Se déconnecter », session terminée par le serveur, case décochée : plus rien de gardé.
    pub fn forget(&self) {
        *lock(&self.state.kept) = None;
        self.state.vault.clear();
    }
}

impl State {
    /// Un jeton porteur gardé (serveur antérieur à 1.23) suit ses renouvellements : un redémarrage reprend avec le dernier.
    fn follow(&self, token: &str) {
        let mut kept = lock(&self.kept);
        let Some(current) = kept.as_ref().filter(|k| k.renewal_token.is_none()) else {
            return;
        };
        let next = RememberedSession {
            bearer_token: Some(token.to_owned()),
            saved_utc: self.clock.utc_now(),
            ..current.clone()
        };
        if self.vault.save(&next) {
            *kept = Some(next);
        }
    }
}

impl Drop for SessionKeeper {
    fn drop(&mut self) {
        self.config.session_token_renewed().unsubscribe(self.renewed);
    }
}
