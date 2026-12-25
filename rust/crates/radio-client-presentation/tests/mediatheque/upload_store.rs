//! Magasin a envois pilotes : le test fait progresser, aboutir, echouer chaque envoi, ou l'observe annule. `FakeUploadStore` du C#.

use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
};

use async_trait::async_trait;
use radio_client_core::{Error, Progress, Result, media_store::MediaStore};
use radio_client_presentation::{services::demo_media_store::guess_tags, view_models::media_browser_view_model::item_of};
use radio_contracts::{
    CategoryDto, CuePointsDto, DateTime, ItemKind, MediaDeleteRefusalDto, MediaDeleteRequest, MediaDeleteResultDto, MediaDeletedDto,
    MediaDetailDto, MediaFileOutcome, MediaHistoryDto, MediaPageDto, MediaQueryDto, MediaTreeDto, MediaTreeNodeDto, MediaUpdateRequest,
    MediaUploadRequest, MediaUploadResultDto, media_delete_rules,
};
use tokio::sync::oneshot;

use crate::{
    harness::wait_until,
    support::{DAY_MS, category, filter_node, tree_node},
};

type Reply = oneshot::Sender<Result<MediaUploadResultDto>>;

/// Un envoi recu par le faux magasin.
pub struct Upload {
    pub request: MediaUploadRequest,
    pub progress: Option<Progress<f64>>,
    pub is_interrupted: Arc<AtomicBool>,
    reply: Option<Reply>,
}

/// Leve quand l'envoi est abandonne avant sa reponse.
struct Interruption {
    flag: Arc<AtomicBool>,
    is_answered: bool,
}

impl Drop for Interruption {
    fn drop(&mut self) {
        self.flag.store(!self.is_answered, Ordering::SeqCst);
    }
}

pub struct UploadStore {
    categories: Vec<CategoryDto>,
    items: Mutex<indexmap::IndexMap<i64, MediaDetailDto>>,
    uploads: Mutex<Vec<Upload>>,
    pub can_upload: bool,
    /// Faux : un serveur de moins de 1.24, qui n'a que l'ancienne corbeille.
    pub deletes_for_good: bool,
    pub refusals: Mutex<HashMap<i64, String>>,
    pub delete_requests: Mutex<Vec<MediaDeleteRequest>>,
    pub deleted: Mutex<Vec<i64>>,
    pub disabled: Mutex<Vec<i64>>,
    pub restored: Mutex<Vec<i64>>,
    queries: Mutex<Vec<MediaQueryDto>>,
    tree_calls: AtomicI32,
}

pub fn detail(id: i64, artist: &str, title: &str, category: Option<(i32, &str)>) -> MediaDetailDto {
    MediaDetailDto {
        id,
        station_id: 1,
        category_id: category.map(|(id, _)| id),
        category_name: category.map(|(_, name)| name.to_owned()),
        title: title.to_owned(),
        artist: artist.to_owned(),
        year: Some(2020),
        is_enabled: true,
        file_path: format!("/srv/audio/{id}.mp3"),
        file_size: 1000,
        duration_ms: 180_000,
        loudness_lufs: Some(-14.0),
        cues: CuePointsDto {
            cue_out_ms: Some(180_000),
            segue_ms: Some(179_000),
            fade_out_ms: Some(200),
            ..CuePointsDto::default()
        },
        added_at: DateTime::utc_now().add_ms(-30 * DAY_MS),
        updated_at: DateTime::utc_now(),
        ..MediaDetailDto::default()
    }
}

fn label(detail: &MediaDetailDto) -> String {
    media_delete_rules::label(Some(&detail.artist), Some(&detail.title))
}

impl UploadStore {
    /// Trois categories, sans element.
    pub fn empty() -> Self {
        Self {
            categories: vec![
                category(1, "GOLD", "Gold", ItemKind::Music, Some("#D97706"), None),
                category(2, "NOUVEAUTE", "Nouveautés", ItemKind::Music, Some("#3B82F6"), None),
                category(3, "ID", "Identifiants", ItemKind::Id, Some("#10B981"), None),
            ],
            items: Mutex::default(),
            uploads: Mutex::default(),
            can_upload: true,
            deletes_for_good: true,
            refusals: Mutex::default(),
            delete_requests: Mutex::default(),
            deleted: Mutex::default(),
            disabled: Mutex::default(),
            restored: Mutex::default(),
            queries: Mutex::default(),
            tree_calls: AtomicI32::default(),
        }
    }

    /// Cinq elements, dont le dernier hors diffusion.
    pub fn seeded() -> Self {
        let store = Self::empty();
        let gold = Some((1, "Gold"));
        store.items().extend(
            [
                detail(1, "Angèle", "Bruxelles je t'aime", gold),
                detail(2, "Stromae", "Alors on danse", gold),
                detail(3, "Zaho de Sagazan", "La symphonie des éclairs", Some((2, "Nouveautés"))),
                MediaDetailDto {
                    kind: ItemKind::Id,
                    ..detail(4, "Ma Radio", "Jingle top horaire", Some((3, "Identifiants")))
                },
                MediaDetailDto {
                    is_enabled: false,
                    ..detail(5, "Vianney", "D'or et d'étain", gold)
                },
            ]
            .map(|detail| (detail.id, detail)),
        );
        store
    }

    pub fn with(mut self, change: impl FnOnce(&mut Self)) -> Self {
        change(&mut self);
        self
    }

    pub fn items(&self) -> MutexGuard<'_, indexmap::IndexMap<i64, MediaDetailDto>> {
        self.items.lock().unwrap()
    }

    pub fn queries(&self) -> Vec<MediaQueryDto> {
        self.queries.lock().unwrap().clone()
    }

    pub fn tree_calls(&self) -> i32 {
        self.tree_calls.load(Ordering::SeqCst)
    }

    /// Fichiers recus, par ordre d'arrivee.
    pub fn received(&self) -> Vec<String> {
        self.with_uploads(|uploads| uploads.iter().map(|upload| upload.request.file_name.clone()).collect())
    }

    pub fn request(&self, index: usize) -> MediaUploadRequest {
        self.with_uploads(|uploads| uploads[index].request.clone())
    }

    pub fn with_uploads<T>(&self, read: impl FnOnce(&mut Vec<Upload>) -> T) -> T {
        read(&mut self.uploads.lock().unwrap())
    }

    /// Attend que le poste ait lance ce nombre d'envois.
    #[track_caller]
    pub fn wait_for(&self, count: usize) {
        wait_until("les envois", || self.received().len() >= count);
    }

    pub fn report(&self, file: &str, part: f64) {
        let progress = self.with_uploads(|uploads| {
            let upload = uploads.iter().find(|upload| upload.request.file_name == file);
            upload.unwrap().progress.clone()
        });
        (progress.unwrap())(part);
    }

    fn reply(&self, file: &str) -> (Reply, MediaUploadRequest) {
        self.with_uploads(|uploads| {
            let upload = uploads
                .iter_mut()
                .find(|upload| upload.request.file_name == file && upload.reply.is_some())
                .expect("envoi en cours");
            (upload.reply.take().unwrap(), upload.request.clone())
        })
    }

    /// Fait aboutir un envoi : fiche creee dans la categorie demandee, artiste et titre tires du nom.
    pub fn complete(&self, file: &str, warning: Option<&str>) -> i64 {
        let (reply, request) = self.reply(file);
        let (mut artist, mut title) = guess_tags(&request.file_name);
        if !request.keep_file_tags {
            title = request.title.unwrap_or(title);
            artist = request.artist.unwrap_or(artist);
        }
        let category = self.categories.iter().find(|c| c.id == request.category_id).unwrap();
        let id = self.with_uploads(|uploads| uploads.iter().filter(|upload| upload.reply.is_none()).count()) as i64 + 99;
        let item = MediaDetailDto {
            kind: category.kind,
            added_at: DateTime::utc_now(),
            ..detail(id, &artist, &title, Some((category.id, &category.name)))
        };
        self.items().insert(id, item.clone());
        self.answer(reply, item, true, warning);
        id
    }

    /// Le contenu envoye etait deja dans la base.
    pub fn complete_as_duplicate(&self, file: &str, existing: i64) {
        let (reply, _) = self.reply(file);
        let item = self.items()[&existing].clone();
        self.answer(reply, item, false, None);
    }

    fn answer(&self, reply: Reply, item: MediaDetailDto, created: bool, warning: Option<&str>) {
        let result = MediaUploadResultDto {
            item,
            created,
            stored_path: "/srv/audio/hits".to_owned(),
            warning: warning.map(str::to_owned),
        };
        assert!(reply.send(Ok(result)).is_ok(), "le poste attend la reponse");
    }

    pub fn fail(&self, file: &str, message: &str) {
        let (reply, _) = self.reply(file);
        assert!(reply.send(Err(Error::InvalidOperation(message.to_owned()))).is_ok());
    }

    fn set_enabled(&self, id: i64, is_enabled: bool, done: &Mutex<Vec<i64>>) -> bool {
        let mut items = self.items();
        let Some(item) = items.get_mut(&id).filter(|item| item.is_enabled != is_enabled) else {
            return false;
        };
        item.is_enabled = is_enabled;
        done.lock().unwrap().push(id);
        true
    }
}

#[async_trait]
impl MediaStore for UploadStore {
    fn can_upload(&self) -> bool {
        self.can_upload
    }

    fn deletes_for_good(&self) -> bool {
        self.deletes_for_good
    }

    async fn upload(&self, _path: &Path, request: &MediaUploadRequest, progress: Option<&Progress<f64>>) -> Result<MediaUploadResultDto> {
        let (reply, answer) = oneshot::channel();
        let flag = Arc::new(AtomicBool::default());
        self.uploads.lock().unwrap().push(Upload {
            request: request.clone(),
            progress: progress.cloned(),
            is_interrupted: flag.clone(),
            reply: Some(reply),
        });
        let mut interruption = Interruption { flag, is_answered: false };
        let answer = answer.await.expect("le test repond");
        interruption.is_answered = true;
        answer
    }

    async fn delete(&self, request: &MediaDeleteRequest) -> Result<MediaDeleteResultDto> {
        self.delete_requests.lock().unwrap().push(request.clone());
        let known: Vec<_> = {
            let items = self.items();
            request.ids.iter().filter_map(|id| items.get(id).cloned()).collect()
        };
        let refusals = self.refusals.lock().unwrap().clone();
        let (no, ok): (Vec<_>, Vec<_>) = known.iter().partition(|d| refusals.contains_key(&d.id));
        let refused: Vec<_> = no
            .into_iter()
            .map(|d| MediaDeleteRefusalDto {
                id: d.id,
                label: label(d),
                reason: refusals[&d.id].clone(),
            })
            .collect();
        let count = ok.len() as i32;
        let single = (ok.len() == 1).then(|| label(ok[0]));
        if !request.confirmed {
            return Ok(MediaDeleteResultDto {
                deletable: count,
                ignored: (request.ids.len() - known.len()) as i32,
                future_lines: 2,
                confirm_question: (count > 0).then(|| media_delete_rules::question(count, single.as_deref())),
                confirm_detail: (count > 0).then(|| media_delete_rules::detail(count, 2, &refused, 0)),
                refused,
                ..MediaDeleteResultDto::default()
            });
        }
        for d in &ok {
            self.items().shift_remove(&d.id);
            self.deleted.lock().unwrap().push(d.id);
        }
        Ok(MediaDeleteResultDto {
            applied: true,
            deletable: count,
            refused,
            deleted: ok
                .into_iter()
                .map(|d| MediaDeletedDto {
                    id: d.id,
                    label: label(d),
                    file_path: d.file_path.clone(),
                    file: MediaFileOutcome::Deleted,
                })
                .collect(),
            future_lines: 2,
            lines_replaced: 1,
            lines_removed: 1,
            ..MediaDeleteResultDto::default()
        })
    }

    async fn disable(&self, media_item_id: i64) -> Result<bool> {
        Ok(self.set_enabled(media_item_id, false, &self.disabled))
    }

    async fn restore(&self, media_item_id: i64) -> Result<bool> {
        Ok(self.set_enabled(media_item_id, true, &self.restored))
    }

    async fn tree(&self) -> Result<MediaTreeDto> {
        self.tree_calls.fetch_add(1, Ordering::SeqCst);
        let items: Vec<_> = self.items().values().cloned().collect();
        let live = |wanted: &dyn Fn(&MediaDetailDto) -> bool| items.iter().filter(|m| m.is_enabled && !m.is_missing && wanted(m)).count();
        let all = live(&|_| true);
        let mut nodes = vec![
            filter_node("all", None, "Tout", all, "live"),
            tree_node("categories", None, "Catégories", all),
        ];
        nodes.extend(self.categories.iter().map(|c| MediaTreeNodeDto {
            category_id: Some(c.id),
            kind: Some(c.kind),
            color: c.color.clone(),
            ..tree_node(
                &format!("cat:{}", c.id),
                Some("categories"),
                &c.name,
                live(&|m| m.category_id == Some(c.id)),
            )
        }));
        nodes.push(tree_node("kinds", None, "Types", all));
        for (key, name, kind) in [
            ("kind:Music", "Musique", ItemKind::Music),
            ("kind:Id", "Identifiants", ItemKind::Id),
        ] {
            nodes.push(MediaTreeNodeDto {
                kind: Some(kind),
                ..tree_node(key, Some("kinds"), name, live(&|m| m.kind == kind))
            });
        }
        nodes.push(tree_node("special", None, "États", 0));
        let disabled = items.iter().filter(|m| !m.is_enabled).count();
        nodes.push(filter_node(
            "trash",
            Some("special"),
            "Hors diffusion (ancienne corbeille)",
            disabled,
            "trash",
        ));
        Ok(MediaTreeDto {
            station_id: 1,
            total: all as i32,
            nodes,
        })
    }

    async fn page(&self, query: &MediaQueryDto) -> Result<MediaPageDto> {
        self.queries.lock().unwrap().push(query.clone());
        let mut found: Vec<_> = self.items().values().cloned().collect();
        found.retain(|m| match query.filter.as_deref() {
            Some("trash") => !m.is_enabled,
            Some("all") => true,
            _ => m.is_enabled && !m.is_missing,
        });
        found.retain(|m| query.kind.is_none_or(|kind| m.kind == kind));
        found.retain(|m| query.category_id.is_none_or(|id| m.category_id == Some(id)));
        if query.order_by.as_deref() == Some("title") {
            found.sort_by(|a, b| a.title.cmp(&b.title));
        } else {
            found.sort_by(|a, b| (&a.artist, &a.title).cmp(&(&b.artist, &b.title)));
        }
        Ok(MediaPageDto {
            total: found.len() as i32,
            skip: query.skip,
            items: found
                .iter()
                .skip(query.skip as usize)
                .take(query.take as usize)
                .map(item_of)
                .collect(),
        })
    }

    async fn detail(&self, media_item_id: i64) -> Result<Option<MediaDetailDto>> {
        Ok(self.items().get(&media_item_id).cloned())
    }

    async fn history(&self, _media_item_id: i64, _take: i32) -> Result<Option<MediaHistoryDto>> {
        Ok(None)
    }

    async fn update(&self, _media_item_id: i64, _request: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        Err(Error::NotSupported("lecture seule".to_owned()))
    }

    async fn categories(&self) -> Result<Vec<CategoryDto>> {
        Ok(self.categories.clone())
    }
}
