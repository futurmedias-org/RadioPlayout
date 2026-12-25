//! Une installation change de serveur : tout ce que le C# a ecrit (`tests/golden/installation.json`, par `rust/tools/reference-server-api`) vaut pour le serveur
//! Rust, et l'inverse. `RADIO_REFERENCE_API` (la bibliotheque .dll du projet de reference) fait reprendre par le vrai C# ce que ce serveur ecrit, et lui fait
//! face avec le vrai client.

mod common;

use std::process::Command;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::TimeDelta;
use common::{Http, SECRETS_KEY, TempDir, TestClock, TestDatabase, account, add_station, context, options, port, port_of};
use radio_contracts::{DateTime, UserRole};
use radio_server_api::oidc::{OidcOptions, OidcProvider};
use radio_server_api::security::{
    AuditService, LoginThrottle, LoginThrottleOptions, ServerCertificates, TotpOutcome, TotpService, TotpStep, UserService, totp,
};
use radio_server_api::{ApiOptions, ApiServer, system_clock};
use radio_server_core::security::ServerSecretBox;
use radio_server_data::{RadioDb, params};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde_json::{Map, Value, json};

const TABLES: [&str; 7] = [
    "Stations",
    "Users",
    "UserPermissions",
    "UserTotp",
    "UserRecoveryCodes",
    "ApiSessions",
    "ServerSettings",
];
const PROTECTED: &str = "un texte à garder";
const PURPOSES: [&str; 2] = ["un usage", "précis"];

fn installation() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/installation.json");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

async fn restore(db: &RadioDb, tables: &Value) {
    for (table, rows) in tables.as_object().unwrap() {
        for row in rows.as_array().unwrap() {
            let row = row.as_object().unwrap();
            let names: Vec<_> = row.keys().map(|name| format!("`{name}`")).collect();
            let values: Vec<_> = row
                .values()
                .map(|value| match value {
                    Value::Null => "NULL".to_owned(),
                    Value::Number(n) => n.to_string(),
                    text => format!("'{}'", text.as_str().unwrap().replace('\'', "''")),
                })
                .collect();
            let sql = format!("INSERT INTO `{table}` ({}) VALUES ({})", names.join(", "), values.join(", "));
            common::sql(db, &sql).await;
        }
    }
}

async fn dump(db: &RadioDb) -> Value {
    let mut tables = Map::new();
    for table in TABLES {
        let mut ctx = db.context();
        let columns: Vec<String> = ctx
            .rows(&format!("SELECT name FROM pragma_table_info('{table}')"), &params![])
            .await
            .unwrap();
        let fields: Vec<_> = columns.iter().map(|c| format!("'{c}', `{c}`")).collect();
        let rows: Vec<String> = ctx
            .rows(&format!("SELECT json_object({}) FROM `{table}`", fields.join(", ")), &params![])
            .await
            .unwrap();
        let rows = rows.iter().map(|row| serde_json::from_str(row).unwrap()).collect();
        tables.insert(table.into(), Value::Array(rows));
    }
    tables.into()
}

fn totp_service(api: &ApiServer, db: &RadioDb, clock: &TestClock) -> TotpService {
    TotpService::new(
        db,
        &api.services().tokens,
        Some(ServerSecretBox::from_key(&SECRETS_KEY).into()),
        true,
        LoginThrottle::new(LoginThrottleOptions::default()).into(),
        AuditService::new(db),
        clock.clock(),
    )
}

/// Le secret des jetons est celui de la base.
fn own_secret(clock: &TestClock) -> ApiOptions {
    ApiOptions {
        jwt_secret: None,
        clock: Some(clock.clock()),
        ..options()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_csharp_server_wrote_still_works() {
    let given = installation();
    let text = |name: &str| given[name].as_str().unwrap();
    let base = TestDatabase::new().await;
    restore(&base.db, &given["tables"]).await;
    let secrets = async || {
        let settings = dump(&base.db).await["ServerSettings"].take();
        let pair = |row: &Value| (row["Key"].to_string(), row["Value"].to_string());
        settings.as_array().unwrap().iter().map(pair).collect::<Vec<_>>()
    };
    let before = secrets().await;
    // Le lendemain de l'ecriture d'une installation, son cookie serait expire : l'horloge reste a ce jour-la.
    let clock = TestClock::at(text("at"));
    clock.advance(TimeDelta::seconds(5));
    let api = ApiServer::start(own_secret(&clock), context(&base.db)).await.unwrap();
    let http = Http::new(&api);

    for (user, password) in [("julie", "motdepasse1"), ("admin", "motdepasse2 é")] {
        assert_eq!(http.login(user, password).await.status, 200, "mot de passe de {user}");
    }
    assert_eq!(http.login("julie", "motdepasse2").await.status, 401);
    let me = http.bearer(text("bearer")).get("/api/auth/me").await;
    assert_eq!((me.status, &me.json()["user"]["username"]), (200, &json!("julie")), "{}", me.text());
    assert_eq!(http.bearer(text("bearer")).post("/api/auth/refresh", Value::Null).await.status, 200);
    assert_eq!(
        http.bearer(text("ended")).post("/api/auth/refresh", Value::Null).await.status,
        401,
        "session terminee"
    );
    let resumed = http
        .post(
            "/api/auth/resume",
            json!({ "renewalToken": text("renewal"), "clientName": "poste" }),
        )
        .await;
    assert_eq!(resumed.status, 200, "{}", resumed.text());

    // La session du navigateur est celle de julie, sans le droit demande par l'ingress ; avec lui, elle passe.
    let cookie = format!("radio_admin={}", text("cookie"));
    let browser = Http::bare(&api).with("Cookie", &cookie);
    assert_eq!(browser.get("/api/admin/auth-check").await.status, 401);
    let mut julie = account("julie", None, UserRole::Admin, &[]);
    julie.display_name = "Julie".into();
    UserService::new(&base.db).upsert(&julie, None).await.unwrap();
    api.services().access.invalidate(1);
    assert_eq!(browser.get("/api/admin/auth-check").await.status, 200);
    let forged = Http::bare(&api).with("Cookie", &format!("{}AAAA", &cookie[..cookie.len() - 4]));
    assert_eq!(forged.get("/api/admin/auth-check").await.status, 401);

    let service = totp_service(&api, &base.db, &clock);
    let challenge = service
        .read_challenge(text("challenge"), TotpStep::Verify)
        .expect("jeton de deuxieme etape");
    let admin = service.resolve(&challenge).await.unwrap().expect("compte");
    assert_eq!(admin.username, "admin");
    let code = totp::code(&totp::from_base32(text("totp")).unwrap(), totp::step_at(clock.now()));
    let verify = async |code: &str| service.verify(&admin, code, None, None).await.unwrap();
    assert!(matches!(verify(&code).await, TotpOutcome::Accepted { .. }));
    let recovery = given["recovery"][0].as_str().unwrap();
    assert_eq!(verify(recovery).await, TotpOutcome::AcceptedRecovery { left: 9 });
    assert_eq!(verify(recovery).await, TotpOutcome::Invalid, "une seule fois");

    let signer = OidcProvider::new(OidcOptions::new("https://radio.test", "radio.test", vec![]), &base.db).signer;
    assert_eq!(signer.jwks().await.unwrap(), given["jwks"]);
    check_signature(text("idToken"), &given["jwks"]);

    let protector = api.services().admin.protector(&PURPOSES);
    assert_eq!(protector.unprotect(text("protected")).await.unwrap().unwrap(), PROTECTED.as_bytes());
    assert_eq!(secrets().await, before, "ni cle ni secret en plus");
    api.stop().await;

    let tls = TempDir::new();
    tls.write(ServerCertificates::CERTIFICATE_FILE_NAME, text("certificate"));
    tls.write(ServerCertificates::KEY_FILE_NAME, text("key"));
    let pfx = tls.write("serveur.pfx", STANDARD.decode(text("pfx")).unwrap());
    let (certified, created) = ServerCertificates::load_or_create(tls.path()).unwrap();
    assert!(!created);
    let from_pfx = ServerCertificates::load_pfx(&pfx, Some(text("pfxPassword"))).unwrap();
    for certified in [certified, from_pfx] {
        assert_eq!(ServerCertificates::fingerprint(&certified.chain[0]), text("fingerprint"));
        assert!(ServerCertificates::is_self_signed(&certified.chain[0]));
    }
    // Servi par ce serveur, avec sa cle.
    for mode in [pfx.display().to_string(), "auto".into()] {
        let options = ApiOptions {
            tls: mode,
            tls_pfx_password: Some(text("pfxPassword").into()),
            tls_directory: Some(tls.path().to_owned()),
            ..options()
        };
        let api = ApiServer::start(options, context(&base.db)).await.unwrap();
        assert_eq!(api.tls_fingerprint(), Some(text("fingerprint")));
        let https = Http::on(port_of(api.https_address.as_ref().unwrap()), true);
        assert_eq!(https.get("/api/health").await.status, 200);
        api.stop().await;
    }
}

/// Verifie un `id_token` comme le ferait une application, avec la cle publiee.
fn check_signature(token: &str, jwks: &Value) {
    let decode = |text: &str| URL_SAFE_NO_PAD.decode(text).unwrap();
    let key = &jwks["keys"][0];
    let key = RsaPublicKeyComponents {
        n: decode(key["n"].as_str().unwrap()),
        e: decode(key["e"].as_str().unwrap()),
    };
    let (signed, signature) = token.rsplit_once('.').unwrap();
    key.verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &decode(signature))
        .unwrap();
}

/// Ecrit une installation comme le fait le C#, puis la lui fait reprendre.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_this_server_wrote_works_with_the_csharp_server() {
    let base = TestDatabase::new().await;
    let db = &base.db;
    add_station(db, "DEMO", "Radio de démonstration").await;
    let users = UserService::new(db);
    users
        .upsert(&account("julie", Some("motdepasse1"), UserRole::Host, &["DEMO"]), None)
        .await
        .unwrap();
    users
        .upsert(&account("admin", Some("motdepasse2 é"), UserRole::Admin, &[]), None)
        .await
        .unwrap();
    let clock = TestClock::at(&DateTime::utc_now().to_string());
    let options = ApiOptions {
        token_lifetime: Some(TimeDelta::days(36_500)),
        clock: Some(system_clock()),
        ..own_secret(&clock)
    };
    let api = ApiServer::start_with(options, context(db), common::web_login).await.unwrap();
    let http = Http::new(&api);
    let login = json!({ "username": "julie", "password": "motdepasse1", "clientName": "poste du studio", "remember": true });
    let login = http.post("/api/auth/login", login).await.json();
    let form = "Username=julie&Password=motdepasse1";
    let web = Http::bare(&api)
        .send("POST", "/admin/login", "application/x-www-form-urlencoded", form)
        .await;
    let ended = http.login("julie", "motdepasse1").await.json()["token"].clone();
    assert_eq!(
        http.bearer(ended.as_str().unwrap())
            .post("/api/auth/logout", Value::Null)
            .await
            .status,
        204
    );

    let service = totp_service(&api, db, &clock);
    let admin = users.check_password("admin", "motdepasse2 é").await.unwrap().unwrap();
    let first = service.issue_challenge(&admin, TotpStep::Enroll).unwrap();
    let first = service.read_challenge(&first, TotpStep::Enroll).unwrap();
    let secret = service.begin_enrollment(&admin, &first).await.unwrap().unwrap().secret;
    // Le code d'avant : celui du moment servira a la reprise.
    let code = totp::code(&totp::from_base32(&secret).unwrap(), totp::step_at(clock.now()) - 1);
    let confirmed = service.confirm_enrollment(&admin, &first, &code, None, None).await.unwrap();
    let TotpOutcome::Accepted { recovery_codes } = confirmed else {
        panic!("enrolement refuse")
    };

    let signer = OidcProvider::new(OidcOptions::new("https://radio.test", "radio.test", vec![]), db).signer;
    let claims = json!({ "sub": "2", "é": "à" });
    let id_token = signer.sign(claims.as_object().unwrap()).await.unwrap();
    let jwks = signer.jwks().await.unwrap();
    check_signature(&id_token, &jwks);
    let tls = base.dir.join("tls");
    let (certified, created) = ServerCertificates::load_or_create(&tls).unwrap();
    assert!(created);

    let written = json!({
        "bearer": login["token"],
        "renewal": login["renewalToken"],
        "cookie": web.read("cookie:radio_admin"),
        "ended": ended,
        "totp": secret.replace(' ', ""),
        "recovery": recovery_codes,
        "challenge": service.issue_challenge(&admin, TotpStep::Verify).unwrap(),
        "idToken": id_token,
        "jwks": jwks,
        "purposes": PURPOSES,
        "protected": api.services().admin.protector(&PURPOSES).protect(PROTECTED.as_bytes()).await.unwrap(),
        "fingerprint": ServerCertificates::fingerprint(&certified.chain[0]),
        "certificate": std::fs::read_to_string(ServerCertificates::certificate_path(&tls)).unwrap(),
        "key": std::fs::read_to_string(ServerCertificates::key_path(&tls)).unwrap(),
        "tables": dump(db).await,
    });
    // Le fichier du C# dit ce que le serveur suivant lira : les memes tables, les memes colonnes et les memes types.
    let shape = |tables: &Value| -> Vec<String> {
        let kind = |v: &Value| if v.is_number() { 'n' } else { 't' };
        let mut lines: Vec<String> = Vec::new();
        for (table, rows) in tables.as_object().unwrap() {
            for (name, value) in rows.as_array().unwrap().iter().flat_map(|r| r.as_object().unwrap()) {
                if !value.is_null() {
                    lines.push(format!("{table}.{name} {}", kind(value)));
                }
            }
        }
        lines.sort();
        lines.dedup();
        lines
    };
    assert_eq!(shape(&written["tables"]), shape(&installation()["tables"]));
    api.stop().await;

    let Some(reference) = reference() else { return };
    let file = base.dir.write("installation.json", written.to_string());
    run(Command::new("dotnet").arg(reference).arg("verify").arg(file)).await;
}

/// Le vrai client C# : connexion, deuxieme etape, reprise, renouvellement, comptes, certificat epingle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_csharp_client_works_with_this_server() {
    let Some(reference) = reference() else { return };
    let base = TestDatabase::new().await;
    add_station(&base.db, "DEMO", "Radio de démonstration").await;
    let users = UserService::new(&base.db);
    let mut julie = account("julie", Some("motdepasse1"), UserRole::Host, &["DEMO"]);
    julie.display_name = "Julie".into();
    let mut admin = account("admin", Some("motdepasse2"), UserRole::Admin, &[]);
    admin.display_name = "Admin".into();
    users.upsert(&julie, None).await.unwrap();
    users.upsert(&admin, None).await.unwrap();
    let options = ApiOptions {
        jwt_secret: None,
        tls: "auto".into(),
        tls_directory: Some(base.dir.join("tls")),
        totp: true,
        totp_reverify: Some(TimeDelta::hours(2)),
        ..options()
    };
    let api = ApiServer::start(options, context(&base.db)).await.unwrap();
    let http = format!("http://127.0.0.1:{}", port(&api));
    let https = format!("https://127.0.0.1:{}", port_of(api.https_address.as_ref().unwrap()));
    run(Command::new("dotnet").arg(reference).arg("client").arg(http).arg(https)).await;
}

fn reference() -> Option<String> {
    let reference = std::env::var("RADIO_REFERENCE_API").ok().filter(|r| !r.is_empty());
    if reference.is_none() {
        eprintln!("face au C# : ignore, RADIO_REFERENCE_API est absente (chemin de reference-server-api.dll)");
    }
    reference
}

async fn run(command: &mut Command) {
    let output = tokio::task::block_in_place(|| command.output().unwrap());
    let text = String::from_utf8_lossy(&output.stdout);
    println!("{text}");
    assert!(output.status.success(), "{text}\n{}", String::from_utf8_lossy(&output.stderr));
}
