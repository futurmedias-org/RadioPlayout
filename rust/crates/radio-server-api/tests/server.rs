//! Le serveur lui-meme : ecouteurs, certificats, sondes, mandataires, decisions d'acces, limites. Portage de `Api/LoginThrottleTests.cs`,
//! `Api/ServerCertificatesTests.cs`, `Api/KubernetesApiTests.cs`, et de ce qui concerne l'identite dans `Api/TlsApiServerTests.cs`, `Api/ApiServerTests.cs`,
//! `Admin/AdminWebTests.cs` et `Security/RouteDecisionTests.cs`.

mod common;

use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::TimeDelta;
use common::{Http, TempDir, TestClock, TestDatabase, account, audit, context, logs, options, port, port_of, wire};
use http_body_util::BodyExt;
use hyper_util::rt::{TokioExecutor, TokioIo};
use radio_contracts::{ServerHealthDto, UserRole, contract_version, perm, permission_catalog};
use radio_server_api::admin::{AdminAssets, PageDecision};
use radio_server_api::http::{Ctx, Routes, TrustedProxies, body, text_reply};
use radio_server_api::oidc::{OidcClient, OidcOptions};
use radio_server_api::security::{
    LoginThrottle, LoginThrottleOptions, RouteDecision, ServerCertificates, TlsCommands, TlsMaterial, UserService,
};
use radio_server_api::{ApiOptions, ApiServer};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use x509_parser::extensions::GeneralName;
use x509_parser::prelude::{FromDer, X509Certificate};

async fn start(base: &TestDatabase, options: ApiOptions) -> ApiServer {
    ApiServer::start(options, context(&base.db)).await.unwrap()
}

// ------------------------------------------------------------------ limitation des essais

fn throttle(per_account: usize, per_address: usize) -> (LoginThrottle, TestClock) {
    let clock = TestClock::at("2026-10-31T12:00:00Z");
    let options = LoginThrottleOptions {
        max_failures_per_account: per_account,
        max_failures_per_address: per_address,
        window: TimeDelta::minutes(15),
        lock_for: TimeDelta::minutes(10),
    };
    (LoginThrottle::with_clock(options, clock.clock()), clock)
}

#[test]
fn an_account_is_locked_from_one_address_after_too_many_failures_then_released() {
    let (t, clock) = throttle(3, 5);
    let here = Some("10.0.0.1");
    assert_eq!(t.retry_after(here, "admin"), None);
    assert!(!t.failure(here, "admin"));
    assert!(!t.failure(here, "Admin"));
    assert!(t.failure(here, "admin "), "troisieme echec, casse et espaces ignores");
    assert_eq!(t.retry_after(here, "admin"), Some(TimeDelta::minutes(10)));
    assert_eq!(
        t.retry_after(Some("10.0.0.2"), "admin"),
        None,
        "jamais un compte bloque pour toutes les adresses"
    );
    assert_eq!(t.retry_after(here, "julie"), None);
    clock.advance(TimeDelta::seconds(601));
    assert_eq!(t.retry_after(here, "admin"), None);
}

#[test]
fn failures_outside_the_window_are_forgotten_and_a_success_clears_the_account() {
    let (t, clock) = throttle(3, 5);
    let here = Some("10.0.0.1");
    t.failure(here, "admin");
    t.failure(here, "admin");
    clock.advance(TimeDelta::minutes(16));
    assert!(!t.failure(here, "admin"), "les deux premiers sont hors fenetre");
    t.failure(here, "admin");
    t.success(here, "admin");
    assert!(!t.failure(here, "admin"), "une connexion reussie efface les echecs du couple");
}

#[test]
fn an_address_trying_many_accounts_is_locked() {
    let (t, _) = throttle(10, 5);
    let here = Some("192.0.2.9");
    for i in 0..4 {
        assert!(!t.failure(here, &format!("compte{i}")));
    }
    assert!(t.failure(here, "compte4"));
    assert!(t.retry_after(here, "nimporte").is_some());
    assert_eq!(t.retry_after(Some("192.0.2.10"), "nimporte"), None);
}

#[test]
fn a_wait_is_described_in_french() {
    assert_eq!(LoginThrottle::describe(TimeDelta::seconds(30)), "30 s");
    assert_eq!(LoginThrottle::describe(TimeDelta::seconds(552)), "10 min");
}

// ------------------------------------------------------------------ certificats

fn der_of_file(path: &Path) -> Vec<u8> {
    ServerCertificates::load_pem(path, Some(&path.with_extension("key"))).unwrap().chain[0].to_vec()
}

fn names_of(der: &[u8]) -> (Vec<String>, Vec<IpAddr>) {
    let (_, certificate) = X509Certificate::from_der(der).unwrap();
    let san = certificate.subject_alternative_name().unwrap().unwrap();
    let (mut names, mut addresses) = (Vec::new(), Vec::new());
    for name in &san.value.general_names {
        match name {
            GeneralName::DNSName(name) => names.push((*name).to_owned()),
            GeneralName::IPAddress(raw) => addresses.push(match <[u8; 4]>::try_from(*raw) {
                Ok(v4) => v4.into(),
                Err(_) => <[u8; 16]>::try_from(*raw).unwrap().into(),
            }),
            other => panic!("{other:?}"),
        }
    }
    (names, addresses)
}

#[test]
fn a_self_signed_certificate_is_written_once_with_a_useful_san() {
    let dir = TempDir::new();
    let tls = dir.join("tls");
    let (first, created) = ServerCertificates::load_or_create(&tls).unwrap();
    assert!(created);
    let read = |name: &str| std::fs::read_to_string(tls.join(name)).unwrap();
    assert!(read("server.crt").starts_with("-----BEGIN CERTIFICATE-----"));
    assert!(read("server.key").starts_with("-----BEGIN PRIVATE KEY-----"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(tls.join("server.key")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "la cle n'est lisible que par le serveur");
    }

    let der = &first.chain[0];
    let print = ServerCertificates::fingerprint(der);
    let parts: Vec<&str> = print.split(':').collect();
    let hex = |p: &str| p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b));
    assert!(parts.len() == 32 && parts.iter().all(|p| hex(p)), "{print}");
    assert_eq!(der_of_file(&tls.join("server.crt")), der.to_vec());
    assert!(ServerCertificates::is_self_signed(der));
    let (_, certificate) = X509Certificate::from_der(der).unwrap();
    assert_eq!(certificate.subject().to_string(), format!("CN={}", ServerCertificates::host_name()));
    let validity = certificate.validity();
    let days = (validity.not_after.timestamp() - validity.not_before.timestamp()) / 86_400;
    assert!(days > 365 * 10 - 5, "dix ans");
    let (names, addresses) = names_of(der);
    assert!(names.contains(&"localhost".to_owned()) && names.contains(&ServerCertificates::host_name()));
    for address in ["127.0.0.1", "::1"]
        .map(|a| a.parse().unwrap())
        .into_iter()
        .chain(ServerCertificates::local_unicast_addresses())
    {
        assert!(addresses.contains(&address), "{address}");
    }

    // Second demarrage : rien n'est regenere.
    let (second, created) = ServerCertificates::load_or_create(&tls).unwrap();
    assert!(!created);
    assert_eq!(second.chain, first.chain);
}

#[test]
fn a_provided_certificate_is_loaded_with_the_same_fingerprint() {
    let dir = TempDir::new();
    let made = ServerCertificates::generate_self_signed("studio-a", &["192.168.1.20".parse().unwrap()]).unwrap();
    let certificate = dir.write("fourni.pem", &made.certificate_pem);
    let key = dir.write("fourni.key", &made.key_pem);
    let resolve = |mode: &str, key: Option<&Path>, dir: Option<&Path>| TlsMaterial::resolve(mode, key, None, dir);
    let material = resolve(certificate.to_str().unwrap(), Some(&key), None).unwrap().unwrap();
    assert_eq!(material.fingerprint, ServerCertificates::fingerprint(&made.certified.chain[0]));
    assert!(material.self_signed && material.description.starts_with("certificat PEM"));
    assert!(names_of(&made.certified.chain[0]).1.contains(&"192.168.1.20".parse().unwrap()));

    assert!(resolve("off", None, Some(dir.path())).unwrap().is_none());
    assert!(resolve("", None, Some(dir.path())).unwrap().is_none());
    let error = |mode: &str, key: Option<&Path>| resolve(mode, key, None).err().unwrap().to_string();
    assert!(error(dir.join("absent.pem").to_str().unwrap(), None).contains("introuvable"));
    assert!(error("auto", None).contains("RADIO_TLS_DIR"));
    // Une cle illisible ne se retrouve pas dans l'erreur.
    let broken = dir.write("fausse.key", "contenu-secret");
    assert!(!error(certificate.to_str().unwrap(), Some(&broken)).contains("contenu-secret"));
}

#[test]
fn tls_commands_print_the_fingerprint_and_renew_with_a_warning() {
    let dir = TempDir::new();
    let run = |command: &str| {
        let mut output = Vec::new();
        let code = TlsCommands::run(command, dir.path(), &mut output).unwrap();
        (code, String::from_utf8(output).unwrap())
    };
    let print = || ServerCertificates::fingerprint(&der_of_file(&dir.join("server.crt")));
    let (code, text) = run("fingerprint");
    let first = print();
    assert!(code == 0 && text.contains("Certificat auto-signe genere dans") && text.contains(&format!("Empreinte SHA-256 : {first}")));
    let (_, text) = run("fingerprint");
    assert!(!text.contains("genere dans") && text.contains(&first), "deja present");
    let (code, text) = run("renew");
    let renewed = print();
    assert_ne!(renewed, first);
    for part in [
        format!("Empreinte SHA-256 : {renewed}"),
        format!("(ancienne : {first})"),
        "Attention".into(),
        "Oublier l'empreinte".into(),
    ] {
        assert!(code == 0 && text.contains(&part), "{part}");
    }
    assert_eq!(run("inconnue").0, 2);
}

// ------------------------------------------------------------------ ecouteurs

fn https(dir: &TempDir, http: &str) -> ApiOptions {
    ApiOptions {
        tls: "auto".into(),
        tls_directory: Some(dir.join("tls")),
        http: http.into(),
        ..options()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn https_serves_the_announced_certificate_in_http_1_and_2() {
    let base = TestDatabase::new().await;
    let api = start(&base, https(&base.dir, "public")).await;
    let secure = port_of(api.https_address.as_deref().unwrap());
    let expected = ServerCertificates::fingerprint(&der_of_file(&base.dir.join("tls/server.crt")));
    assert_eq!(api.tls_fingerprint(), Some(expected.as_str()));
    for http in [Http::bare(&api), Http::on(secure, true)] {
        let health: ServerHealthDto = serde_json::from_slice(&http.get("/api/health").await.body).unwrap();
        let tls = health.tls.unwrap();
        assert_eq!(
            (tls.port, &tls.fingerprint_sha256, tls.self_signed),
            (secure.into(), &expected, true)
        );
    }

    let stream = TcpStream::connect(("127.0.0.1", secure)).await.unwrap();
    let name = "localhost".try_into().unwrap();
    let stream = wire::tls_connector(&[b"h2", b"http/1.1"]).connect(name, stream).await.unwrap();
    let session = stream.get_ref().1;
    assert_eq!(session.alpn_protocol(), Some(&b"h2"[..]));
    assert_eq!(ServerCertificates::fingerprint(&session.peer_certificates().unwrap()[0]), expected);
    let (mut sender, connection) = hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(stream))
        .await
        .unwrap();
    let connection = tokio::spawn(connection);
    let request = |target: &str| {
        Request::get(format!("https://localhost:{secure}{target}"))
            .body(Body::empty())
            .unwrap()
    };
    let answer = sender.send_request(request("/api/version")).await.unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    let body = answer.into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&body).contains(&contract_version::full()));
    assert_eq!(
        sender.send_request(request("/api/stations")).await.unwrap().status(),
        StatusCode::BAD_REQUEST,
        "contrat requis"
    );
    drop(sender);
    _ = connection.await;
    api.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_off_binds_only_https_and_local_binds_the_loopback() {
    let base = TestDatabase::new().await;
    let off = start(&base, https(&base.dir, "off")).await;
    assert!(off.base_address.starts_with("https:"));
    assert_eq!(off.https_address.as_ref(), Some(&off.base_address));
    let mut plain = TcpStream::connect(("127.0.0.1", port(&off))).await.unwrap();
    plain
        .write_all(b"GET /api/health HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut answer = Vec::new();
    _ = plain.read_to_end(&mut answer).await;
    assert!(!answer.starts_with(b"HTTP/"), "le port https ne parle pas HTTP en clair");
    off.stop().await;

    // 127.0.0.2 : une autre adresse de la boucle locale.
    #[cfg(target_os = "linux")]
    {
        let bind_address = "127.0.0.2".parse().unwrap();
        let local = start(
            &base,
            ApiOptions {
                bind_address,
                ..https(&base.dir, "local")
            },
        )
        .await;
        assert!(local.base_address.starts_with("http://127.0.0.1:"));
        assert!(local.https_address.as_ref().unwrap().starts_with("https://127.0.0.2:"));
        local.stop().await;
    }

    let refused = async |options| ApiServer::start(options, context(&base.db)).await.err().unwrap().to_string();
    assert!(
        refused(ApiOptions {
            http: "off".into(),
            ..options()
        })
        .await
        .contains("rien a ecouter")
    );
    assert!(
        refused(ApiOptions {
            http: "partout".into(),
            ..options()
        })
        .await
        .contains("RADIO_API_HTTP")
    );
}

// ------------------------------------------------------------------ sondes et mandataires

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probes_answer_without_token_nor_contract_and_ready_turns_503_when_stopping() {
    let base = TestDatabase::new().await;
    // Un autre test peut prendre le port libre avant le serveur : on en essaie un autre.
    let (mut probe, mut started) = (0, None);
    for _ in 0..10 {
        probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let options = ApiOptions {
            http: "local".into(),
            probe_port: probe,
            ..options()
        };
        started = ApiServer::start(options, context(&base.db)).await.ok();
        if started.is_some() {
            break;
        }
    }
    let api = started.unwrap();
    let probes = Http::on(probe, false);
    for http in [&probes, &Http::bare(&api)] {
        for path in ["/healthz/live", "/healthz/ready"] {
            let answer = http.get(path).await;
            assert_eq!((answer.status, answer.text()), (200, "ok".into()));
        }
    }
    for path in ["/api/version", "/api/health", "/admin/assets/admin.css"] {
        assert_eq!(probes.get(path).await.status, 404, "{path}");
    }
    assert_eq!(Http::bare(&api).get("/api/version").await.status, 200);

    api.begin_stopping();
    let ready = probes.get("/healthz/ready").await;
    assert_eq!((ready.status, ready.text()), (503, "stopping".into()));
    assert_eq!(
        probes.get("/healthz/live").await.status,
        200,
        "un processus qui finit proprement n'est pas tue"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_forwarded_address_counts_only_behind_a_declared_proxy() {
    let base = TestDatabase::new().await;
    for (trusted, expected) in [
        (Some("127.0.0.1"), "203.0.113.7"),
        (Some("127.0.0.0/8, 10.42.0.0/16"), "203.0.113.7"),
        (None, "127.0.0.1"),
        (Some("10.42.0.0/16"), "127.0.0.1"),
    ] {
        let api = start(
            &base,
            ApiOptions {
                trusted_proxies: trusted.map(Into::into),
                ..options()
            },
        )
        .await;
        let http = Http::new(&api)
            .with("X-Forwarded-For", "203.0.113.7")
            .with("X-Forwarded-Proto", "https");
        assert_eq!(http.login("personne", "faux").await.status, 401);
        let row = audit(&base.db, "login").await.pop().unwrap();
        assert_eq!(row.remote_address.as_deref(), Some(expected), "{trusted:?}");
        api.stop().await;
    }
    for unreadable in ["pas-une-adresse", "10.0.0.0/33", "10.0.0.0/x"] {
        assert!(
            TrustedProxies::parse(Some(unreadable))
                .err()
                .unwrap()
                .to_string()
                .contains("RADIO_TRUSTED_PROXIES")
        );
    }
}

// ------------------------------------------------------------------ decisions d'acces

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_route_has_a_decision_whose_rights_exist() {
    let base = TestDatabase::new().await;
    let client = OidcClient {
        id: "wiki".into(),
        redirect_uri: "https://wiki.example.org/retour".into(),
        secret_file: base.dir.join("absent").display().to_string(),
        legacy_min_role: None,
        label: None,
        url: None,
    };
    let oidc = Some(OidcOptions::new("https://radio.example.org", "radio.example.org", vec![client]));
    let api = start(&base, ApiOptions { oidc, ..options() }).await;
    let mut open = Vec::new();
    for route in api.routes().iter() {
        let (why, permissions) = match &route.decision {
            RouteDecision::Public(why) | RouteDecision::SignedIn(why) => (Some(*why), &[][..]),
            RouteDecision::InHandler(why, permissions) | RouteDecision::OwnCredential(why, permissions) => (Some(*why), *permissions),
            RouteDecision::OnStation(permissions) | RouteDecision::OnAnyStation(permissions) | RouteDecision::OnServer(permissions) => {
                (None, *permissions)
            }
            RouteDecision::Page(page) => (None, page.permissions()),
        };
        assert!(
            why.is_none_or(|why| !why.trim().is_empty()),
            "{} : une route sans droit dit pourquoi",
            route.template
        );
        for permission in permissions {
            assert!(permission_catalog::find(permission).is_some(), "{} : {permission}", route.template);
        }
        let is_public = match &route.decision {
            RouteDecision::Public(_) => true,
            RouteDecision::Page(PageDecision::Page(page)) => {
                for permission in page.handlers().iter().flat_map(|h| h.need).flatten() {
                    assert!(permission_catalog::find(permission).is_some(), "{} : {permission}", route.template);
                }
                page.decision.is_public()
            }
            _ => false,
        };
        if is_public {
            open.push(route.template);
        }
    }
    open.sort_unstable();
    // Une route ouverte a tous s'ajoute ici en le decidant.
    let expected = [
        "/.well-known/openid-configuration",
        "/admin/assets/{name}",
        "/admin/login",
        "/admin/login/code",
        "/admin/login/enrolement",
        "/admin/theme",
        "/api/auth/login",
        "/api/auth/logout",
        "/api/auth/resume",
        "/api/auth/totp/enroll",
        "/api/auth/totp/enroll/confirm",
        "/api/auth/totp/verify",
        "/api/health",
        "/api/version",
        "/healthz/live",
        "/healthz/ready",
        "/oidc/authorize",
        "/oidc/jwks",
    ];
    assert_eq!(open, expected);
}

/// Des routes en panne, lentes ou limitees.
fn more(routes: &mut Routes) {
    routes.get("/test/panique", RouteDecision::Public("essai"), async |_| panic!("faute"));
    routes.post("/test/corps", RouteDecision::Public("essai"), async |mut ctx: Ctx| {
        let size = ctx.bytes(1000).await?.len();
        Ok(text_reply(StatusCode::OK, size.to_string()))
    });
    routes.post("/test/lent", RouteDecision::Public("essai"), async |mut ctx: Ctx| {
        ctx.bytes(body::AUTH_LIMIT).await?;
        Ok(text_reply(StatusCode::OK, "lu"))
    });
}

async fn with_more(base: &TestDatabase, options: ApiOptions) -> ApiServer {
    let users = UserService::new(&base.db);
    users
        .upsert(&account("admin", Some("motdepasse1"), UserRole::Admin, &[]), None)
        .await
        .unwrap();
    users
        .upsert(&account("visiteur", Some("motdepasse3"), UserRole::Observer, &[]), None)
        .await
        .unwrap();
    ApiServer::start_with(options, context(&base.db), more).await.unwrap()
}

async fn cookie(http: &Http, name: &str, password: &str) -> (String, wire::Answer) {
    let answer = http.web_login(name, password).await;
    (format!("radio_admin={}", answer.read("cookie:radio_admin")), answer)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_needs_a_session_and_its_right_read_again_each_time() {
    let base = TestDatabase::new().await;
    let api = with_more(&base, options()).await;
    let bare = Http::bare(&api);
    let anonymous = bare.get("/admin/journal?page=2").await;
    assert_eq!(
        (anonymous.status, anonymous.read("location")),
        (302, "/admin/login?rd=%2Fadmin%2Fjournal%3Fpage%3D2".into())
    );

    let admin = bare.with("Cookie", &cookie(&bare, "admin", "motdepasse1").await.0);
    let page = admin.get("/admin/journal").await;
    assert!(page.status == 200 && page.text().contains("Journal d'audit"));
    let policy = page.header("content-security-policy").unwrap();
    assert!(policy.contains("default-src 'none'") && policy.contains("frame-ancestors 'none'") && !policy.contains("unsafe"));
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        ("cache-control", "no-cache, no-store"),
    ] {
        assert_eq!(page.header(name), Some(value));
    }
    assert_eq!(admin.get("/admin/mon-compte").await.status, 200);

    let visitor = bare.with("Cookie", &cookie(&bare, "visiteur", "motdepasse3").await.0);
    for (path, right) in [("/admin/journal", perm::SERVEUR_JOURNAL), ("/admin/comptes", perm::COMPTES_VOIR)] {
        let refused = visitor.get(path).await;
        assert_eq!(
            (refused.status, refused.read("location")),
            (302, format!("/admin/refus?droit={right}"))
        );
    }
    // Un droit donne ou retire vaut a la page suivante, sans nouvelle connexion.
    let users = UserService::new(&base.db);
    users.upsert(&account("visiteur", None, UserRole::Admin, &[]), None).await.unwrap();
    assert_eq!(visitor.get("/admin/journal").await.status, 200);
    users
        .upsert(&account("visiteur", None, UserRole::Observer, &[]), None)
        .await
        .unwrap();
    assert_eq!(visitor.get("/admin/journal").await.status, 302);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cookie_never_opens_the_api_and_a_token_never_opens_a_page() {
    let base = TestDatabase::new().await;
    let api = with_more(&base, options()).await;
    let bare = Http::bare(&api);
    let session = cookie(&bare, "admin", "motdepasse1").await.0;
    assert_eq!(bare.with("Cookie", &session).get("/api/admin/auth-check").await.status, 200);
    assert_eq!(Http::new(&api).with("Cookie", &session).get("/api/users").await.status, 401);

    let token = Http::new(&api).login("admin", "motdepasse1").await.read("token");
    assert_eq!(Http::new(&api).bearer(&token).get("/api/users").await.status, 200);
    let page = bare.bearer(&token).get("/admin/journal").await;
    assert!(page.status == 302 && page.read("location").starts_with("/admin/login"));
    assert_eq!(bare.bearer(&token).get("/api/admin/auth-check").await.status, 401);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_clear_over_the_network_the_administration_is_refused_and_the_cookie_is_secure_behind_https() {
    let base = TestDatabase::new().await;
    let api = with_more(
        &base,
        ApiOptions {
            trusted_proxies: Some("127.0.0.1".into()),
            ..options()
        },
    )
    .await;
    let far = Http::bare(&api).with("X-Forwarded-For", "203.0.113.7");
    let clear = far.with("X-Forwarded-Proto", "http");
    let refused = clear.get("/admin/login").await;
    assert!(refused.status == 403 && refused.text().contains("Connexion chiffrée requise"));
    let form = "Username=admin&Password=motdepasse1";
    let login = clear.send("POST", "/admin/login", "application/x-www-form-urlencoded", form).await;
    assert_eq!((login.status, login.header("set-cookie")), (403, None));
    assert_eq!(clear.get("/api/admin/auth-check").await.status, 401);

    let (_, login) = cookie(&far.with("X-Forwarded-Proto", "https"), "admin", "motdepasse1").await;
    let set = login.header("set-cookie").unwrap().to_lowercase();
    for part in ["; secure", "; httponly", "; samesite=strict"] {
        assert!(set.contains(part), "{set}");
    }
    assert_eq!(
        audit(&base.db, "login").await.pop().unwrap().remote_address.as_deref(),
        Some("203.0.113.7")
    );
}

// ------------------------------------------------------------------ limites et pannes

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_too_large_or_too_slow_is_refused() {
    let base = TestDatabase::new().await;
    let api = with_more(&base, options()).await;
    let http = Http::bare(&api);
    let kind = "application/octet-stream";
    let fits = http.send("POST", "/test/corps", kind, &"x".repeat(1000)).await;
    assert_eq!((fits.status, fits.text()), (200, "1000".into()));
    assert_eq!(http.send("POST", "/test/corps", kind, &"x".repeat(1001)).await.status, 413);
    // Sans taille annoncee.
    let chunked = format!(
        "POST /test/corps HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n3e9\r\n{}\r\n0\r\n\r\n",
        "x".repeat(1001)
    );
    let stream = TcpStream::connect(("127.0.0.1", port(&api))).await.unwrap();
    assert_eq!(wire::parse(&wire::exchange(stream, chunked.as_bytes()).await, false).status, 413);
    // Une connexion n'accepte que quelques octets : la limite est verifiee avant tout le reste.
    let password = "x".repeat(body::AUTH_LIMIT);
    assert_eq!(Http::new(&api).login("admin", &password).await.status, 413);

    // Annonce puis plus rien : le serveur n'attend pas toujours.
    let mut slow = TcpStream::connect(("127.0.0.1", port(&api))).await.unwrap();
    slow.write_all(b"POST /test/lent HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 100\r\n\r\nabc")
        .await
        .unwrap();
    let mut answer = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(60), slow.read_to_end(&mut answer)).await;
    _ = read.expect("la requete reste ouverte");
    assert_eq!(wire::parse(&answer, false).status, 408);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_panic_costs_one_answer_and_says_nothing() {
    logs::capture();
    let base = TestDatabase::new().await;
    let api = with_more(&base, options()).await;
    let http = Http::bare(&api);
    let answer = http.get("/test/panique").await;
    assert_eq!((answer.status, answer.text()), (500, String::new()));
    assert!(logs::text().contains("/test/panique"));
    assert_eq!(http.get("/api/version").await.status, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_lets_the_current_requests_finish() {
    let base = TestDatabase::new().await;
    let (entered, mut inside) = tokio::sync::mpsc::unbounded_channel();
    let gate = std::sync::Arc::new(tokio::sync::Notify::new());
    let open = gate.clone();
    let api = ApiServer::start_with(options(), context(&base.db), move |routes: &mut Routes| {
        routes.get("/test/long", RouteDecision::Public("essai"), move |_| {
            let (entered, gate) = (entered.clone(), gate.clone());
            async move {
                entered.send(()).unwrap();
                gate.notified().await;
                Ok(text_reply(StatusCode::OK, "fini"))
            }
        });
    })
    .await
    .unwrap();
    let (http, at) = (Http::bare(&api), port(&api));
    let current = tokio::spawn(async move { http.get("/test/long").await });
    inside.recv().await.unwrap();
    let stopping = tokio::spawn(api.stop());
    // Plus aucune connexion n'est acceptee.
    while TcpStream::connect(("127.0.0.1", at)).await.is_ok() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    open.notify_one();
    assert_eq!(current.await.unwrap().text(), "fini");
    stopping.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_contract_is_checked_before_everything_else() {
    let base = TestDatabase::new().await;
    let api = with_more(&base, options()).await;
    let bare = Http::bare(&api);
    assert_eq!(bare.get("/api/version").await.json()["contract"], json!(contract_version::full()));
    assert_eq!(bare.get("/api/stations").await.status, 400);
    let old = bare.with("X-Radio-Contract", "99.0").get("/api/stations").await;
    assert_eq!((old.status, old.read("serverContract")), (426, contract_version::full()));
    assert!(old.read("detail").contains("mettez à jour"));
    assert_eq!(Http::new(&api).get("/api/stations").await.status, 401);
}

/// Feuille de style, polices et licences : les fichiers du serveur C#, a l'octet pres.
#[tokio::test]
async fn the_assets_are_those_of_the_csharp_server() {
    let base = TestDatabase::new().await;
    let api = ApiServer::start(options(), context(&base.db)).await.unwrap();
    let http = Http::bare(&api);
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/Server/Radio.Server.Api/Admin/Assets");
    let files: Vec<_> = std::fs::read_dir(folder).unwrap().map(|f| f.unwrap()).collect();
    assert_eq!(files.len(), 8);
    for file in files {
        let name = file.file_name().into_string().unwrap();
        let url = AdminAssets::url(&name);
        assert!(url.starts_with(&format!("/admin/assets/{name}?v=")));
        let answer = http.get(&url).await;
        assert_eq!(
            (answer.status, answer.content()),
            (200, std::fs::read(file.path()).unwrap()),
            "{name}"
        );
        assert!(answer.header("cache-control").unwrap().contains("max-age=31536000"));
    }
    assert_eq!(http.get("/admin/assets/absent.css").await.status, 404);
    assert_eq!(http.get("/admin/assets/..%2Fadmin.css").await.status, 404);
}
