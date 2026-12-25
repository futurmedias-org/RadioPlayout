//! Velopack derriere [`UpdateChannel`], sous Windows et macOS : le meme flux, le meme `Update.exe` et la meme identite que le poste C#, dont une installation se met
//! donc a jour vers celui-ci. Le flux se lit avec la politique de certificat du poste, comme l'API.

use std::{
    ffi::OsString,
    fs::{self, File},
    io::Write,
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{self, Sender},
    },
    time::Duration,
};

use async_trait::async_trait;
use radio_client_core::{
    Progress,
    api::{
        server_certificate_policy::ServerCertificatePolicy,
        transport::{HttpRequest, HttpResponse, HttpTransport, NetTransport},
    },
};
use radio_client_presentation::services::{UpdateCandidate, UpdateChannel, client_version};
use reqwest::{
    Method,
    header::{HeaderMap, HeaderValue, USER_AGENT},
};
use tokio::{runtime::Handle, task::spawn_blocking, time::timeout};
use url::Url;
use velopack::{
    Error, UpdateCheck, UpdateInfo, UpdateManager, VelopackApp, VelopackAsset, VelopackAssetFeed,
    bundle::Manifest,
    locator::VelopackLocatorConfig,
    sources::{NoneSource, UpdateSource},
};

use crate::log::{self, Log};

/// Delai d'une lecture du flux ou d'un paquet, celui de Velopack.
const PATIENCE: Duration = Duration::from_secs(30 * 60);
const NO_CHECK: &str = "Aucune vérification préalable du flux de mise à jour";

/// Premier geste du programme : pendant une installation, une mise a jour ou une desinstallation, il fait ce qu'on lui demande et sort ici, sans rien ouvrir. Une
/// version telechargee a la derniere session, mais pas encore en place, s'applique ici aussi.
pub fn run_hooks(log: &Log) {
    // Hors installateur, Velopack n'a rien a faire, et le journal rien a en dire.
    if installed_version(None).is_some() {
        log::install_velopack(log);
    }
    VelopackApp::build().run();
}

fn installed_version(place: Option<VelopackLocatorConfig>) -> Option<String> {
    let manager = UpdateManager::new(NoneSource {}, None, place).ok()?;
    Some(manager.get_current_version_as_string())
}

pub struct VelopackChannel {
    transport: Arc<dyn HttpTransport>,
    /// Version installee ; `None` hors installateur (archive, dossier de compilation) : rien n'est tente.
    installed: Option<String>,
    /// Ou est l'installation, si ce n'est pas celle de ce programme.
    place: Option<VelopackLocatorConfig>,
    /// Le flux de la derniere verification.
    manager: Mutex<Option<UpdateManager>>,
}

impl VelopackChannel {
    /// `certificates` : `None`, seuls les certificats reconnus par le systeme passent.
    pub fn new(certificates: Option<Arc<ServerCertificatePolicy>>) -> Self {
        Self::at(None, Arc::new(NetTransport::new(certificates)))
    }

    pub fn at(place: Option<VelopackLocatorConfig>, transport: Arc<dyn HttpTransport>) -> Self {
        Self {
            transport,
            installed: installed_version(place.clone()),
            place,
            manager: Mutex::default(),
        }
    }

    fn manager(&self) -> Result<UpdateManager, String> {
        let manager = self.manager.lock().unwrap_or_else(PoisonError::into_inner);
        manager.clone().ok_or_else(|| NO_CHECK.to_owned())
    }
}

impl std::fmt::Debug for VelopackChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "VelopackChannel({:?})", self.installed)
    }
}

/// Travail qui attend le disque ou le reseau.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, Error> + Send + 'static) -> Result<T, String> {
    let done = spawn_blocking(work).await;
    done.map_err(|error| error.to_string())?.map_err(|error| error.to_string())
}

fn info(candidate: &UpdateCandidate) -> Result<Arc<UpdateInfo>, String> {
    let token = candidate.token.clone().and_then(|token| token.downcast::<UpdateInfo>().ok());
    token.ok_or_else(|| "Candidat sans information Velopack".to_owned())
}

#[async_trait]
impl UpdateChannel for VelopackChannel {
    fn is_installed(&self) -> bool {
        self.installed.is_some()
    }

    fn current_version(&self) -> String {
        self.installed.clone().unwrap_or_else(client_version::current)
    }

    async fn check(&self, feed_url: &str) -> Result<Option<UpdateCandidate>, String> {
        let base = Url::parse(&format!("{}/", feed_url.trim_end_matches('/'))).map_err(|error| error.to_string())?;
        let source = FeedSource {
            base,
            transport: self.transport.clone(),
            runtime: Handle::current(),
        };
        let place = self.place.clone();
        let (manager, found) = blocking(move || {
            let manager = UpdateManager::new(source, None, place)?;
            let found = manager.check_for_updates()?;
            Ok((manager, found))
        })
        .await?;
        self.manager.lock().unwrap_or_else(PoisonError::into_inner).replace(manager);
        let UpdateCheck::UpdateAvailable(update) = found else {
            return Ok(None);
        };
        let target = &update.TargetFullRelease;
        Ok(Some(UpdateCandidate {
            version: target.Version.clone(),
            release_notes: Some(target.NotesMarkdown.clone()).filter(|notes| !notes.is_empty()),
            token: Some(Arc::new(*update)),
        }))
    }

    async fn download(&self, candidate: &UpdateCandidate, progress: Progress<i32>) -> Result<(), String> {
        let (manager, info) = (self.manager()?, info(candidate)?);
        let (sender, steps) = mpsc::channel::<i16>();
        let shown = spawn_blocking(move || steps.iter().for_each(|step| progress(i32::from(step))));
        let downloaded = blocking(move || manager.download_updates(&info, Some(sender))).await;
        shown.await.map_err(|error| error.to_string())?;
        downloaded
    }

    /// `Update.exe` attend la sortie de ce processus (60 s au plus), applique le paquet en silence, puis relance le poste avec ses arguments si on le demande.
    fn apply_after_exit(&self, candidate: &UpdateCandidate, restart: bool) -> Result<(), String> {
        let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
        self.manager()?
            .wait_exit_then_apply_updates(&*info(candidate)?, true, restart, arguments)
            .map_err(|error| error.to_string())
    }
}

/// Dossier HTTP du serveur : `releases.win.json` ou `releases.osx.json`, et les paquets.
struct FeedSource {
    base: Url,
    transport: Arc<dyn HttpTransport>,
    runtime: Handle,
}

impl FeedSource {
    /// Velopack appelle depuis un fil qui peut attendre.
    fn wait<T>(&self, work: impl Future<Output = Result<T, String>>) -> Result<T, Error> {
        let done = self.runtime.block_on(async { timeout(PATIENCE, work).await });
        done.unwrap_or_else(|_| Err("Le flux de mise à jour ne répond plus".to_owned()))
            .map_err(Error::Other)
    }

    async fn get(&self, url: Url) -> Result<HttpResponse, String> {
        let agent = HeaderValue::from_str(&format!("RadioPlayout/{}", client_version::current()));
        let request = HttpRequest {
            method: Method::GET,
            headers: HeaderMap::from_iter([(USER_AGENT, agent.map_err(|error| error.to_string())?)]),
            url: url.clone(),
            body: None,
        };
        let response = self.transport.send(request).await.map_err(|error| error.to_string())?;
        if response.is_success() {
            Ok(response)
        } else {
            Err(format!("{} : réponse {}", url.path(), response.status))
        }
    }
}

impl UpdateSource for FeedSource {
    fn get_release_feed(&self, channel: &str, app: &Manifest, staged_user_id: &str) -> Result<VelopackAssetFeed, Error> {
        let mut url = self.base.join(&format!("releases.{channel}.json"))?;
        url.query_pairs_mut()
            .append_pair("localVersion", &app.version.to_string())
            .append_pair("id", &app.id)
            .append_pair("stagingId", staged_user_id);
        let feed = self.wait(async { self.get(url).await?.bytes().await.map_err(|error| error.to_string()) })?;
        let text = feed.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&feed);
        Ok(serde_json::from_slice(text)?)
    }

    fn download_release_entry(&self, asset: &VelopackAsset, local_file: &Path, progress: Option<Sender<i16>>) -> Result<(), Error> {
        let url = self.base.join(&asset.FileName)?;
        if let Some(dir) = local_file.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut file = File::create(local_file)?;
        let report = |percent: i16| {
            if let Some(progress) = &progress {
                // Plus personne n'ecoute : le telechargement finit quand meme.
                _ = progress.send(percent);
            }
        };
        self.wait(async {
            let mut response = self.get(url).await?;
            let total = response.content_length().filter(|total| *total > 0);
            let (mut done, mut last) = (0_u64, 0);
            report(0);
            while let Some(chunk) = response.next_chunk().await.map_err(|error| error.to_string())? {
                file.write_all(&chunk).map_err(|error| error.to_string())?;
                done += chunk.len() as u64;
                // Cent n'est dit qu'une fois le fichier complet.
                let percent = total.map_or(0, |total| (done * 100 / total).min(99) as i16);
                if percent != last {
                    last = percent;
                    report(percent);
                }
            }
            Ok(())
        })?;
        file.sync_all()?;
        report(100);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use radio_client_core::api::transport::HttpBody;

    use super::*;
    use crate::testing::Scratch;

    const PACKAGE: &[u8] = b"le paquet du poste";
    const SHA1: &str = "cbd6ee0af707a6373528b14400697003d606f8a1";
    const NAME: &str = "RadioPlayoutPoste-2.0.0-full.nupkg";

    /// Le serveur : le flux, et un paquet.
    struct Server {
        feed: String,
        asked: Mutex<Vec<(Url, HeaderMap)>>,
    }

    impl Server {
        fn with(version: &str, sha1: &str) -> Arc<Self> {
            let asset = serde_json::json!({
                "PackageId": "RadioPlayoutPoste", "Version": version, "Type": "Full", "FileName": NAME,
                "SHA1": sha1, "Size": PACKAGE.len(), "NotesMarkdown": "Nouveau",
            });
            Arc::new(Self {
                feed: serde_json::json!({ "Assets": [asset] }).to_string(),
                asked: Mutex::default(),
            })
        }
    }

    #[async_trait]
    impl HttpTransport for Server {
        async fn send(&self, request: HttpRequest) -> radio_client_core::Result<HttpResponse> {
            let path = request.url.path().to_owned();
            self.asked.lock().unwrap().push((request.url, request.headers));
            Ok(match path.rsplit('/').next().unwrap() {
                "releases.win.json" => HttpResponse::json(200, self.feed.clone()),
                NAME => HttpResponse::new(200, HeaderMap::new(), PACKAGE),
                _ => HttpResponse::new(404, HeaderMap::new(), HttpBody::text("", "text/plain").read().await.unwrap()),
            })
        }
    }

    /// Une installation de la version 1.0.0, dont le programme de mise a jour ecrit ses arguments.
    fn install(root: &Path) -> VelopackLocatorConfig {
        let current = root.join("current");
        fs::create_dir_all(&current).unwrap();
        let manifest = current.join("sq.version");
        fs::write(
            &manifest,
            r#"<?xml version="1.0"?><package><metadata><id>RadioPlayoutPoste</id><title>RadioPlayout</title><version>1.0.0</version>
            <channel>win</channel><mainExe>Radio.Client.Desktop.exe</mainExe></metadata></package>"#,
        )
        .unwrap();
        let update = root.join("Update.exe");
        fs::write(&update, "#!/bin/sh\necho \"$@\" > arguments.tmp && mv arguments.tmp arguments\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&update, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        VelopackLocatorConfig {
            RootAppDir: root.to_owned(),
            UpdateExePath: update,
            PackagesDir: root.join("packages"),
            ManifestPath: manifest,
            CurrentBinaryDir: current,
            IsPortable: false,
        }
    }

    fn run<T>(work: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(work)
    }

    #[test]
    fn a_program_outside_an_installation_has_nothing_to_update() {
        let channel = VelopackChannel::new(None);
        assert!(!channel.is_installed());
        assert_eq!(channel.current_version(), client_version::current());
    }

    #[test]
    fn an_installed_post_reads_the_feed_of_its_server() {
        let scratch = Scratch::new("velopack");
        let server = Server::with("2.0.0", SHA1);
        let channel = VelopackChannel::at(Some(install(scratch.path())), server.clone());
        assert!(channel.is_installed());
        assert_eq!(channel.current_version(), "1.0.0");

        let candidate = run(channel.check("http://serveur:5080/updates/client/")).unwrap().unwrap();
        assert_eq!(candidate.version, "2.0.0");
        assert_eq!(candidate.release_notes.as_deref(), Some("Nouveau"));
        let (url, headers) = server.asked.lock().unwrap().remove(0);
        assert_eq!(url.path(), "/updates/client/releases.win.json");
        assert_eq!(headers[USER_AGENT], format!("RadioPlayout/{}", client_version::current()));

        let up_to_date = VelopackChannel::at(Some(install(scratch.path())), Server::with("1.0.0", SHA1));
        assert!(run(up_to_date.check("http://serveur:5080/updates/client")).unwrap().is_none());
    }

    #[test]
    fn a_downloaded_version_is_applied_once_the_post_has_left() {
        let scratch = Scratch::new("velopack");
        let channel = VelopackChannel::at(Some(install(scratch.path())), Server::with("2.0.0", SHA1));
        let steps: Arc<Mutex<Vec<i32>>> = Arc::default();
        let shown = steps.clone();
        let candidate = run(async {
            let candidate = channel.check("http://serveur/updates").await.unwrap().unwrap();
            channel
                .download(&candidate, Arc::new(move |step| shown.lock().unwrap().push(step)))
                .await
                .unwrap();
            candidate
        });
        assert_eq!(fs::read(scratch.path().join("packages").join(NAME)).unwrap(), PACKAGE);
        assert_eq!(steps.lock().unwrap().last(), Some(&100));
        if cfg!(unix) {
            channel.apply_after_exit(&candidate, false).unwrap();
            let arguments = scratch.path().join("arguments");
            let limit = Instant::now() + Duration::from_secs(60);
            while !arguments.exists() {
                assert!(Instant::now() < limit, "le programme de mise à jour n'est pas parti");
                std::thread::sleep(Duration::from_millis(5));
            }
            let arguments = fs::read_to_string(arguments).unwrap();
            assert!(arguments.starts_with("apply --package "), "{arguments}");
            let pid = format!("--waitPid {}", std::process::id());
            for part in [NAME, &pid, "--silent", "--norestart"] {
                assert!(arguments.contains(part), "{part} : {arguments}");
            }
        }
    }

    #[test]
    fn a_damaged_package_is_refused() {
        let scratch = Scratch::new("velopack");
        let channel = VelopackChannel::at(Some(install(scratch.path())), Server::with("2.0.0", &"0".repeat(40)));
        let error = run(async {
            let candidate = channel.check("http://serveur/updates").await.unwrap().unwrap();
            channel.download(&candidate, Arc::new(|_| {})).await.unwrap_err()
        });
        assert!(error.contains("Checksum"), "{error}");
        assert!(!scratch.path().join("packages").join(NAME).exists());
    }
}
