//! Faux service S3 en memoire (`Airchecks/FakeS3.cs`) : un vrai serveur HTTP sur la boucle locale, que le vrai client attaque (signature, XML, en-tetes).
//! Il fait ce qu'un service fait (Content-MD5 verifie, ETag MD5, ETag composite des envois en parties, plages, inventaire pagine) et sait mal se conduire
//! a la demande : coupure en cours d'envoi, contenu altere, ETag opaque, refus, silence.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use md5::{Digest, Md5};
use radio_contracts::DateTime;
use radio_server_core::airchecks::AircheckS3Settings;
use uuid::Uuid;

use super::http::{HttpServer, Reply, Request, Response, Service, unescape};

pub const ACCESS_KEY: &str = "CLE-ACCES-DE-TEST";
/// Ne doit apparaitre nulle part ailleurs que dans la memoire du client : il ne l'envoie jamais, il signe avec.
pub const SECRET_KEY: &str = "cle-SECRETE-de-test/0123456789+abcdef";
pub const BUCKET: &str = "piges-test";

#[derive(Debug, Clone)]
pub struct StoredObject {
    pub data: Vec<u8>,
    pub etag: String,
    pub last_modified: DateTime,
    pub content_type: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Received {
    pub method: String,
    /// Decode, sans la barre de debut.
    pub path: String,
    pub query: String,
    pub headers: String,
    pub bytes: usize,
}

struct Upload {
    key: String,
    initiated: DateTime,
    parts: BTreeMap<u32, Vec<u8>>,
}

pub struct State {
    pub objects: BTreeMap<String, StoredObject>,
    pub requests: Vec<Received>,
    uploads: HashMap<String, Upload>,
    next_upload: u32,
    /// Plus rien ne repond : connexion coupee a chaque requete.
    pub down: bool,
    /// La requete reste sans reponse jusqu'a l'annulation du client.
    pub hang: bool,
    /// Le service ecrit autre chose que ce qu'il recoit : meme taille, contenu altere, ETag de ce qu'il a ecrit.
    pub corrupt_on_write: bool,
    /// ETag qui n'est pas une empreinte (chiffrement cote service) ; le contenu est juste.
    pub opaque_etag: bool,
    /// Nombre d'ecritures a couper en cours de route, apres 100 000 octets recus.
    pub drop_writes: u32,
    /// La partie de ce numero fait echouer l'envoi (une seule fois).
    pub fail_next_part: Option<u32>,
    /// Reponse imposee pour une methode : (statut, code d'erreur S3). « PUT », « GET », « HEAD », « DELETE », « LIST », « POST ».
    pub refuse: HashMap<&'static str, (u16, &'static str)>,
    /// Taille d'une page d'inventaire : les tests forcent la pagination.
    pub list_page_size: usize,
    /// Hote attendu en style d'hote virtuel ; `None` : style de chemin, le bucket est le premier segment.
    pub virtual_host: Option<&'static str>,
}

struct Handler(Mutex<State>);

pub struct FakeS3 {
    server: HttpServer,
    handler: Arc<Handler>,
    tls: bool,
}

pub fn md5_hex(data: &[u8]) -> String {
    hex(&Md5::digest(data))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn xml(text: String) -> Response {
    Response::text(200, "application/xml", format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>{text}"))
}

fn error(status: u16, code: &str) -> Response {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Error><Code>{code}</Code><Message>message du service, avec la cle {ACCESS_KEY}</Message>\
         <Resource>/{BUCKET}</Resource><RequestId>1</RequestId></Error>"
    );
    Response::text(status, "application/xml", body)
}

fn iso(at: DateTime) -> String {
    at.naive().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

impl FakeS3 {
    pub async fn start() -> Self {
        Self::listen(false).await
    }

    /// HTTPS avec un certificat de test : le chemin normal d'un vrai service.
    pub async fn start_tls() -> Self {
        Self::listen(true).await
    }

    async fn listen(tls: bool) -> Self {
        let handler = Arc::new(Handler(Mutex::new(State {
            objects: BTreeMap::new(),
            requests: Vec::new(),
            uploads: HashMap::new(),
            next_upload: 0,
            down: false,
            hang: false,
            corrupt_on_write: false,
            opaque_etag: false,
            drop_writes: 0,
            fail_next_part: None,
            refuse: HashMap::new(),
            list_page_size: 1000,
            virtual_host: None,
        })));
        let server = if tls {
            HttpServer::start_tls(handler.clone()).await
        } else {
            HttpServer::start(handler.clone()).await
        };
        FakeS3 { server, handler, tls }
    }

    pub fn port(&self) -> u16 {
        self.server.port
    }

    pub fn endpoint(&self) -> String {
        format!("{}://127.0.0.1:{}", if self.tls { "https" } else { "http" }, self.port())
    }

    /// L'etat du service, a lire ou a changer.
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.handler.0.lock().unwrap()
    }

    pub fn settings(&self) -> AircheckS3Settings {
        AircheckS3Settings {
            enabled: true,
            endpoint: self.endpoint(),
            region: "test-region-1".into(),
            bucket: BUCKET.into(),
            prefix: "piges".into(),
            access_key: ACCESS_KEY.into(),
            secret_key: SECRET_KEY.into(),
            max_upload_mbps: 10_000,
            ..Default::default()
        }
    }

    pub fn put(&self, key: &str, data: Vec<u8>) {
        let object = StoredObject {
            etag: md5_hex(&data),
            data,
            last_modified: DateTime::utc_now(),
            content_type: Some("audio/mpeg".into()),
        };
        self.state().objects.insert(key.into(), object);
    }

    pub fn requests(&self) -> Vec<Received> {
        self.state().requests.clone()
    }

    pub fn count(&self, method: &str) -> usize {
        self.state().requests.iter().filter(|r| r.method == method).count()
    }

    pub fn object(&self, key: &str) -> Option<StoredObject> {
        self.state().objects.get(key).cloned()
    }

    pub fn has(&self, key: &str) -> bool {
        self.state().objects.contains_key(key)
    }

    pub fn open_uploads(&self) -> Vec<String> {
        self.state().uploads.values().map(|u| u.key.clone()).collect()
    }

    /// Un envoi en parties abandonne, comme apres un arret brutal du serveur.
    pub fn abandon_upload(&self, key: &str, initiated: DateTime) {
        let upload = Upload {
            key: key.into(),
            initiated,
            parts: BTreeMap::new(),
        };
        self.state().uploads.insert(format!("abandon-{}", Uuid::new_v4().simple()), upload);
    }
}

impl Handler {
    fn received(&self, request: &Request, bytes: usize) {
        let received = Received {
            method: request.method.clone(),
            path: unescape(request.path.trim_start_matches('/')),
            query: request.query.clone(),
            headers: request.headers.iter().map(|(n, v)| format!("{n}: {v}\n")).collect(),
            bytes,
        };
        self.0.lock().unwrap().requests.push(received);
    }
}

impl Service for Handler {
    fn abort_after(&self, head: &Request) -> Option<usize> {
        const LIMIT: usize = 100_000;
        let mut state = self.0.lock().unwrap();
        let length: usize = head.header("Content-Length").map_or(0, |l| l.parse().unwrap());
        if state.down || state.drop_writes == 0 || head.method != "PUT" || length <= LIMIT {
            return None;
        }
        state.drop_writes -= 1;
        drop(state);
        self.received(head, LIMIT);
        Some(LIMIT)
    }

    fn answer(&self, request: Request) -> Reply {
        {
            let state = self.0.lock().unwrap();
            if state.down {
                return Reply::Abort;
            }
            if state.hang {
                return Reply::Silence;
            }
        }
        self.received(&request, request.body.len());
        Reply::Send(self.0.lock().unwrap().answer(&request))
    }
}

impl State {
    fn answer(&mut self, request: &Request) -> Response {
        let path = unescape(request.path.trim_start_matches('/'));
        let key = match self.virtual_host {
            Some(host) => {
                let asked = request.header("Host").unwrap_or_default();
                if asked.split(':').next() != Some(&format!("{BUCKET}.{host}")) {
                    return error(404, "NoSuchBucket");
                }
                path
            }
            None => {
                let (bucket, key) = path.split_once('/').unwrap_or((&path, ""));
                if bucket != BUCKET {
                    return error(404, "NoSuchBucket");
                }
                key.to_owned()
            }
        };
        let method = request.method.as_str();
        let verb = if method == "GET" && key.is_empty() { "LIST" } else { method };
        if let Some((status, code)) = self.refuse.get(verb) {
            return error(*status, code);
        }
        let digest = request.header("Content-MD5");
        if method == "PUT" && digest.is_some_and(|d| d != STANDARD.encode(Md5::digest(&request.body))) {
            return error(400, "BadDigest");
        }
        let content_type = request.header("Content-Type").map(str::to_owned);
        match (method, key.as_str()) {
            ("PUT", _) if request.has("uploadId") => self.upload_part(request),
            ("PUT", _) => {
                self.store(&key, request.body.clone(), md5_hex(&request.body), content_type);
                Response::status(200).with("ETag", format!("\"{}\"", self.objects[&key].etag))
            }
            ("POST", _) if request.has("uploads") => {
                self.next_upload += 1;
                let id = format!("envoi-{}", self.next_upload);
                let upload = Upload {
                    key: key.clone(),
                    initiated: DateTime::utc_now(),
                    parts: BTreeMap::new(),
                };
                self.uploads.insert(id.clone(), upload);
                xml(format!(
                    "<InitiateMultipartUploadResult><Bucket>{BUCKET}</Bucket><Key>{}</Key><UploadId>{id}</UploadId></InitiateMultipartUploadResult>",
                    escape(&key)
                ))
            }
            ("POST", _) => self.complete(request, &key, content_type),
            ("DELETE", _) if request.has("uploadId") => {
                self.uploads.remove(&request.param("uploadId").unwrap());
                Response::status(204)
            }
            ("DELETE", _) => {
                self.objects.remove(&key);
                Response::status(204)
            }
            ("HEAD", _) => match self.objects.get(&key) {
                Some(object) => described(object).with("Content-Length", object.data.len().to_string()),
                None => Response::status(404),
            },
            ("GET", "") if request.has("uploads") => self.list_uploads(request),
            ("GET", "") => self.list(request),
            ("GET", _) => self.get(request, &key),
            _ => Response::status(405),
        }
    }

    fn store(&mut self, key: &str, mut data: Vec<u8>, mut etag: String, content_type: Option<String>) {
        if self.corrupt_on_write && !data.is_empty() {
            let middle = data.len() / 2;
            data[middle] ^= 0xFF;
            etag = md5_hex(&data);
        }
        if self.opaque_etag {
            etag = Uuid::new_v4().simple().to_string();
        }
        let object = StoredObject {
            data,
            etag,
            last_modified: DateTime::utc_now(),
            content_type,
        };
        self.objects.insert(key.into(), object);
    }

    fn upload_part(&mut self, request: &Request) -> Response {
        let Some(upload) = self.uploads.get_mut(&request.param("uploadId").unwrap()) else {
            return error(404, "NoSuchUpload");
        };
        let number: u32 = request.param("partNumber").unwrap().parse().unwrap();
        if self.fail_next_part == Some(number) {
            self.fail_next_part = None;
            return error(400, "InvalidPart");
        }
        upload.parts.insert(number, request.body.clone());
        Response::status(200).with("ETag", format!("\"{}\"", md5_hex(&request.body)))
    }

    fn complete(&mut self, request: &Request, key: &str, content_type: Option<String>) -> Response {
        let Some(upload) = self.uploads.remove(&request.param("uploadId").unwrap_or_default()) else {
            return error(404, "NoSuchUpload");
        };
        // Comme un vrai service : seules les parties citees, avec leur ETag, composent l'objet.
        let cited: String = upload
            .parts
            .iter()
            .map(|(number, part)| format!("<Part><ETag>\"{}\"</ETag><PartNumber>{number}</PartNumber></Part>", md5_hex(part)))
            .collect();
        if !request.text().contains(&cited) {
            return error(400, "InvalidPart");
        }
        let parts: Vec<&[u8]> = upload.parts.values().map(Vec::as_slice).collect();
        let hashes: Vec<u8> = parts.iter().flat_map(|p| Md5::digest(p).to_vec()).collect();
        self.store(key, parts.concat(), format!("{}-{}", md5_hex(&hashes), parts.len()), content_type);
        xml(format!(
            "<CompleteMultipartUploadResult><Bucket>{BUCKET}</Bucket><Key>{}</Key><ETag>&quot;{}&quot;</ETag></CompleteMultipartUploadResult>",
            escape(key),
            self.objects[key].etag
        ))
    }

    fn get(&self, request: &Request, key: &str) -> Response {
        let Some(object) = self.objects.get(key) else {
            return error(404, "NoSuchKey");
        };
        let length = object.data.len();
        let Some(range) = request.header("Range").and_then(|r| r.strip_prefix("bytes=")) else {
            return described(object).body(object.data.clone());
        };
        let from: usize = range.trim_end_matches('-').parse().unwrap();
        if from >= length {
            return error(416, "InvalidRange");
        }
        let mut response = described(object)
            .with("Content-Range", format!("bytes {from}-{}/{length}", length - 1))
            .body(object.data[from..].to_vec());
        response.status = 206;
        response
    }

    fn list(&self, request: &Request) -> Response {
        let prefix = request.param("prefix").unwrap_or_default();
        let start: usize = request.param("continuation-token").and_then(|t| t.parse().ok()).unwrap_or(0);
        let found: Vec<_> = self.objects.iter().filter(|(k, _)| k.starts_with(&prefix)).collect();
        let page: Vec<_> = found.iter().skip(start).take(self.list_page_size).collect();
        let next = start + page.len();
        let truncated = next < found.len();
        let mut text = format!(
            "<ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Name>{BUCKET}</Name><Prefix>{}</Prefix><KeyCount>{}</KeyCount>\
             <MaxKeys>{}</MaxKeys><IsTruncated>{truncated}</IsTruncated>",
            escape(&prefix),
            page.len(),
            self.list_page_size
        );
        if truncated {
            text += &format!("<NextContinuationToken>{next}</NextContinuationToken>");
        }
        for (key, object) in page {
            text += &format!(
                "<Contents><Key>{}</Key><LastModified>{}</LastModified><ETag>&quot;{}&quot;</ETag><Size>{}</Size>\
                 <StorageClass>STANDARD</StorageClass></Contents>",
                escape(key),
                iso(object.last_modified),
                object.etag,
                object.data.len()
            );
        }
        xml(text + "</ListBucketResult>")
    }

    fn list_uploads(&self, request: &Request) -> Response {
        let prefix = request.param("prefix").unwrap_or_default();
        let mut text = format!(
            "<ListMultipartUploadsResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Bucket>{BUCKET}</Bucket><IsTruncated>false</IsTruncated>"
        );
        for (id, upload) in self.uploads.iter().filter(|(_, u)| u.key.starts_with(&prefix)) {
            text += &format!(
                "<Upload><Key>{}</Key><UploadId>{id}</UploadId><Initiated>{}</Initiated></Upload>",
                escape(&upload.key),
                iso(upload.initiated)
            );
        }
        xml(text + "</ListMultipartUploadsResult>")
    }
}

fn described(object: &StoredObject) -> Response {
    Response::status(200)
        .with("ETag", format!("\"{}\"", object.etag))
        .with(
            "Last-Modified",
            object.last_modified.naive().format("%a, %d %b %Y %H:%M:%S GMT").to_string(),
        )
        .with(
            "Content-Type",
            object.content_type.clone().unwrap_or_else(|| "application/octet-stream".into()),
        )
}
