//! Connexion des applications declarees : portage d'`Admin/OidcProviderTests.cs`. Les reponses sont comparees a celles du C# par `scenario.rs` (`oidc.jsonl`) et la
//! lecture de la configuration par `units.rs` ; ici, ce qui demande une horloge, des droits changes en route, plusieurs reglages ou le journal.

mod common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::TimeDelta;
use common::wire::Answer;
use common::{Http, TestClock, TestDatabase, account, add_station, audit, context, logs, options, user, web_login};
use radio_contracts::{PermissionRuleDto, UserRole, UserUpsertRequest};
use radio_server_api::oidc::{OidcClient, OidcOptions, OidcSigner};
use radio_server_api::security::UserService;
use radio_server_api::{ApiOptions, ApiServer};
use radio_server_data::{AuditRow, ServerSettingRow, params};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde_json::Value;
use url::form_urlencoded::Serializer;

const ISSUER: &str = "https://radio.example.org";
const WIKI: &str = "https://wiki.example.org/auth/oidc.callback";
const TOOL: &str = "https://outil.example.org/retour";
const WIKI_SECRET: &str = "secret-du-wiki-suffisamment-long";
const TOOL_SECRET: &str = "secret-de-l-outil-reserve-aux-admins";

struct World {
    base: TestDatabase,
    clock: TestClock,
    users: UserService,
    api: Option<ApiServer>,
}

impl World {
    async fn new() -> Self {
        logs::capture();
        let base = TestDatabase::new().await;
        base.dir.write("wiki", format!("{WIKI_SECRET}\n"));
        base.dir.write("outil", TOOL_SECRET);
        add_station(&base.db, "DEMO", "Radio de démonstration").await;
        let users = UserService::new(&base.db);
        users
            .upsert(&account("admin", Some("motdepasse1"), UserRole::Admin, &[]), None)
            .await
            .unwrap();
        users
            .upsert(&account("Julie", Some("motdepasse2"), UserRole::Host, &["DEMO"]), None)
            .await
            .unwrap();
        users
            .upsert(&account("visiteur", Some("motdepasse3"), UserRole::Observer, &[]), None)
            .await
            .unwrap();
        let clock = TestClock::at("2026-11-06T12:00:00Z");
        let mut world = Self {
            base,
            clock,
            users,
            api: None,
        };
        world.restart(world.options()).await;
        world
    }

    fn oidc(&self) -> OidcOptions {
        let client = |id: &str, redirect: &str, role, label: &str, url: &str| OidcClient {
            id: id.into(),
            redirect_uri: redirect.into(),
            secret_file: self.base.dir.join(id).display().to_string(),
            legacy_min_role: role,
            label: Some(label.into()),
            url: Some(url.into()),
        };
        let clients = vec![
            client("wiki", WIKI, None, "Wiki", "https://wiki.example.org/"),
            client("outil", TOOL, Some(UserRole::Admin), "Outil", "https://outil.example.org/"),
        ];
        let mut oidc = OidcOptions::new(ISSUER, "radio.example.org", clients);
        oidc.clock = Some(self.clock.clock());
        oidc
    }

    fn options(&self) -> ApiOptions {
        ApiOptions {
            clock: Some(self.clock.clock()),
            oidc: Some(self.oidc()),
            ..options()
        }
    }

    async fn restart(&mut self, options: ApiOptions) {
        if let Some(api) = self.api.take() {
            api.stop().await;
        }
        self.api = Some(ApiServer::start_with(options, context(&self.base.db), web_login).await.unwrap());
    }

    fn api(&self) -> &ApiServer {
        self.api.as_ref().unwrap()
    }

    fn app(&self) -> Http {
        Http::bare(self.api())
    }

    /// Un navigateur dont la session est ouverte.
    async fn browser(&self, name: &str, password: &str) -> Http {
        let body = form(&[("Username", name), ("Password", password)]);
        let answer = self.app().send("POST", "/admin/login", FORM, &body).await;
        assert_eq!(answer.status, 302);
        self.app()
            .with("Cookie", &format!("radio_admin={}", answer.read("cookie:radio_admin")))
    }

    async fn exchange_as(&self, code: &str, client: &str, secret: &str, redirect: &str) -> Answer {
        let body = form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect),
            ("client_id", client),
            ("client_secret", secret),
        ]);
        self.app().send("POST", "/oidc/token", FORM, &body).await
    }

    async fn exchange(&self, code: &str) -> Answer {
        self.exchange_as(code, "wiki", WIKI_SECRET, WIKI).await
    }

    async fn user_info(&self, access: &str) -> Answer {
        self.app().bearer(access).get("/oidc/userinfo").await
    }

    async fn audit(&self, action: &str) -> Vec<AuditRow> {
        audit(&self.base.db, action).await
    }

    async fn refused_exchange(&self, why: &str) -> bool {
        self.audit("oidc.jeton")
            .await
            .iter()
            .any(|a| !a.success && a.details.as_deref().is_some_and(|d| d.contains(why)))
    }
}

const FORM: &str = "application/x-www-form-urlencoded";

fn form(fields: &[(&str, &str)]) -> String {
    Serializer::new(String::new()).extend_pairs(fields).finish()
}

fn authorize(client: &str, redirect: &str) -> String {
    let query = form(&[
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", redirect),
        ("scope", "openid profile email"),
        ("state", "etat/42 +é"),
        ("nonce", "le-nonce"),
    ]);
    format!("/oidc/authorize?{query}")
}

/// Le code rendu a l'application, a son adresse exacte.
fn code(answer: &Answer) -> String {
    assert_eq!(answer.status, 302, "{}", answer.text());
    let location = answer.read("location");
    assert!(
        location.starts_with(&format!("{WIKI}?")) || location.starts_with(&format!("{TOOL}?")),
        "{location}"
    );
    answer.read("location:code")
}

fn refused_grant(answer: &Answer, because: &str) {
    assert_eq!((answer.status, answer.read("error")), (400, "invalid_grant".into()), "{because}");
}

fn part(text: &str) -> Value {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(text).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_flow_gives_a_code_a_signed_id_token_and_the_identity() {
    let w = World::new().await;
    let browser = w.browser("Julie", "motdepasse2").await;
    let back = browser.get(&authorize("wiki", WIKI)).await;
    assert_eq!(back.header("cache-control"), Some("no-store"));
    assert_eq!(back.read("location:state"), "etat/42 +é");
    let token = w.exchange(&code(&back)).await;
    assert_eq!((token.status, token.header("cache-control")), (200, Some("no-store")));
    let access = token.read("access_token");
    assert!(!access.contains('.') && !access.contains("Julie"));

    let id_token = token.read("id_token");
    let parts: Vec<&str> = id_token.split('.').collect();
    let jwks = w.app().get("/oidc/jwks").await;
    assert_eq!(part(parts[0])["kid"], jwks.json()["keys"][0]["kid"]);
    let number = |name: &str| URL_SAFE_NO_PAD.decode(jwks.read(&format!("keys.0.{name}"))).unwrap();
    let key = RsaPublicKeyComponents {
        n: number("n"),
        e: number("e"),
    };
    let signed = format!("{}.{}", parts[0], parts[1]);
    key.verify(
        &RSA_PKCS1_2048_8192_SHA256,
        signed.as_bytes(),
        &URL_SAFE_NO_PAD.decode(parts[2]).unwrap(),
    )
    .unwrap();

    let claims = part(parts[1]);
    let me = w.user_info(&access).await;
    assert_eq!(
        (&claims["iss"], &claims["aud"], &claims["nonce"]),
        (&ISSUER.into(), &"wiki".into(), &"le-nonce".into())
    );
    assert_eq!(claims["sub"], user(&w.base.db, "Julie").await.id.to_string());
    assert_eq!(
        (me.read("sub"), me.read("email")),
        (claims["sub"].as_str().unwrap().into(), "julie@radio.example.org".into())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disabled_account_or_a_changed_password_stops_what_was_given() {
    let w = World::new().await;
    for change in [
        UserUpsertRequest {
            is_enabled: false,
            ..account("Julie", None, UserRole::Host, &["DEMO"])
        },
        account("Julie", Some("nouveau-mot-de-passe"), UserRole::Host, &["DEMO"]),
    ] {
        w.users
            .upsert(&account("Julie", Some("motdepasse2"), UserRole::Host, &["DEMO"]), None)
            .await
            .unwrap();
        let browser = w.browser("Julie", "motdepasse2").await;
        let access = w
            .exchange(&code(&browser.get(&authorize("wiki", WIKI)).await))
            .await
            .read("access_token");
        let pending = code(&browser.get(&authorize("wiki", WIKI)).await);
        assert_eq!(w.user_info(&access).await.status, 200);

        w.users.upsert(&change, None).await.unwrap();
        let again = browser.get(&(authorize("wiki", WIKI) + "&relais=1")).await;
        assert!(
            again.read("location").starts_with("/admin/login?rd="),
            "session fermee, comme dans l'administration"
        );
        refused_grant(&w.exchange(&pending).await, "code d'avant le changement");
        assert_eq!(w.user_info(&access).await.status, 401);
    }
    assert!(w.audit("oidc.jeton").await.iter().any(|a| !a.success && a.user == "Julie"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_application_opens_by_its_own_right_or_a_joker() {
    let w = World::new().await;
    let rule = |permission: &str, station: Option<&str>, deny| PermissionRuleDto {
        pattern: permission.into(),
        station: station.map(Into::into),
        deny,
    };
    let with = |rules: Vec<PermissionRuleDto>| UserUpsertRequest {
        rules: Some(rules),
        ..account("neuf", Some("motdepasse4"), UserRole::Observer, &[])
    };
    for (rules, wiki, why) in [
        (vec![], false, "un compte neuf n'a rien"),
        (vec![rule("applications.wiki", None, false)], true, "son droit"),
        (vec![rule("applications.*", None, false)], true, "un joker"),
        (
            vec![rule("applications.*", None, false), rule("applications.wiki", None, true)],
            false,
            "le refus gagne sur le joker",
        ),
    ] {
        w.users.upsert(&with(rules), None).await.unwrap();
        let browser = w.browser("neuf", "motdepasse4").await;
        let answer = browser.get(&authorize("wiki", WIKI)).await;
        let location = answer.read("location");
        assert_eq!(
            (location.contains("code="), location.contains("error=access_denied")),
            (wiki, !wiki),
            "{why}"
        );
        // « minRole », encore lu, s'ajoute au droit : rien de plus n'est ouvert.
        let tool = browser.get(&authorize("outil", TOOL)).await;
        assert_eq!(tool.read("location:error"), "access_denied", "{why}");
    }
    let refused = |a: &AuditRow| {
        !a.success
            && a.details
                .as_deref()
                .is_some_and(|d| d.contains("droit applications.outil manquant"))
    };
    assert_eq!(w.audit("oidc.connexion").await.iter().filter(|a| refused(a)).count(), 4);
    // Une regle sur une station n'existe pas pour un droit de tout le serveur.
    assert!(
        w.users
            .upsert(&with(vec![rule("applications.wiki", Some("DEMO"), false)]), None)
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_right_removed_between_the_code_and_the_exchange_stops_the_exchange() {
    let w = World::new().await;
    w.users
        .upsert(&account("visiteur", None, UserRole::Admin, &[]), None)
        .await
        .unwrap();
    let browser = w.browser("visiteur", "motdepasse3").await;
    let given = code(&browser.get(&authorize("outil", TOOL)).await);
    w.users
        .upsert(&account("visiteur", None, UserRole::Observer, &[]), None)
        .await
        .unwrap();
    refused_grant(&w.exchange_as(&given, "outil", TOOL_SECRET, TOOL).await, "droit retire");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_redirect_address_that_is_not_exactly_the_declared_one_never_receives_anything() {
    let w = World::new().await;
    let browser = w.browser("admin", "motdepasse1").await;
    for redirect in [
        "https://evil.example.com/auth/oidc.callback",
        "https://wiki.example.org/auth/oidc.callback/",
        "https://wiki.example.org/auth/oidc.callback?x=1",
        "https://WIKI.example.org/auth/oidc.callback",
        "http://wiki.example.org/auth/oidc.callback",
        "https://wiki.example.org/auth/OIDC.callback",
        TOOL,
    ] {
        let answer = browser.get(&authorize("wiki", redirect)).await;
        assert_eq!((answer.status, answer.header("location")), (400, None), "{redirect}");
        assert!(answer.text().contains("Demande refus") && !answer.text().contains(redirect));
    }
    let audit = w.audit("oidc.connexion").await;
    assert_eq!(
        audit
            .iter()
            .filter(|a| !a.success && a.details.as_deref().unwrap().contains("adresse de retour"))
            .count(),
        7
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_code_expires_after_sixty_seconds_and_a_token_after_its_lifetime() {
    let w = World::new().await;
    let browser = w.browser("admin", "motdepasse1").await;
    let late = code(&browser.get(&authorize("wiki", WIKI)).await);
    let good = code(&browser.get(&authorize("wiki", WIKI)).await);
    w.clock.advance(TimeDelta::seconds(59));
    let token = w.exchange(&good).await;
    assert_eq!((token.status, &token.json()["expires_in"]), (200, &300.into()));
    w.clock.advance(TimeDelta::seconds(1));
    refused_grant(&w.exchange(&late).await, "60 s");
    assert!(w.refused_exchange("expiré").await);

    let access = token.read("access_token");
    w.clock.advance(TimeDelta::seconds(298));
    assert_eq!(w.user_info(&access).await.status, 200);
    w.clock.advance(TimeDelta::seconds(1));
    let expired = w.user_info(&access).await;
    assert_eq!(expired.status, 401);
    assert!(expired.header("www-authenticate").unwrap().contains("invalid_token"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_code_works_once_for_its_application_and_its_address() {
    let w = World::new().await;
    let browser = w.browser("admin", "motdepasse1").await;
    let new = async || code(&browser.get(&authorize("wiki", WIKI)).await);
    refused_grant(&w.exchange_as(&new().await, "outil", TOOL_SECRET, WIKI).await, "autre application");
    refused_grant(
        &w.exchange_as(&new().await, "wiki", WIKI_SECRET, TOOL).await,
        "autre adresse de retour",
    );
    refused_grant(&w.exchange("code-invente").await, "code inconnu");

    let given = new().await;
    let refused = w.exchange_as(&given, "wiki", "pas-le-bon-secret-pas-le-bon", WIKI).await;
    assert_eq!((refused.status, refused.read("error")), (401, "invalid_client".into()));
    let first = w.exchange(&given).await;
    assert_eq!(first.status, 200, "un mauvais secret ne brule pas le code");
    let access = first.read("access_token");
    assert_eq!(w.user_info(&access).await.status, 200);
    refused_grant(&w.exchange(&given).await, "second usage");
    assert_eq!(w.user_info(&access).await.status, 401, "le jeton obtenu par ce code est retire");
    assert!(w.refused_exchange("déjà utilisé").await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_code_sent_twice_together_works_once() {
    let w = World::new().await;
    let browser = w.browser("admin", "motdepasse1").await;
    let given = code(&browser.get(&authorize("wiki", WIKI)).await);
    let answers = futures_util::future::join_all((0..8).map(|_| w.exchange(&given))).await;
    assert_eq!(answers.iter().filter(|a| a.status == 200).count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rotated_secret_applies_without_a_restart_and_an_unreadable_one_lets_nobody_in() {
    let w = World::new().await;
    let browser = w.browser("admin", "motdepasse1").await;
    let given = code(&browser.get(&authorize("wiki", WIKI)).await);
    w.base.dir.write("wiki", "le-nouveau-secret-du-wiki-tout-neuf");
    assert_eq!(w.exchange(&given).await.status, 401, "l'ancien secret ne vaut plus");
    assert_eq!(
        w.exchange_as(&given, "wiki", "le-nouveau-secret-du-wiki-tout-neuf", WIKI)
            .await
            .status,
        200
    );

    w.base.dir.write("wiki", "trop-court");
    assert_eq!(w.exchange_as("x", "wiki", "trop-court", WIKI).await.status, 401);
    std::fs::remove_file(w.base.dir.join("wiki")).unwrap();
    assert_eq!(
        w.exchange_as("x", "wiki", "", WIKI).await.status,
        401,
        "un secret vide n'ouvre rien"
    );
    let log = logs::text();
    assert!(log.contains("illisible") && !log.contains("le-nouveau-secret") && !log.contains("trop-court"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_clear_over_the_network_only_an_allowed_backchannel_works() {
    let mut w = World::new().await;
    for plain in [false, true] {
        let mut oidc = w.oidc();
        oidc.plain_backchannel = plain;
        w.restart(ApiOptions {
            oidc: Some(oidc),
            trusted_proxies: Some("127.0.0.1".into()),
            ..w.options()
        })
        .await;
        let clear = w.app().with("X-Forwarded-For", "10.42.0.9").with("X-Forwarded-Proto", "http");
        let page = clear.get(&authorize("wiki", WIKI)).await;
        assert_eq!(page.status, 403, "le navigateur, jamais en clair");
        assert!(page.text().contains("Connexion chiffrée requise"));
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", "x"),
            ("client_id", "wiki"),
            ("client_secret", WIKI_SECRET),
        ];
        let token = clear.send("POST", "/oidc/token", FORM, &form(&fields)).await;
        let error = if plain { "invalid_grant" } else { "invalid_request" };
        assert_eq!((token.status, token.read("error")), (400, error.into()));
        assert_eq!(clear.get("/oidc/userinfo").await.status, if plain { 401 } else { 400 });
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_declaration_no_route_answers_and_no_key_is_made() {
    let mut w = World::new().await;
    w.restart(ApiOptions { oidc: None, ..w.options() }).await;
    let browser = w.browser("admin", "motdepasse1").await;
    for path in [
        "/oidc/authorize",
        "/oidc/userinfo",
        "/oidc/jwks",
        "/.well-known/openid-configuration",
    ] {
        assert_eq!(browser.get(path).await.status, 404, "{path}");
    }
    assert_eq!(browser.send("POST", "/oidc/token", FORM, "").await.status, 404);
    let mut ctx = w.base.db.context();
    let keys = ctx
        .query::<ServerSettingRow>()
        .filter("`Key` = ?", params![OidcSigner::SETTING_KEY])
        .count()
        .await
        .unwrap();
    assert_eq!(keys, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_menu_shows_each_account_what_it_may_open() {
    let w = World::new().await;
    let provider = w.api().services().oidc.clone().unwrap();
    for (name, expected) in [
        ("visiteur", vec!["Wiki"]),
        ("Julie", vec!["Wiki"]),
        ("admin", vec!["Wiki", "Outil"]),
    ] {
        let menu = provider.menu_for(&w.users.access_of_name(name).await.unwrap());
        assert_eq!(menu.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(), expected, "{name}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_token_code_or_secret_reaches_the_log_or_the_audit() {
    let w = World::new().await;
    let browser = w.browser("admin", "motdepasse1").await;
    let given = code(&browser.get(&authorize("wiki", WIKI)).await);
    let token = w.exchange(&given).await;
    let (access, id_token) = (token.read("access_token"), token.read("id_token"));
    w.user_info(&access).await;
    w.exchange(&given).await;
    w.exchange_as(&given, "wiki", "mauvais-secret-qui-ne-doit-pas-sortir", WIKI).await;
    let rows = w.base.db.context().query::<AuditRow>().to_list().await.unwrap();
    let audit: String = rows.iter().filter_map(|a| a.details.clone()).collect::<Vec<_>>().join("\n");
    for text in [logs::text(), audit] {
        for secret in [given.as_str(), &access, &id_token, WIKI_SECRET, "mauvais-secret", "motdepasse1"] {
            assert!(!text.contains(secret));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_signing_key_is_created_once_and_survives_a_restart() {
    let mut w = World::new().await;
    // Demandee par plusieurs applications a la fois, une seule cle est creee.
    let app = w.app();
    let answers = futures_util::future::join_all((0..4).map(|_| app.get("/oidc/jwks"))).await;
    let first = answers[0].json();
    assert!(answers.iter().all(|a| a.json() == first));
    assert!(first["keys"][0]["d"].is_null(), "seule la partie publique");
    w.restart(w.options()).await;
    assert_eq!(w.app().get("/oidc/jwks").await.json(), first);
}

#[test]
fn a_wrong_declaration_is_reported_and_never_stops_the_server() {
    logs::capture();
    let read = |clients: &'static str| {
        OidcOptions::from_configuration(|key| match key {
            "OIDC_CLIENTS" => Some(clients.into()),
            "OIDC_ISSUER" => Some(ISSUER.into()),
            "OIDC_EMAIL_DOMAIN" => Some("radio.example.org".into()),
            _ => None,
        })
    };
    assert!(read("pas du json").is_none());
    assert!(logs::text().contains("desactivee"));
    // Une application fausse n'emporte pas les autres, et un role illisible ne devient jamais « tout le monde ».
    let some = read(
        r#"[{"id":"wiki","redirectUri":"https://wiki.example.org/cb","secretFile":"/s"},
            {"id":"role","redirectUri":"https://a.example.org/cb","secretFile":"/s","minRole":"Chef"},
            {"id":"lien","redirectUri":"https://a.example.org/cb","secretFile":"/s","url":"javascript:alert(1)"}]"#,
    );
    assert_eq!(some.unwrap().clients.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["wiki"]);
    assert!(logs::text().contains("application lien ignoree"));
}
