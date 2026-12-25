//! Lignes de la playlist et du LOG en elements ecoutables sur ce poste : marqueurs, fichier et onde par le magasin de reperes.

use std::sync::Arc;

use radio_automation::PlaylistEntry;
use radio_client_core::cue_store::CueStore;
use radio_contracts::{CuePointsDto, LogEntryDto, MediaCueDto, VoiceOverlayDto, VoiceTrackContextDto, WaveformDto};

use super::VoiceTrackScreenViewModel;
use crate::{
    abstractions::background,
    programming::context_entry,
    view_models::{PlaylistItemViewModel, kind_of},
};

pub(super) type Heard = (PlaylistEntry, Option<WaveformDto>);

const FADE_OUT_MS: i32 = 3000;

/// Une fiche qui ne se lit pas laisse la voix se poser, sans onde ni fichier local.
async fn read(store: Arc<dyn CueStore>, media: Option<i64>) -> Option<MediaCueDto> {
    let media = media?;
    background(async move { store.get(media).await }).await.ok().flatten()
}

fn local_file(cue: Option<&MediaCueDto>) -> Option<String> {
    cue.map(|cue| cue.file_path.clone()).filter(|path| !path.is_empty())
}

impl VoiceTrackScreenViewModel {
    /// Ligne de la playlist d'antenne. En telecommande, son fichier se rapatrie d'abord.
    pub(super) async fn playlist_entry(&self, item: &PlaylistItemViewModel) -> Heard {
        let cue = read(self.session.cues.clone(), Some(item.media_item_id.unwrap_or(item.id))).await;
        let duration_ms = item.duration.total_milliseconds() as i32;
        let (intro_ms, outro_ms) = (item.intro.total_milliseconds() as i32, item.outro.total_milliseconds() as i32);
        let played = item.cues.borrow().clone();
        let cues = played
            .or_else(|| cue.as_ref().map(|cue| cue.effective.clone()))
            .unwrap_or_else(|| CuePointsDto {
                cue_out_ms: Some(duration_ms),
                intro_end_ms: (intro_ms > 0).then_some(intro_ms),
                outro_start_ms: (outro_ms > 0).then_some(duration_ms - outro_ms),
                segue_ms: Some(duration_ms - FADE_OUT_MS),
                ..CuePointsDto::default()
            });
        let entry = PlaylistEntry {
            id: item.id,
            media_item_id: item.media_item_id,
            kind: kind_of(item.type_),
            title: item.title.clone(),
            artist: item.artist.clone(),
            file_path: local_file(cue.as_ref()).unwrap_or_else(|| item.file_path.clone()),
            duration_ms,
            fade_out_ms: cues.fade_out_ms.unwrap_or(FADE_OUT_MS),
            cues,
            ..PlaylistEntry::default()
        };
        (entry, cue.and_then(|cue| cue.waveform))
    }

    /// Ligne d'une heure planifiee, avec ses marqueurs : ce sont eux qui joueront.
    pub(super) async fn log_entry(&self, line: &LogEntryDto) -> Heard {
        let cue = read(self.session.media_cues(), line.media_item_id).await;
        let entry = PlaylistEntry {
            id: line.id,
            media_item_id: line.media_item_id,
            kind: line.kind,
            title: line.title.clone(),
            artist: line.artist.clone(),
            file_path: local_file(cue.as_ref()).unwrap_or_else(|| line.file_path.clone()),
            duration_ms: line.duration_ms,
            cues: line.cues.clone(),
            fade_out_ms: line.cues.fade_out_ms.unwrap_or(FADE_OUT_MS),
            ..PlaylistEntry::default()
        };
        (entry, cue.and_then(|cue| cue.waveform))
    }

    /// Voisin d'un emplacement ; le precedent d'un emplacement rempli porte ses marqueurs d'avant la prise.
    pub(super) async fn context_entry(&self, context: Option<&VoiceTrackContextDto>) -> Option<Heard> {
        let context = context?;
        let cue = read(self.session.media_cues(), context.media_item_id).await;
        let entry = PlaylistEntry {
            file_path: local_file(cue.as_ref()).unwrap_or_default(),
            ..context_entry(context)
        };
        Some((entry, cue.and_then(|cue| cue.waveform)))
    }

    /// Voix deja posee : son fichier rendu lisible sur ce poste, et son onde.
    pub(super) async fn placed_voice(&self, voice: Option<VoiceOverlayDto>) -> (Option<VoiceOverlayDto>, Option<WaveformDto>) {
        let Some(mut voice) = voice else { return (None, None) };
        let cue = read(self.session.media_cues(), voice.media_item_id).await;
        if let Some(file) = local_file(cue.as_ref()) {
            voice.file_path = file;
        }
        (Some(voice), cue.and_then(|cue| cue.waveform))
    }
}
