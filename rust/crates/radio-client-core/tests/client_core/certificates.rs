//! Politique de certificat du poste (TOFU, ADR-0039), seule puis dans de vraies poignées de main TLS locales.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use radio_automation::ManualClock;
use radio_client_core::Error;
use radio_client_core::api::api_client::ApiClient;
use radio_client_core::api::server_certificate_policy::ServerCertificatePolicy;
use radio_client_core::api::web_socket::WebSocket;
use radio_client_core::client_config::{ClientConfig, SharedConfig};
use radio_contracts::{DateTime, StationSummaryDto};
use rcgen::{CertificateParams, DnType, KeyPair};
use rustls_pki_types::PrivateKeyDer;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::{ServerConfig, SupportedProtocolVersion, version};
use url::Url;

fn now() -> DateTime {
    DateTime::utc(2026, 9, 25, 9, 30, 0)
}

struct Identity {
    der: Vec<u8>,
    key: KeyPair,
}

fn certificate(name: &str) -> Identity {
    let mut params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    params.distinguished_name.push(DnType::CommonName, name);
    let key = KeyPair::generate().unwrap();
    let der = params.self_signed(&key).unwrap().der().to_vec();
    Identity { der, key }
}

struct Bench {
    policy: Arc<ServerCertificatePolicy>,
    config: SharedConfig,
    notices: Arc<Mutex<Vec<String>>>,
    persisted: Arc<AtomicUsize>,
}

fn bench() -> Bench {
    let config = SharedConfig::new(ClientConfig::new());
    let persisted = Arc::new(AtomicUsize::new(0));
    let count = persisted.clone();
    let persist = move || {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    };
    let policy = ServerCertificatePolicy::with(&config, persist, Arc::new(ManualClock::new(now())));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let seen = notices.clone();
    policy.notice().subscribe(move |n: &str| seen.lock().unwrap().push(n.to_owned()));
    Bench {
        policy: Arc::new(policy),
        config,
        notices,
        persisted,
    }
}

impl Bench {
    fn persisted(&self) -> usize {
        self.persisted.load(Ordering::SeqCst)
    }

    fn pins(&self) -> usize {
        self.config.read(|c| c.trusted_servers.len())
    }

    fn pin(&self, port: u16) -> Option<String> {
        self.config
            .read(|c| c.find_trusted_server("serveur", port).map(|t| t.fingerprint_sha256.clone()))
    }
}

#[test]
fn first_contact_is_recorded_same_certificate_accepted_and_a_changed_one_refused_with_the_exact_message() {
    let b = bench();
    let (a, other) = (certificate("serveur").der, certificate("serveur").der);
    let (fp_a, fp_b) = (
        ServerCertificatePolicy::fingerprint(&a),
        ServerCertificatePolicy::fingerprint(&other),
    );
    assert!(ClientConfig::is_fingerprint(&fp_a), "{fp_a}");

    assert!(b.policy.validate("Serveur", 8443, Some(&a), false), "premier contact");
    let pinned = b.config.read(|c| c.trusted_servers.clone());
    assert_eq!(pinned.len(), 1);
    assert_eq!((pinned[0].host.as_str(), pinned[0].port), ("serveur", 8443), "hôte en minuscules");
    assert_eq!((&pinned[0].fingerprint_sha256, pinned[0].first_seen_utc), (&fp_a, now()));
    assert_eq!(b.persisted(), 1, "écrit dans client.json tout de suite");
    assert_eq!(
        *b.notices.lock().unwrap(),
        [format!("Nouveau serveur : empreinte {fp_a} enregistrée pour Serveur:8443.")]
    );
    assert_eq!(b.policy.presented_fingerprint("serveur", 8443).as_ref(), Some(&fp_a));

    assert!(
        b.policy.validate("serveur", 8443, Some(&a), false),
        "même empreinte, quelles que soient les erreurs de chaîne"
    );
    assert_eq!(b.persisted(), 1);
    assert_eq!(b.notices.lock().unwrap().len(), 1, "pas de nouvel avis");
    assert_eq!(b.policy.last_refusal("serveur", 8443), None);

    assert!(!b.policy.validate("serveur", 8443, Some(&other), false), "certificat changé");
    let expected = format!(
        "Le certificat du serveur a changé (empreinte SHA-256 reçue {fp_b}, attendue {fp_a}). Si le serveur a été réinstallé ou son certificat renouvelé, oubliez l'empreinte dans Paramètres › Serveur."
    );
    assert_eq!(b.policy.last_refusal("SERVEUR", 8443).as_ref(), Some(&expected));
    assert_eq!(b.policy.last_refusal_message(), Some(expected));
    assert_eq!(b.pin(8443), Some(fp_a), "un refus n'écrase jamais l'empreinte");
    assert_eq!(b.persisted(), 1);

    // Le même serveur sur un autre port est un autre premier contact ; le bon certificat efface le refus.
    assert!(b.policy.validate("serveur", 8444, Some(&other), false));
    assert_eq!(b.pins(), 2);
    assert!(b.policy.validate("serveur", 8443, Some(&a), false));
    assert_eq!(b.policy.last_refusal("serveur", 8443), None);
    assert_eq!(b.policy.last_refusal_message(), None);

    // « Oublier l'empreinte » : le certificat changé devient un premier contact.
    assert!(b.config.update(|c| c.forget_trusted_server("serveur", 8443)));
    assert!(b.policy.validate("serveur", 8443, Some(&other), false));
    assert_eq!(b.pin(8443), Some(fp_b));
}

#[test]
fn a_valid_chain_is_accepted_without_pinning_and_a_missing_certificate_is_refused() {
    let b = bench();
    assert!(
        b.policy
            .validate("radio.example.org", 443, Some(&certificate("autorite").der), true)
    );
    assert_eq!((b.pins(), b.persisted()), (0, 0), "une autorité publique n'a pas besoin d'épingle");
    assert!(b.notices.lock().unwrap().is_empty());
    assert!(!b.policy.validate("serveur", 8443, None, false));
    assert_eq!(
        b.policy.last_refusal("serveur", 8443).as_deref(),
        Some("Le serveur serveur:8443 n'a présenté aucun certificat : connexion refusée.")
    );
}

#[test]
fn the_fingerprint_announced_by_health_must_be_the_one_presented() {
    let b = bench();
    let (a, other) = (certificate("serveur").der, certificate("intrus").der);
    let (fp_a, fp_b) = (
        ServerCertificatePolicy::fingerprint(&a),
        ServerCertificatePolicy::fingerprint(&other),
    );
    b.policy.expect("serveur", 8443, &fp_a);
    assert!(
        !b.policy.validate("serveur", 8443, Some(&other), false),
        "ce n'est pas le certificat annoncé"
    );
    let expected = format!(
        "Le certificat présenté par serveur:8443 (empreinte SHA-256 {fp_b}) n'est pas celui que le serveur annonce ({fp_a}) : connexion refusée."
    );
    assert_eq!(b.policy.last_refusal("serveur", 8443), Some(expected));
    assert_eq!(b.pins(), 0, "rien n'est épinglé sur un refus");

    // L'annonce a été consommée : sans nouvelle annonce, la règle TOFU ordinaire reprend (premier contact).
    assert!(b.policy.validate("serveur", 8443, Some(&other), false));
    b.config.update(|c| c.forget_trusted_server("serveur", 8443));

    b.policy.expect("serveur", 8443, &fp_a.to_lowercase().replace(':', ""));
    assert!(
        b.policy.validate("serveur", 8443, Some(&a), false),
        "annonce normalisée, même empreinte"
    );
    assert_eq!(b.pin(8443), Some(fp_a));
}

/// Serveur https local, une réponse « [] » par connexion : chaque connexion est une nouvelle poignée de main.
async fn https(identity: &Identity, versions: &[&'static SupportedProtocolVersion]) -> u16 {
    #[expect(deprecated, reason = "le même fournisseur que le poste")]
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let key = PrivateKeyDer::try_from(identity.key.serialize_der()).unwrap();
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![identity.der.clone().into()], key)
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let mut tls = acceptor.accept(socket).await.ok()?;
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(tls.read_u8().await.ok()?);
                }
                let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n[]";
                tls.write_all(answer).await.ok()?;
                tls.shutdown().await.ok()
            });
        }
    });
    port
}

/// Du test C# du même nom : le rappel posé sur HttpClientHandler et ClientWebSocket devient ici une vraie poignée de main, en HTTP et en WebSocket.
#[tokio::test(flavor = "multi_thread")]
async fn http_handler_and_websocket_callback_are_wired_to_the_policy() {
    for versions in [&[&version::TLS13][..], &[&version::TLS12][..]] {
        let b = bench();
        let (first, second) = (certificate("serveur"), certificate("autre"));
        let port = https(&first, versions).await;
        let url = Url::parse(&format!("https://localhost:{port}/")).unwrap();
        let api = ApiClient::new(url.clone(), Some(b.policy.clone()));
        let read = || api.get::<Vec<StationSummaryDto>>("/api/health");
        read().await.unwrap();
        let pinned = b
            .config
            .read(|c| c.find_trusted_server("localhost", port).unwrap().fingerprint_sha256.clone());
        assert_eq!(
            pinned,
            ServerCertificatePolicy::fingerprint(&first.der),
            "la liaison HTTP passe par la politique"
        );
        read().await.unwrap();

        // Le certificat du serveur change : HTTP et WebSocket le refusent, avec le message de la politique.
        b.config
            .update(|c| c.trust("localhost", port, &ServerCertificatePolicy::fingerprint(&second.der), now()));
        match read().await {
            Err(Error::CertificateRejected(message)) => assert!(message.starts_with("Le certificat du serveur a changé"), "{message}"),
            other => panic!("{other:?}"),
        }
        let socket = Url::parse(&format!("wss://localhost:{port}/ws")).unwrap();
        assert!(WebSocket::connect(&socket, Some(b.policy.clone())).await.is_err());
        assert!(
            b.policy
                .last_refusal("localhost", port)
                .unwrap()
                .starts_with("Le certificat du serveur a changé")
        );

        // Sans politique : un certificat que le système ne connaît pas est refusé.
        let plain = ApiClient::new(url, None);
        match plain.get::<Vec<StationSummaryDto>>("/api/health").await {
            Err(Error::Http(message)) => assert_eq!(message, "The SSL connection could not be established, see inner exception."),
            other => panic!("{other:?}"),
        }
    }
}

/// Du test C# du même nom : le rappel de certificat est celui de l'ApiClient, que le WebSocket réutilise.
#[tokio::test]
async fn station_link_socket_is_wss_with_the_certificate_callback_in_https_and_plain_ws_in_http() {
    let secure = ApiClient::new(Url::parse("https://serveur:8443").unwrap(), Some(bench().policy));
    assert!(secure.is_encrypted());
    let url = secure.web_socket_url("RADIO1").unwrap();
    assert_eq!((url.scheme(), url.host_str(), url.port()), ("wss", Some("serveur"), Some(8443)));
    assert!(secure.certificates().is_some(), "la politique TOFU s'applique au WebSocket");
    let plain = ApiClient::new(Url::parse("http://serveur:8080").unwrap(), None);
    assert!(!plain.is_encrypted());
    assert_eq!(plain.web_socket_url("RADIO1").unwrap().scheme(), "ws");
    assert!(plain.certificates().is_none());
}
