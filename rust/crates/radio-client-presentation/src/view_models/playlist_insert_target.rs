use std::{cell::RefCell, fmt, rc::Rc, sync::Arc};

use chrono::{NaiveDateTime, Timelike};
use radio_audio::TimeSpan;
use radio_client_core::media_store::MediaStore;
use radio_contracts::{ItemKind, MediaDetailDto, time, week_masks};

use crate::{
    abstractions::{Answer, background},
    local_time::to_local,
    services::local_now,
    view_models::{ItemType, MainViewModel, MediaInsertTarget, PlaylistItemFacts, PlaylistItemViewModel, time_text},
};

/// Cible « playlist d'antenne » : par le controleur d'antenne quand le poste est relie, sinon insertion locale (demonstration).
#[derive(Clone)]
pub struct PlaylistInsertTarget(Rc<Target>);

struct Target {
    main: Rc<MainViewModel>,
    store: Arc<dyn MediaStore>,
    now: Box<dyn Fn() -> NaiveDateTime>,
    /// Hors masque de diffusion ou hors periode a l'instant de l'insertion : averti, jamais refuse.
    last_warning: RefCell<Option<String>>,
    /// Recalage par les gardes du direct ; `None` si l'element est alle ou demande.
    last_notice: RefCell<Option<String>>,
}

impl fmt::Debug for PlaylistInsertTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PlaylistInsertTarget")
    }
}

impl PlaylistInsertTarget {
    pub fn new(main: Rc<MainViewModel>, store: Arc<dyn MediaStore>) -> Self {
        Self::with_clock(main, store, local_now)
    }

    pub fn with_clock(main: Rc<MainViewModel>, store: Arc<dyn MediaStore>, now: impl Fn() -> NaiveDateTime + 'static) -> Self {
        Self(Rc::new(Target {
            main,
            store,
            now: Box::new(now),
            last_warning: RefCell::default(),
            last_notice: RefCell::default(),
        }))
    }
}

impl Target {
    async fn detail(&self, id: i64) -> radio_client_core::Result<Option<MediaDetailDto>> {
        let store = self.store.clone();
        background(async move { store.detail(id).await }).await
    }

    fn insert_local(
        &self,
        detail: Option<MediaDetailDto>,
        place: impl FnOnce(&MainViewModel, Rc<PlaylistItemViewModel>),
    ) -> Option<String> {
        match detail {
            Some(detail) => {
                place(&self.main, playlist_item(&detail, self.main.next_local_id()));
                None
            }
            None => Some("élément introuvable".to_owned()),
        }
    }
}

impl MediaInsertTarget for PlaylistInsertTarget {
    fn label(&self) -> String {
        "playlist".to_owned()
    }

    fn can_insert(&self) -> bool {
        true
    }

    fn insert(&self, media_item_id: i64, at_end: bool) -> Answer<Option<String>> {
        let target = self.0.clone();
        Box::pin(async move {
            let detail = target.detail(media_item_id).await;
            let warning = detail
                .as_ref()
                .ok()
                .and_then(Option::as_ref)
                .and_then(|d| warning(d, (target.now)()));
            target.last_warning.replace(warning);
            target.last_notice.replace(None);
            if let Some(air) = target.main.air() {
                if let Some(refusal) = air.insert(media_item_id, at_end).await {
                    return Some(refusal);
                }
                // Recalee par les gardes du direct : le bandeau de l'antenne le dit aussi (la demonstration l'ecrit elle-meme).
                let notice = air.last_notice();
                if let Some(moved) = &notice {
                    target.main.last_info.set(format!("Élément ajouté, {moved}"));
                }
                target.last_notice.replace(notice);
                return None;
            }
            let detail = match detail {
                Ok(detail) => detail,
                Err(error) => return Some(error.to_string()),
            };
            let refusal = target.insert_local(detail, |main, item| main.insert_local(item, at_end));
            if refusal.is_none() {
                target.last_notice.replace(target.main.last_insert_notice());
            }
            refusal
        })
    }

    /// Glisser-deposer : a l'index demande (borne a la zone en attente par le moteur ou par la playlist locale).
    fn insert_at(&self, media_item_id: i64, index: i32) -> Answer<Option<String>> {
        let target = self.0.clone();
        Box::pin(async move {
            let detail = target.detail(media_item_id).await;
            let warning = detail
                .as_ref()
                .ok()
                .and_then(Option::as_ref)
                .and_then(|d| warning(d, (target.now)()));
            target.last_warning.replace(warning);
            if let Some(air) = target.main.air() {
                return air.insert_at(media_item_id, index).await;
            }
            match detail {
                Ok(detail) => target.insert_local(detail, |main, item| main.insert_local_at(item, index)),
                Err(error) => Some(error.to_string()),
            }
        })
    }

    fn last_warning(&self) -> Option<String> {
        self.0.last_warning.borrow().clone()
    }

    fn last_notice(&self) -> Option<String> {
        self.0.last_notice.borrow().clone()
    }
}

/// Ce que l'operateur doit savoir de cette fiche si elle part maintenant.
fn warning(detail: &MediaDetailDto, now: NaiveDateTime) -> Option<String> {
    let start = detail.start_date.map(to_local).filter(|start| now.date() < start.date());
    if let Some(start) = start {
        return Some(format!("hors période de validité (à partir du {})", start.format("%d/%m/%Y")));
    }
    let end = detail.end_date.map(to_local).filter(|end| now.date() > end.date());
    if let Some(end) = end {
        return Some(format!("hors période de validité (jusqu'au {})", end.format("%d/%m/%Y")));
    }
    let mask = detail.week_mask.clone();
    let mask = mask.unwrap_or_else(|| week_masks::from_legacy(detail.daypart_hours_mask, detail.daypart_days_mask));
    let allowed = week_masks::is_allowed(Some(&mask), time::day_of_week(now.date()), now.hour() as i32);
    (!allowed).then(|| {
        let day = time_text::short_day(now.date());
        format!(
            "hors masque de diffusion ({day} {:02}h, {}/168 heures autorisées)",
            now.hour(),
            week_masks::count(Some(&mask))
        )
    })
}

/// Pastille d'une fiche de la mediatheque : identifiants et sweepers se lisent comme des jingles.
pub fn item_type(kind: ItemKind) -> ItemType {
    match kind {
        ItemKind::Jingle | ItemKind::Id | ItemKind::Sweeper => ItemType::Jingle,
        ItemKind::Ad => ItemType::Ad,
        ItemKind::News => ItemType::News,
        ItemKind::Voicetrack => ItemType::Voicetrack,
        ItemKind::Bed => ItemType::Bed,
        ItemKind::Hook => ItemType::Hook,
        ItemKind::Stream => ItemType::Stream,
        ItemKind::Command => ItemType::Command,
        _ => ItemType::Music,
    }
}

/// Ligne de playlist d'une fiche (pre-ecoute, insertion locale en demonstration).
pub fn playlist_item(detail: &MediaDetailDto, id: i64) -> Rc<PlaylistItemViewModel> {
    let cues = &detail.cues;
    let from_cue_in = |at: i32| TimeSpan::from_millis((i64::from(at) - i64::from(cues.cue_in_ms)).max(0));
    let duration = from_cue_in(cues.cue_out_ms.unwrap_or(detail.duration_ms));
    PlaylistItemViewModel::of(PlaylistItemFacts {
        id,
        media_item_id: Some(detail.id),
        file_path: detail.file_path.clone(),
        type_: item_type(detail.kind),
        artist: detail.artist.clone(),
        title: detail.title.clone(),
        duration,
        intro: cues.intro_end_ms.map(from_cue_in).unwrap_or_default(),
        outro: cues.outro_start_ms.map(|at| duration - from_cue_in(at)).unwrap_or_default(),
        category: detail.category_name.clone().unwrap_or_default(),
    })
}
