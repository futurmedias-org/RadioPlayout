//! Certificat du serveur vu du poste (ADR-0039). Porte de `ServerCertificatePolicy.cs`.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use radio_automation::{Clock, Event, SystemClock};
use radio_contracts::text;
use sha2::{Digest, Sha256};

use crate::client_config::{ClientConfig, SharedConfig};
use crate::error::Result;
use crate::files::{lock, lower};

/// Politique de certificat du poste, partagée par le client API, le WebSocket et le flux de mise à jour. Règle « confiance au premier contact » (TOFU, comme SSH) : chaîne valide (autorité
/// publique) acceptée ; sinon empreinte SHA-256 égale à celle épinglée pour hôte:port acceptée ; sinon aucune empreinte connue pour hôte:port : acceptée et enregistrée dans client.json
/// (`trusted_servers`) ; sinon (empreinte connue différente) refus écrit, à lever par « Oublier l'empreinte ». Une empreinte annoncée par /api/health ([`expect`](Self::expect)) est exigée au
/// contact suivant : c'est ce qui borne la bascule http vers https.
pub struct ServerCertificatePolicy {
    config: SharedConfig,
    persist: Persist,
    clock: Arc<dyn Clock>,
    contacts: Mutex<Contacts>,
    notice: Event<str>,
}

type Persist = Box<dyn Fn() -> Result<()> + Send + Sync>;

/// Par « hôte:port ».
#[derive(Default)]
struct Contacts {
    announced: HashMap<String, String>,
    refusals: HashMap<String, String>,
    presented: HashMap<String, String>,
    last_refusal: Option<String>,
}

impl fmt::Debug for ServerCertificatePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ServerCertificatePolicy")
    }
}

impl ServerCertificatePolicy {
    /// `config` : les empreintes y vivent, et elle s'enregistre après un premier contact.
    pub fn new(config: &SharedConfig) -> Self {
        let saved = config.clone();
        Self::with(config, move || saved.save(), Arc::new(SystemClock))
    }

    /// `persist` : écriture de la configuration après un premier contact ; un échec va au journal, l'empreinte reste en mémoire pour la session.
    pub fn with(config: &SharedConfig, persist: impl Fn() -> Result<()> + Send + Sync + 'static, clock: Arc<dyn Clock>) -> Self {
        ServerCertificatePolicy {
            config: config.clone(),
            persist: Box::new(persist),
            clock,
            contacts: Mutex::default(),
            notice: Event::new(),
        }
    }

    /// « Nouveau serveur : empreinte … enregistrée » (premier contact) ; levé depuis le thread de la poignée de main TLS.
    pub fn notice(&self) -> &Event<str> {
        &self.notice
    }

    /// Dernier message de refus, tous serveurs confondus (`None` si le dernier contact a été accepté).
    pub fn last_refusal_message(&self) -> Option<String> {
        lock(&self.contacts).last_refusal.clone()
    }

    /// Empreinte SHA-256 d'un certificat (DER), « AB:CD:… ».
    pub fn fingerprint(certificate: &[u8]) -> String {
        let hash = Sha256::digest(certificate);
        let parts: Vec<String> = hash.iter().map(|b| format!("{b:02X}")).collect();
        parts.join(":")
    }

    /// Exige que le prochain certificat présenté par hôte:port ait cette empreinte (annoncée par /api/health) ; consommée au contact suivant.
    pub fn expect(&self, host: &str, port: u16, fingerprint: &str) {
        let expected = ClientConfig::normalize_fingerprint(fingerprint);
        lock(&self.contacts).announced.insert(key(host, port), expected);
    }

    /// Message du dernier refus pour ce serveur, `None` s'il a été accepté.
    pub fn last_refusal(&self, host: &str, port: u16) -> Option<String> {
        lock(&self.contacts).refusals.get(&key(host, port)).cloned()
    }

    /// Dernière empreinte présentée par ce serveur (acceptée ou non) ; `None` s'il n'y a pas eu de poignée de main.
    pub fn presented_fingerprint(&self, host: &str, port: u16) -> Option<String> {
        lock(&self.contacts).presented.get(&key(host, port)).cloned()
    }

    /// Applique la règle au certificat (DER) présenté par hôte:port ; `trusted_by_system` : chaîne et nom reconnus par le système. Vrai = connexion acceptée.
    pub fn validate(&self, host: &str, port: u16, certificate: Option<&[u8]>, trusted_by_system: bool) -> bool {
        let key = key(host, port);
        let mut contacts = lock(&self.contacts);
        let fingerprint = certificate.map(Self::fingerprint);
        if let Some(fingerprint) = &fingerprint {
            contacts.presented.insert(key.clone(), fingerprint.clone());
        }
        if trusted_by_system {
            contacts.announced.remove(&key);
            contacts.accept(&key);
            return true;
        }
        let Some(fingerprint) = fingerprint else {
            return contacts.refuse(
                key,
                format!("Le serveur {host}:{port} n'a présenté aucun certificat : connexion refusée."),
            );
        };
        if let Some(announced) = contacts.announced.remove(&key)
            && !text::eq_ignore_case(&announced, &fingerprint)
        {
            let message = format!(
                "Le certificat présenté par {host}:{port} (empreinte SHA-256 {fingerprint}) n'est pas celui que le serveur annonce ({announced}) : connexion refusée."
            );
            return contacts.refuse(key, message);
        }
        let pinned = self
            .config
            .read(|c| c.find_trusted_server(host, port).map(|t| t.fingerprint_sha256.clone()));
        let mut notice = None;
        match pinned {
            Some(pinned) if !text::eq_ignore_case(&pinned, &fingerprint) => {
                let message = format!(
                    "Le certificat du serveur a changé (empreinte SHA-256 reçue {fingerprint}, attendue {pinned}). Si le serveur a été réinstallé ou son certificat renouvelé, oubliez l'empreinte dans Paramètres › Serveur."
                );
                return contacts.refuse(key, message);
            }
            Some(_) => {}
            None => {
                self.config.update(|c| c.trust(host, port, &fingerprint, self.clock.utc_now()));
                if let Err(e) = (self.persist)() {
                    tracing::warn!("Empreinte de {host}:{port} non enregistrée, gardée pour la session : {e}");
                }
                notice = Some(format!("Nouveau serveur : empreinte {fingerprint} enregistrée pour {host}:{port}."));
            }
        }
        contacts.accept(&key);
        drop(contacts);
        if let Some(notice) = notice {
            self.notice.raise(&notice);
        }
        true
    }
}

impl Contacts {
    fn accept(&mut self, key: &str) {
        self.refusals.remove(key);
        self.last_refusal = None;
    }

    fn refuse(&mut self, key: String, message: String) -> bool {
        self.refusals.insert(key, message.clone());
        self.last_refusal = Some(message);
        false
    }
}

fn key(host: &str, port: u16) -> String {
    format!("{}:{port}", lower(host.trim().trim_start_matches('[').trim_end_matches(']')))
}
