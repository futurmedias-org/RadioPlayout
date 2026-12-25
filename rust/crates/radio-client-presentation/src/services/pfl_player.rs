use std::{path::Path, rc::Rc, sync::Arc};

use radio_client_core::{Result, cue_store::CueAudition};
use radio_contracts::MediaCueDto;

use crate::{
    abstractions::{Answer, blocking},
    view_models::PlaylistItemViewModel,
};

/// Pre-ecoute (PFL) d'une ligne de playlist sur le bus casque : jamais a l'antenne.
pub trait PflPlayer {
    fn is_available(&self) -> bool;
    fn is_playing(&self) -> bool;

    /// Faux si le fichier n'est pas lisible depuis ce poste.
    fn play(&self, item: &Rc<PlaylistItemViewModel>) -> Answer<Result<bool>>;
    fn stop(&self);
}

/// Marqueurs d'un media.
pub type CueReader = Rc<dyn Fn(i64) -> Answer<Result<Option<MediaCueDto>>>>;
/// Chemin local d'une ligne (lettre reseau ou telechargement).
pub type FileResolver = Rc<dyn Fn(&Rc<PlaylistItemViewModel>) -> Answer<Result<Option<String>>>>;

/// PFL sur l'auditionneur de cue : lecture du cue-in au cue-out.
pub struct AuditionPflPlayer {
    audition: Arc<dyn CueAudition>,
    cues: CueReader,
    resolve: FileResolver,
}

impl AuditionPflPlayer {
    pub fn new(audition: Arc<dyn CueAudition>, cues: CueReader, resolve: FileResolver) -> Rc<Self> {
        Rc::new(Self { audition, cues, resolve })
    }
}

impl PflPlayer for AuditionPflPlayer {
    fn is_available(&self) -> bool {
        self.audition.is_available()
    }

    fn is_playing(&self) -> bool {
        self.audition.is_playing()
    }

    fn play(&self, item: &Rc<PlaylistItemViewModel>) -> Answer<Result<bool>> {
        if !self.is_available() {
            return Box::pin(async { Ok(false) });
        }
        let (audition, cues, resolve, item) = (self.audition.clone(), self.cues.clone(), self.resolve.clone(), item.clone());
        Box::pin(async move {
            let cue = cues(item.media_item_id.unwrap_or(item.id)).await.ok().flatten();
            let resolved = resolve(&item).await.ok().flatten();
            let Some(path) = resolved.or_else(|| Some(cue.as_ref()?.file_path.clone())).filter(|p| !p.is_empty()) else {
                return Ok(false);
            };
            let started = blocking(move || {
                if !Path::new(&path).is_file() {
                    return Ok(false);
                }
                let gain = cue.as_ref().and_then(|c| c.replay_gain_db).unwrap_or(0.0) as f32;
                let effective = cue.map(|c| c.effective).unwrap_or_default();
                audition.play(&path, effective.cue_in_ms, effective.cue_out_ms, gain).map(|()| true)
            });
            started.await.unwrap_or(Ok(false))
        })
    }

    fn stop(&self) {
        self.audition.stop();
    }
}
