//! Porte de `Updates/PosteFeedMirror.cs`.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use indexmap::IndexMap;
use radio_contracts::text::eq_ignore_case;
use radio_contracts::{ArgumentError, DateTime, contract_version, json, record, text};
use radio_server_encoders::free_bytes_for;
use regex::Regex;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use reqwest::{Client, Response, StatusCode, Url};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::support::{full_path, hex, http_client, http_message, lock, read_text, replace_ignore_case, with_path};

const INCOMING_FOLDER: &str = ".incoming";
const MAX_FILES: usize = 32;
const MAX_FILE_BYTES: i64 = 2 * 1024 * 1024 * 1024;
const NO_CREDENTIALS: &str =
    "RADIO_UPDATES_SOURCE : pas d'identifiants dans l'adresse (RADIO_UPDATES_SOURCE_USER, RADIO_UPDATES_SOURCE_PASSWORD).";

static SAFE_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[A-Za-z0-9][A-Za-z0-9._-]{0,199}$").expect("motif"));
static SAFE_VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$").expect("motif"));
static SAFE_CHANNEL: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[a-z0-9-]{1,32}$").expect("motif"));

record! {
    /// Un fichier d'une version du poste : nom simple, taille et empreinte, lus dans `poste.<canal>.json`.
    pub struct PosteFeedFile {
        pub name: String,
        pub size: i64,
        pub sha256: String,
    }
}

record! {
    /// Ce que publie la CI du poste pour un canal (win, osx) : la version, le contrat d'API avec lequel elle a ete construite, ses fichiers (paquets
    /// d'abord, manifestes de Velopack ensuite).
    pub struct PosteFeedManifest {
        pub channel: String,
        pub version: String,
        pub commit: Option<String>,
        pub built_utc: Option<DateTime>,
        pub contract_major: i32,
        pub contract_minor: i32,
        pub files: Vec<PosteFeedFile>,
    }
}

/// Etat d'un canal : ce que le serveur sert, ce que la source propose, ce qui retient une version plus recente, et la derniere erreur.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PosteFeedStatus {
    pub channel: String,
    pub served_version: Option<String>,
    pub served_commit: Option<String>,
    pub setup_file: Option<String>,
    pub available_version: Option<String>,
    pub held_because: Option<String>,
    pub last_error: Option<String>,
    pub last_check_utc: Option<DateTime>,
}

#[derive(Clone)]
pub struct PosteFeedMirrorOptions {
    /// Dossier HTTP de la source (le site de telechargement) ; aucun identifiant dans l'adresse : `user` et `password`.
    pub source: String,
    /// Dossier du flux, celui que le serveur sert sous /updates/.
    pub root: PathBuf,
    pub user: Option<String>,
    pub password: Option<String>,
    pub interval: Duration,
    pub first_delay: Duration,
    pub channels: Vec<String>,
    /// Espace libre a garder sur le volume en plus des fichiers a reprendre : les piges passent avant le flux.
    pub min_free_bytes: i64,
    /// Contrat du serveur (les tests en donnent un autre).
    pub contract: (i32, i32),
}

impl PosteFeedMirrorOptions {
    pub fn new(source: impl Into<String>, root: impl Into<PathBuf>) -> Self {
        PosteFeedMirrorOptions {
            source: source.into(),
            root: root.into(),
            user: None,
            password: None,
            interval: Duration::from_secs(15 * 60),
            first_delay: Duration::from_secs(20),
            channels: PosteFeedMirror::CHANNELS.map(str::to_owned).to_vec(),
            min_free_bytes: 2 * 1024 * 1024 * 1024,
            contract: (contract_version::MAJOR, contract_version::MINOR),
        }
    }
}

#[derive(Default, Clone)]
struct Channel {
    available: Option<String>,
    held: Option<String>,
    error: Option<String>,
    last_check_utc: Option<DateTime>,
}

/// Le serveur reprend lui-meme les versions du poste (ADR-0055) : il lit `poste.<canal>.json` sur la source, et prend la version si elle est plus recente
/// et compatible avec lui (meme contrat majeur, mineur pas plus recent que le sien). Une version qui attend un serveur plus recent reste de cote jusqu'au
/// deploiement de ce serveur : c'est ce qui fait qu'un poste n'arrive jamais avant son serveur. Fichiers verifies (taille, SHA-256) puis mis en place du
/// plus inerte au plus visible : paquets, manifestes de Velopack, `poste.<canal>.json` en dernier ; un poste qui lit le flux pendant la copie voit
/// l'ancienne version ou la nouvelle, jamais un paquet absent. Les fichiers de la version d'avant restent jusqu'a la suivante, pour un poste qui venait de
/// lire l'ancien manifeste. Jamais de retour en arriere. Tout echec s'arrete au journal : le flux reste tel quel, l'antenne n'en sait rien.
pub struct PosteFeedMirror {
    inner: Arc<Inner>,
    running: Mutex<Option<JoinHandle<()>>>,
}

struct Inner {
    options: PosteFeedMirrorOptions,
    http: Client,
    root: PathBuf,
    source: Url,
    stop: CancellationToken,
    busy: tokio::sync::Mutex<()>,
    channels: Mutex<IndexMap<String, Channel>>,
}

type Failure = String;

impl PosteFeedMirror {
    pub const CHANNELS: [&str; 2] = ["win", "osx"];

    pub fn new(options: PosteFeedMirrorOptions) -> Result<Self, ArgumentError> {
        let source = Url::parse(options.source.trim())
            .map_err(|_| ArgumentError("Invalid URI: The format of the URI could not be determined.".to_owned()))?;
        // L'adresse sert de base aux noms de fichiers : toujours un dossier. Des identifiants dans l'adresse finiraient au journal : refuses, ils ont leurs options.
        if !source.username().is_empty() || source.password().is_some() {
            return Err(ArgumentError(NO_CREDENTIALS.to_owned()));
        }
        if !matches!(source.scheme(), "https" | "http") {
            return Err(ArgumentError("RADIO_UPDATES_SOURCE : adresse http ou https attendue.".to_owned()));
        }
        let source = if source.as_str().ends_with('/') {
            source
        } else {
            Url::parse(&format!("{source}/")).map_err(|e| ArgumentError(e.to_string()))?
        };
        let mut headers = HeaderMap::new();
        if let Some(user) = options.user.as_deref().filter(|u| !u.is_empty()) {
            let pair = STANDARD.encode(format!("{user}:{}", options.password.as_deref().unwrap_or_default()));
            let mut basic = HeaderValue::from_str(&format!("Basic {pair}")).expect("base64");
            basic.set_sensitive(true);
            headers.insert(AUTHORIZATION, basic);
        }
        let http = http_client()
            .user_agent("RadioPlayoutServer")
            .default_headers(headers)
            // Comme HttpClient : 50 redirections au plus, et jamais de https vers http.
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let downgrade = attempt.previous().last().is_some_and(|from| from.scheme() == "https") && attempt.url().scheme() != "https";
                if downgrade || attempt.previous().len() > 50 {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .expect("client HTTP");
        let channels = options.channels.iter().map(|c| (c.clone(), Channel::default())).collect();
        Ok(PosteFeedMirror {
            inner: Arc::new(Inner {
                http,
                root: full_path(&options.root),
                source,
                stop: CancellationToken::new(),
                busy: tokio::sync::Mutex::new(()),
                channels: Mutex::new(channels),
                options,
            }),
            running: Mutex::new(None),
        })
    }

    /// La source, telle qu'on peut l'ecrire au journal et dans l'administration.
    pub fn source_label(&self) -> String {
        let mut source = self.inner.source.clone();
        source.set_query(None);
        source.set_fragment(None);
        source.into()
    }

    /// Boucle de fond : une reprise peu apres le demarrage (l'antenne d'abord), puis a chaque periode. A appeler dans un runtime tokio.
    pub fn start(&self) {
        let mut running = lock(&self.running);
        if running.is_some() {
            return;
        }
        let inner = Arc::clone(&self.inner);
        *running = Some(tokio::spawn(async move {
            let rounds = async {
                tokio::time::sleep(inner.options.first_delay).await;
                loop {
                    inner.run_once().await;
                    tokio::time::sleep(inner.options.interval).await;
                }
            };
            inner.stop.run_until_cancelled(rounds).await;
        }));
    }

    /// Etat de chaque canal, pour l'administration ; lit ce qui est servi sur le disque, source configuree ou non.
    pub fn status(&self) -> Vec<PosteFeedStatus> {
        let mut served = Self::read_served(&self.inner.root, &self.inner.options.channels);
        let channels = lock(&self.inner.channels);
        for status in &mut served {
            if let Some(c) = channels.get(&status.channel).cloned() {
                status.available_version = c.available;
                status.held_because = c.held;
                status.last_error = c.error;
                status.last_check_utc = c.last_check_utc;
            }
        }
        served
    }

    /// Ce que le dossier du flux sert, canal par canal ([`CHANNELS`](Self::CHANNELS) d'ordinaire), sans source : l'administration s'en sert aussi quand les
    /// versions y sont deposees a la main.
    pub fn read_served(root: &Path, channels: &[impl AsRef<str>]) -> Vec<PosteFeedStatus> {
        let read = |channel: &str| {
            let m = try_read_local(&root.join(manifest_name(channel)));
            let setup = |m: &PosteFeedManifest| {
                let mut names = m.files.iter().map(|f| &f.name);
                names.find(|n| n.to_ascii_lowercase().contains("-setup.")).cloned()
            };
            PosteFeedStatus {
                channel: channel.to_owned(),
                setup_file: m.as_ref().and_then(setup),
                served_commit: m.as_ref().and_then(|m| m.commit.clone()),
                served_version: m.map(|m| m.version),
                ..Default::default()
            }
        };
        channels.iter().map(|c| read(c.as_ref())).collect()
    }

    /// Une reprise, tous les canaux ; un canal en echec n'empeche pas l'autre. Une reprise deja en cours (boucle, bouton de l'administration) suffit :
    /// celle-ci ne fait rien.
    pub async fn run_once(&self) {
        self.inner.run_once().await;
    }

    /// Lance une reprise sans l'attendre (bouton de l'administration) ; son resultat se lit dans [`status`](Self::status).
    pub fn run_now(&self) {
        let inner = Arc::clone(&self.inner);
        tokio::spawn(async move { inner.stop.run_until_cancelled(inner.run_once()).await });
    }

    pub async fn dispose(&self) {
        self.inner.stop.cancel();
        let running = lock(&self.running).take();
        if let Some(running) = running {
            // Annulee, la boucle rend la main au prochain point d'attente.
            drop(tokio::time::timeout(Duration::from_secs(3), running).await);
        }
    }

    #[cfg(feature = "testing")]
    pub fn parse(raw: &str, channel: &str) -> Result<PosteFeedManifest, String> {
        parse(raw, channel)
    }

    #[cfg(feature = "testing")]
    pub fn compare(a: &str, b: &str) -> std::cmp::Ordering {
        compare(a, b)
    }
}

impl Drop for PosteFeedMirror {
    fn drop(&mut self) {
        self.inner.stop.cancel();
    }
}

/// Dossier de travail, efface quoi qu'il arrive.
struct Incoming(PathBuf);

impl Drop for Incoming {
    fn drop(&mut self) {
        // La reprise suivante l'efface de toute facon avant de s'en servir.
        drop(fs::remove_dir_all(&self.0));
    }
}

impl Inner {
    async fn run_once(&self) {
        let Ok(_busy) = self.busy.try_lock() else { return };
        for channel in &self.options.channels {
            // Affiche dans l'administration : l'etat, pas l'adresse.
            let host = self.source.host_str().unwrap_or_default();
            let error = self.sync_channel(channel).await.err();
            let error = error.map(|text| replace_ignore_case(&text, host, "la source"));
            let mut channels = lock(&self.channels);
            let state = channels.entry(channel.clone()).or_default();
            match &error {
                Some(text) if error != state.error => {
                    tracing::warn!("Versions du poste, canal {channel} : {text} ; le flux reste tel quel");
                }
                None if state.error.is_some() => tracing::info!("Versions du poste, canal {channel} : la source repond de nouveau"),
                _ => {}
            }
            state.error = error;
            state.last_check_utc = Some(DateTime::utc_now());
        }
    }

    async fn sync_channel(&self, channel: &str) -> Result<(), Failure> {
        if !SAFE_CHANNEL.is_match(channel) {
            return Err(format!("canal invalide : {channel}"));
        }
        let Some(raw) = self.get_manifest(channel).await? else {
            if let Some(state) = lock(&self.channels).get_mut(channel) {
                state.available = None;
                state.held = None;
            }
            return Ok(()); // ce canal n'a encore rien de publie
        };
        let incoming = parse(&raw, channel)?;
        let local = try_read_local(&self.root.join(manifest_name(channel)));

        let held = self.held_because(&incoming);
        let hold_news = {
            let mut channels = lock(&self.channels);
            let state = channels.entry(channel.to_owned()).or_default();
            let available = Some(incoming.version.clone());
            let news = held.is_some() && (state.held != held || state.available != available);
            state.available = available;
            state.held.clone_from(&held);
            news
        };
        if let Some(held) = held {
            if hold_news {
                tracing::info!("Versions du poste, canal {channel} : {} reste de cote ({held})", incoming.version);
            }
            return Ok(());
        }
        if let Some(local) = &local
            && (compare(&incoming.version, &local.version).is_lt() // jamais de retour en arriere
                || (incoming.version == local.version && self.is_complete(&incoming)))
        {
            return Ok(());
        }
        self.install(&incoming, &raw, local.as_ref()).await?;
        tracing::info!(
            "Versions du poste, canal {channel} : {} reprise de la source, servie sous /updates/ (avant : {})",
            incoming.version,
            local.as_ref().map_or("aucune", |l| &l.version)
        );
        Ok(())
    }

    /// Compatible : meme contrat majeur (sinon le serveur refuserait le poste), et rien que ce serveur ne saurait pas encore servir.
    fn held_because(&self, m: &PosteFeedManifest) -> Option<String> {
        let (major, minor) = self.options.contract;
        if m.contract_major != major {
            return Some(format!(
                "construite pour le contrat {}.{}, ce serveur est en {major}.{minor}",
                m.contract_major, m.contract_minor
            ));
        }
        (m.contract_minor > minor).then(|| {
            format!(
                "attend un serveur en contrat {}.{}, celui-ci est en {major}.{minor} : à déployer d'abord",
                m.contract_major, m.contract_minor
            )
        })
    }

    async fn install(&self, m: &PosteFeedManifest, raw: &str, previous: Option<&PosteFeedManifest>) -> Result<(), Failure> {
        // Dossier a point : le serveur de fichiers ne le sert pas.
        let incoming = Incoming(self.root.join(INCOMING_FOLDER).join(&m.channel));
        if incoming.0.is_dir() {
            on(&incoming.0, fs::remove_dir_all(&incoming.0))?;
        }
        on(&incoming.0, fs::create_dir_all(&incoming.0))?;
        let needed: i64 = m.files.iter().map(|f| f.size).sum();
        let free = free_bytes_for(&self.root);
        if free >= 0 && free < needed + self.options.min_free_bytes {
            return Err(format!(
                "espace disque insuffisant : {} Mo libres, {} Mo demandés",
                free / 1_048_576,
                (needed + self.options.min_free_bytes) / 1_048_576
            ));
        }
        let mut fresh = Vec::new();
        for file in &m.files {
            if self.is_already_here(file).await? {
                continue;
            }
            self.download(file, &incoming.0.join(&file.name)).await?;
            fresh.push(file);
        }
        // Tout est verifie : mise en place, dans l'ordre du manifeste de la CI (paquets, manifestes de Velopack).
        for file in fresh {
            let target = self.root.join(&file.name);
            on(&target, fs::rename(incoming.0.join(&file.name), &target))?;
        }
        let name = manifest_name(&m.channel);
        let manifest = incoming.0.join(&name);
        on(&manifest, fs::write(&manifest, raw))?;
        self.rotate_previous(m, previous)?;
        let target = self.root.join(&name);
        on(&target, fs::rename(&manifest, &target))
    }

    /// La version d'avant reste servie jusqu'a la suivante ; celle d'avant encore s'en va. Un fichier commun (installateur a nom fixe) reste.
    fn rotate_previous(&self, next: &PosteFeedManifest, current: Option<&PosteFeedManifest>) -> Result<(), Failure> {
        let Some(current) = current.filter(|c| c.version != next.version) else {
            return Ok(());
        };
        let previous_path = self.root.join(format!("poste.{}.previous.json", next.channel));
        let older = try_read_local(&previous_path).map(|m| m.files).unwrap_or_default();
        let kept = |name: &str| next.files.iter().chain(&current.files).any(|f| f.name == name);
        for file in older.iter().filter(|f| !kept(&f.name) && SAFE_NAME.is_match(&f.name)) {
            let path = self.root.join(&file.name);
            match fs::remove_file(&path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    let error = with_path::<()>(&path, Err(error)).err().map(|e| e.to_string()).unwrap_or_default();
                    tracing::warn!("Versions du poste : {} non supprimé ({error})", file.name);
                }
                _ => {}
            }
        }
        on(
            &previous_path,
            fs::copy(self.root.join(manifest_name(&next.channel)), &previous_path).map(|_| ()),
        )
    }

    fn is_complete(&self, m: &PosteFeedManifest) -> bool {
        m.files.iter().all(|f| self.has_size(f))
    }

    fn has_size(&self, file: &PosteFeedFile) -> bool {
        fs::metadata(self.root.join(&file.name)).is_ok_and(|info| info.is_file() && i64::try_from(info.len()) == Ok(file.size))
    }

    async fn is_already_here(&self, file: &PosteFeedFile) -> Result<bool, Failure> {
        if !self.has_size(file) {
            return Ok(false);
        }
        let path = self.root.join(&file.name);
        let hash = tokio::task::spawn_blocking(move || on(&path, hash_file(&path)));
        let actual = hash.await.map_err(|e| e.to_string())??;
        Ok(actual.eq_ignore_ascii_case(&file.sha256))
    }

    async fn download(&self, file: &PosteFeedFile, target: &Path) -> Result<(), Failure> {
        // Debit plancher large : un fichier de 100 Mo a 30 min, un serveur muet n'immobilise pas la reprise suivante pour toujours.
        deadline(Duration::from_secs(30 * 60), async {
            let mut response = self.get(&file.name).await?;
            let mut output = on(target, tokio::fs::File::create_new(target).await)?;
            let mut hash = Sha256::new();
            let mut total: i64 = 0;
            while let Some(chunk) = response.chunk().await.map_err(|e| http_message(&e))? {
                total += chunk.len() as i64;
                if total > file.size {
                    return Err(format!("{} : plus long que les {} octets annoncés", file.name, file.size));
                }
                hash.update(&chunk);
                on(target, output.write_all(&chunk).await)?;
            }
            on(target, output.flush().await)?;
            if total != file.size {
                return Err(format!("{} : {total} octets reçus, {} annoncés", file.name, file.size));
            }
            if !hex(&hash.finalize()).eq_ignore_ascii_case(&file.sha256) {
                return Err(format!("{} : empreinte SHA-256 différente de celle annoncée", file.name));
            }
            Ok(())
        })
        .await
    }

    /// `None` : la source n'a rien de publie pour ce canal.
    async fn get_manifest(&self, channel: &str) -> Result<Option<String>, Failure> {
        deadline(Duration::from_secs(30), async {
            let response = self.request(&manifest_name(channel)).await?;
            if response.status() == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            let bytes = success(response)?.bytes().await.map_err(|e| http_message(&e))?;
            Ok(Some(crate::support::decode_text(&bytes)))
        })
        .await
    }

    async fn get(&self, name: &str) -> Result<Response, Failure> {
        success(self.request(name).await?)
    }

    /// Les noms sont verifies ([`SAFE_NAME`]) : rien a echapper dans l'adresse.
    async fn request(&self, name: &str) -> Result<Response, Failure> {
        let url = self.source.join(name).map_err(|e| e.to_string())?;
        self.http.get(url).send().await.map_err(|e| http_message(&e))
    }
}

fn success(response: Response) -> Result<Response, Failure> {
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status();
    Err(format!(
        "Response status code does not indicate success: {} ({}).",
        status.as_u16(),
        status.canonical_reason().unwrap_or_default()
    ))
}

async fn deadline<T>(limit: Duration, work: impl Future<Output = Result<T, Failure>>) -> Result<T, Failure> {
    let done = tokio::time::timeout(limit, work).await;
    done.unwrap_or_else(|_| Err("The operation was canceled.".to_owned()))
}

/// L'erreur d'un fichier, en texte.
fn on<T>(path: &Path, result: io::Result<T>) -> Result<T, Failure> {
    with_path(path, result).map_err(|e| e.to_string())
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok(hex(&hash.finalize()));
        }
        hash.update(&buffer[..n]);
    }
}

fn manifest_name(channel: &str) -> String {
    format!("poste.{channel}.json")
}

/// Manifeste de la source : tout y est verifie avant de s'en servir, un nom de fichier finit dans un chemin.
fn parse(raw: &str, channel: &str) -> Result<PosteFeedManifest, Failure> {
    let m: Option<PosteFeedManifest> = json::WEB.from_str(raw).map_err(|e| format!("manifeste illisible : {e}"))?;
    let m = m.ok_or("manifeste vide")?;
    if m.channel != channel {
        return Err(format!("manifeste du canal {}, {channel} attendu", m.channel));
    }
    if !SAFE_VERSION.is_match(&m.version) {
        return Err(format!("version invalide : {}", m.version));
    }
    if m.files.is_empty() || m.files.len() > MAX_FILES {
        return Err("liste de fichiers invalide".to_owned());
    }
    for f in &m.files {
        if !SAFE_NAME.is_match(&f.name) || f.name.contains("..") || f.name.to_ascii_lowercase().starts_with("poste.") {
            return Err(format!("nom de fichier refusé : {}", f.name));
        }
        if f.size <= 0 || f.size > MAX_FILE_BYTES {
            return Err(format!("{} : taille refusée ({})", f.name, f.size));
        }
        if text::len(&f.sha256) != 64 {
            return Err(format!("{} : empreinte SHA-256 absente", f.name));
        }
    }
    let twice = |i: usize, f: &PosteFeedFile| m.files[..i].iter().any(|other| eq_ignore_case(&other.name, &f.name));
    if m.files.iter().enumerate().any(|(i, f)| twice(i, f)) {
        return Err("fichier en double dans le manifeste".to_owned());
    }
    let releases = format!("releases.{channel}.json");
    if !m.files.iter().any(|f| f.name == releases) {
        return Err(format!("{releases} absent du manifeste"));
    }
    Ok(m)
}

/// Absent ou illisible : rien n'est servi.
fn try_read_local(path: &Path) -> Option<PosteFeedManifest> {
    json::WEB.from_str(&read_text(path).ok()?).ok()?
}

/// Compare deux versions « 0.4.123 » nombre par nombre (une version de suffixe compte comme sa base).
fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    let numbers = |v: &str| -> Vec<i64> {
        let base = v.split('-').next().unwrap_or_default();
        let mut numbers: Vec<i64> = base.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        // « 1.0 » vaut « 1.0.0 ».
        while numbers.last() == Some(&0) {
            numbers.pop();
        }
        numbers
    };
    numbers(a).cmp(&numbers(b))
}
