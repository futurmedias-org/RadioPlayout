//! Fichiers par station (ADR-0049) : la station deja installee garde ses chemins (sa racine est la mediatheque entiere) ; une nouvelle station recoit
//! `<mediatheque>/<CODE>`, que le scan de la premiere saute ; aucune racine ne peut couvrir les fichiers d'une autre station. Piges et presets Stereo
//! Tool sont deja dans un sous-dossier par code sous leurs racines.

use std::path::MAIN_SEPARATOR;

use radio_audio::CancellationToken;
use radio_contracts::{ItemKind, StreamCodec, TimeZone};
use radio_server_core::administration::{MediaAdminService, ScanRootInfo};
use radio_server_core::encoders::StereoToolStore;
use radio_server_core::voice_tracking::VoiceTrackService;
use radio_server_data::scanning::{MediaScanner, ScanOptions};
use radio_server_data::{MediaItem, params};
use radio_server_encoders::AircheckCatalog;

use crate::common::{TempDir, TestDatabase, add_station, item, refused};

struct Bench {
    base: TestDatabase,
    media: TempDir,
    service: MediaAdminService,
    radio: i32,
    autre: i32,
}

impl Bench {
    async fn new() -> Self {
        let base = TestDatabase::new().await;
        Bench {
            radio: add_station(&base.db, "RADIO").await,
            autre: add_station(&base.db, "AUTRE").await,
            service: MediaAdminService::new(&base.db),
            media: TempDir::new("paths"),
            base,
        }
    }

    fn file(&self, name: &str) -> String {
        self.media.write(name, [1, 2, 3, 4]).to_str().unwrap().to_owned()
    }

    async fn index(&self, station: i32, path: &str) {
        let mut media = item(station, "x", "titre", path);
        self.base.db.context().add(&mut media).await.unwrap();
    }

    async fn add(&self, station: i32, path: &str) -> radio_server_core::Result<ScanRootInfo> {
        let root = Some(self.media.path());
        self.service.add_root(station, path, true, ItemKind::Music, None, root).await
    }

    /// Fichiers vus par le scan de la racine de la station.
    async fn scan(&self, station: i32) -> i32 {
        let root = self.service.enabled_roots(station).await.unwrap().remove(0);
        let options = ScanOptions {
            analyze: false,
            ..Default::default()
        };
        let scanner = MediaScanner::new(self.base.db.clone(), None);
        let report = scanner.scan(&root, &options, None, &CancellationToken::new()).await.unwrap();
        report.files_seen
    }

    async fn media_item(&self, station: i32, path: &str) -> Option<MediaItem> {
        let mut db = self.base.db.context();
        let query = db
            .query::<MediaItem>()
            .filter("`StationId` = ? AND `FilePath` = ?", params![station, path]);
        query.first().await.unwrap()
    }
}

#[tokio::test]
async fn the_installed_station_keeps_its_root_and_a_new_station_gets_its_own_folder() {
    let b = Bench::new().await;
    let legacy = b
        .service
        .add_root(b.radio, &b.media.text(), true, ItemKind::Music, None, None)
        .await
        .unwrap();
    let titre = b.file("FR/titre.mp3");
    b.index(b.radio, &titre).await;

    // Station deja installee : elle a une racine, rien ne change.
    let none = b.service.ensure_station_root(b.radio, "RADIO", b.media.path()).await.unwrap();
    assert!(none.unwrap_err().contains("déjà"));
    let paths: Vec<_> = b.service.roots(b.radio).await.unwrap().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, [legacy.path]);

    // Nouvelle station : <mediatheque>/AUTRE, cree sur le disque.
    let own = b.media.join("AUTRE").to_str().unwrap().to_owned();
    let root = b.service.ensure_station_root(b.autre, "AUTRE", b.media.path()).await.unwrap();
    assert_eq!(root.unwrap().path, own);
    assert!(b.media.join("AUTRE").is_dir());
    let again = b.service.ensure_station_root(b.autre, "AUTRE", b.media.path()).await.unwrap();
    assert!(again.is_err(), "une seule fois");

    // Le scan de la station installee saute le dossier de l'autre : ni indexe, ni manquant.
    let jingle = b.file("AUTRE/jingle.mp3");
    assert_eq!(b.scan(b.radio).await, 1, "seul FR/titre.mp3 est a RADIO");
    assert!(b.media_item(b.radio, &jingle).await.is_none());
    assert!(!b.media_item(b.radio, &titre).await.unwrap().is_missing);
    let enabled = b.service.enabled_roots(b.radio).await.unwrap().remove(0);
    let foreign = MediaScanner::foreign_roots_under(&b.base.db, &enabled).await.unwrap();
    assert_eq!(foreign, [format!("{own}{MAIN_SEPARATOR}")]);
    // L'autre station voit bien son fichier.
    assert_eq!(b.scan(b.autre).await, 1);
}

#[tokio::test]
async fn a_root_can_neither_be_another_station_root_nor_cover_its_files() {
    let b = Bench::new().await;
    let media = b.media.text();
    b.service
        .add_root(b.radio, &media, true, ItemKind::Music, None, None)
        .await
        .unwrap();
    let titre = b.file("A80/titre.mp3");
    b.index(b.radio, &titre).await;
    assert!(refused(b.add(b.autre, &media).await).contains("autre station (RADIO)"));
    let covering = b.media.join("A80");
    assert!(refused(b.add(b.autre, covering.to_str().unwrap()).await).contains("fichiers de la station RADIO"));
    // Le dossier par defaut d'une station ne prend jamais un dossier deja indexe par une autre (station dont le code vaut un dossier existant).
    let none = b.service.ensure_station_root(b.autre, "A80", b.media.path()).await.unwrap();
    assert!(none.unwrap_err().contains("RADIO"));
    // Un dossier propre, meme sous la racine de RADIO, est accepte.
    std::fs::create_dir_all(b.media.join("PROPRE")).unwrap();
    assert_eq!(
        b.add(b.autre, "PROPRE").await.unwrap().path,
        b.media.join("PROPRE").to_str().unwrap()
    );
}

#[tokio::test]
async fn logger_voice_tracks_and_stereo_tool_files_live_in_a_folder_per_station_code() {
    let root = TempDir::new("donnees");
    for code in ["RADIO", "AUTRE"] {
        let logger = AircheckCatalog::new(root.join("logger"), code, TimeZone::UTC, StreamCodec::Mp3, None);
        assert_eq!(logger.station_directory(), root.join("logger").join(code));
        let stereo_tool = StereoToolStore::new(&root.join("stereotool"), code);
        assert_eq!(stereo_tool.station_directory(), root.join("stereotool").join(code));
    }
    let base = TestDatabase::new().await;
    let voice_tracks = VoiceTrackService::new(base.db.clone(), root.join("vt"));
    assert_eq!(voice_tracks.root_directory(), root.join("vt"));
    assert_eq!(MediaAdminService::station_media_directory(root.path(), "AUTRE"), root.join("AUTRE"));
}
