//! Bases, dossiers, horloge et connexions jetables des tests.
#![allow(dead_code)]

pub mod logs;
pub mod phone;
pub mod wire;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::TimeDelta;
use radio_contracts::{DateTime, UserRole, UserUpsertRequest, contract_version};
use radio_server_api::http::{Ctx, Routes, body, redirect};
use radio_server_api::security::RouteDecision;
use radio_server_api::{ApiContext, ApiOptions, ApiServer, Clock};
use radio_server_core::security::ServerSecretBox;
use radio_server_data::{AuditRow, DbProvider, RadioDb, Station, UserRow, params};
use serde_json::{Value, json};
use wire::Answer;

/// Cle des secrets en base, la meme que celle du projet de reference.
pub const SECRETS_KEY: [u8; 32] = {
    let mut key = [0; 32];
    let mut i = 0;
    while i < 32 {
        key[i] = i as u8 + 1;
        i += 1;
    }
    key
};

pub const JWT_SECRET: &str = "secret-de-test-suffisamment-long";

/// Dossier efface a la fin du test.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("radio-api-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join(&self, name: impl AsRef<Path>) -> PathBuf {
        self.0.join(name)
    }

    pub fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Base d'un test : SQLite dans un dossier jetable, ou MariaDB.
pub struct TestDatabase {
    pub dir: TempDir,
    pub db: RadioDb,
    /// Nom de la base MariaDB, qui reste si le test echoue.
    maria: Option<String>,
}

impl TestDatabase {
    pub async fn new() -> Self {
        let dir = TempDir::new();
        let db = open(&dir.join("radio.db"));
        db.initialize_schema().await.unwrap();
        Self { dir, db, maria: None }
    }

    /// `None` sans `RADIO_TEST_MARIADB` (chaine de connexion du C#) : le test s'arrete la.
    pub async fn maria() -> Option<Self> {
        let Some(server) = std::env::var("RADIO_TEST_MARIADB").ok().filter(|s| !s.is_empty()) else {
            eprintln!("test MariaDB ignore : RADIO_TEST_MARIADB est absente (chaine de connexion d'un serveur jetable)");
            return None;
        };
        let name = format!("radio_api_{}", uuid::Uuid::new_v4().simple());
        let db = RadioDb::open(DbProvider::MariaDb, &format!("{server};Database={name}")).unwrap();
        db.initialize_schema().await.unwrap();
        Some(Self {
            dir: TempDir::new(),
            db,
            maria: Some(name),
        })
    }

    pub fn is_maria(&self) -> bool {
        self.maria.is_some()
    }

    pub async fn drop(self) {
        if let Some(name) = &self.maria {
            sql(&self.db, &format!("DROP DATABASE `{name}`")).await;
        }
    }
}

pub fn open(file: &Path) -> RadioDb {
    RadioDb::open(DbProvider::Sqlite, &format!("Data Source={}", file.display())).unwrap()
}

pub async fn sql(db: &RadioDb, sql: &str) {
    db.context().execute(sql, &params![]).await.unwrap();
}

pub async fn add_station(db: &RadioDb, code: &str, name: &str) -> i32 {
    let mut station = Station {
        code: code.into(),
        name: name.into(),
        ..Default::default()
    };
    db.context().add(&mut station).await.unwrap();
    station.id
}

pub fn account(username: &str, password: Option<&str>, role: UserRole, stations: &[&str]) -> UserUpsertRequest {
    UserUpsertRequest {
        username: username.into(),
        display_name: username.into(),
        password: password.map(Into::into),
        role,
        is_enabled: true,
        allowed_stations: (!stations.is_empty()).then(|| stations.iter().map(|s| (*s).to_owned()).collect()),
        ..Default::default()
    }
}

pub async fn user(db: &RadioDb, name: &str) -> UserRow {
    let found = db
        .context()
        .query::<UserRow>()
        .filter("`Username` = ?", params![name])
        .first()
        .await;
    found.unwrap().expect("compte absent")
}

/// Lignes d'audit d'une action, dans l'ordre.
pub async fn audit(db: &RadioDb, action: &str) -> Vec<AuditRow> {
    let mut ctx = db.context();
    let rows = ctx.query::<AuditRow>().filter("`Action` = ?", params![action]).order_by("`Id`");
    rows.to_list().await.unwrap()
}

/// Horloge que le test avance.
#[derive(Clone)]
pub struct TestClock(Arc<Mutex<DateTime>>);

impl TestClock {
    pub fn at(text: &str) -> Self {
        Self(Arc::new(Mutex::new(DateTime::parse(text).unwrap())))
    }

    pub fn now(&self) -> DateTime {
        *self.0.lock().unwrap()
    }

    pub fn advance(&self, by: TimeDelta) {
        let mut now = self.0.lock().unwrap();
        *now = *now + by;
    }

    pub fn clock(&self) -> Clock {
        let clock = self.clone();
        Arc::new(move || clock.now())
    }
}

/// Reglages d'un serveur de test : boucle locale, port libre.
pub fn options() -> ApiOptions {
    ApiOptions {
        bind_address: std::net::Ipv4Addr::LOCALHOST.into(),
        port: 0,
        tls_port: 0,
        jwt_secret: Some(JWT_SECRET.into()),
        ..Default::default()
    }
}

pub fn context(db: &RadioDb) -> ApiContext {
    let mut context = ApiContext::new(db, "test");
    context.secrets = Some(Arc::new(ServerSecretBox::from_key(&SECRETS_KEY)));
    context
}

pub fn port_of(address: &str) -> u16 {
    address.rsplit(':').next().unwrap().parse().unwrap()
}

pub fn port(api: &ApiServer) -> u16 {
    port_of(&api.base_address)
}

/// Un poste, ou un navigateur : ses en-tetes accompagnent chaque demande. Une connexion par demande.
#[derive(Clone)]
pub struct Http {
    port: u16,
    tls: bool,
    headers: Vec<(String, String)>,
}

impl Http {
    /// En-tete de contrat de cette version.
    pub fn new(api: &ApiServer) -> Self {
        Self::bare(api).with("X-Radio-Contract", &contract_version::full())
    }

    pub fn bare(api: &ApiServer) -> Self {
        Self::on(port(api), api.base_address.starts_with("https"))
    }

    pub fn on(port: u16, tls: bool) -> Self {
        let headers = vec![("Host".into(), "localhost".into()), ("Connection".into(), "close".into())];
        Self { port, tls, headers }
    }

    pub fn with(&self, name: &str, value: &str) -> Self {
        let mut http = self.clone();
        http.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        http.headers.push((name.into(), value.into()));
        http
    }

    pub fn bearer(&self, token: &str) -> Self {
        self.with("Authorization", &format!("Bearer {token}"))
    }

    pub async fn get(&self, target: &str) -> Answer {
        wire::send(self.port, self.tls, "GET", target, &self.headers, b"").await
    }

    pub async fn send(&self, method: &str, target: &str, kind: &str, body: &str) -> Answer {
        let mut http = self.with("Content-Length", &body.len().to_string());
        if !body.is_empty() {
            http = http.with("Content-Type", kind);
        }
        wire::send(http.port, http.tls, method, target, &http.headers, body.as_bytes()).await
    }

    /// `null` : sans corps.
    pub async fn post(&self, target: &str, body: Value) -> Answer {
        let body = if body.is_null() { String::new() } else { body.to_string() };
        self.send("POST", target, "application/json", &body).await
    }

    pub async fn put(&self, target: &str, body: Value) -> Answer {
        self.send("PUT", target, "application/json", &body.to_string()).await
    }

    pub async fn delete(&self, target: &str) -> Answer {
        self.send("DELETE", target, "", "").await
    }

    pub async fn login(&self, username: &str, password: &str) -> Answer {
        let body = json!({ "username": username, "password": password, "clientName": "poste-test" });
        self.post("/api/auth/login", body).await
    }
}

/// Route de test qui ouvre la session de l'administration : la page de connexion viendra avec les autres pages.
pub fn web_login(routes: &mut Routes) {
    routes.post(
        "/admin/login",
        RouteDecision::Public("connexion par mot de passe"),
        async |mut ctx: Ctx| {
            let form = ctx.form(body::AUTH_LIMIT).await?.unwrap();
            let found = ctx
                .users
                .check_password(form.first("Username").unwrap(), form.first("Password").unwrap())
                .await?;
            let mut user = found.expect("mot de passe");
            ctx.users.touch_login(&mut user).await?;
            ctx.admin.sign_in(&ctx, &user).await?;
            ctx.audit
                .log(&user.username, "login", None, Some("administration web"), ctx.remote())
                .await;
            Ok(redirect("/admin"))
        },
    );
}
