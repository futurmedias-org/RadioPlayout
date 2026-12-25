//! Porte de `MediaCueService.cs`.

use std::path::Path;
use std::sync::{Arc, LazyLock};

use radio_audio::CancellationToken;
use radio_audio::analysis::AudioAnalyzer;
use radio_contracts::{CuePointsDto, DateTime, ManualCuesDto, MediaCueDto, WaveformDto, cue_none_rules, cue_rules};
use radio_server_data::scanning::MediaScanner;
use radio_server_data::{DbError, MediaItem, RadioDb, RadioDbContext, Tracked, params};
use tokio::sync::Semaphore;

use crate::error::{CoreError, Result};
use crate::support::CancelOnDrop;

/// Analyses a la demande a la fois, dans tout le processus.
static ANALYSIS_GATE: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));

/// Lecture / ecriture des marqueurs d'un element pour l'editeur de cue. Les marqueurs manuels sont valides ([`cue_rules`]) avant ecriture ; `None` = retour a
/// la valeur automatique ; `no_intro` / `no_outro` / `no_segue` (contrat 1.37) = « aucun », `None` = inchange. Ecriture directe (action d'operateur, la base
/// doit repondre) : pas de differe ici.
///
/// Forme d'onde a la demande : un element jamais analyse (import mAirList avant le scan, fichier pose a la main) dont le fichier est present est analyse a la
/// premiere ouverture et le resultat garde en base ; deux analyses a la fois au plus.
#[derive(Clone)]
pub struct MediaCueService {
    db: RadioDb,
    analyzer: Option<Arc<AudioAnalyzer>>,
}

impl MediaCueService {
    pub fn new(db: &RadioDb, analyzer: Option<Arc<AudioAnalyzer>>) -> Self {
        MediaCueService { db: db.clone(), analyzer }
    }

    pub async fn get(&self, media_item_id: i64) -> std::result::Result<Option<MediaCueDto>, DbError> {
        Ok(self.analyzed(media_item_id).await?.as_ref().map(Self::to_dto))
    }

    pub async fn waveform(&self, media_item_id: i64) -> std::result::Result<Option<WaveformDto>, DbError> {
        Ok(self.analyzed(media_item_id).await?.as_ref().and_then(waveform_of))
    }

    async fn analyzed(&self, id: i64) -> std::result::Result<Option<MediaItem>, DbError> {
        let mut db = self.db.context();
        let Some(mut m) = db.query::<MediaItem>().filter("`Id` = ?", params![id]).tracked_first().await? else {
            return Ok(None);
        };
        self.ensure_analyzed(&mut db, &mut m).await;
        Ok(Some(m.into_inner()))
    }

    /// Analyse a la demande (sonie, marqueurs automatiques, forme d'onde). Un echec laisse l'element tel quel : le scan complet repassera.
    async fn ensure_analyzed(&self, db: &mut RadioDbContext, m: &mut Tracked<MediaItem>) {
        let Some(analyzer) = &self.analyzer else { return };
        if m.waveform_peaks.is_some() || m.is_missing || m.file_path.is_empty() || !Path::new(&m.file_path).is_file() {
            return;
        }
        // Le semaphore n'est jamais ferme.
        let Ok(permit) = Arc::clone(&ANALYSIS_GATE).acquire_owned().await else {
            return;
        };
        let stop = CancelOnDrop(CancellationToken::new());
        let analysis = tokio::task::spawn_blocking({
            let (analyzer, path, stop) = (Arc::clone(analyzer), m.file_path.clone(), stop.0.clone());
            move || {
                let _permit = permit;
                analyzer.analyze_file(&path, &stop)
            }
        });
        let failure = match analysis.await {
            Ok(Ok(result)) => {
                MediaScanner::apply_analysis(m, result);
                m.updated_at = DateTime::utc_now();
                match db.update(m).await {
                    Ok(()) => {
                        tracing::info!("Analyse a la demande : {} ({})", m.title, m.file_path);
                        return;
                    }
                    Err(error) => error.to_string(),
                }
            }
            Ok(Err(error)) => error.to_string(),
            Err(error) => error.to_string(),
        };
        tracing::warn!("Analyse a la demande impossible : {} : {failure}", m.file_path);
    }

    /// Enregistre les surcharges manuelles. [`CoreError::Argument`] si les marqueurs effectifs sont incoherents, [`CoreError::NotFound`] si l'element n'existe
    /// pas.
    pub async fn save(&self, media_item_id: i64, manual: &ManualCuesDto) -> Result<MediaCueDto> {
        let mut db = self.db.context();
        let found = db
            .query::<MediaItem>()
            .filter("`Id` = ?", params![media_item_id])
            .tracked_first()
            .await?;
        let mut m = found.ok_or_else(|| CoreError::NotFound(format!("Element {media_item_id} introuvable")))?;
        // « Aucun » (contrat 1.37) : `None` = inchange (poste plus ancien) ; une valeur manuelle du meme marqueur l'emporte et l'efface.
        let no_intro = cue_none_rules::merge(manual.intro_end_ms, manual.no_intro, m.no_intro);
        let no_outro = cue_none_rules::merge(manual.outro_start_ms, manual.no_outro, m.no_outro);
        let no_segue = cue_none_rules::merge(manual.segue_ms, manual.no_segue, m.no_segue);
        let merged = ManualCuesDto {
            no_intro: Some(no_intro),
            no_outro: Some(no_outro),
            no_segue: Some(no_segue),
            ..manual.clone()
        };
        let effective = cue_rules::effective(&Self::auto_cues(&m), &merged, m.duration_ms);
        let errors = cue_rules::validate(&effective, m.duration_ms);
        if !errors.is_empty() {
            return Err(CoreError::Argument(errors.join(" ")));
        }

        m.cue_in_ms = manual.cue_in_ms;
        m.cue_out_ms = manual.cue_out_ms;
        m.intro_end_ms = manual.intro_end_ms;
        m.outro_start_ms = manual.outro_start_ms;
        m.segue_ms = manual.segue_ms;
        m.fade_in_ms = manual.fade_in_ms;
        m.fade_out_ms = manual.fade_out_ms;
        m.gain_override_db = manual.gain_override_db;
        m.intro2_ms = manual.intro2_ms;
        m.intro3_ms = manual.intro3_ms;
        m.hook_in_ms = manual.hook_in_ms;
        m.hook_fade_ms = manual.hook_fade_ms;
        m.hook_out_ms = manual.hook_out_ms;
        m.loop_in_ms = manual.loop_in_ms;
        m.loop_out_ms = manual.loop_out_ms;
        m.anchor_ms = manual.anchor_ms;
        m.no_intro = no_intro;
        m.no_outro = no_outro;
        m.no_segue = no_segue;
        m.updated_at = DateTime::utc_now();
        db.update(&mut m).await?;
        Ok(Self::to_dto(&m))
    }

    pub fn auto_cues(m: &MediaItem) -> CuePointsDto {
        CuePointsDto {
            cue_in_ms: m.auto_cue_in_ms.unwrap_or(0),
            cue_out_ms: m.auto_cue_out_ms.or((m.duration_ms > 0).then_some(m.duration_ms)),
            outro_start_ms: m.auto_outro_start_ms,
            segue_ms: m.auto_segue_ms,
            fade_in_ms: m.auto_fade_in_ms,
            gain_db: m.replay_gain_db.unwrap_or(0.0) as f32,
            hook_in_ms: m.auto_hook_in_ms,
            hook_out_ms: m.auto_hook_out_ms,
            hook_fade_ms: m.auto_hook_in_ms.map(|_| 1500),
            ..Default::default()
        }
    }

    pub fn manual_cues(m: &MediaItem) -> ManualCuesDto {
        ManualCuesDto {
            cue_in_ms: m.cue_in_ms,
            cue_out_ms: m.cue_out_ms,
            intro_end_ms: m.intro_end_ms,
            outro_start_ms: m.outro_start_ms,
            segue_ms: m.segue_ms,
            fade_in_ms: m.fade_in_ms,
            fade_out_ms: m.fade_out_ms,
            gain_override_db: m.gain_override_db,
            intro2_ms: m.intro2_ms,
            intro3_ms: m.intro3_ms,
            hook_in_ms: m.hook_in_ms,
            hook_fade_ms: m.hook_fade_ms,
            hook_out_ms: m.hook_out_ms,
            loop_in_ms: m.loop_in_ms,
            loop_out_ms: m.loop_out_ms,
            anchor_ms: m.anchor_ms,
            no_intro: Some(m.no_intro),
            no_outro: Some(m.no_outro),
            no_segue: Some(m.no_segue),
        }
    }

    pub fn to_dto(m: &MediaItem) -> MediaCueDto {
        let auto = Self::auto_cues(m);
        let manual = Self::manual_cues(m);
        MediaCueDto {
            media_item_id: m.id,
            title: m.title.clone(),
            artist: m.artist.clone(),
            file_path: m.file_path.clone(),
            duration_ms: m.duration_ms,
            effective: cue_rules::effective(&auto, &manual, m.duration_ms),
            auto,
            manual,
            loudness_lufs: m.loudness_lufs,
            replay_gain_db: m.replay_gain_db,
            waveform: waveform_of(m),
        }
    }
}

fn waveform_of(m: &MediaItem) -> Option<WaveformDto> {
    Some(WaveformDto {
        duration_ms: m.duration_ms,
        ms_per_column: m.waveform_ms_per_column,
        peaks: m.waveform_peaks.clone()?,
    })
}
