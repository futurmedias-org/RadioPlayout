//! Ce qui protege les pages de l'administration, pour toutes a la fois : session, jeton de chaque formulaire, droit de chaque gestionnaire, station ; puis les
//! secrets, qui ne vont nulle part. Ce que disent les pages : `admin_pages.rs`. Portage de `Admin/AdminWebTests.cs`, `Admin/AccountRightsPageTests.cs`,
//! `Admin/OidcTotpTests.cs`, `Admin/PostesAdminPageTests.cs`, `Alerts/AlertesAdminPageTests.cs` et `Airchecks/PigesS3AdminPageTests.cs`.

mod common;
#[allow(dead_code)]
#[path = "."]
mod fakes {
    #[path = "../../radio-server-core/tests/common/fake_s3.rs"]
    pub mod fake_s3;
    #[path = "../../radio-server-core/tests/common/http.rs"]
    pub mod http;
}

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Http, TestClock, TestDatabase, account, add_station, audit, context, form_token, logs, options, port_of, wire::Answer};
use fakes::fake_s3::{self, FakeS3};
use fakes::http::{HttpServer, Reply, Request, Response};
use radio_contracts::{PermissionRuleDto, StreamCodec, UserRole, UserUpsertRequest, perm};
use radio_server_api::admin::PageDecision;
use radio_server_api::admin::page_access::{Handler, Page};
use radio_server_api::http::url::escape;
use radio_server_api::oidc::{OidcClient, OidcOptions};
use radio_server_api::security::{LoginThrottleOptions, RouteDecision, UserService, totp};
use radio_server_api::{ApiOptions, ApiServer};
use radio_server_core::airchecks::{AircheckArchiveOptions, AircheckArchiveService, ArchiveStation};
use radio_server_core::alerts::DiscordWebhookClient;
use radio_server_core::updates::{PosteFeedMirror, PosteFeedMirrorOptions};
use radio_server_encoders::AircheckCatalog;
use serde_json::json;

/// Attend, sans delai fixe : la machine peut etre chargee.
async fn eventually(what: &str, mut condition: impl AsyncFnMut() -> bool) {
    for _ in 0..1000 {
        if condition().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("jamais arrive : {what}");
}

const PASSWORD: &str = "motdepasse1";
const FORM: &str = "application/x-www-form-urlencoded";

fn rule(pattern: &str, station: Option<&str>) -> PermissionRuleDto {
    PermissionRuleDto {
        pattern: pattern.into(),
        station: station.map(Into::into),
        deny: false,
    }
}

async fn base() -> TestDatabase {
    let base = TestDatabase::new().await;
    add_station(&base.db, "RADIO", "Radio Une").await;
    add_station(&base.db, "DEUX", "Radio Deux").await;
    let admin = account("admin", Some(PASSWORD), UserRole::Admin, &[]);
    UserService::new(&base.db).upsert(&admin, None).await.unwrap();
    base
}

/// Un compte avec ces seuls droits.
async fn add(base: &TestDatabase, name: &str, rules: Vec<PermissionRuleDto>) {
    let request = UserUpsertRequest {
        rules: Some(rules),
        is_super_admin: Some(false),
        ..account(name, Some(PASSWORD), UserRole::Observer, &[])
    };
    UserService::new(&base.db).change(&request, None).await.unwrap();
}

/// Un compte connecte : ses cookies, et le jeton de ses formulaires.
struct Browser {
    http: Http,
    token: String,
}

impl Browser {
    async fn new(http: Http, name: &str) -> Self {
        let page = http.get("/admin/login").await;
        let own = format!("radio_af={}", page.read("cookie:radio_af"));
        let body = format!("Username={name}&Password={PASSWORD}&__af={}", form_token(&page));
        let login = http.with("Cookie", &own).send("POST", "/admin/login", FORM, &body).await;
        assert_eq!(login.status, 302, "{name}");
        let http = http.with("Cookie", &format!("{own}; radio_admin={}", login.read("cookie:radio_admin")));
        let token = form_token(&http.get("/admin/mon-compte").await);
        Self { http, token }
    }

    async fn login(api: &ApiServer, name: &str) -> Self {
        Self::new(Http::bare(api), name).await
    }

    async fn post(&self, target: &str, fields: &[(&str, &str)]) -> Answer {
        self.post_as(target, fields, &self.token).await
    }

    async fn post_as(&self, target: &str, fields: &[(&str, &str)], token: &str) -> Answer {
        let mut body: Vec<_> = fields.iter().map(|(n, v)| format!("{}={}", escape(n), escape(v))).collect();
        body.push(format!("__af={}", escape(token)));
        self.http.send("POST", target, FORM, &body.join("&")).await
    }
}

fn pages(api: &ApiServer) -> Vec<&'static Page> {
    let pages = api.routes().iter().filter_map(|route| match route.decision {
        RouteDecision::Page(PageDecision::Page(page)) => Some(page),
        _ => None,
    });
    let pages: Vec<_> = pages.collect();
    assert_eq!(pages.len(), 22 + 1, "les 22 pages, et l'accueil");
    pages
}

/// L'adresse d'un gestionnaire.
fn target(page: &Page, handler: &Handler, station: Option<&str>) -> String {
    let named = (!["get", "post"].contains(&handler.name)).then(|| format!("handler={}", handler.name));
    let query: Vec<_> = named.into_iter().chain(station.map(|s| format!("station={s}"))).collect();
    let mark = if query.is_empty() { "" } else { "?" };
    format!("{}{mark}{}", page.template.replace("{username}", "admin"), query.join("&"))
}

async fn send(b: &Browser, page: &Page, handler: &Handler, station: Option<&str>) -> Answer {
    let target = target(page, handler, station);
    if handler.is_post() {
        b.post(&target, &[]).await
    } else {
        b.http.get(&target).await
    }
}

// ------------------------------------------------------------------ toutes les pages

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_page_needs_a_session_and_every_form_its_own_token() {
    let base = base().await;
    let api = ApiServer::start(options(), context(&base.db)).await.unwrap();
    let anonymous = Http::bare(&api);
    let login = anonymous.get("/admin/login").await;
    let admin = Browser::login(&api, "admin").await;
    let other = Browser::login(&api, "admin").await;
    let written = async || base.db.context().scalar::<i64>("SELECT COUNT(*) FROM `Audit`", &[]).await.unwrap();
    let before = written().await;
    let mut forms = 0;
    for page in pages(&api) {
        for handler in page.handlers() {
            let target = target(page, handler, Some("RADIO"));
            if !page.decision.is_public() {
                let answer = match handler.is_post() {
                    true => anonymous.send("POST", &target, FORM, "").await,
                    false => anonymous.get(&target).await,
                };
                let expected = format!("/admin/login?rd={}", escape(&target));
                assert_eq!(
                    (answer.status, answer.header("location")),
                    (302, Some(expected.as_str())),
                    "{target}"
                );
            }
            if !handler.is_post() {
                continue;
            }
            forms += 1;
            let with_header = admin.http.with("RequestVerificationToken", &admin.token);
            for (what, answer) in [
                ("sans jeton", admin.http.send("POST", &target, FORM, "").await),
                ("jeton vide", admin.post_as(&target, &[], "").await),
                ("jeton d'un autre navigateur", admin.post_as(&target, &[], &other.token).await),
                ("jeton d'avant la connexion", admin.post_as(&target, &[], &form_token(&login)).await),
                ("jeton hors du formulaire", with_header.send("POST", &target, FORM, "").await),
                (
                    "corps d'un autre type",
                    admin.http.send("POST", &target, "application/json", "{}").await,
                ),
            ] {
                assert_eq!(answer.status, 400, "{target} : {what}");
                assert!(answer.text().contains("Formulaire expiré"));
            }
        }
    }
    assert!(forms >= 40, "{forms}");
    assert_eq!(written().await, before, "rien n'a ete fait");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_handler_checks_its_own_right() {
    let base = base().await;
    add(&base, "neuf", vec![]).await;
    let api = ApiServer::start(options(), context(&base.db)).await.unwrap();
    let nobody = Browser::login(&api, "neuf").await;
    let refused = |answer: &Answer, right: &str, what: &str| {
        let expected = format!("/admin/refus?droit={right}");
        assert_eq!((answer.status, answer.header("location")), (302, Some(expected.as_str())), "{what}");
    };
    let mut own = 0;
    for page in pages(&api) {
        let of_page = page.decision.permissions();
        for handler in page.handlers() {
            let needed = handler.need.unwrap_or(of_page);
            let Some(first) = needed.first() else { continue };
            let target = target(page, handler, None);
            refused(&send(&nobody, page, handler, None).await, first, &target);
            // Ce qui ouvre la page n'ouvre pas ses autres formulaires.
            for (n, code) in of_page.iter().filter(|c| !needed.contains(c)).enumerate() {
                let name = format!("seul-{own}-{n}");
                add(&base, &name, vec![rule(code, None)]).await;
                let limited = Browser::login(&api, &name).await;
                refused(&send(&limited, page, handler, None).await, first, &format!("{target} avec {code}"));
                own += 1;
            }
        }
    }
    assert!(own >= 15, "{own}");
}

/// Tous les droits, mais sur RADIO seulement : aucun gestionnaire d'une page de station ne touche DEUX.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_page_checks_the_right_on_that_station() {
    let base = base().await;
    let rules = radio_contracts::permission_catalog::all()
        .iter()
        .filter(|p| p.scope == radio_contracts::PermissionScope::Station);
    add(&base, "locale", rules.map(|p| rule(&p.code, Some("RADIO"))).collect()).await;
    let api = ApiServer::start(options(), context(&base.db)).await.unwrap();
    let local = Browser::login(&api, "locale").await;
    let mut checked = 0;
    for page in pages(&api).into_iter().filter(|p| p.station) {
        for handler in page.handlers() {
            for station in ["DEUX", "deux"] {
                let answer = send(&local, page, handler, Some(station)).await;
                let to = answer.header("location").unwrap_or_default().to_owned();
                let target = target(page, handler, Some(station));
                assert!(
                    answer.status == 302 && to.starts_with("/admin/refus"),
                    "{target} : {} {to}",
                    answer.status
                );
            }
            let absent = send(&local, page, handler, Some("ABSENTE")).await;
            assert_eq!(absent.status, 404, "{}", page.template);
            let allowed = send(&local, page, handler, Some("RADIO")).await;
            assert!(
                !allowed.header("location").unwrap_or_default().starts_with("/admin/refus"),
                "{}",
                page.template
            );
            checked += 1;
        }
    }
    assert!(checked >= 25, "{checked}");
    for action in ["output.save", "category.create", "stereotool.bypass"] {
        let rows = audit(&base.db, action).await;
        assert!(rows.iter().all(|r| r.station_id != Some(2)), "{action}");
    }
}

// ------------------------------------------------------------------ connexion

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_attempts_are_throttled_for_the_web_and_the_api_alike() {
    let base = base().await;
    let options = ApiOptions {
        login_throttle: LoginThrottleOptions {
            max_failures_per_account: 3,
            max_failures_per_address: 50,
            ..Default::default()
        },
        ..options()
    };
    let api = ApiServer::start(options, context(&base.db)).await.unwrap();
    let (web, poste) = (Http::bare(&api), Http::new(&api));
    assert_eq!(web.web_login("admin", "faux").await.status, 200);
    assert_eq!(poste.login("admin", "faux").await.status, 401);
    assert_eq!(web.web_login("ADMIN", "faux").await.status, 200);
    let blocked = web.web_login("admin", PASSWORD).await;
    assert!(blocked.status == 429 && blocked.header("retry-after").is_some());
    assert!(blocked.header("set-cookie").is_none_or(|c| !c.contains("radio_admin")));
    assert_eq!(poste.login("admin", PASSWORD).await.status, 429);
}

/// La connexion d'une application passe par les deux etapes du telephone, et revient a l'application.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_way_back_to_authorize_goes_through_both_second_factor_steps() {
    const REDIRECT: &str = "https://wiki.example.org/oauth2/callback";
    let base = base().await;
    let clock = TestClock::at("2026-11-06T12:00:00Z");
    let client = OidcClient {
        id: "wiki".into(),
        redirect_uri: REDIRECT.into(),
        secret_file: base.dir.write("wiki", "secret-du-wiki-suffisamment-long").display().to_string(),
        legacy_min_role: None,
        label: None,
        url: None,
    };
    let options = ApiOptions {
        totp: true,
        clock: Some(clock.clock()),
        oidc: Some(OidcOptions::new("https://radio.example.org", "radio.example.org", vec![client])),
        ..options()
    };
    let api = ApiServer::start(options, context(&base.db)).await.unwrap();
    let authorize = format!(
        "/oidc/authorize?response_type=code&client_id=wiki&redirect_uri={}&scope=openid%20profile%20email&state=etat-42",
        escape(REDIRECT)
    );
    let mut secret = Vec::new();
    for (step, status) in [("/admin/login/enrolement", 200), ("/admin/login/code", 302)] {
        let bare = Http::bare(&api);
        let relay = bare.get(&authorize).await;
        let login = bare.get(&relay.read("refresh")).await;
        let login = login.read("location");
        assert!(login.starts_with("/admin/login?rd="));
        let page = bare.get(&login).await;
        let own = format!("radio_af={}", page.read("cookie:radio_af"));
        let rd = percent_encoding::percent_decode_str(login.split_once("rd=").unwrap().1)
            .decode_utf8()
            .unwrap()
            .into_owned();
        let body = format!("Username=admin&Password={PASSWORD}&rd={}&__af={}", escape(&rd), form_token(&page));
        let answer = bare.with("Cookie", &own).send("POST", "/admin/login", FORM, &body).await;
        let next = answer.read("location");
        assert!(next.starts_with(&format!("{step}?rd=")), "{next}");
        assert!(answer.headers.iter().all(|(_, v)| !v.starts_with("radio_admin=")));

        let waiting = bare.with("Cookie", &format!("{own}; radio_2fa={}", answer.read("cookie:radio_2fa")));
        let page = waiting.get(&next).await;
        if secret.is_empty() {
            let text = page.text();
            let key = text
                .split("enrol-key mono\">")
                .nth(1)
                .unwrap()
                .split('<')
                .next()
                .unwrap()
                .replace(' ', "");
            secret = totp::from_base32(&key).unwrap();
        }
        let code = totp::code(&secret, totp::step_at(clock.now()));
        let body = format!("Code={code}&rd={}&__af={}", escape(&rd), form_token(&page));
        let answer = waiting.send("POST", &next, FORM, &body).await;
        assert_eq!(answer.status, status);
        let back = match status {
            302 => answer.read("location"),
            _ => {
                let text = answer.text();
                let link = text
                    .split("<a class=\"btn btn-primary\" href=\"")
                    .nth(1)
                    .unwrap()
                    .split('"')
                    .next()
                    .unwrap();
                link.replace("&#38;", "&")
            }
        };
        assert_eq!(back, rd);
        let session = bare.with("Cookie", &format!("radio_admin={}", answer.read("cookie:radio_admin")));
        let relay = session.get(&back).await;
        let granted = session.get(&relay.read("refresh")).await.read("location");
        assert!(
            granted.starts_with(REDIRECT) && granted.contains("state=etat-42") && granted.contains("code="),
            "{granted}"
        );
        clock.advance(chrono::TimeDelta::seconds(30));
    }
}

// ------------------------------------------------------------------ secrets et services

/// Mots de passe, cles et adresses de webhook : ni dans une page, ni dans l'audit, ni au journal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_typed_secret_goes_nowhere_else() {
    logs::capture();
    let hook = "112233445566778899/Jeton-secret_du_salon-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH";
    let secrets = [
        "mot-de-passe-de-sortie-42",
        fake_s3::SECRET_KEY,
        "Jeton-secret_du_salon",
        "nouveau-motdepasse-77",
    ];
    let discord = HttpServer::start(Arc::new(|_: Request| Reply::Send(Response::status(500)))).await;
    let s3 = FakeS3::start().await;
    s3.state().refuse = HashMap::from([("PUT", (403, "SignatureDoesNotMatch"))]);
    let base = base().await;
    let mut context = context(&base.db);
    context.alert_client = Some(Arc::new(DiscordWebhookClient::redirected(discord.port, Duration::from_secs(5))));
    let api = ApiServer::start(options(), context).await.unwrap();
    let b = Browser::login(&api, "admin").await;
    let mut seen = String::new();

    let endpoint = s3.endpoint();
    let url = format!("https://discord.com/api/webhooks/{hook}");
    let output = [
        ("Input.Name", "Principale"),
        ("Input.ServerKind", "Icecast2"),
        ("Input.Host", "127.0.0.1"),
        ("Input.Port", "1"),
        ("Input.Mount", "/radio"),
        ("Input.User", "source"),
        ("Input.Password", secrets[0]),
        ("Input.Codec", "Mp3"),
        ("Input.BitrateKbps", "128"),
        ("Input.SampleRate", "44100"),
        ("Input.Channels", "2"),
        ("Input.SignalSource", "Processed"),
        ("Input.MetadataMode", "Icecast"),
    ];
    let storage = [
        ("Input.Endpoint", endpoint.as_str()),
        ("Input.Region", "eu"),
        ("Input.Bucket", fake_s3::BUCKET),
        ("Input.AccessKey", fake_s3::ACCESS_KEY),
        ("Input.SecretKey", secrets[1]),
        ("Input.LocalKeepHours", "48"),
        ("Input.MaxUploadMbps", "8"),
        ("Input.PathStyle", "true"),
    ];
    let alert = [
        ("Input.Name", "Salon"),
        ("Input.Url", url.as_str()),
        ("Input.Scope", "all"),
        ("Input.MinSeverity", "Warning"),
        ("Input.GroupSeconds", "60"),
        ("Input.Events", "silence"),
    ];
    let rejected = |fields: &[(&'static str, &str)], name: &str, value: &str| -> Vec<(&'static str, String)> {
        fields
            .iter()
            .map(|(n, v)| (*n, if *n == name { value.to_owned() } else { (*v).to_owned() }))
            .collect()
    };
    for (path, fields) in [
        (
            "/admin/diffusion/sortie?station=RADIO&handler=Test",
            output.map(|(n, v)| (n, v.to_owned())).to_vec(),
        ),
        (
            "/admin/diffusion/sortie?station=RADIO&handler=Save",
            rejected(&output, "Input.Port", "99999"),
        ),
        (
            "/admin/diffusion/sortie?station=RADIO&handler=Save",
            output.map(|(n, v)| (n, v.to_owned())).to_vec(),
        ),
        ("/admin/piges/s3?handler=Test", storage.map(|(n, v)| (n, v.to_owned())).to_vec()),
        ("/admin/piges/s3?handler=Save", rejected(&storage, "Input.Bucket", "x")),
        ("/admin/piges/s3?handler=Save", storage.map(|(n, v)| (n, v.to_owned())).to_vec()),
        (
            "/admin/alertes/webhook?handler=Test",
            alert.map(|(n, v)| (n, v.to_owned())).to_vec(),
        ),
        ("/admin/alertes/webhook?handler=Save", rejected(&alert, "Input.Name", &url)),
        (
            "/admin/alertes/webhook?handler=Save",
            rejected(&alert, "Input.Url", &url.replace("https", "http")),
        ),
        (
            "/admin/alertes/webhook?handler=Save",
            alert.map(|(n, v)| (n, v.to_owned())).to_vec(),
        ),
        (
            "/admin/mon-compte",
            vec![
                ("Current", "faux".into()),
                ("NewPassword", secrets[3].into()),
                ("Confirm", secrets[3].into()),
            ],
        ),
        (
            "/admin/comptes",
            vec![
                ("NewUsername", "x".into()),
                ("NewPassword", secrets[3].into()),
                ("NewConfirm", "autre".into()),
            ],
        ),
    ] {
        let fields: Vec<_> = fields.iter().map(|(n, v)| (*n, v.as_str())).collect();
        let answer = b.post(path, &fields).await;
        assert!([200, 302].contains(&answer.status), "{path} : {}", answer.status);
        seen += &format!("\n== {path}\n{:?}\n{}", answer.headers, answer.text());
    }
    for path in [
        "/diffusion?station=RADIO",
        "/diffusion/sortie?station=RADIO&id=1",
        "/piges/s3",
        "/alertes",
        "/alertes/webhook?id=1",
        "/journal",
        "/mon-compte",
        "/comptes",
    ] {
        let page = b.http.get(&format!("/admin{path}")).await;
        assert_eq!(page.status, 200, "{path}");
        seen += &page.text();
    }
    for action in ["output.save", "airchecks.s3.save", "alert.webhook.save"] {
        assert!(audit(&base.db, action).await.iter().any(|r| r.success), "{action}");
    }
    let mut details = String::new();
    for row in base.db.context().query::<radio_server_data::AuditRow>().to_list().await.unwrap() {
        details += &format!("{:?}\n", row.details);
    }
    let journal = logs::text();
    for secret in secrets {
        for (place, text) in [("page", &seen), ("audit", &details), ("journal", &journal)] {
            assert!(!text.contains(secret), "{secret} dans : {place}");
            assert!(!text.contains(&escape(secret)), "{secret} encode dans : {place}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_discord_gives_a_readable_failure_within_the_timeout() {
    let discord = HttpServer::start(Arc::new(|_: Request| Reply::Silence)).await;
    let base = base().await;
    let mut context = context(&base.db);
    context.alert_client = Some(Arc::new(DiscordWebhookClient::redirected(discord.port, Duration::from_millis(300))));
    let api = ApiServer::start(options(), context).await.unwrap();
    let b = Browser::login(&api, "admin").await;
    let url = "https://discord.com/api/webhooks/112233445566778899/Jeton-secret_du_salon-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH";
    let answer = b
        .post("/admin/alertes/webhook?handler=Test", &[("Input.Url", url), ("Input.Name", "x")])
        .await;
    let text = answer.text();
    assert!(text.contains("Test en échec") && text.contains("a pas répondu"), "{text}");
}

/// Un reglage du stockage S3 enregistre par la page vaut tout de suite pour l'envoi en cours.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saving_the_storage_applies_to_the_running_service() {
    let s3 = FakeS3::start().await;
    let base = base().await;
    let mut context = context(&base.db);
    let quick = AircheckArchiveOptions {
        reload_every: chrono::TimeDelta::hours(1),
        scan_every: chrono::TimeDelta::milliseconds(50),
        scan_delay: chrono::TimeDelta::zero(),
        quiet_after_write: chrono::TimeDelta::zero(),
        ..Default::default()
    };
    let archive = Arc::new(AircheckArchiveService::new(&base.db, context.secrets.clone(), quick));
    let zone = radio_server_core::grid_time::find_time_zone(Some("Europe/Paris"));
    let catalog = AircheckCatalog::new(base.dir.join("logger"), "RADIO", zone, StreamCodec::Mp3, None);
    let day = (chrono::Utc::now() - chrono::TimeDelta::days(2)).date_naive();
    let file = catalog.path_for(day, 4);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, vec![0; 1000]).unwrap();
    archive.attach(ArchiveStation {
        code: "RADIO".into(),
        catalog: Arc::new(catalog),
        retention_days: Some(Arc::new(|| 30)),
        incident: None,
    });
    archive.start();
    context.aircheck_archive = Some(archive.clone());
    let api = ApiServer::start(options(), context).await.unwrap();
    let b = Browser::login(&api, "admin").await;
    let endpoint = s3.endpoint();
    let fields = [
        ("Input.Enabled", "true"),
        ("Input.Endpoint", endpoint.as_str()),
        ("Input.Region", "eu"),
        ("Input.Bucket", fake_s3::BUCKET),
        ("Input.Prefix", "piges"),
        ("Input.AccessKey", fake_s3::ACCESS_KEY),
        ("Input.SecretKey", fake_s3::SECRET_KEY),
        ("Input.LocalKeepHours", "48"),
        ("Input.MaxUploadMbps", "16"),
        ("Input.PathStyle", "true"),
    ];
    assert_eq!(b.post("/admin/piges/s3?handler=Save", &fields).await.status, 302);
    let key = format!("piges/RADIO/{day}/04.mp3");
    eventually("la pige envoyee", async || s3.has(&key)).await;
    let shown = async || {
        let page = b.http.get("/admin/piges/s3").await.text();
        page.contains("ACTIF") && page.contains(&format!("RADIO_{day}_04h.mp3")) && !page.contains("n'envoie pas de piges")
    };
    eventually("l'envoi sur la page", shown).await;
    archive.dispose().await;
}

/// Le flux du poste repris d'une source : a jour, une version qui attend un serveur plus recent, puis le bouton.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_of_the_poste_follows_its_source() {
    let files: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
    let served = files.clone();
    let source = HttpServer::start(Arc::new(move |request: Request| {
        let name = request.path.rsplit('/').next().unwrap();
        Reply::Send(match served.lock().unwrap().get(name) {
            Some(content) => Response::text(200, "application/octet-stream", String::from_utf8(content.clone()).unwrap()),
            None => Response::status(404),
        })
    }))
    .await;
    let publish = |version: &str, minor: i32| {
        let released = [
            ("RadioPlayoutPoste-win-Setup.exe".to_owned(), format!("installateur {version}")),
            (format!("RadioPlayoutPoste-{version}-full.nupkg"), format!("paquet {version}")),
            ("releases.win.json".to_owned(), json!({ "Assets": [version] }).to_string()),
        ];
        let list = released.iter().map(|(name, content)| {
            let hash = ring::digest::digest(&ring::digest::SHA256, content.as_bytes());
            let hash: String = hash.as_ref().iter().map(|b| format!("{b:02x}")).collect();
            json!({ "name": name, "size": content.len(), "sha256": hash })
        });
        let manifest = json!({
            "channel": "win", "version": version, "commit": "abc1234", "builtUtc": "2026-11-06T16:00:00Z",
            "contractMajor": 1, "contractMinor": minor, "files": list.collect::<Vec<_>>(),
        });
        let mut files = files.lock().unwrap();
        files.insert("poste.win.json".into(), manifest.to_string().into_bytes());
        files.extend(released.map(|(name, content)| (name, content.into_bytes())));
    };
    let base = base().await;
    let feed = base.dir.join("updates");
    std::fs::create_dir_all(&feed).unwrap();
    let mirror = PosteFeedMirrorOptions {
        channels: vec!["win".into()],
        contract: (1, 19),
        min_free_bytes: 0,
        ..PosteFeedMirrorOptions::new(format!("http://127.0.0.1:{}/feed/", source.port), &feed)
    };
    let mirror = Arc::new(PosteFeedMirror::new(mirror).unwrap());
    let mut context = context(&base.db);
    context.updates_root = Some(feed);
    context.poste_feed = Some(mirror.clone());
    publish("0.4.100", 19);
    mirror.run_once().await;
    let api = ApiServer::start(options(), context).await.unwrap();
    let b = Browser::login(&api, "admin").await;
    let read = async || b.http.get("/admin/postes").await.text();
    let page = read().await;
    assert!(
        page.contains("0.4.100") && page.contains("&#192; JOUR") && page.contains("reprises automatiquement"),
        "{page}"
    );
    assert!(
        !page.contains("127.0.0.1:") && !page.contains("macOS"),
        "ni l'adresse de la source, ni un canal qui n'est pas suivi"
    );

    publish("0.4.101", 20);
    mirror.run_once().await;
    assert!(read().await.contains("0.4.101 EN ATTENTE"));
    publish("0.4.102", 19);
    assert_eq!(b.post("/admin/postes?handler=Check", &[]).await.status, 302);
    eventually("la version reprise", async || read().await.contains("0.4.102")).await;
    assert_eq!(audit(&base.db, "poste.updates.check").await.len(), 1);
    add(&base, "neuf", vec![]).await;
    let page = Browser::login(&api, "neuf").await.http.get("/admin/telecharger").await.text();
    assert!(page.contains("/updates/RadioPlayoutPoste-win-Setup.exe") && !page.contains("handler=Check"));
    let here = format!("127.0.0.1:{}", port_of(&api.base_address));
    let page = Browser::new(Http::bare(&api).with("Host", &here), "neuf")
        .await
        .http
        .get("/admin/telecharger")
        .await
        .text();
    assert!(page.contains(&here), "l'adresse a saisir dans le poste");
    mirror.dispose().await;
}

/// Le formulaire des droits, envoye tel que rendu, ne change rien ; le dernier super administrateur reste.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_last_super_administrator_stays() {
    let base = base().await;
    add(&base, "chef", vec![rule("comptes.*", None)]).await;
    let api = ApiServer::start(options(), context(&base.db)).await.unwrap();
    let admin = Browser::login(&api, "admin").await;
    for (target, fields) in [
        ("/admin/comptes/admin?handler=Rights", &[("SuperInput", "false")][..]),
        ("/admin/comptes/admin?handler=Save", &[("DisplayNameInput", "Admin")]),
        ("/admin/comptes/admin?handler=Delete", &[("ConfirmDelete", "true")]),
    ] {
        _ = admin.post(target, fields).await;
        let user = common::user(&base.db, "admin").await;
        assert!(user.is_enabled && user.is_super_admin, "{target}");
    }
    // Qui n'est pas super administrateur ne le devient pas, et ne touche pas a qui l'est.
    let chief = Browser::login(&api, "chef").await;
    _ = chief.post("/admin/comptes/chef?handler=Rights", &[("SuperInput", "true")]).await;
    _ = chief
        .post(
            "/admin/comptes/admin?handler=Password",
            &[("ResetPassword", "motdepasse9"), ("ResetConfirm", "motdepasse9")],
        )
        .await;
    assert!(!common::user(&base.db, "chef").await.is_super_admin);
    assert_eq!(Http::new(&api).login("admin", PASSWORD).await.status, 200);
    assert!(!perm::COMPTES_VOIR.is_empty());
}
