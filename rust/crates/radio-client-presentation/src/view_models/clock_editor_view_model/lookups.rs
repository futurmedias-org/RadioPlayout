//! Ce que la mediatheque sait des creneaux : titre et temps d'antenne des elements fixes, moyenne des categories tirees.

use std::{rc::Rc, sync::Arc};

use radio_client_core::{Result, media_store::MediaStore};
use radio_contracts::{CategoryDto, ClockSlotKind, DateTime, MediaDetailDto, MediaItemDto, MediaQueryDto};

use super::{ClockEditorViewModel, ClockFacts, ClockSlotViewModel, background, start, time_text};
use crate::view_models::{MediaItemSearcher, media_item_picker::air_length};

/// Lignes demandees par une recherche ; l'ecran en montre 40.
const FOUND: i32 = 60;
/// Elements dont la moyenne d'une categorie est faite.
const AVERAGED: i32 = 200;

pub(super) fn searcher(media: Arc<dyn MediaStore>) -> MediaItemSearcher {
    Rc::new(move |text| {
        let media = media.clone();
        let query = MediaQueryDto {
            text: Some(text).filter(|text| !text.is_empty()),
            take: FOUND,
            ..MediaQueryDto::default()
        };
        Box::pin(async move { background(async move { present(&*media, &query).await }).await })
    })
}

/// Les elements d'une page dont le fichier existe.
async fn present(media: &dyn MediaStore, query: &MediaQueryDto) -> Result<Vec<MediaItemDto>> {
    let mut items = media.page(query).await?.items;
    items.retain(|item| !item.is_missing);
    Ok(items)
}

fn detail_length(detail: &MediaDetailDto) -> i32 {
    radio_automation::air_time::line_ms(detail.kind, Some(&detail.file_path), &detail.cues, detail.duration_ms)
}

impl ClockFacts for ClockEditorViewModel {
    fn item_duration(&self, media_item_id: i64) -> Option<i32> {
        self.items.borrow().get(&media_item_id).map(|(_, duration_ms)| *duration_ms)
    }

    fn item_title(&self, media_item_id: i64) -> Option<String> {
        self.items.borrow().get(&media_item_id).map(|(title, _)| title.clone())
    }

    fn category_average(&self, category_id: i32) -> Option<i32> {
        self.category_averages.borrow().get(&category_id).copied()
    }

    fn category_code(&self, category_id: i32) -> Option<String> {
        self.category(category_id).map(|category| category.code)
    }

    fn category_color(&self, category_id: i32) -> Option<String> {
        self.category(category_id)?.color
    }

    fn template_code(&self, template_id: i32) -> Option<String> {
        let templates = self.templates.borrow();
        templates
            .iter()
            .find(|template| template.id == template_id)
            .map(|template| template.code.clone())
    }

    /// Un bloc absent vaut toute la sequence (ADR-0025).
    fn template_block_count(&self, template_id: i32, block: i32) -> Option<i32> {
        let templates = self.templates.borrow();
        let slots = &templates.iter().find(|template| template.id == template_id)?.slots;
        let count = slots.iter().filter(|slot| slot.block == block).count();
        Some(if count > 0 { count } else { slots.len() })
            .filter(|count| *count > 0)
            .map(|count| count as i32)
    }

    fn screen_list(&self, list_id: i32) -> Option<(String, Option<i32>)> {
        self.lists.with(|lists| {
            let list = &lists.iter().find(|list| list.0.id == list_id)?.0;
            Some((list.name.clone(), list.target_ms))
        })
    }

    fn condition_hour(&self) -> Option<DateTime> {
        Some(self.preview_hour_start())
    }
}

impl ClockEditorViewModel {
    pub(super) fn category(&self, id: i32) -> Option<CategoryDto> {
        self.choices
            .categories
            .with(|all| all.iter().find(|category| category.id == id).cloned())
    }

    /// Un element choisi en ligne : sa duree compte tout de suite.
    pub(super) fn learn_items(&self, slot: &ClockSlotViewModel) {
        let mut chosen = vec![(slot.media_item_id.get(), slot.media_title.get(), slot.media_duration_ms.get())];
        let branches = slot.branches.to_vec();
        chosen.extend(
            branches
                .iter()
                .map(|b| (b.media_item_id.get(), b.media_title.get(), b.media_duration_ms.get())),
        );
        let mut items = self.items.borrow_mut();
        for (id, title, duration_ms) in chosen {
            if let (Some(id), Some(duration_ms)) = (id, duration_ms) {
                items.entry(id).or_insert((title, duration_ms));
            }
        }
    }

    /// Donne au creneau et a ses cas le titre et la duree des elements connus.
    pub(super) fn tell_items(&self, slot: &ClockSlotViewModel) {
        let known = |id: Option<i64>| Some((id?, self.items.borrow().get(&id?).cloned()?));
        if let Some((id, (title, duration_ms))) = known(slot.media_item_id.get()) {
            slot.set_item_info(id, &title, Some(duration_ms));
        }
        for branch in slot.branches.to_vec() {
            if let Some((id, (title, duration_ms))) = known(branch.media_item_id.get()) {
                branch.set_item_info(id, &title, Some(duration_ms));
            }
        }
    }

    /// Elements fixes des creneaux et des cas, sans doublon.
    fn cited_items(&self) -> Vec<i64> {
        let mut cited = Vec::new();
        for slot in self.slots.to_vec() {
            match slot.kind.get() {
                ClockSlotKind::Item => cited.extend(slot.media_item_id.get()),
                ClockSlotKind::Condition => {
                    let cases = slot.branches.to_vec();
                    cited.extend(cases.iter().filter(|b| b.is_item()).filter_map(|b| b.media_item_id.get()));
                }
                _ => {}
            }
        }
        distinct(cited)
    }

    /// Categories tirees par les creneaux et les cas, sans doublon.
    fn cited_categories(&self) -> Vec<i32> {
        let id = |category: &Option<CategoryDto>| category.as_ref().map(|category| category.id);
        let slots = self.slots.to_vec();
        let mut cited: Vec<i32> = slots
            .iter()
            .filter(|s| s.shows_source())
            .filter_map(|s| s.category.with(id))
            .collect();
        for slot in slots.iter().filter(|s| s.shows_branches()) {
            let cases = slot.branches.to_vec();
            cited.extend(cases.iter().filter(|b| b.is_pick()).filter_map(|b| b.category.with(id)));
        }
        distinct(cited)
    }

    /// Demande a la mediatheque ce qui manque. Sans elle, ou sans reponse, les durees par defaut suffisent pour editer.
    pub(super) fn look_up(&self) {
        let (Some(editor), Some(media)) = (self.this.upgrade(), self.media.clone()) else {
            return;
        };
        for slot in self.slots.to_vec() {
            self.tell_items(&slot);
        }
        let (items, categories) = (self.cited_items(), self.cited_categories());
        start(async move {
            let has_items = editor.look_up_items(&media, items).await;
            let has_averages = match has_items {
                Some(_) => editor.look_up_averages(&media, categories).await,
                None => false,
            };
            if has_items == Some(true) || has_averages {
                editor.recalculate();
                editor.refresh_row_summaries();
            }
        });
    }

    /// Vrai si un element a ete appris ; `None` si la mediatheque ne repond pas.
    async fn look_up_items(&self, media: &Arc<dyn MediaStore>, ids: Vec<i64>) -> Option<bool> {
        let mut has_learnt = false;
        for id in ids {
            if self.items.borrow().contains_key(&id) || !self.items_asked.borrow_mut().insert(id) {
                continue;
            }
            let store = media.clone();
            match background(async move { store.detail(id).await }).await {
                Ok(Some(detail)) => {
                    let title = time_text::item_label(&detail.artist, &detail.title);
                    self.items.borrow_mut().insert(id, (title, detail_length(&detail)));
                    // L'horloge affichee a pu changer pendant l'appel : ses creneaux d'aujourd'hui l'apprennent.
                    for slot in self.slots.to_vec() {
                        self.tell_items(&slot);
                    }
                    has_learnt = true;
                }
                Ok(None) => {}
                Err(_) => {
                    self.items_asked.borrow_mut().remove(&id);
                    return if has_learnt { Some(true) } else { None };
                }
            }
        }
        Some(has_learnt)
    }

    async fn look_up_averages(&self, media: &Arc<dyn MediaStore>, ids: Vec<i32>) -> bool {
        let mut has_learnt = false;
        for id in ids {
            if self.category_averages.borrow().contains_key(&id) || !self.averages_asked.borrow_mut().insert(id) {
                continue;
            }
            let store = media.clone();
            let query = MediaQueryDto {
                category_id: Some(id),
                take: AVERAGED,
                ..MediaQueryDto::default()
            };
            let Ok(items) = background(async move { present(&*store, &query).await }).await else {
                self.averages_asked.borrow_mut().remove(&id);
                break;
            };
            let lengths: Vec<i64> = items.iter().map(air_length).filter(|ms| *ms > 0).map(i64::from).collect();
            if !lengths.is_empty() {
                let average = lengths.iter().sum::<i64>() / lengths.len() as i64;
                self.category_averages.borrow_mut().insert(id, average as i32);
                has_learnt = true;
            }
        }
        has_learnt
    }
}

fn distinct<T: PartialEq + Copy>(items: Vec<T>) -> Vec<T> {
    let mut kept = Vec::with_capacity(items.len());
    for item in items {
        if !kept.contains(&item) {
            kept.push(item);
        }
    }
    kept
}
