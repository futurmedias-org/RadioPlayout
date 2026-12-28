//! Ouvrir une session : reprise au demarrage, mot de passe, reconnexion, changement d'antenne, deconnexion.

use std::{net::Ipv6Addr, sync::Arc};

use radio_client_core::{
    ClientConfig, Error,
    api::{api_client::ApiClient, token_renewer::TokenRenewer},
    session_keeper::KeepOutcome,
};
use radio_contracts::{DateTime, LoginResponse, StationSummaryDto, perm, text, totp_guide};
use url::Url;

use super::{ConnectErrorPlace, ConnectFailure, ConnectStep, ConnectViewModel, ConnectionResult, Outcome, base_of, mode_name};
use crate::{
    abstractions::{background, blocking, start},
    services::client_version,
};

const SESSION_EXPIRED: &str = "La session a expiré : reconnectez-vous.";

impl ConnectViewModel {
    /// Fait une etape : l'action est grisee pendant ce temps, l'erreur s'ecrit sous le champ concerne.
    pub(super) async fn run(&self, step: impl Future<Output = Outcome>) {
        self.is_busy.set(true);
        if let Err(failure) = step.await {
            let (text, place) = self.explain(&failure);
            // Sur un ecran du second facteur, le champ du serveur n'est pas affiche : l'erreur s'ecrit sous le code.
            let hidden = self.step.get() != ConnectStep::Credentials && place == ConnectErrorPlace::Server;
            self.set_error(text, if hidden { ConnectErrorPlace::SecondFactor } else { place });
        }
        self.is_busy.set(false);
    }

    /// Une erreur dite utilement : ce qui se passe et quoi faire, sous le champ concerne. Le refus d'un certificat garde la phrase de la politique du poste.
    pub fn explain(&self, failure: &ConnectFailure) -> (String, ConnectErrorPlace) {
        let error = match failure {
            ConnectFailure::Said(text, place) => return (text.clone(), *place),
            ConnectFailure::Address => {
                let text = "Adresse du serveur illisible : écrivez-la comme https://serveur:8443.";
                return (text.to_owned(), ConnectErrorPlace::Server);
            }
            ConnectFailure::Core(error) => error,
        };
        let address = self.server_url.get();
        let place = Url::parse(address.trim())
            .ok()
            .and_then(|url| Some(format!("{}:{}", host_of(&url)?, url.port_or_known_default()?)));
        let server = place.unwrap_or_else(|| address.trim().to_owned());
        match error {
            Error::CertificateRejected(message) => (message.clone(), ConnectErrorPlace::Server),
            Error::Api(api) if api.is_unauthorized() => {
                let message = error.to_string();
                let message = message.trim_end_matches('.');
                let text = format!("{message} : vérifiez le compte et le mot de passe (un compte désactivé est refusé aussi).");
                (text, ConnectErrorPlace::Credentials)
            }
            Error::Api(api) if api.status == 403 => (
                format!("Connexion refusée par le serveur : {error}"),
                ConnectErrorPlace::Credentials,
            ),
            Error::Api(_) => (format!("Le serveur a répondu une erreur : {error}"), ConnectErrorPlace::Server),
            Error::Timeout(_) => {
                let text =
                    format!("Serveur injoignable : {server} ne répond pas (délai dépassé). Vérifiez l'adresse, le réseau ou le VPN.");
                (text, ConnectErrorPlace::Server)
            }
            Error::Http(message) => {
                let message = message.trim_end_matches('.');
                let text =
                    format!("Serveur injoignable : {server} ne répond pas ({message}). Vérifiez l'adresse, le réseau ou le pare-feu.");
                (text, ConnectErrorPlace::Server)
            }
            _ => (error.to_string(), ConnectErrorPlace::General),
        }
    }

    /// Version du poste refusee par le serveur : ce qu'il faut faire, sans numero de contrat.
    fn incompatible(&self) -> ConnectFailure {
        let refused = format!(
            "Ce poste (version {}) n'est pas compatible avec ce serveur.",
            client_version::current()
        );
        let text = match self.updates.get().filter(|updates| updates.is_installed()) {
            None => {
                format!("{refused} Mettez à jour le poste : téléchargez sa dernière version (installateur sur le site de téléchargement).")
            }
            Some(updates) => {
                // Installe : le serveur a le dernier mot, sa version se telecharge et le poste redemarre dessus.
                let typed = self.server_url.get();
                let feed = self.config.read(|c| {
                    let server = if typed.trim().is_empty() {
                        c.server_url.as_str()
                    } else {
                        typed.trim()
                    };
                    ClientConfig::derive_update_url(c.update_url.as_deref(), Some(server))
                });
                start(updates.require_update(feed.as_deref()));
                format!(
                    "{refused} S'il propose une version plus récente, elle s'installe et le poste redémarre tout seul ; sinon, la personne qui gère le \
                     serveur doit mettre le serveur à jour."
                )
            }
        };
        ConnectFailure::Said(text, ConnectErrorPlace::Server)
    }

    /// Le refus d'une version, ou l'erreur telle quelle.
    fn or_incompatible(&self, error: Error) -> ConnectFailure {
        if error.api().is_some_and(|api| api.is_contract_mismatch()) {
            self.incompatible()
        } else {
            error.into()
        }
    }

    // ---- reprise au demarrage

    /// Reprend la session gardee par « Rester connecté » : le jeton de renouvellement, sans mot de passe (le code du telephone s'il est du) ; ou, gardee face
    /// a un serveur plus ancien, son jeton porteur tant qu'il vit. Session terminee sur le serveur : elle est oubliee.
    pub async fn try_resume(&self) {
        if self.is_reconnect() || !self.config.read(ClientConfig::has_server) {
            return;
        }
        let (keeper, shown) = (self.keeper.clone(), self.stay_signed_in.get());
        let kept = blocking(move || keeper.load()).await.flatten();
        // Le coffre se lit hors du fil d'interface : pendant ce temps, une case touchee ou une connexion lancee a la main l'emportent.
        if self.stay_signed_in.get() == shown {
            // Un jeton laisse en clair par un poste anterieur vient de passer dans le coffre : la case suit.
            self.stay_signed_in.set(self.config.read(|c| c.stay_signed_in));
        }
        // Une connexion tout juste lancee n'a pas encore pris l'ecran : sa commande tourne deja.
        let started = self.login_command.is_running();
        let signing_in = started || self.is_busy.get() || self.is_authenticated.get() || self.step.get() != ConnectStep::Credentials;
        let Some(kept) = kept.filter(|_| !signing_in) else { return };
        // L'action est grisee pendant la reprise : l'ecran dit pourquoi.
        self.username.set(kept.username.clone());
        self.set_status("Reprise de la session gardée sur ce poste…");
        self.run(async {
            let address = Url::parse(&self.config.read(|c| c.server_url.clone())).map_err(|_| ConnectFailure::Address)?;
            let api = self.open(address).await?;
            self.read_version(&api).await?;
            if let Some(renewal) = kept.renewal_token {
                return self.resume_by_renewal(api, renewal, kept.username).await;
            }
            // Face a un serveur anterieur a 1.23 : le jeton porteur garde, renouvele tout de suite s'il est deja sous le seuil.
            if let Some(bearer) = kept.bearer_token {
                let (client, token) = (api.clone(), bearer.clone());
                let resumed = background(async move {
                    Ok(client.resume(&token).await? && TokenRenewer::renew_if_due(&client, DateTime::utc_now()).await?)
                });
                if resumed.await? {
                    self.after_login(&api);
                    // Renouvele a la reprise : le coffre garde le jeton neuf.
                    let token = api.token();
                    if token.as_deref() != Some(bearer.as_str()) {
                        self.config.remember_session_token(token.as_deref());
                    }
                    self.set_status("Session reprise.");
                    return Ok(());
                }
            }
            self.forget_kept().await;
            self.set_status("Session expirée : entrez votre mot de passe.");
            Ok(())
        })
        .await;
    }

    async fn resume_by_renewal(&self, api: Arc<ApiClient>, renewal: String, username: String) -> Outcome {
        let (client, token, name) = (api.clone(), renewal.clone(), self.client_name());
        match background(async move { client.resume_session(&token, name.as_deref(), None).await }).await {
            Ok(resumed) => {
                self.recovery_codes_left.set(resumed.recovery_codes_left);
                self.complete_login(&api, resumed, true).await;
                Ok(())
            }
            Err(Error::Api(refused)) if refused.is_code_due() => {
                // Le code du telephone, jamais le mot de passe : la session reprend avec lui.
                self.second_factor_api.replace(Some(api));
                self.resume_token.replace(Some(renewal));
                self.username.set(username);
                self.totp_code.set("");
                self.set_status("");
                self.step.set(ConnectStep::SessionCode);
                Ok(())
            }
            Err(Error::Api(refused)) if refused.is_unauthorized() => {
                self.forget_kept().await;
                self.username.set(username);
                self.set_status(if refused.is_session_ended() {
                    format!("Session terminée ({}) : entrez votre mot de passe.", reason_of(&refused))
                } else {
                    "Session expirée : entrez votre mot de passe.".to_owned()
                });
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn read_version(&self, api: &Arc<ApiClient>) -> Outcome {
        let client = api.clone();
        let info = background(async move { client.version().await })
            .await
            .map_err(|error| self.or_incompatible(error))?;
        self.server_info.set(format!("serveur {}", info.version));
        Ok(())
    }

    pub(super) fn client_name(&self) -> Option<String> {
        self.config.read(|c| Some(c.client_name.clone()))
    }

    /// Plus rien de garde sur ce poste.
    pub(super) async fn forget_kept(&self) {
        let keeper = self.keeper.clone();
        blocking(move || keeper.forget()).await;
    }

    // ---- mot de passe

    pub(super) fn can_login(&self) -> bool {
        !self.is_busy.get()
            && Url::parse(&self.server_url.get()).is_ok()
            && self.username.with(|name| !name.trim().is_empty())
            && self.password.with(|password| !password.is_empty())
    }

    pub(super) async fn login(&self) {
        match self.reconnect.clone() {
            Some(live) => self.run(self.reconnect_on(live)).await,
            None => self.run(self.open_session()).await,
        }
    }

    async fn send_password(&self, api: &Arc<ApiClient>) -> Result<LoginResponse, Error> {
        let (client, name, remember) = (api.clone(), self.client_name(), self.stay_signed_in.get());
        let (username, password) = (self.username.get().trim().to_owned(), self.password.get());
        background(async move { client.login(&username, &password, name.as_deref(), remember).await }).await
    }

    async fn open_session(&self) -> Outcome {
        let address = Url::parse(self.server_url.get().trim()).map_err(|_| ConnectFailure::Address)?;
        let api = self.open(address).await?;
        self.read_version(&api).await?;
        match self.send_password(&api).await {
            Ok(login) => {
                self.password.set("");
                self.complete_login(&api, login, false).await;
                Ok(())
            }
            Err(Error::Api(required)) if required.is_second_factor_required() => self.begin_second_factor(api, &required).await,
            Err(error) => Err(self.or_incompatible(error)),
        }
    }

    /// Ouverture du poste, mot de passe et code passes, ou reprise sans mot de passe : la suite est la meme. Une connexion par le mot de passe garde ce que
    /// demande « Rester connecté » ; une reprise garde le jeton deja garde.
    pub(super) async fn complete_login(&self, api: &Arc<ApiClient>, login: LoginResponse, resumed: bool) {
        // Un mot de passe tape pendant la reprise au demarrage ne reste pas en memoire.
        self.password.set("");
        let kept = if resumed { "" } else { self.keep_session(api, login).await };
        self.after_login(api);
        if self.stations.is_empty() {
            self.set_error(
                "Connecté, mais aucune antenne n'est autorisée pour ce compte : demandez à la personne qui gère les comptes de vous accorder une station \
                 (administration web, page Comptes).",
                ConnectErrorPlace::Antenna,
            );
        } else {
            let opened = if resumed {
                "Session reprise sans mot de passe. "
            } else {
                "Connecté. "
            };
            self.set_status(format!(
                "{}{opened}{kept}Choisissez l'antenne et le mode, puis ouvrez l'antenne.",
                self.recovery_note()
            ));
        }
        self.recovery_codes_left.set(None);
    }

    pub(super) fn recovery_note(&self) -> String {
        self.recovery_codes_left
            .get()
            .map(|left| totp_guide::recovery_left(left) + " ")
            .unwrap_or_default()
    }

    /// Garde la session ouverte ; rend ce que « Rester connecté » n'a pas pu faire, vide quand tout va bien.
    async fn keep_session(&self, api: &Arc<ApiClient>, login: LoginResponse) -> &'static str {
        let (keeper, api, stay) = (self.keeper.clone(), api.clone(), self.stay_signed_in.get());
        let outcome = blocking(move || keeper.opened(&api, &login, stay)).await;
        match outcome.unwrap_or(KeepOutcome::NotWritten) {
            KeepOutcome::KeptUntilTokenEnds => {
                "Ce serveur, plus ancien, ne garde la session que tant que son jeton vit : un arrêt de plus de 12 heures redemandera le mot de passe. "
            }
            KeepOutcome::RefusedByServer => {
                "Ce serveur ne permet pas de rester connecté : le mot de passe sera redemandé au prochain démarrage. "
            }
            KeepOutcome::NotWritten => {
                "La session n'a pas pu être gardée sur ce poste : le mot de passe sera redemandé au prochain démarrage. "
            }
            _ => "",
        }
    }

    fn after_login(&self, api: &Arc<ApiClient>) {
        self.api.replace(Some(api.clone()));
        self.fill_stations(api.stations());
        // La derniere station ouverte sur ce poste, sinon la premiere de son ordre.
        let last = self.config.read(|c| c.last_station.clone()).unwrap_or_default();
        let station = self
            .find_station(|s| text::eq_ignore_case(&s.code, &last))
            .or_else(|| self.stations.get(0));
        self.selected_station.set(station);
        self.is_authenticated.set(true);
        self.user_changed.raise();
        self.config.update(|c| {
            c.server_url = base_of(api);
            c.last_user = api.user().map(|user| user.username);
            c.session_token = api.token();
        });
        self.save_config();
        // Le serveur vient de changer ou d'etre confirme : son flux dit tout de suite si une version du poste l'attend.
        self.check_updates();
    }

    // ---- reconnexion sur l'antenne ouverte

    /// Meme compte obligatoire : l'antenne ouverte, ses droits et son cartwall sont ceux de ce compte. Quand le serveur demande un code, il se saisit ici,
    /// antenne toujours ouverte.
    async fn reconnect_on(&self, live: Arc<ApiClient>) -> Outcome {
        let expected = live.user().map(|user| user.username).unwrap_or_default();
        if !expected.is_empty() && !text::eq_ignore_case(self.username.get().trim(), &expected) {
            self.set_error(
                format!("Ce poste est ouvert avec le compte « {expected} » : reconnectez-vous avec ce compte, ou fermez l'antenne pour en changer."),
                ConnectErrorPlace::Credentials,
            );
            return Ok(());
        }
        match self.send_password(&live).await {
            Ok(login) => {
                self.password.set("");
                self.complete_reconnect(&live, login).await;
                Ok(())
            }
            Err(Error::Api(required)) if required.is_second_factor_required() => self.begin_second_factor(live, &required).await,
            Err(error) => Err(self.or_incompatible(error)),
        }
    }

    /// Session rouverte sur le client de l'antenne : « Rester connecté » garde la nouvelle.
    pub(super) async fn complete_reconnect(&self, live: &Arc<ApiClient>, login: LoginResponse) {
        let kept = self.keep_session(live, login).await;
        self.config.update(|c| c.last_user = live.user().map(|user| user.username));
        self.config.remember_session_token(live.token().as_deref());
        self.save_config();
        self.set_status(format!("{}Session rouverte : télécommande reprise. {kept}", self.recovery_note()));
        self.recovery_codes_left.set(None);
        self.reconnected.raise(&());
    }

    // ---- adresse et chiffrement

    fn set_transport_notice(&self, text: impl Into<String>, warning: bool) {
        self.transport_notice.set(text);
        self.has_transport_warning.set(warning);
    }

    /// Client API sur l'adresse donnee. En http, si le serveur annonce TLS, retente en https en exigeant l'empreinte annoncee, enregistre la nouvelle adresse
    /// et l'ecrit ; port https injoignable : reste en http avec l'avertissement. Serveur injoignable ou ancien : le client http, la suite dira l'erreur reelle.
    async fn open(&self, address: Url) -> Outcome<Arc<ApiClient>> {
        let api = (self.api_factory)(address.clone());
        if address.scheme() != "http" {
            return Ok(api);
        }
        let client = api.clone();
        let Ok(health) = background(async move { client.health().await }).await else {
            return Ok(api);
        };
        let Some(tls) = health.tls else {
            self.set_transport_notice("", false);
            return Ok(api);
        };
        let secure_address = u16::try_from(tls.port).ok().and_then(|port| secured(&address, port));
        let Some(secure_address) = secure_address else { return Ok(api) };
        let secure = (self.api_factory)(secure_address.clone());
        if let (Some(certificates), Some(host)) = (secure.certificates(), secure_address.host_str()) {
            certificates.expect(host, tls.port as u16, &tls.fingerprint_sha256);
        }
        let client = secure.clone();
        match background(async move { client.health().await }).await {
            Ok(_) => {
                let url = secure_address.as_str().trim_end_matches('/').to_owned();
                self.config.update(|c| c.server_url.clone_from(&url));
                self.save_config();
                self.set_transport_notice(format!("Connexion chiffrée activée ({url})"), false);
                self.server_url.set(url);
                Ok(secure)
            }
            Err(Error::CertificateRejected(message)) => {
                self.set_transport_notice("", false);
                Err(ConnectFailure::Said(message, ConnectErrorPlace::Server))
            }
            Err(_) => {
                self.set_transport_notice(
                    format!(
                        "Connexion NON chiffrée : le serveur annonce TLS sur le port {} mais il est injoignable (pare-feu ?)",
                        tls.port
                    ),
                    true,
                );
                Ok(api)
            }
        }
    }

    // ---- choix et changement d'antenne

    pub(super) fn can_refresh_stations(&self) -> bool {
        !self.is_busy.get() && self.is_authenticated.get() && !self.is_reconnect()
    }

    /// Relit l'etat des stations sans changer la station choisie : une antenne qui demarre passe a « À L'ANTENNE ».
    pub(super) async fn refresh_stations(&self) {
        let Some(api) = self.api.borrow().clone() else { return };
        self.run(async {
            let selected = self.selected_station.get().map(|station| station.code.clone());
            let stations = background(async move { api.fetch_stations().await }).await?;
            self.fill_stations(stations);
            let station = self
                .find_station(|s| Some(&s.code) == selected.as_ref())
                .or_else(|| self.stations.get(0));
            self.selected_station.set(station);
            Ok(())
        })
        .await;
    }

    /// Client neuf pour changer d'antenne, sur le jeton de cette session : l'ancien appartient a la session qui va se fermer. Rend la raison si le serveur
    /// refuse ; rien n'a alors change, et l'antenne ouverte continue.
    pub async fn prepare_switch(&self, station: &StationSummaryDto, studio_local: bool) -> Result<ConnectionResult, String> {
        let (server_url, token) = self.config.read(|c| (c.server_url.clone(), c.session_token.clone()));
        let token = token.filter(|token| !token.is_empty()).ok_or(SESSION_EXPIRED)?;
        let address = Url::parse(&server_url).map_err(|_| self.explain(&ConnectFailure::Address).0)?;
        let api = self.open(address).await.map_err(|failure| match failure {
            ConnectFailure::Core(error) => error.to_string(),
            other => self.explain(&other).0,
        })?;
        let (client, live) = (api.clone(), self.api.borrow().clone());
        let resumed = background(async move {
            if !client.resume(&token).await? {
                return Ok(false);
            }
            // Meme session : son contrat et l'echeance du code suivent le client neuf, sinon le code n'est plus jamais redemande sur cette antenne.
            if let Some(live) = live {
                client.continue_session_of(&live);
            }
            TokenRenewer::renew_if_due(&client, DateTime::utc_now()).await
        });
        if !resumed.await.map_err(|error| error.to_string())? {
            return Err(SESSION_EXPIRED.to_owned());
        }
        if studio_local && !may_take_air(&api, &station.code) {
            return Err("Votre compte n'a pas le droit de prendre l'antenne en studio local sur cette station.".to_owned());
        }
        let target = api.stations().into_iter().find(|s| s.code == station.code);
        let target = target.ok_or_else(|| format!("La station {} n'est plus autorisée pour ce compte.", station.code))?;
        self.api.replace(Some(api.clone()));
        self.user_changed.raise();
        self.fill_stations(api.stations());
        self.selected_station.set(self.find_station(|s| s.code == target.code));
        self.studio_local.set(studio_local);
        self.config.update(|c| {
            c.last_station = Some(target.code.clone());
            c.air_mode = mode_name(studio_local);
            c.session_token = api.token();
        });
        self.save_config();
        Ok(self.result(api, target, studio_local))
    }

    fn result(&self, api: Arc<ApiClient>, station: StationSummaryDto, studio_local: bool) -> ConnectionResult {
        ConnectionResult {
            api,
            station,
            config: self.config.clone(),
            studio_local,
            keeper: self.keeper.clone(),
        }
    }

    pub(super) fn can_connect(&self) -> bool {
        !self.is_busy.get() && self.is_authenticated.get() && self.selected_station.with(Option::is_some)
    }

    pub(super) fn connect(&self) {
        let Some((api, station)) = self.api.borrow().clone().zip(self.selected_station.get()) else {
            return;
        };
        let studio_local = self.studio_local.get();
        if studio_local && !may_take_air(&api, &station.code) {
            self.set_error(
                "Votre compte n'a pas le droit de prendre l'antenne en studio local sur cette station : choisissez Télécommande.",
                ConnectErrorPlace::Antenna,
            );
            return;
        }
        self.config.update(|c| {
            c.last_station = Some(station.code.clone());
            c.air_mode = mode_name(studio_local);
        });
        self.save_config();
        let result = self.result(api, station.dto().clone(), studio_local);
        self.connected.raise(&result);
    }

    // ---- deconnexion

    /// « Changer de compte », avant d'ouvrir une antenne : la session se termine sur le serveur (au mieux) et plus rien n'est garde sur ce poste.
    pub(super) async fn logout(&self) {
        let api = self.api.take();
        let renewal = self.keeper.renewal_token();
        self.forget_kept().await;
        if let Some(api) = api {
            let ended = background(async move { Ok(api.logout(renewal.as_deref()).await) }).await;
            if !matches!(ended, Ok(true)) {
                tracing::info!("Fin de session non confirmée par le serveur");
            }
        }
        self.signed_out("Déconnecté.").await;
    }

    /// La session vient de se terminer : rien de garde, l'ecran revient au compte et au mot de passe.
    pub async fn signed_out(&self, status: &str) {
        self.forget_kept().await;
        self.api.replace(None);
        self.config.update(|c| c.session_token = None);
        self.cancel_second_factor();
        self.is_authenticated.set(false);
        self.stations.clear();
        self.password.set("");
        self.save_config();
        self.user_changed.raise();
        self.set_status(status);
    }
}

/// Ce que dit le serveur d'un refus.
pub(super) fn reason_of(refused: &radio_client_core::ApiError) -> String {
    let detail = refused.error.as_ref().and_then(|e| e.detail.clone());
    detail.unwrap_or_else(|| refused.to_string())
}

fn may_take_air(api: &ApiClient, station: &str) -> bool {
    api.user()
        .is_some_and(|user| user.access().can(perm::ANTENNE_STUDIO, Some(station)))
}

/// La meme adresse en https. `Url` refuse de changer de port par defaut a la volee : l'adresse se reecrit.
fn secured(address: &Url, port: u16) -> Option<Url> {
    let host = address.host_str()?;
    Url::parse(&format!("https://{host}:{port}{}", address.path())).ok()
}

/// Nom d'hote comme `Uri.Host` : une adresse IPv6 garde ses crochets.
fn host_of(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    Some(if host.parse::<Ipv6Addr>().is_ok() {
        format!("[{host}]")
    } else {
        host.to_owned()
    })
}
