//! Mediatheque d'un test : une base, une station, et de quoi la remplir.

use radio_contracts::{ItemKind, MediaCategoryMembershipRequest, MediaCategoryMembershipResultDto, MediaMoveRequest, MediaMoveResultDto};
use radio_server_core::administration::MediaAdminService;
use radio_server_core::{
    DeletedItems, DeletedItemsReport, DeletedItemsScheduler, LivePlaylist, MediaDeletionService, MediaLibraryService, Result,
};
use radio_server_data::{
    Category, Clock, ClockSlot, MediaItem, MediaItemCategory, MusicTemplate, MusicTemplateSlot, PickSource, RadioDb, VirtualFolder,
    VirtualFolderItem, params, sync_versions,
};

use std::sync::{Arc, Mutex};

use radio_server_encoders::BoxFuture;

use crate::common::{TestDatabase, add_station, item};

pub struct Shelf {
    pub database: TestDatabase,
    pub station: i32,
    pub scheduler: Arc<Scheduler>,
}

/// Programmation d'un test : note ce qu'on lui demande.
#[derive(Default)]
pub struct Scheduler(pub Mutex<Vec<DeletedItems>>);

impl DeletedItemsScheduler for Scheduler {
    fn replace_deleted_items(&self, deleted: DeletedItems) -> BoxFuture<'_, Result<DeletedItemsReport>> {
        self.0.lock().unwrap().push(deleted);
        Box::pin(async { Ok(DeletedItemsReport::default()) })
    }
}

impl Shelf {
    pub async fn new() -> Self {
        let database = TestDatabase::new().await;
        let station = add_station(&database.db, "RADIO").await;
        Shelf {
            database,
            station,
            scheduler: Arc::default(),
        }
    }

    pub fn deletion(&self) -> MediaDeletionService {
        self.deletion_with(None)
    }

    pub fn deletion_with(&self, live: Option<LivePlaylist>) -> MediaDeletionService {
        MediaDeletionService::new(self.db(), self.scheduler.clone(), [], live)
    }

    pub fn db(&self) -> &RadioDb {
        &self.database.db
    }

    pub fn library(&self) -> MediaLibraryService {
        MediaLibraryService::new(self.db())
    }

    pub fn admin(&self) -> MediaAdminService {
        MediaAdminService::new(self.db())
    }

    pub async fn category(&self, code: &str, kind: ItemKind) -> i32 {
        self.category_in(self.station, code, kind, None).await
    }

    pub async fn category_in(&self, station_id: i32, code: &str, kind: ItemKind, parent_id: Option<i32>) -> i32 {
        let mut row = Category {
            station_id,
            code: code.into(),
            name: code.into(),
            kind,
            parent_id,
            ..Default::default()
        };
        self.db().context().add(&mut row).await.unwrap();
        row.id
    }

    pub async fn folder_in(&self, station_id: i32, name: &str) -> i32 {
        let mut row = VirtualFolder {
            station_id,
            name: name.into(),
            path: format!("/{name}"),
            ..Default::default()
        };
        self.db().context().add(&mut row).await.unwrap();
        row.id
    }

    /// Un element de `/m`, sans l'ecrire.
    pub fn item(&self, name: &str, category_id: Option<i32>, kind: ItemKind) -> MediaItem {
        MediaItem {
            category_id,
            kind,
            auto_cue_out_ms: Some(180_000),
            ..item(self.station, "Artiste", name, &format!("/m/{name}.mp3"))
        }
    }

    pub async fn add(&self, name: &str, category_id: Option<i32>, kind: ItemKind) -> i64 {
        self.add_item(self.item(name, category_id, kind)).await
    }

    pub async fn add_item(&self, mut row: MediaItem) -> i64 {
        self.db().context().add(&mut row).await.unwrap();
        row.id
    }

    /// Des elements de musique dans une categorie.
    pub async fn seed(&self, count: usize, category_id: i32) -> Vec<i64> {
        let new = |_| self.item(&uuid::Uuid::new_v4().simple().to_string(), Some(category_id), ItemKind::Music);
        let mut rows: Vec<MediaItem> = (0..count).map(new).collect();
        let mut db = self.db().context();
        let mut save = db.save();
        save.add_range(&mut rows);
        save.commit().await.unwrap();
        rows.into_iter().map(|m| m.id).collect()
    }

    pub async fn read(&self, id: i64) -> MediaItem {
        let mut db = self.db().context();
        let row = db.query::<MediaItem>().filter("`Id` = ?", params![id]);
        row.first().await.unwrap().unwrap()
    }

    /// Categories d'un element : principale et secondaires.
    pub async fn categories_of(&self, id: i64) -> (Option<i32>, Vec<i32>) {
        let primary = self.read(id).await.category_id;
        let mut db = self.db().context();
        let rows = db
            .query::<MediaItemCategory>()
            .filter("`MediaItemId` = ?", params![id])
            .order_by("`CategoryId`");
        (primary, rows.columns::<i32>("`CategoryId`").await.unwrap())
    }

    /// Elements d'un dossier virtuel.
    pub async fn members(&self, folder: i32) -> Vec<i64> {
        let mut db = self.db().context();
        let rows = db
            .query::<VirtualFolderItem>()
            .filter("`VirtualFolderId` = ?", params![folder])
            .order_by("`MediaItemId`");
        rows.columns::<i64>("`MediaItemId`").await.unwrap()
    }

    pub async fn media_version(&self) -> i64 {
        let versions = sync_versions::read(&mut self.db().context(), self.station).await.unwrap();
        versions["media"]
    }

    pub async fn move_items(&self, request: MediaMoveRequest) -> MediaMoveResultDto {
        self.library().move_items(self.station, &request).await.unwrap()
    }

    pub async fn also_in(&self, category_id: i32, ids: &[i64]) -> MediaCategoryMembershipResultDto {
        self.membership(category_id, ids, false).await
    }

    pub async fn no_more_in(&self, category_id: i32, ids: &[i64]) -> MediaCategoryMembershipResultDto {
        self.membership(category_id, ids, true).await
    }

    async fn membership(&self, category_id: i32, ids: &[i64], remove: bool) -> MediaCategoryMembershipResultDto {
        let ids = ids.to_vec();
        let request = MediaCategoryMembershipRequest { ids, category_id, remove };
        self.library().set_secondary_category(self.station, &request).await.unwrap()
    }

    /// Une horloge d'un seul tirage.
    pub async fn clock(&self, code: &str, source: PickSource) {
        let mut clock = Clock {
            station_id: self.station,
            code: code.into(),
            name: code.into(),
            slots: vec![ClockSlot {
                position: 1,
                kind: radio_contracts::ClockSlotKind::Pick,
                source,
                ..Default::default()
            }],
            ..Default::default()
        };
        self.db().context().add(&mut clock).await.unwrap();
    }

    /// Une sequence d'un seul tirage.
    pub async fn sequence(&self, code: &str, source: PickSource) {
        let mut template = MusicTemplate {
            station_id: self.station,
            code: code.into(),
            name: code.into(),
            slots: vec![MusicTemplateSlot {
                position: 1,
                source,
                ..Default::default()
            }],
            ..Default::default()
        };
        self.db().context().add(&mut template).await.unwrap();
    }
}

pub fn from_category(id: i32) -> PickSource {
    PickSource {
        category_id: Some(id),
        ..Default::default()
    }
}

pub fn from_folder(id: i32) -> PickSource {
    PickSource {
        virtual_folder_id: Some(id),
        ..Default::default()
    }
}

pub fn to_category(ids: &[i64], category_id: i32) -> MediaMoveRequest {
    MediaMoveRequest {
        ids: ids.to_vec(),
        category_id: Some(category_id),
        ..Default::default()
    }
}

pub fn to_folder(ids: &[i64], folder_id: i32) -> MediaMoveRequest {
    MediaMoveRequest {
        ids: ids.to_vec(),
        folder_id: Some(folder_id),
        ..Default::default()
    }
}

pub fn confirmed(request: MediaMoveRequest) -> MediaMoveRequest {
    MediaMoveRequest {
        confirmed: true,
        ..request
    }
}
