//! Marqueurs de demonstration des elements de la mediatheque. Porte de `DemoMediaCueStore.cs`.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use radio_client_core::cue_store::CueStore;
use radio_client_core::media_store::MediaStore;
use radio_client_core::{Error, Result};
use radio_contracts::{CuePointsDto, ManualCuesDto, MediaCueDto, WaveformDto, cue_rules};

use super::demo_cue_store::{MS_PER_COLUMN, saved, synthesize_peaks};
use crate::support::lock;

/// Cle : l'identifiant de media, comme l'API du serveur (`DemoCueStore` est range par ligne de playlist). Marqueurs automatiques de la fiche, onde synthetique ; un element
/// jamais analyse (sans sonie) n'a pas d'onde. Les surcharges manuelles vivent le temps de la session.
pub struct DemoMediaCueStore {
    media: Arc<dyn MediaStore>,
    items: Mutex<HashMap<i64, MediaCueDto>>,
}

impl DemoMediaCueStore {
    pub fn new(media: Arc<dyn MediaStore>) -> Self {
        DemoMediaCueStore {
            media,
            items: Mutex::default(),
        }
    }
}

impl fmt::Debug for DemoMediaCueStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DemoMediaCueStore")
            .field("items", &lock(&self.items).len())
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl CueStore for DemoMediaCueStore {
    async fn get(&self, media_item_id: i64) -> Result<Option<MediaCueDto>> {
        if let Some(known) = lock(&self.items).get(&media_item_id) {
            return Ok(Some(known.clone()));
        }
        let Some(d) = self.media.detail(media_item_id).await? else {
            return Ok(None);
        };
        let duration_ms = d.duration_ms.max(1000);
        let auto = CuePointsDto {
            cue_out_ms: Some(d.cues.cue_out_ms.unwrap_or(duration_ms)),
            ..d.cues
        };
        let seed = (media_item_id.wrapping_mul(104_729) % i64::from(i32::MAX)) as i32;
        let manual = ManualCuesDto::default();
        let item = MediaCueDto {
            media_item_id: d.id,
            title: d.title,
            artist: d.artist,
            file_path: d.file_path,
            duration_ms,
            effective: cue_rules::effective(&auto, &manual, duration_ms),
            auto,
            manual,
            waveform: d.loudness_lufs.map(|_| WaveformDto {
                duration_ms,
                ms_per_column: MS_PER_COLUMN,
                peaks: synthesize_peaks(seed, duration_ms),
            }),
            loudness_lufs: d.loudness_lufs,
            replay_gain_db: d.replay_gain_db,
        };
        // Une surcharge enregistree entre-temps gagne.
        Ok(Some(lock(&self.items).entry(media_item_id).or_insert(item).clone()))
    }

    async fn save(&self, media_item_id: i64, manual: &ManualCuesDto) -> Result<MediaCueDto> {
        let known = self.get(media_item_id).await?;
        let known = known.ok_or_else(|| Error::InvalidOperation(format!("élément #{media_item_id} introuvable")))?;
        let mut items = lock(&self.items);
        let item = items.entry(media_item_id).or_insert(known);
        *item = saved(item, manual)?;
        Ok(item.clone())
    }
}
