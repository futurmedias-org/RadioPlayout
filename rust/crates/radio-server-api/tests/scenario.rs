//! Egalite avec le vrai serveur C# : les memes requetes, octet pour octet, contre le serveur Rust, et le meme texte en reponse (codes, en-tetes, corps, journal
//! d'audit, tables). `tests/golden/*.txt` vient de `rust/tools/reference-server-api`.
//!
//! Un scenario de `tests/scenarios` a une etape JSON par ligne ; la premiere est la configuration du serveur. Etapes :
//! - `{"station":{…}}`, `{"user":{…}}`, `{"sql":"…"}` : la base ; `{"clock":secondes}` avance l'horloge des codes et des sessions ;
//! - `{"GET":"/…","as":jeton,"cookie":session,"headers":{…},"body":…|"text":…|"form":{…},"tls":true,"keep":{"nom":"ou"},"note":"…"}` : une requete ;
//! - `{"login":compte,"password":…,"as":"nom"}` : la page de connexion de l'administration web ;
//! - `{"jwt":jeton}`, `{"dump":"SELECT …"}` : montre un jeton, une table ; `{"let":{"nom":"valeur"}}`.
//!
//! `{nom}` reprend une valeur retenue, `{totp:nom:+1}` le code d'une cle, `{url:nom}` la valeur echappee. Dans le texte compare, une valeur retenue est remplacee
//! par son nom et une date proche de maintenant par son ecart.

mod common;

use std::collections::HashMap;
use std::fmt::Write;
use std::path::PathBuf;

use chrono::{Datelike, TimeDelta};
use common::wire::{self, Answer};
use common::{TestClock, TestDatabase, context, options, port, port_of, sql};
use radio_contracts::{DateTime, UserRole, UserUpsertRequest, contract_version, json};
use radio_server_api::oidc::{OidcClient, OidcOptions};
use radio_server_api::security::{LoginThrottleOptions, UserService, totp};
use radio_server_api::{ApiServer, http};
use radio_server_data::{DbError, DbRow, FromRow, Station, params};
use ring::digest::{SHA256, digest};
use serde_json::Value;

/// Un scenario joue contre le serveur Rust.
struct Player<'a> {
    base: &'a TestDatabase,
    /// Valeurs retenues, la derniere a la fin : deux jetons de la meme seconde sont egaux, le plus recent donne son nom.
    kept: Vec<(String, String)>,
    out: String,
    clock: Option<TestClock>,
}

fn is_seed(line: &str) -> bool {
    line.starts_with("{\"station\"") || line.starts_with("{\"user\"")
}

fn first(step: &Value) -> (&str, &Value) {
    let (kind, value) = step.as_object().unwrap().iter().next().unwrap();
    (kind, value)
}

fn seconds(value: &Value) -> Option<TimeDelta> {
    Some(TimeDelta::milliseconds((value.as_f64()? * 1000.0) as i64))
}

fn throttle(of: &Value) -> LoginThrottleOptions {
    let (t, d) = (&of["throttle"], LoginThrottleOptions::default());
    LoginThrottleOptions {
        max_failures_per_account: t["account"].as_u64().map_or(d.max_failures_per_account, |n| n as usize),
        max_failures_per_address: t["address"].as_u64().map_or(d.max_failures_per_address, |n| n as usize),
        window: seconds(&t["window"]).unwrap_or(d.window),
        lock_for: seconds(&t["lock"]).unwrap_or(d.lock_for),
    }
}

/// Une ligne d'un `SELECT`, telle que la montre .NET.
struct Shown(String);

impl FromRow for Shown {
    fn from_row(row: &DbRow) -> Result<Self, DbError> {
        let mut cells = Vec::new();
        for i in 0..row.len() {
            let sqlite = matches!(row, DbRow::Sqlite(_));
            let text = if sqlite {
                row.get::<Option<String>>(i)?
            } else if let Some(text) = row
                .get::<Option<String>>(i)
                .ok()
                .filter(|t| !t.iter().any(|t| t.contains(char::is_control)))
            {
                // MariaDB rend les nombres et les dates en binaire : tout autre texte est du texte.
                text
            } else if let Some(date) = row.get::<DateTime>(i).ok().filter(|d| (2000..2100).contains(&d.naive().year())) {
                Some(date.naive().format("%Y-%m-%d %H:%M:%S%.f").to_string())
            } else if let Ok(number) = row.get::<Option<i64>>(i) {
                number.map(|n| n.to_string())
            } else if let Ok(flag) = row.get::<Option<bool>>(i) {
                flag.map(|f| i32::from(f).to_string())
            } else {
                row.get::<Option<String>>(i)?
            };
            cells.push(text.unwrap_or_else(|| "<null>".into()));
        }
        Ok(Shown(cells.join(" | ")))
    }
}

impl Player<'_> {
    async fn play(mut self, script: &str) -> String {
        let lines: Vec<&str> = script.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).collect();
        let settings: Value = serde_json::from_str(lines[0]).unwrap();
        let seeds = lines[1..].iter().take_while(|l| is_seed(l)).count();
        for line in &lines[1..=seeds] {
            self.seed(&serde_json::from_str(line).unwrap()).await;
        }
        let api = self.start(&settings).await;
        self.keep("port", port(&api).to_string());
        if let Some(address) = &api.https_address {
            self.keep("tls_port", port_of(address).to_string());
        }
        if let Some(fingerprint) = api.tls_fingerprint() {
            self.keep("fingerprint", fingerprint.to_owned());
        }
        for line in &lines[seeds + 1..] {
            let step = self.fill(line);
            self.step(&api, &serde_json::from_str(&step).unwrap_or_else(|e| panic!("{e} : {step}")))
                .await;
        }
        api.stop().await;
        self.out
    }

    async fn start(&mut self, o: &Value) -> ApiServer {
        let dir = &self.base.dir;
        self.clock = o["clock"].as_str().map(TestClock::at);
        let text = |name: &str| o[name].as_str().map(str::to_owned);
        let mut options = options();
        options.tls = text("tls").unwrap_or(options.tls);
        options.tls_directory = Some(dir.join("tls"));
        options.http = text("http").unwrap_or(options.http);
        options.trusted_proxies = text("trusted");
        options.login_throttle = throttle(o);
        options.totp = o["totp"].as_bool().unwrap_or(false);
        options.clock = self.clock.as_ref().map(TestClock::clock);
        options.totp_reverify = seconds(&o["reverify"]);
        options.session_remember = seconds(&o["remember"]).or(options.session_remember).filter(|d| !d.is_zero());
        if let Some(oidc) = o.get("oidc") {
            let client = |c: &Value| {
                let id = c["id"].as_str().unwrap();
                let own = |name: &str| c[name].as_str().map(str::to_owned);
                OidcClient {
                    id: id.to_owned(),
                    redirect_uri: own("redirect").unwrap(),
                    secret_file: dir.write(&format!("{id}.secret"), own("secret").unwrap()).display().to_string(),
                    legacy_min_role: c["minRole"].as_str().map(|r| UserRole::parse(r).unwrap()),
                    label: own("label"),
                    url: own("url"),
                }
            };
            let clients = oidc["clients"].as_array().unwrap().iter().map(client).collect();
            options.oidc = Some(OidcOptions {
                plain_backchannel: oidc["plain"].as_bool().unwrap_or(false),
                throttle: Some(throttle(oidc)),
                ..OidcOptions::new(oidc["issuer"].as_str().unwrap(), oidc["domain"].as_str().unwrap(), clients)
            });
        }
        ApiServer::start_with(options, context(&self.base.db), common::web_login)
            .await
            .unwrap()
    }

    async fn seed(&self, step: &Value) {
        let (kind, value) = first(step);
        if kind == "station" {
            let mut station = Station {
                code: value["code"].as_str().unwrap().into(),
                name: value["name"].as_str().unwrap().into(),
                is_enabled: value.get("off").is_none(),
                ..Default::default()
            };
            self.base.db.context().add(&mut station).await.unwrap();
        } else {
            let request: UserUpsertRequest = json::WEB.from_str(&value.to_string()).unwrap();
            UserService::new(&self.base.db).upsert(&request, None).await.unwrap();
        }
    }

    async fn step(&mut self, api: &ApiServer, step: &Value) {
        let (kind, value) = first(step);
        match kind {
            "station" | "user" => self.seed(step).await,
            "clock" => self.clock.as_ref().unwrap().advance(seconds(value).unwrap()),
            "sql" => sql(&self.base.db, value.as_str().unwrap()).await,
            "dump" => {
                let rows: Vec<Shown> = self.base.db.context().rows(value.as_str().unwrap(), &params![]).await.unwrap();
                for Shown(row) in rows {
                    let row = self.mask(&row);
                    writeln!(self.out, "| {row}").unwrap();
                }
                self.out.push('\n');
            }
            "jwt" => {
                let parts: Vec<&str> = value.as_str().unwrap().split('.').collect();
                // Un jeton porteur a trois morceaux, celui de la deuxieme etape deux ; le dernier est la signature.
                for part in &parts[..parts.len() - 1] {
                    let bytes = base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, part).unwrap();
                    let mut text = self.mask(std::str::from_utf8(&bytes).unwrap());
                    for name in ["st", "n", "sid"] {
                        let key = format!("\"{name}\":\"");
                        if let Some(start) = text.find(&key).map(|i| i + key.len()) {
                            let end = start + text[start..].find('"').unwrap();
                            text.replace_range(start..end, &format!("<{}>", end - start));
                        }
                    }
                    writeln!(self.out, "{text}").unwrap();
                }
                self.out.push('\n');
            }
            "let" => {
                for (name, value) in value.as_object().unwrap() {
                    self.keep(name, value.as_str().unwrap().to_owned());
                }
            }
            "login" => {
                let (user, password) = (value.as_str().unwrap(), step["password"].as_str().unwrap());
                let body = format!("Username={}&Password={password}", http::url::escape(user));
                let headers = [
                    ("Host", "radio.test"),
                    ("Connection", "close"),
                    ("Content-Type", "application/x-www-form-urlencoded"),
                    ("Content-Length", &body.len().to_string()),
                ]
                .map(|(n, v)| (n.to_owned(), v.to_owned()));
                let answer = wire::send(port(api), false, "POST", "/admin/login", &headers, body.as_bytes()).await;
                self.keep(step["as"].as_str().unwrap(), answer.read("cookie:radio_admin"));
                self.show(&format!("connexion web de {user}"), &answer, true);
            }
            method => self.request(api, method, value.as_str().unwrap(), step).await,
        }
    }

    async fn request(&mut self, api: &ApiServer, method: &str, target: &str, step: &Value) {
        let mut headers = vec![
            ("Host".to_owned(), "radio.test".to_owned()),
            ("X-Radio-Contract".to_owned(), contract_version::full()),
            ("Connection".to_owned(), "close".to_owned()),
        ];
        let mut set = |name: &str, value: Option<&str>| {
            headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            headers.extend(value.map(|v| (name.to_owned(), v.to_owned())));
        };
        let mut body = String::new();
        if let Some(json) = step.get("body") {
            set("Content-Type", Some("application/json"));
            body = json.to_string();
        }
        if let Some(text) = step["text"].as_str() {
            body = text.to_owned();
        }
        if let Some(form) = step["form"].as_object() {
            set("Content-Type", Some("application/x-www-form-urlencoded"));
            let field = |(name, value): (&String, &Value)| format!("{name}={}", http::url::escape(value.as_str().unwrap()));
            body = form.iter().map(field).collect::<Vec<_>>().join("&");
        }
        if let Some(token) = step["as"].as_str() {
            set("Authorization", Some(&format!("Bearer {token}")));
        }
        if let Some(cookie) = step["cookie"].as_str() {
            set("Cookie", Some(&format!("radio_admin={cookie}")));
        }
        for (name, value) in step["headers"].as_object().into_iter().flatten() {
            set(name, value.as_str());
        }
        if !body.is_empty() || ["POST", "PUT"].contains(&method) {
            set("Content-Length", Some(&body.len().to_string()));
        }
        let tls = step.get("tls").is_some();
        let to = if tls {
            port_of(api.https_address.as_ref().unwrap())
        } else {
            port(api)
        };
        let answer = wire::send(to, tls, method, target, &headers, body.as_bytes()).await;
        for (name, at) in step["keep"].as_object().into_iter().flatten() {
            let value = answer.read(at.as_str().unwrap());
            self.keep(name, value);
        }
        let note = step["note"].as_str().map(|n| format!("   ({n})")).unwrap_or_default();
        self.show(
            &format!("{}{method} {target}{note}", if tls { "https " } else { "" }),
            &answer,
            false,
        );
    }

    /// `login` : la connexion web, dont seules comptent la redirection et la session posee.
    fn show(&mut self, title: &str, answer: &Answer, login: bool) {
        const TRANSPORT: [&str; 5] = ["date", "server", "content-length", "transfer-encoding", "connection"];
        const LOGIN: [&str; 5] = ["location", "cache-control", "pragma", "expires", "set-cookie"];
        let title = self.mask(title);
        writeln!(self.out, "== {title}\n{}", answer.status).unwrap();
        let mut headers: Vec<_> = answer.headers.iter().filter(|(n, _)| !TRANSPORT.contains(&n.as_str())).collect();
        headers.retain(|(n, _)| !login || LOGIN.contains(&n.as_str()));
        headers.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, value) in headers {
            let value = self.mask(value);
            writeln!(self.out, "{name}: {value}").unwrap();
        }
        if !answer.body.is_empty() && !login {
            let kind = answer.header("content-type").unwrap_or_default();
            let mut content = answer.content();
            if self.base.is_maria() && title.contains("GET /api/users") && content.starts_with(b"[") {
                // Les comptes sortent dans l'ordre alphabetique de la base : celui de MariaDB ignore la casse.
                let mut users: Vec<Value> = serde_json::from_slice(&content).unwrap();
                users.sort_by_key(|u| u["username"].as_str().unwrap().to_owned());
                content = serde_json::to_vec(&users).unwrap();
            }
            if kind.contains("json") || kind.starts_with("text/") {
                content = self.mask(std::str::from_utf8(&content).unwrap()).into_bytes();
            }
            let readable = !kind.starts_with("font/") && content.len() < 20_000 && answer.header("content-encoding").is_none();
            let shown = if readable {
                String::from_utf8(content).unwrap()
            } else {
                let print: String = digest(&SHA256, &content).as_ref()[..8].iter().map(|b| format!("{b:02X}")).collect();
                format!("<{} octets, {print}>", content.len())
            };
            writeln!(self.out, "{shown}").unwrap();
        }
        self.out.push('\n');
    }

    fn keep(&mut self, name: &str, value: String) {
        self.kept.retain(|(n, _)| n != name);
        self.kept.push((name.to_owned(), value));
    }

    fn kept(&self, name: &str) -> &str {
        let found = self.kept.iter().find(|(n, _)| n == name);
        &found.unwrap_or_else(|| panic!("valeur inconnue : {name}")).1
    }

    fn fill(&self, line: &str) -> String {
        let mut out = String::new();
        let mut rest = line;
        while let Some(open) = rest.find('{') {
            out += &rest[..open];
            rest = &rest[open..];
            let name = rest.find('}').map(|close| &rest[1..close]);
            let is_name = |n: &&str| {
                !n.is_empty()
                    && n.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_:+-".contains(&b))
            };
            let Some(name) = name.filter(is_name) else {
                out.push('{');
                rest = &rest[1..];
                continue;
            };
            rest = &rest[name.len() + 2..];
            let parts: Vec<&str> = name.split(':').collect();
            out += &match parts[..] {
                ["totp", key, ..] => {
                    let step = totp::step_at(self.clock.as_ref().unwrap().now()) + parts.get(2).map_or(0, |s| s.parse::<i64>().unwrap());
                    totp::code(&totp::from_base32(self.kept(key)).unwrap(), step)
                }
                ["url", name] => http::url::escape(self.kept(name)),
                _ => self.kept(name).replace('\\', "\\\\").replace('"', "\\\""),
            };
        }
        out + rest
    }

    fn mask(&self, text: &str) -> String {
        let mut text = text.to_owned();
        let mut kept: Vec<_> = self.kept.iter().rev().filter(|(_, v)| !v.is_empty()).collect();
        kept.sort_by_key(|(_, v)| std::cmp::Reverse(v.chars().count()));
        for (name, value) in kept {
            text = text.replace(value, &format!("<{name}>"));
        }
        let mut text = near_dates(&text);
        for (from, to, with) in [("\"qrRows\":[", "]", ""), ("\"uptimeSeconds\":", ",", "0")] {
            if let Some(start) = text.find(from).map(|i| i + from.len()) {
                let end = start + text[start..].find(to).unwrap();
                text.replace_range(start..end, with);
            }
        }
        text
    }
}

/// Dates et secondes Unix proches de maintenant : leur ecart en minutes.
fn near_dates(text: &str) -> String {
    let now = DateTime::utc_now();
    let near = |at: DateTime| {
        let minutes = ((at - now).num_milliseconds() as f64 / 60_000.0).round() as i64;
        (minutes.abs() <= 400 * 1440).then(|| {
            if minutes == 0 {
                "<now>".into()
            } else {
                format!("<now{minutes:+}min>")
            }
        })
    };
    let bytes = text.as_bytes();
    let digits = |from: usize| bytes[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let mut out = String::new();
    let (mut at, mut done) = (0, 0);
    while at < bytes.len() {
        let alone = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
        let mut found = None;
        if bytes[at].is_ascii_digit() && alone {
            let shape = b"dddd-dd-dd?dd:dd:dd";
            let fits = |(b, s): (&u8, &u8)| match s {
                b'd' => b.is_ascii_digit(),
                b'?' => matches!(b, b'T' | b' '),
                s => b == s,
            };
            if bytes.len() >= at + shape.len() && bytes[at..].iter().zip(shape).all(fits) {
                let mut end = at + shape.len();
                if bytes.get(end) == Some(&b'.') {
                    end += 1 + digits(end + 1);
                }
                let date = DateTime::parse(&format!("{}Z", text[at..end].replace(' ', "T"))).unwrap();
                end += usize::from(bytes.get(end) == Some(&b'Z'));
                found = near(date).map(|n| (n, end));
            } else if digits(at) == 10 && !bytes.get(at + 10).is_some_and(u8::is_ascii_alphabetic) {
                let date = chrono::DateTime::from_timestamp(text[at..at + 10].parse().unwrap(), 0).unwrap();
                found = near(date.into()).map(|n| (n, at + 10));
            }
        }
        if let Some((shown, end)) = found {
            out += &text[done..at];
            out += &shown;
            (at, done) = (end, end);
        } else {
            at += 1;
        }
    }
    out + &text[done..]
}

fn file(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{} : {e}", path.display()))
}

async fn check(name: &str, base: TestDatabase) {
    let player = Player {
        base: &base,
        kept: Vec::new(),
        out: String::new(),
        clock: None,
    };
    let ours = player.play(&file(&format!("scenarios/{name}.jsonl"))).await;
    let theirs = file(&format!("golden/{name}.txt"));
    // Une reponse par bloc : le premier ecart suffit, avec ce qui le precede.
    let blocks = |text: &str| text.split("\n\n==").map(str::to_owned).collect::<Vec<_>>();
    let (a, b) = (blocks(&theirs), blocks(&ours));
    let mut differences = String::new();
    for (i, (c, r)) in a.iter().zip(&b).enumerate() {
        if c != r {
            write!(differences, "\n--- {name}, bloc {i}, C#\n{c}\n--- Rust\n{r}\n").unwrap();
        }
    }
    assert!(differences.is_empty(), "{differences}");
    assert_eq!(a.len(), b.len(), "{name}");
    base.drop().await;
}

macro_rules! scenarios {
    ($($name:ident => $file:literal),+ $(,)?) => {
        const ALL: &[&str] = &[$($file),+];

        $(
            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn $name() {
                check($file, TestDatabase::new().await).await;
            }
        )+
    };
}

scenarios! {
    accounts => "accounts",
    names_and_case => "case",
    throttle_behind_a_proxy => "throttle",
    second_factor => "totp",
    sessions => "sessions",
    remember => "remember",
    remember_refused => "remember-off",
    admin_web => "admin",
    https => "https",
    https_only => "https-only",
    applications => "oidc",
}

/// MariaDB repond comme SQLite, a la casse des noms pres.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn everything_on_maria_db() {
    for name in ALL.iter().filter(|n| **n != "case") {
        let Some(base) = TestDatabase::maria().await else { return };
        check(name, base).await;
    }
}

/// Un scenario oublie ici ne serait pas joue.
#[test]
fn every_scenario_is_played() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/scenarios");
    let files: HashMap<String, ()> = std::fs::read_dir(dir)
        .unwrap()
        .map(|f| (f.unwrap().path().file_stem().unwrap().to_str().unwrap().to_owned(), ()))
        .collect();
    assert_eq!(files.len(), ALL.len());
    assert!(ALL.iter().all(|name| files.contains_key(*name)));
}
