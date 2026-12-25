//! L'ecran de connexion : comptes, station memorisee, contrat refuse, reprise de session, bascule http vers https (sante qui annonce TLS, empreinte concordante ou
//! non, port https injoignable).

use std::{cell::RefCell, rc::Rc, sync::Arc};

use radio_client_core::{
    Error, SharedConfig,
    api::{server_certificate_policy::ServerCertificatePolicy, transport::HttpResponse},
};
use radio_client_presentation::{
    abstractions::flush_disk,
    services::client_version,
    view_models::{ConnectErrorPlace, ConnectModeOption, ConnectViewModel, ConnectionResult},
};
use radio_contracts::{
    DateTime, HealthTlsDto, LoginRequest, LoginResponse, ServerHealthDto, ServerInfoDto, StationSummaryDto, UserDto, UserRole,
    contract_version,
};
use url::Url;

use super::{
    fake_api::{Answer, ok, with_status},
    harness::{Scratch, wait},
    site::{Ask, Server, Site, enabled, keep, press, refusal, run, token, web},
};

struct Office {
    contract: String,
    /// Bloc tls annonce par /api/health ; absent : serveur sans TLS, ou ancien.
    tls: Option<HealthTlsDto>,
    /// Certificat que presente la couche TLS simulee sur les requetes https, soumis a la politique du poste.
    certificate: Option<(&'static [u8], Arc<ServerCertificatePolicy>)>,
    https_reachable: bool,
    reachable: bool,
}

fn account(name: &str, stations: &[&str]) -> UserDto {
    UserDto {
        id: 1,
        username: name.to_owned(),
        display_name: "Julie".to_owned(),
        role: UserRole::Host,
        is_enabled: true,
        allowed_stations: stations.iter().map(|s| (*s).to_owned()).collect(),
        ..UserDto::default()
    }
}

fn stations() -> [StationSummaryDto; 2] {
    [(1, "RADIO1", "Ma Radio", 1200), (2, "RADIO2", "Radio 2", 800)].map(|(id, code, name, media_count)| StationSummaryDto {
        id,
        code: code.to_owned(),
        name: name.to_owned(),
        time_zone: "Europe/Paris".to_owned(),
        is_enabled: true,
        media_count,
        ..StationSummaryDto::default()
    })
}

impl Site for Office {
    fn answer(&mut self, ask: &Ask) -> Option<Answer> {
        if !self.reachable {
            return Some(Err(Error::Http("connexion refusée".to_owned())));
        }
        if ask.url.scheme() == "https" {
            if !self.https_reachable {
                return Some(Err(Error::Http(format!("Connexion refusée par {}", ask.server()))));
            }
            let (host, port) = (ask.url.host_str().unwrap(), ask.url.port_or_known_default().unwrap());
            if let Some((certificate, policy)) = &self.certificate
                && !policy.validate(host, port, Some(certificate), false)
            {
                return Some(Err(Error::CertificateRejected(policy.last_refusal(host, port).unwrap())));
            }
        }
        if ask.path() == "/api/health" {
            return ok(&ServerHealthDto {
                status: "Ok".to_owned(),
                uptime_seconds: 120,
                station: Some("RADIO1".to_owned()),
                air_state: Some("OnAir".to_owned()),
                tls: self.tls.clone(),
                ..ServerHealthDto::default()
            });
        }
        let major = |contract: &str| contract.split('.').next().unwrap().to_owned();
        let Some(contract) = &ask.contract else {
            return refusal(400, "En-tete X-Radio-Contract manquant", None, None);
        };
        if major(contract) != major(&self.contract) {
            return with_status(
                426,
                &radio_contracts::ApiErrorDto {
                    error: "Version de contrat incompatible".to_owned(),
                    server_contract: Some(self.contract.clone()),
                    ..Default::default()
                },
            );
        }
        match ask.path() {
            "/api/version" => ok(&ServerInfoDto {
                version: "1.0-test".to_owned(),
                contract: self.contract.clone(),
                ..ServerInfoDto::default()
            }),
            "/api/auth/login" => {
                let login: LoginRequest = ask.read();
                if login.password != "secret" {
                    return refusal(401, "Identifiants invalides", None, None);
                }
                ok(&LoginResponse {
                    token: format!("jeton-{}", login.username),
                    expires_utc: DateTime::utc_now().add_ms(12 * 3_600_000),
                    user: account(&login.username, &["RADIO1", "RADIO2"]),
                    stations: stations().to_vec(),
                    server_contract: self.contract.clone(),
                    server_version: "1.0-test".to_owned(),
                    ..LoginResponse::default()
                })
            }
            "/api/auth/me" if ask.bearer.as_deref() == Some("jeton-julie") => {
                let me = format!(
                    r#"{{"user":{},"stations":{}}}"#,
                    web(&account("julie", &["RADIO1"])),
                    web(&stations()[..1].to_vec())
                );
                Some(Ok(HttpResponse::json(200, me)))
            }
            "/api/auth/me" => refusal(401, "Session expiree", None, None),
            _ => refusal(404, "Inconnu", None, None),
        }
    }
}

struct Bench {
    scratch: Scratch,
    config: SharedConfig,
    server: Arc<Server<Office>>,
    policy: Option<Arc<ServerCertificatePolicy>>,
}

impl Bench {
    fn new() -> Self {
        let scratch = Scratch::new();
        Self {
            config: scratch.config(),
            scratch,
            server: Server::new(Office {
                contract: contract_version::full(),
                tls: None,
                certificate: None,
                https_reachable: true,
                reachable: true,
            }),
            policy: None,
        }
    }

    /// Serveur qui annonce TLS sur 8443 avec un certificat auto-signe, et poste dote de sa politique de certificat.
    fn tls(certificate: &'static [u8]) -> Self {
        let mut bench = Self::new();
        bench.present(certificate);
        bench
    }

    fn present(&mut self, certificate: &'static [u8]) {
        let policy = Arc::new(ServerCertificatePolicy::new(&self.config));
        let mut site = self.server.site();
        site.certificate = Some((certificate, policy.clone()));
        site.tls = Some(HealthTlsDto {
            port: 8443,
            fingerprint_sha256: ServerCertificatePolicy::fingerprint(certificate),
            self_signed: true,
        });
        drop(site);
        self.policy = Some(policy);
    }

    fn screen(&self) -> Rc<ConnectViewModel> {
        self.server.screen(&self.config, self.policy.clone())
    }

    fn filled(&self, server: &str, password: &str) -> Rc<ConnectViewModel> {
        let vm = self.screen();
        vm.server_url.set(server);
        vm.username.set("julie");
        vm.password.set(password);
        vm
    }

    fn server_url(&self) -> String {
        self.config.read(|c| c.server_url.clone())
    }

    fn pins(&self) -> Vec<(String, i32, String)> {
        let pins = |c: &radio_client_core::ClientConfig| {
            c.trusted_servers
                .iter()
                .map(|t| (t.host.clone(), t.port, t.fingerprint_sha256.clone()))
                .collect()
        };
        self.config.read(pins)
    }

    fn servers(&self) -> Vec<String> {
        self.server.asks().iter().map(Ask::server).collect()
    }
}

fn no_error(vm: &ConnectViewModel) {
    assert!(!vm.has_error.get(), "{}", vm.status.get());
}

fn codes(vm: &ConnectViewModel) -> Vec<String> {
    vm.stations().to_vec().iter().map(|s| s.code.clone()).collect()
}

const CLEAR: &str = "http://serveur:8080";
const SECURE: &str = "https://serveur:8443";

// ---- bascule http vers https (ADR-0039)

#[test]
fn http_address_switches_to_https_when_health_announces_tls_and_the_presented_fingerprint_matches() {
    let mut bench = Bench::tls(b"serveur");
    let fingerprint = ServerCertificatePolicy::fingerprint(b"serveur");
    let vm = bench.filled(CLEAR, "secret");
    assert!(!vm.is_encrypted());
    assert_eq!(vm.transport_label(), "Non chiffré");

    run(&vm.login_command);

    no_error(&vm);
    assert!(vm.is_authenticated.get());
    assert_eq!(bench.server_url(), SECURE, "l'adresse enregistree suit la bascule");
    assert_eq!(vm.server_url.get(), SECURE);
    assert!(vm.is_encrypted());
    assert_eq!(vm.transport_label(), "Chiffré");
    assert_eq!(vm.transport_notice.get(), "Connexion chiffrée activée (https://serveur:8443)");
    assert!(!vm.has_transport_warning.get());
    let notice = vm.certificate_notice.get();
    assert!(
        notice.starts_with(&format!("Nouveau serveur : empreinte {fingerprint}")),
        "{notice}"
    );
    assert_eq!(bench.pins(), [("serveur".to_owned(), 8443, fingerprint)]);
    let updates = bench.config.read(|c| c.effective_update_url());
    assert_eq!(
        updates.as_deref(),
        Some("https://serveur:8443/updates/"),
        "le flux de mise a jour derive suit"
    );
    let servers = bench.servers();
    assert!(servers.iter().any(|s| s == CLEAR));
    assert_eq!(servers.last().unwrap(), SECURE, "la connexion se fait sur la nouvelle adresse");
    assert!(
        vm.transport_detail().starts_with("https : certificat du serveur enregistré le "),
        "{}",
        vm.transport_detail()
    );

    // La session suivante part directement en https : plus de bascule, le certificat epingle est accepte tel quel.
    bench.server = Bench::new().server;
    bench.present(b"serveur");
    let again = bench.screen();
    assert_eq!(again.server_url.get(), SECURE);
    again.username.set("julie");
    again.password.set("secret");
    run(&again.login_command);
    no_error(&again);
    assert!(bench.servers().iter().all(|s| s == SECURE));
    assert_eq!(again.transport_notice.get(), "");
}

#[test]
fn announced_fingerprint_that_does_not_match_the_presented_certificate_refuses_the_switch() {
    let bench = Bench::tls(b"serveur");
    bench.server.site().tls.as_mut().unwrap().fingerprint_sha256 = ServerCertificatePolicy::fingerprint(b"intrus");
    let vm = bench.filled(CLEAR, "secret");

    run(&vm.login_command);

    assert!(!vm.is_authenticated.get());
    assert!(vm.has_error.get());
    let status = vm.status.get();
    assert!(
        status.contains("n'est pas celui que le serveur annonce") && status.contains("connexion refusée"),
        "{status}"
    );
    assert_eq!(bench.server_url(), "", "rien n'est enregistre");
    assert_eq!(vm.server_url.get(), CLEAR);
    assert_eq!(bench.pins(), [], "rien n'est epingle sur un refus");
    assert_eq!(vm.transport_notice.get(), "");
}

#[test]
fn unreachable_https_port_keeps_http_and_says_so() {
    let bench = Bench::tls(b"serveur");
    bench.server.site().https_reachable = false;
    let vm = bench.filled(CLEAR, "secret");

    run(&vm.login_command);

    no_error(&vm);
    assert!(vm.is_authenticated.get(), "la connexion en clair aboutit");
    assert_eq!(bench.server_url(), CLEAR);
    assert!(!vm.is_encrypted());
    assert_eq!(vm.transport_label(), "Non chiffré");
    assert_eq!(
        vm.transport_notice.get(),
        "Connexion NON chiffrée : le serveur annonce TLS sur le port 8443 mais il est injoignable (pare-feu ?)"
    );
    assert!(vm.has_transport_warning.get());
    assert_eq!(bench.pins(), []);
    assert_eq!(bench.servers().last().unwrap(), CLEAR);
}

#[test]
fn changed_certificate_on_a_pinned_https_server_is_refused_with_the_operator_message() {
    let bench = Bench::tls(b"serveur");
    let stale = ["11"; 32].join(":");
    bench.config.update(|c| {
        c.server_url = SECURE.to_owned();
        c.trust("serveur", 8443, &stale, DateTime::utc_now());
    });
    let vm = bench.filled(SECURE, "secret");

    run(&vm.login_command);

    assert!(!vm.is_authenticated.get());
    assert!(vm.has_error.get());
    let received = ServerCertificatePolicy::fingerprint(b"serveur");
    assert_eq!(
        vm.status.get(),
        format!(
            "Le certificat du serveur a changé (empreinte SHA-256 reçue {received}, attendue {stale}). Si le serveur a été réinstallé ou son certificat \
             renouvelé, oubliez l'empreinte dans Paramètres › Serveur."
        )
    );
    assert_eq!(bench.pins(), [("serveur".to_owned(), 8443, stale)]);
}

/// Le rappel de certificat du WebSocket est celui de l'`ApiClient` : l'essai sur une vraie poignee de main est dans `radio-client-core`.
#[test]
fn station_link_socket_is_wss_with_the_certificate_callback_in_https_and_plain_ws_in_http() {
    let bench = Bench::tls(b"serveur");
    let secure = bench.server.client(Url::parse(SECURE).unwrap(), bench.policy.clone());
    assert!(secure.is_encrypted());
    let url = secure.web_socket_url("RADIO1").unwrap();
    assert_eq!((url.scheme(), url.host_str(), url.port()), ("wss", Some("serveur"), Some(8443)));
    assert!(secure.certificates().is_some(), "la politique TOFU s'applique au WebSocket");

    let plain = bench.server.client(Url::parse(CLEAR).unwrap(), None);
    assert!(!plain.is_encrypted());
    assert_eq!(plain.web_socket_url("RADIO1").unwrap().scheme(), "ws");
    assert!(plain.certificates().is_none());
}

// ---- compte et station

#[test]
fn login_lists_allowed_stations_and_remembers_server_user_and_token_but_never_the_password() {
    let bench = Bench::new();
    let vm = bench.screen();
    assert!(!enabled(&vm.login_command), "rien de saisi");
    vm.server_url.set(CLEAR);
    vm.username.set("julie");
    vm.password.set("secret");
    assert!(enabled(&vm.login_command));

    run(&vm.login_command);

    no_error(&vm);
    assert!(vm.is_authenticated.get());
    assert_eq!(codes(&vm), ["RADIO1", "RADIO2"]);
    assert_eq!(vm.selected_station.get().unwrap().code, "RADIO1");
    assert!(vm.user_label().contains("Julie") && !vm.user_label().contains("animateur"));
    assert!(vm.server_info.get().contains("1.0-test"));
    assert_eq!(vm.password.get(), "", "le mot de passe est oublie des la reponse");
    assert_eq!(token(&bench.config).as_deref(), Some("jeton-julie"));
    assert_eq!(bench.config.read(|c| c.last_user.clone()).as_deref(), Some("julie"));
    assert_eq!(bench.server_url(), CLEAR);
    flush_disk();
    let written = std::fs::read_to_string(bench.scratch.dir().join("client.json")).unwrap();
    assert!(!written.contains("secret"));
    assert!(
        !written.contains("jeton-julie"),
        "le jeton ne s'écrit plus jamais en clair (contrat 1.23)"
    );
    assert_eq!(bench.server.asks().last().unwrap().contract, Some(contract_version::full()));
}

#[test]
fn wrong_password_is_reported_in_french_and_keeps_the_form() {
    let vm = Bench::new().filled(CLEAR, "faux");
    run(&vm.login_command);
    assert!(!vm.is_authenticated.get());
    assert!(vm.has_error.get());
    assert!(vm.status.get().contains("Identifiants invalides"));
}

fn next_contract() -> String {
    format!("{}.0", contract_version::MAJOR + 1)
}

#[test]
fn contract_mismatch_tells_the_operator_to_update_the_client() {
    let bench = Bench::new();
    bench.server.site().contract = next_contract();
    let vm = bench.filled(CLEAR, "secret");
    run(&vm.login_command);
    assert!(!vm.is_authenticated.get());
    assert!(vm.has_error.get());
    let status = vm.status.get();
    assert!(status.contains("pas compatible") && status.contains("Mettez à jour"), "{status}");
}

#[test]
fn connect_picks_the_remembered_station_and_refuses_studio_local_to_observers_only() {
    let bench = Bench::new();
    bench.config.update(|c| {
        c.last_station = Some("RADIO2".to_owned());
        c.air_mode = "StudioLocal".to_owned();
    });
    let vm = bench.filled(CLEAR, "secret");
    run(&vm.login_command);
    assert_eq!(
        vm.selected_station.get().unwrap().code,
        "RADIO2",
        "la derniere antenne est proposee par defaut"
    );
    assert!(vm.studio_local.get());

    let result: Rc<RefCell<Option<ConnectionResult>>> = Rc::default();
    let store = result.clone();
    vm.connected
        .subscribe(move |r| {
            store.replace(Some(r.clone()));
        })
        .forever();
    press(&vm.connect_command);
    let result = result.take().unwrap();
    assert_eq!(result.station.code, "RADIO2");
    assert!(result.studio_local, "julie est animatrice");
    assert_eq!(bench.config.read(|c| c.last_station.clone()).as_deref(), Some("RADIO2"));
}

#[test]
fn resume_uses_the_stored_token_and_falls_back_to_the_password_when_expired() {
    let resumed = |bearer: &str| {
        let bench = Bench::new();
        bench.config.update(|c| {
            c.server_url = CLEAR.to_owned();
            c.last_user = Some("julie".to_owned());
        });
        keep(&bench.config, bearer);
        let vm = bench.screen();
        let screen = vm.clone();
        wait(async move { screen.try_resume().await });
        (bench, vm)
    };
    let (bench, vm) = resumed("jeton-julie");
    assert!(vm.is_authenticated.get());
    assert_eq!(codes(&vm), ["RADIO1"]);
    let paths = bench.server.paths();
    assert!(
        paths.iter().any(|p| p == "/api/auth/me") && !paths.iter().any(|p| p.contains("login")),
        "{paths:?}"
    );

    let (_bench, vm) = resumed("perime");
    assert!(!vm.is_authenticated.get());
    assert!(!vm.has_error.get(), "une session expiree n'est pas une erreur");
    assert!(vm.status.get().contains("expirée"));
    assert_eq!(vm.username.get(), "julie", "le compte est pre-rempli");
}

// ---- un parcours, des erreurs utiles sous leur champ

#[test]
fn errors_say_what_to_do_and_go_under_the_field_they_concern() {
    let bench = Bench::new();
    let vm = bench.filled(CLEAR, "faux");
    run(&vm.login_command);
    assert_eq!(vm.error_place.get(), ConnectErrorPlace::Credentials);
    assert!(vm.show_login_error());
    assert!(!vm.show_server_error());
    assert_eq!(
        vm.status.get(),
        "Identifiants invalides : vérifiez le compte et le mot de passe (un compte désactivé est refusé aussi)."
    );
    assert_eq!(vm.info_text(), "", "une erreur n'est pas une information");

    bench.server.site().contract = next_contract();
    vm.password.set("secret");
    run(&vm.login_command);
    assert_eq!(
        vm.error_place.get(),
        ConnectErrorPlace::Server,
        "une version incompatible concerne le serveur"
    );
    assert!(vm.show_server_error());
    assert!(!vm.status.get().contains("contrat"), "jamais de numero de contrat a l'ecran");
    assert!(vm.status.get().contains("téléchargez sa dernière version"));

    bench.server.site().reachable = false;
    let offline = bench.filled("http://studio:8080", "secret");
    run(&offline.login_command);
    assert_eq!(offline.error_place.get(), ConnectErrorPlace::Server);
    let status = offline.status.get();
    assert!(status.starts_with("Serveur injoignable : studio:8080 ne répond pas"), "{status}");
    assert!(status.ends_with("Vérifiez l'adresse, le réseau ou le pare-feu."), "{status}");
}

#[test]
fn one_green_action_changes_its_label_and_the_mode_is_written_in_full() {
    let bench = Bench::new();
    let vm = bench.filled(CLEAR, "secret");
    assert_eq!(vm.server_info.get(), "");
    let own = format!("Ce poste : version {}", client_version::current());
    assert_eq!(vm.version_line(), own);
    run(&vm.login_command);
    assert!(vm.is_authenticated.get());
    assert_eq!(vm.version_line(), format!("{own} · serveur 1.0-test"));
    assert_eq!(vm.connect_label(), "Ouvrir l'antenne RADIO1");
    let second = vm.stations().get(1).filter(|s| s.code == "RADIO2");
    assert!(second.is_some());
    vm.selected_station.set(second);
    assert_eq!(vm.connect_label(), "Ouvrir l'antenne RADIO2");
    assert!(vm.info_text().starts_with("Connecté."));

    let modes = ConnectModeOption::all();
    assert_eq!(modes.each_ref().map(|m| m.title), ["Télécommande", "Studio local"]);
    assert!(!vm.selected_mode().studio_local);
    vm.set_selected_mode(Some(modes[1].clone()));
    assert!(vm.studio_local.get(), "la carte « Studio local » pilote le mode");
    vm.studio_local.set(false);
    assert_eq!(vm.selected_mode(), modes[0]);
}
