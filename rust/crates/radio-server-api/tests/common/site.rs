//! Un serveur dont on visite l'administration : celui de ce depot, ou le vrai serveur C# (`rust/tools/reference-server-api serve`), sur la meme base et avec les
//! memes reglages. Ce que le navigateur recoit s'ecrit dans un texte, compare a `tests/golden/admin`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write as _};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::TimeDelta;
use radio_audio::analysis::AudioAnalyzer;
use radio_audio::decoding::FfmpegDecoderFactory;
use radio_contracts::{DateTime, station_hosting_states as states};
use radio_server_api::hosting::{
    SingleStationHosting, StationHost, StationHosting, StationHostingStatus, StationRuntime, StationRuntimeObserver, Suspension,
};
use radio_server_api::oidc::{OidcClient, OidcOptions};
use radio_server_api::security::totp;
use radio_server_api::{ApiError, ApiServer, Result};
use radio_server_core::CoreError;
use radio_server_core::alerts::DiscordWebhookClient;
use radio_server_core::encoders::HouseIcecastOptions;
use radio_server_core::secours::SecoursCoverage;
use radio_server_data::{DbError, DbRow, FromRow, RadioDb, Station, params};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::common::station::{start_host, station_options};
use crate::common::wire::{self, Answer};
use crate::common::{TestClock, TestDatabase, context, options, port};
use crate::html::{self, Form};

/// Chemin de `Radio.Server.Tests.dll` (le projet de reference compile) : les textes de reference se reecrivent au lieu d'etre compares.
pub const REFERENCE: &str = "RADIO_ADMIN_REFERENCE";

/// Celui de tous les comptes de ces essais.
pub const PASSWORD: &str = "motdepasse1";

pub async fn station_id(db: &RadioDb, code: &str) -> i32 {
    let mut ctx = db.context();
    let found = ctx.query::<Station>().filter("`Code` = ?", params![code]).first().await;
    found.unwrap().expect("station absente").id
}

pub struct Line(pub String);

impl FromRow for Line {
    fn from_row(row: &DbRow) -> std::result::Result<Self, DbError> {
        row.get(0).map(Line)
    }
}

pub struct Site<'a> {
    pub base: &'a TestDatabase,
    pub port: u16,
    server: Server,
    clock: Option<TestClock>,
    /// Ce que les navigateurs ont vu.
    seen: Mutex<Seen>,
}

#[allow(clippy::large_enum_variant)]
enum Server {
    Rust {
        api: ApiServer,
        hosts: Vec<Arc<StationHost>>,
        gate: watch::Sender<bool>,
    },
    Reference(Mutex<Reference>),
}

struct Reference {
    process: Child,
    orders: ChildStdin,
    answers: BufReader<ChildStdout>,
}

struct Seen {
    text: String,
    /// Le dossier de l'essai, dont le nom change a chaque fois.
    dir: String,
    headers: Vec<String>,
    /// La mise en page autour du contenu, a la reponse precedente.
    frame: Vec<String>,
    /// Les contenus vus sur chaque page : `/admin/comptes`, `/admin/comptes/…`.
    contents: BTreeMap<String, Vec<Vec<String>>>,
}

/// Un essai qui s'arrete avant sa fin laisse ce qu'il a vu.
impl Drop for Seen {
    fn drop(&mut self) {
        if std::thread::panicking() {
            _ = std::fs::write(std::env::temp_dir().join("admin-arret.txt"), &self.text);
        }
    }
}

impl<'a> Site<'a> {
    /// Reglages : `clock`, `totp`, `applications` (id, label, url), `icecast` (adresse publique), `secours`, `mediaRoot`, `stereoToolUi`, `updates`, `analyzer`,
    /// `holdScan`, `noSecrets` ; `hosted` : stations vraiment a l'antenne (`encoders`, `logger`, `stereoTool`) ; `states` et `mode` : plusieurs stations.
    pub async fn start(base: &'a TestDatabase, mut settings: Value) -> Site<'a> {
        assert_eq!(
            chrono::Local::now().offset().local_minus_utc(),
            0,
            "les references sont a l'heure UTC : TZ=UTC cargo test…"
        );
        settings["dir"] = json!(base.dir.path());
        base.dir.write("oidc.secret", "secret-application-0123456789");
        let clock = settings["clock"].as_str().map(TestClock::at);
        let (port, server) = match std::env::var_os(REFERENCE) {
            Some(program) => {
                let (port, reference) = Reference::start(program.into(), &settings);
                (port, Server::Reference(Mutex::new(reference)))
            }
            None => start_rust(base, &settings, clock.as_ref()).await,
        };
        Site {
            base,
            port,
            server,
            clock,
            seen: Mutex::new(Seen {
                dir: base.dir.path().display().to_string(),
                text: String::new(),
                headers: Vec::new(),
                frame: Vec::new(),
                contents: BTreeMap::new(),
            }),
        }
    }

    pub fn is_reference(&self) -> bool {
        matches!(self.server, Server::Reference(_))
    }

    fn order(&self, order: &str) {
        if let Server::Reference(reference) = &self.server {
            let mut reference = reference.lock().unwrap();
            writeln!(reference.orders, "{order}").unwrap();
            let mut answer = String::new();
            reference.answers.read_line(&mut answer).unwrap();
            assert_eq!(answer.trim(), "ok");
        }
    }

    pub fn advance(&self, seconds: i64) {
        let clock = self.clock.as_ref().unwrap();
        clock.advance(TimeDelta::seconds(seconds));
        self.order(&format!("clock {}Z", clock.now().naive().format("%Y-%m-%dT%H:%M:%S")));
    }

    /// Code du telephone, a cet instant, ou quelques periodes plus tard.
    pub fn code(&self, key: &str, later: i64) -> String {
        let key = totp::from_base32(key).unwrap();
        totp::code(&key, totp::step_at(self.clock.as_ref().unwrap().now()) + later)
    }

    /// Le scan retenu commence.
    pub fn release(&self) {
        self.order("release");
        if let Server::Rust { gate, .. } = &self.server {
            gate.send_replace(true);
        }
    }

    pub fn browser(&self, who: &str) -> Browser<'_> {
        Browser {
            site: self,
            who: who.into(),
            cookies: BTreeMap::new(),
            at: String::new(),
            html: String::new(),
        }
    }

    /// Un navigateur connecte par la page de connexion.
    pub async fn login(&self, who: &str) -> Browser<'_> {
        let mut browser = self.browser(who);
        browser.send("GET", "/admin/login", None).await;
        let form = browser.form("Se connecter", &[("Username", who), ("Password", PASSWORD)]);
        let answer = browser.submit_form(form).await;
        assert_eq!(
            answer.header("location"),
            Some("/admin"),
            "{who} : {} {}",
            answer.status,
            html::text(&answer.text())
        );
        browser
    }

    /// Ce que la base contient, dans le texte compare : une ligne par rangee.
    pub async fn dump(&self, table: &str, columns: &str) {
        let cells: Vec<_> = columns.split(", ").map(|c| format!("COALESCE({c}, '<null>')")).collect();
        let sql = format!("SELECT {} AS `Line` FROM {table}", cells.join(" || ' | ' || "));
        let lines: Vec<Line> = self.base.db.context().rows(&sql, &params![]).await.unwrap();
        let mut seen = self.seen.lock().unwrap();
        seen.text += &format!("\n== {table}\n");
        for Line(line) in lines {
            let line = seen.mask(&line);
            seen.text += &format!("{line}\n");
        }
    }

    /// Arrete tout, et compare ce qui a ete vu a la reference, ou l'ecrit.
    pub async fn finish(self, name: &str) {
        let reference = self.is_reference();
        // Le journal d'audit de toute la visite, le meme des deux cotes.
        self.dump(
            "`Audit` ORDER BY `Id`",
            "`User`, `Action`, `StationId`, `Details`, `RemoteAddress`, `Success`",
        )
        .await;
        match self.server {
            Server::Rust { api, hosts, .. } => {
                api.stop().await;
                for host in hosts {
                    host.dispose().await;
                }
            }
            Server::Reference(mut reference) => {
                let reference = reference.get_mut().unwrap();
                writeln!(reference.orders, "stop").unwrap();
                reference.process.wait().unwrap();
            }
        }
        let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/admin/{name}.txt"));
        let seen = self.seen.into_inner().unwrap().text.clone();
        if reference {
            std::fs::create_dir_all(golden.parent().unwrap()).unwrap();
            std::fs::write(golden, seen).unwrap();
            return;
        }
        let expected = std::fs::read_to_string(&golden).unwrap_or_default();
        if seen != expected {
            let actual = std::env::temp_dir().join(format!("admin-{name}.txt"));
            std::fs::write(&actual, &seen).unwrap();
            let at = seen.lines().zip(expected.lines()).take_while(|(a, b)| a == b).count();
            let step = seen
                .lines()
                .take(at + 1)
                .filter(|l| l.starts_with("== "))
                .last()
                .unwrap_or_default();
            panic!(
                "{name} : different du C# a la ligne {}, {step}\n  rust : {}\n  c#   : {}\ndiff {} {}",
                at + 1,
                seen.lines().nth(at).unwrap_or("(fin)"),
                expected.lines().nth(at).unwrap_or("(fin)"),
                golden.display(),
                actual.display()
            );
        }
    }
}

impl Reference {
    fn start(program: PathBuf, settings: &Value) -> (u16, Self) {
        let mut process = Command::new("dotnet")
            .arg(program)
            .arg("serve")
            .arg(settings.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut answers = BufReader::new(process.stdout.take().unwrap());
        let mut port = String::new();
        answers.read_line(&mut port).unwrap();
        let orders = process.stdin.take().unwrap();
        let port = port.trim().parse().expect("le serveur C# n'a pas demarre");
        (port, Self { process, orders, answers })
    }
}

async fn start_rust(base: &TestDatabase, settings: &Value, clock: Option<&TestClock>) -> (u16, Server) {
    let text = |name: &str| settings[name].as_str().map(str::to_owned);
    let on = |name: &str| settings[name].as_bool().unwrap_or(false);
    let mut hosts = Vec::new();
    for code in settings["hosted"].as_array().into_iter().flatten() {
        let mut station = station_options(base);
        station.decoders = None;
        station.encoders = on("encoders");
        station.audio_logger = on("logger");
        station.stereo_tool_command = text("stereoTool");
        station.encoder_reload_every = Some(Duration::from_secs(3600));
        hosts.push(start_host(&base.db, station_id(&base.db, code.as_str().unwrap()).await, station).await);
    }
    let mut context = context(&base.db);
    if on("noSecrets") {
        context.secrets = None;
    }
    context.voice_track_root = base.dir.join("vt");
    context.media_root = text("mediaRoot").map(Into::into);
    context.updates_root = text("updates").map(Into::into);
    context.stereo_tool_ui_url = text("stereoToolUi");
    context.secours_coverage = SecoursCoverage::parse(text("secours").as_deref());
    context.icecast = text("icecast").map(|public_url| HouseIcecastOptions {
        source_password: Some("motdepasse-source".into()),
        public_url: Some(public_url),
        ..HouseIcecastOptions::new("icecast")
    });
    if on("analyzer") {
        context.analyzer = Some(Arc::new(AudioAnalyzer::new(Arc::new(FfmpegDecoderFactory::new("ffmpeg")))));
    }
    if let Some(port) = settings["discord"].as_u64() {
        let port = u16::try_from(port).unwrap();
        context.alert_client = Some(Arc::new(DiscordWebhookClient::redirected(
            port,
            DiscordWebhookClient::DEFAULT_TIMEOUT,
        )));
    }
    let gate = watch::Sender::new(!on("holdScan"));
    let held = gate.subscribe();
    context.before_scan = Some(Arc::new(move || {
        let mut held = held.clone();
        Box::pin(async move { _ = held.wait_for(|open| *open).await })
    }));
    let runtimes: Vec<_> = hosts.iter().map(|h| h.runtime().clone()).collect();
    context.hosting = match settings.get("states") {
        Some(states) => Arc::new(StatedHosting {
            mode: text("mode").unwrap_or("all".into()),
            runtimes,
            states: states.clone(),
        }),
        None => Arc::new(SingleStationHosting::new(runtimes.first().cloned())),
    };
    let mut options = options();
    options.totp = on("totp");
    options.clock = clock.map(TestClock::clock);
    if let Some(applications) = settings["applications"].as_array() {
        let client = |a: &Value| OidcClient {
            id: a["id"].as_str().unwrap().into(),
            redirect_uri: "https://application.test/retour".into(),
            secret_file: base.dir.join("oidc.secret").display().to_string(),
            legacy_min_role: None,
            label: a["label"].as_str().map(Into::into),
            url: a["url"].as_str().map(Into::into),
        };
        let clients = applications.iter().map(client).collect();
        options.oidc = Some(OidcOptions::new("https://radio.test", "radio.test", clients));
    }
    let api = ApiServer::start(options, context).await.unwrap();
    (port(&api), Server::Rust { api, hosts, gate })
}

/// Plusieurs stations dont l'etat est ecrit d'avance ; celles a l'antenne tournent vraiment.
struct StatedHosting {
    mode: String,
    runtimes: Vec<Arc<StationRuntime>>,
    states: Value,
}

impl StationHosting for StatedHosting {
    fn mode(&self) -> &str {
        &self.mode
    }

    fn max_stations(&self) -> i32 {
        8
    }

    fn runtimes(&self) -> Vec<Arc<StationRuntime>> {
        self.runtimes.clone()
    }

    fn get(&self, code: &str) -> Option<Arc<StationRuntime>> {
        self.runtimes.iter().find(|r| r.station_code().eq_ignore_ascii_case(code)).cloned()
    }

    fn describe(&self, code: &str, is_enabled: bool) -> StationHostingStatus {
        let status = |hosted, state: &str, reason: Option<&str>, since: Option<&str>| StationHostingStatus {
            code: code.into(),
            hosted,
            state: state.into(),
            reason: reason.map(Into::into),
            since_utc: since.map(|s| DateTime::parse(s).unwrap()),
        };
        if self.get(code).is_some() {
            return status(true, states::ON_AIR, None, Some("2026-01-02T03:04:05Z"));
        }
        match self.states.get(code) {
            None => status(false, states::STOPPED, (!is_enabled).then_some("station désactivée"), None),
            Some(s) => status(false, s[0].as_str().unwrap(), s[1].as_str(), s[2].as_str()),
        }
    }

    fn observe(&self, _: Arc<dyn StationRuntimeObserver>) -> futures_util::future::BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn unobserve(&self, _: &Arc<dyn StationRuntimeObserver>) {}

    fn retry<'a>(&'a self, code: &'a str) -> futures_util::future::BoxFuture<'a, Result<StationHostingStatus>> {
        let now = self.describe(code, true);
        let reason = now.reason.clone().unwrap_or_default();
        let next = match now.state.as_str() {
            states::ERROR if !reason.contains("tenace") => Ok(StationHostingStatus {
                state: states::STARTING.into(),
                reason: None,
                since_utc: None,
                ..now
            }),
            states::ERROR | states::PENDING => Ok(now),
            _ => Err(ApiError::Core(CoreError::InvalidOperation(format!(
                "station {code} : rien à réessayer"
            )))),
        };
        Box::pin(async { next })
    }

    fn suspend<'a>(&'a self, _: &'a str) -> futures_util::future::BoxFuture<'a, Result<Suspension>> {
        Box::pin(async { Ok(Suspension::default()) })
    }

    fn refresh(&self) {}
}

/// Un navigateur : ses cookies, sa page.
pub struct Browser<'a> {
    site: &'a Site<'a>,
    who: String,
    pub cookies: BTreeMap<String, String>,
    /// Adresse et texte de la page affichee.
    at: String,
    pub html: String,
}

impl Browser<'_> {
    /// Demande sans rien ecrire dans le texte compare.
    pub async fn send(&mut self, method: &str, target: &str, body: Option<(&str, &[u8])>) -> Answer {
        let mut headers = vec![("Host".to_owned(), "radio.test".to_owned()), ("Connection".into(), "close".into())];
        if !self.cookies.is_empty() {
            let cookies: Vec<_> = self.cookies.iter().map(|(n, v)| format!("{n}={v}")).collect();
            headers.push(("Cookie".into(), cookies.join("; ")));
        }
        let content = body.map_or(&b""[..], |(_, content)| content);
        if let Some((kind, _)) = body {
            headers.push(("Content-Type".into(), kind.into()));
        }
        if method == "POST" {
            headers.push(("Content-Length".into(), content.len().to_string()));
        }
        let answer = wire::send(self.site.port, false, method, target, &headers, content).await;
        for (_, cookie) in answer.headers.iter().filter(|(n, _)| n == "set-cookie") {
            let (name, value) = cookie.split(';').next().unwrap().split_once('=').unwrap();
            match value.is_empty() || cookie.contains("01 Jan 1970") {
                true => self.cookies.remove(name),
                false => self.cookies.insert(name.into(), value.into()),
            };
        }
        if answer.header("content-type").is_some_and(|t| t.starts_with("text/html")) && method != "HEAD" {
            self.at = target.split('#').next().unwrap().to_owned();
            self.html = answer.text();
        }
        answer
    }

    async fn show(&mut self, method: &str, target: &str, body: Option<(&str, &[u8])>) -> Answer {
        let answer = self.send(method, target.split('#').next().unwrap(), body).await;
        self.site
            .seen
            .lock()
            .unwrap()
            .add(&format!("{} {method} {target}", self.who), &answer);
        answer
    }

    /// Ouvre une page, en suivant une redirection.
    pub async fn open(&mut self, target: &str) -> Answer {
        let answer = self.show("GET", target, None).await;
        self.follow(answer).await
    }

    /// Une demande, sans suivre sa redirection.
    pub async fn ask(&mut self, method: &str, target: &str) -> Answer {
        let body = (method == "POST").then_some(("application/x-www-form-urlencoded", &b""[..]));
        self.show(method, target, body).await
    }

    async fn follow(&mut self, answer: Answer) -> Answer {
        let Some(next) = answer.header("location").map(str::to_owned) else {
            return answer;
        };
        let answer = self.show("GET", &next, None).await;
        assert!(answer.header("location").is_none(), "deux redirections : {next}");
        answer
    }

    /// Le formulaire du bouton « texte », ou « texte#2 » pour le deuxieme, ces champs changes ; « !nom » retire un champ (case decochee).
    pub fn form(&self, button: &str, changes: &[(&str, &str)]) -> Form {
        let (label, nth) = match button.split_once('#') {
            Some((label, nth)) => (label, nth.parse().unwrap()),
            None => (button, 1),
        };
        let mut form = html::form_of(&self.html, &self.at, label, nth);
        for (name, _) in changes {
            form.fields.retain(|(n, _)| n != name.trim_start_matches('!'));
        }
        let set = changes.iter().filter(|(n, _)| !n.starts_with('!'));
        form.fields.extend(set.map(|(n, v)| ((*n).to_owned(), (*v).to_owned())));
        form
    }

    async fn submit_form(&mut self, form: Form) -> Answer {
        let body = encode(&form.fields);
        self.send(
            &form.method,
            &form.action,
            Some(("application/x-www-form-urlencoded", body.as_bytes())),
        )
        .await
    }

    /// Remplit et envoie un formulaire de la page, puis suit la redirection.
    pub async fn submit(&mut self, button: &str, changes: &[(&str, &str)]) -> Answer {
        let answer = self.click(button, changes).await;
        self.follow(answer).await
    }

    /// Remplit et envoie un formulaire de la page, sans suivre la redirection.
    pub async fn click(&mut self, button: &str, changes: &[(&str, &str)]) -> Answer {
        let form = self.form(button, changes);
        self.replay(&form).await
    }

    /// Envoie un formulaire pris plus tot.
    pub async fn replay(&mut self, form: &Form) -> Answer {
        let body = encode(&form.fields);
        match form.method.as_str() {
            "GET" => {
                self.show("GET", &format!("{}?{body}", form.action.split('?').next().unwrap()), None)
                    .await
            }
            _ => {
                let kind = "application/x-www-form-urlencoded";
                self.show("POST", &form.action, Some((kind, body.as_bytes()))).await
            }
        }
    }

    /// Un formulaire a fichier : nom du champ, nom du fichier, contenu.
    pub async fn upload(&mut self, button: &str, field: &str, file: &str, content: &[u8]) -> Answer {
        let form = self.form(button, &[]);
        assert!(form.multipart);
        let mut body = Vec::new();
        for (name, value) in &form.fields {
            body.extend(format!("--borne\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").bytes());
        }
        let head = format!(
            "--borne\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{file}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        );
        body.extend(head.bytes());
        body.extend(content);
        body.extend(b"\r\n--borne--\r\n");
        let kind = "multipart/form-data; boundary=borne";
        let answer = self.show("POST", &form.action, Some((kind, &body))).await;
        self.follow(answer).await
    }

    /// Une demande ecrite a la main, avec le jeton de la page affichee.
    pub async fn forge(&mut self, target: &str, fields: &[(&str, &str)]) -> Answer {
        let mut fields: Vec<_> = fields.iter().map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect();
        fields.push(("__af".into(), self.token()));
        let body = encode(&fields);
        let answer = self
            .show("POST", target, Some(("application/x-www-form-urlencoded", body.as_bytes())))
            .await;
        self.follow(answer).await
    }

    /// La cle a recopier de la page d'enrolement.
    pub fn key(&self) -> String {
        let key = self.html.split("enrol-key mono\">").nth(1).expect("page sans cle");
        key.split('<').next().unwrap().replace(' ', "")
    }

    /// Les codes de secours montres.
    pub fn recovery_codes(&self) -> Vec<String> {
        let codes = self.html.split("<li>").skip(1).map(|c| c.split('<').next().unwrap());
        codes
            .filter(|c| c.len() == 19 && c.matches('-').count() == 3)
            .map(Into::into)
            .collect()
    }

    pub fn token(&self) -> String {
        let field = self.html.split("name=\"__af\"").nth(1).expect("page sans formulaire");
        html::decode(field.split("value=\"").nth(1).unwrap().split('"').next().unwrap())
    }

    /// Attend que la page dise cela, sans rien ecrire.
    pub async fn wait_for(&mut self, target: &str, text: &str) {
        for _ in 0..1200 {
            self.send("GET", target, None).await;
            if html::text(&self.html).contains(text) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("« {text} » attendu sur {target} : {}", html::text(&self.html));
    }
}

fn encode(fields: &[(String, String)]) -> String {
    let pairs: Vec<_> = fields
        .iter()
        .map(|(n, v)| format!("{}={}", html::escape(n), html::escape(v)))
        .collect();
    pairs.join("&")
}

const TRANSPORT: [&str; 7] = [
    "date",
    "server",
    "content-length",
    "transfer-encoding",
    "connection",
    "set-cookie",
    "location",
];

impl Seen {
    fn mask(&self, text: &str) -> String {
        html::mask(&text.replace(&self.dir, "<dossier>").replace(&html::escape(&self.dir), "<dossier>"))
    }

    fn add(&mut self, title: &str, answer: &Answer) {
        let title = self.mask(title);
        self.text += &format!("\n== {title}\n{}\n", answer.status);
        if let Some(location) = answer.header("location") {
            self.text += &format!("-> {}\n", self.mask(location));
        }
        let mut cookies: Vec<_> = answer
            .headers
            .iter()
            .filter(|(n, _)| n == "set-cookie")
            .map(|(_, c)| cookie(c))
            .collect();
        cookies.sort();
        for cookie in cookies {
            self.text += &format!("cookie {cookie}\n");
        }
        let mut headers: Vec<_> = answer
            .headers
            .iter()
            .filter(|(n, _)| !TRANSPORT.contains(&n.as_str()))
            .map(|(n, v)| format!("{n}: {v}\n"))
            .collect();
        headers.sort();
        let headers = self.mask(&headers.concat());
        match self.headers.iter().position(|h| *h == headers) {
            Some(known) => self.text += &format!("en-têtes {known}\n"),
            None => {
                self.text += &format!("en-têtes {} :\n{headers}", self.headers.len());
                self.headers.push(headers);
            }
        }
        if answer.body.is_empty() {
            return;
        }
        if !answer.header("content-type").unwrap_or_default().starts_with("text/html") {
            self.text += &format!("{} octets\n", answer.body.len());
            return;
        }
        let nodes = html::parse(&answer.text());
        let mut lines: Vec<String> = html::lines(&nodes).iter().map(|l| self.mask(l)).collect();
        // Une machine chargee peut rater un rendu audio : cette alerte vient ou non.
        lines.retain(|l| !l.contains("dépassement du temps de rendu"));
        let is_main = |l: &String| l.starts_with("<main");
        let start = lines.iter().position(is_main).unwrap_or(0);
        let end = lines.iter().position(|l| l == "</main>").unwrap_or(lines.len());
        let frame: Vec<String> = lines[..start].iter().chain(&lines[end..]).cloned().collect();
        for line in changes(&self.frame, &frame) {
            self.text += &format!("cadre {line}\n");
        }
        self.frame = frame;
        // La premiere fois en entier, ensuite ce qui change depuis la vue la plus proche.
        let content = lines[start..end].to_vec();
        let path = title.split(['?', '#']).next().unwrap().rsplit(' ').next().unwrap();
        let mut parts = path.splitn(4, '/');
        let path = [parts.nth(1), parts.next(), parts.next().map(|_| "…")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("/");
        let known = self.contents.entry(path).or_default();
        if let Some(view) = known.iter().position(|k| *k == content) {
            self.text += &format!("vue {view}\n");
            return;
        }
        let whole = content.join("\n");
        let closest = known
            .iter()
            .enumerate()
            .map(|(view, k)| (changes(k, &content).join("\n"), view))
            .min_by_key(|(c, _)| c.len());
        self.text += &match closest.filter(|(c, _)| c.len() < whole.len()) {
            Some((changes, view)) => format!("vue {}, depuis la vue {view} :\n{changes}\n", known.len()),
            None => format!("vue {} :\n{whole}\n", known.len()),
        };
        known.push(content);
    }
}

/// Lignes retirees et ajoutees, avec leur rang, par la plus longue suite commune.
fn changes(before: &[String], after: &[String]) -> Vec<String> {
    let same = before.iter().zip(after).take_while(|(a, b)| a == b).count();
    let (before, after) = (&before[same..], &after[same..]);
    let end = before.iter().rev().zip(after.iter().rev()).take_while(|(a, b)| a == b).count();
    let (before, after) = (&before[..before.len() - end], &after[..after.len() - end]);
    let mut common = vec![vec![0; after.len() + 1]; before.len() + 1];
    for i in (0..before.len()).rev() {
        for j in (0..after.len()).rev() {
            common[i][j] = match before[i] == after[j] {
                true => common[i + 1][j + 1] + 1,
                false => common[i + 1][j].max(common[i][j + 1]),
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < before.len() || j < after.len() {
        if i < before.len() && j < after.len() && before[i] == after[j] {
            (i, j) = (i + 1, j + 1);
        } else if j == after.len() || i < before.len() && common[i + 1][j] >= common[i][j + 1] {
            out.push(format!("-{} {}", same + i, before[i]));
            i += 1;
        } else {
            out.push(format!("+{} {}", same + j, after[j]));
            j += 1;
        }
    }
    out
}

/// Nom, presence d'une valeur et attributs d'un cookie, ranges.
fn cookie(cookie: &str) -> String {
    let mut parts = cookie.split(';').map(str::trim);
    let (name, value) = parts.next().unwrap().split_once('=').unwrap();
    let value = match value {
        "" => "",
        value if name == "radio_theme" => value,
        _ => "<…>",
    };
    let mut attributes: Vec<_> = parts
        .map(|a| match a.split_once('=') {
            Some((n, date)) if n.eq_ignore_ascii_case("expires") => format!("expires={}", html::expiry(date)),
            _ => a.to_ascii_lowercase(),
        })
        .collect();
    attributes.sort();
    format!("{name}={value}; {}", attributes.join("; "))
}
