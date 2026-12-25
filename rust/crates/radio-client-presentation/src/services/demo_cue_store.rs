//! Marqueurs de demonstration des lignes de playlist, et pre-ecoute absente. Porte de `DemoCueStore.cs`.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use radio_audio::TimeSpan;
use radio_client_core::cue_store::{CueAudition, CueStore};
use radio_client_core::{Error, Result};
use radio_contracts::{CuePointsDto, ManualCuesDto, MediaCueDto, WaveformDto, cue_none_rules, cue_rules};

use crate::dotnet_random::DotnetRandom;
use crate::support::lock;

/// Une colonne d'onde toutes les 20 ms.
pub(crate) const MS_PER_COLUMN: i32 = 20;

/// Forme d'onde synthetique deterministe, marqueurs automatiques plausibles, surcharges manuelles gardees le temps de la session. Cle : la ligne de playlist.
#[derive(Debug, Default)]
pub struct DemoCueStore {
    items: Mutex<HashMap<i64, MediaCueDto>>,
}

impl DemoCueStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, id: i64, title: &str, artist: &str, duration: TimeSpan, file_path: Option<&str>) {
        let duration_ms = duration.total_milliseconds() as i32;
        let auto = CuePointsDto {
            cue_in_ms: 180,
            cue_out_ms: Some(duration_ms.wrapping_sub(250)),
            outro_start_ms: Some(duration_ms.wrapping_sub(4000)),
            segue_ms: Some(duration_ms.wrapping_sub(3000)),
            gain_db: -4.2,
            ..Default::default()
        };
        let manual = ManualCuesDto::default();
        let item = MediaCueDto {
            media_item_id: id,
            title: title.to_owned(),
            artist: artist.to_owned(),
            file_path: file_path.unwrap_or_default().to_owned(),
            duration_ms,
            effective: cue_rules::effective(&auto, &manual, duration_ms),
            auto,
            manual,
            loudness_lufs: Some(-12.8),
            replay_gain_db: Some(4.2),
            waveform: Some(WaveformDto {
                duration_ms,
                ms_per_column: MS_PER_COLUMN,
                peaks: synthesize_peaks((id as i32).wrapping_mul(7919), duration_ms),
            }),
        };
        lock(&self.items).insert(id, item);
    }
}

#[async_trait]
impl CueStore for DemoCueStore {
    async fn get(&self, media_item_id: i64) -> Result<Option<MediaCueDto>> {
        Ok(lock(&self.items).get(&media_item_id).cloned())
    }

    async fn save(&self, media_item_id: i64, manual: &ManualCuesDto) -> Result<MediaCueDto> {
        let mut items = lock(&self.items);
        let item = items
            .get_mut(&media_item_id)
            .ok_or_else(|| Error::InvalidArgument(format!("élément #{media_item_id} introuvable")))?;
        *item = saved(item, manual)?;
        Ok(item.clone())
    }
}

/// La fiche avec ses nouveaux marqueurs manuels, ou ce qui ne va pas.
pub(crate) fn saved(item: &MediaCueDto, manual: &ManualCuesDto) -> Result<MediaCueDto> {
    let manual = keep_none(manual, &item.manual);
    let effective = cue_rules::effective(&item.auto, &manual, item.duration_ms);
    let errors = cue_rules::validate(&effective, item.duration_ms);
    if !errors.is_empty() {
        return Err(Error::InvalidArgument(errors.join(" ")));
    }
    Ok(MediaCueDto {
        manual,
        effective,
        ..item.clone()
    })
}

/// « Aucun » enregistre comme le serveur 1.37 : un drapeau absent garde l'etat enregistre, une valeur manuelle l'efface.
fn keep_none(manual: &ManualCuesDto, stored: &ManualCuesDto) -> ManualCuesDto {
    let merge = |value, asked, kept: Option<bool>| Some(cue_none_rules::merge(value, asked, kept == Some(true)));
    ManualCuesDto {
        no_intro: merge(manual.intro_end_ms, manual.no_intro, stored.no_intro),
        no_outro: merge(manual.outro_start_ms, manual.no_outro, stored.no_outro),
        no_segue: merge(manual.segue_ms, manual.no_segue, stored.no_segue),
        ..manual.clone()
    }
}

/// Onde synthetique (un pic toutes les 20 ms, montee de 2 %, descente de 4 %) : meme graine, meme onde.
pub fn synthesize_peaks(seed: i32, duration_ms: i32) -> Vec<u8> {
    let mut rng = DotnetRandom::new(seed);
    let columns = (duration_ms / MS_PER_COLUMN).max(1);
    let mut level = 0.2f64;
    (0..columns)
        .map(|i| {
            level = (level + (rng.next_double() - 0.5) * 0.08).clamp(0.05, 1.0);
            let t = f64::from(i) / f64::from(columns);
            let fade = (t / 0.02).min((1.0 - t) / 0.04).min(1.0);
            ((level * (0.7 + 0.3 * rng.next_double()) * fade).clamp(0.0, 1.0) * 255.0) as u8
        })
        .collect()
}

/// Pre-ecoute indisponible : poste sans audio configure, maquette sans fichiers.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoAudition;

impl CueAudition for NoAudition {
    fn play(&self, _path: &str, _start_ms: i32, _end_ms: Option<i32>, _gain_db: f32) -> Result<()> {
        Ok(())
    }

    fn stop(&self) {}

    fn is_playing(&self) -> bool {
        false
    }

    fn position_ms(&self) -> i32 {
        0
    }

    fn is_available(&self) -> bool {
        false
    }

    fn peak(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
}
