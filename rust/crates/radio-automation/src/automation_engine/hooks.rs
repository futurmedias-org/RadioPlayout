//! Elements « extraits à venir » (ADR-0029).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use radio_audio::rendering::{HookRender, HookSource};
use radio_audio::{AudioError, CancellationToken, TimeSpan};
use radio_contracts::{CuePointsDto, ItemKind};

use super::core::{Brain, Core, ms};
use super::loading::BLOCKING_HOOK;
use crate::playlist_model::{EntryRef, PlaylistEntry};
use crate::sync::{lock, spawn};

/// Montage en cours sur son propre thread ; le resultat est lu une fois.
#[derive(Default)]
pub(super) struct HookRenderTask {
    result: Mutex<Option<Option<HookRender>>>,
    done: Condvar,
}

impl HookRenderTask {
    /// `None` : pas fini, apres au plus 1,5 s d'attente si `blocking`.
    fn take(&self, blocking: bool) -> Option<Option<HookRender>> {
        let mut result = lock(&self.result);
        if blocking {
            let waited = self.done.wait_timeout_while(result, BLOCKING_HOOK, |r| r.is_none());
            result = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        result.take()
    }
}

impl Core {
    /// Lance le montage des hooks des N prochains titres (hors thread audio), puis remplace le chemin, la duree et les marqueurs de l'element quand il est pret. Vrai = pret a
    /// charger ; faux = en cours (ou saute, avec incident). `blocking` attend le rendu jusqu'a 1,5 s (lancement manuel, heure fixe).
    pub fn prepare_hook(&self, brain: &mut Brain, entry: &EntryRef, blocking: bool) -> Result<bool, AudioError> {
        let id = entry.id();
        let mut give_up = |why: &str| -> Result<bool, AudioError> {
            if brain.reported_missing.insert(id) {
                self.mark_skipped(entry, &format!("extraits à venir : {why}"), "hook")?;
            }
            Ok(false)
        };
        let Some(renderer) = self.options.hook_renderer.clone() else {
            return give_up("aucun moteur de rendu (FFmpeg absent)");
        };
        let task = match brain.hook_renders.get(&id) {
            Some(task) => task.clone(),
            None => {
                let count = entry.with(PlaylistEntry::hook_count);
                let sources: Vec<HookSource> = self.playlist.with(|list| {
                    let after = list.iter().skip_while(|e| e.id() != id).skip(1);
                    after.filter_map(|e| e.with(hook_source)).take(count.max(0) as usize).collect()
                });
                if sources.is_empty() {
                    return give_up("aucun titre suivant avec un hook");
                }
                let titles: Vec<String> = sources.iter().map(|s| s.title.clone()).collect();
                let task = Arc::new(HookRenderTask::default());
                let crossfade = ms(self.options.hook_crossfade_ms.max(0));
                spawn("Extraits a venir", false, {
                    let task = task.clone();
                    move || {
                        let render = catch_unwind(AssertUnwindSafe(|| renderer.render(&sources, crossfade, &CancellationToken::new())));
                        *lock(&task.result) = Some(render.unwrap_or_default());
                        task.done.notify_all();
                    }
                });
                brain.hook_renders.insert(id, task.clone());
                self.playlist.mutate(|list| {
                    if let Some(line) = list.iter().find(|e| e.id() == id) {
                        line.set_note(format!("extraits : {}", titles.join(" · ")));
                    }
                });
                tracing::info!(
                    "Extraits à venir #{id} : montage de {} hook(s) ({})",
                    titles.len(),
                    titles.join(", ")
                );
                task
            }
        };
        let Some(render) = task.take(blocking) else { return Ok(false) };
        brain.hook_renders.remove(&id);
        let Some(render) = render else { return give_up("rendu impossible") };
        let length = render.duration.total_milliseconds().max(1.0) as i32;
        self.playlist.mutate(|list| {
            if let Some(line) = list.iter().find(|e| e.id() == id) {
                line.update(|e| {
                    e.file_path = render.file_path.clone();
                    e.duration_ms = length;
                    e.cues = CuePointsDto {
                        cue_out_ms: Some(length),
                        segue_ms: Some(length),
                        ..Default::default()
                    };
                    e.fade_out_ms = 0;
                });
            }
        });
        tracing::info!("Extraits à venir #{id} : montage pret, {length} ms ({})", render.file_path);
        Ok(true)
    }
}

/// Le hook d'une musique en attente, s'il dure plus de 200 ms.
fn hook_source(e: &PlaylistEntry) -> Option<HookSource> {
    let (from, to) = (e.cues.hook_in_ms?, e.cues.hook_out_ms?);
    let usable = e.is_pending() && e.kind == ItemKind::Music && !e.is_hook_placeholder() && to > from + 200;
    usable.then(|| HookSource {
        file_path: e.file_path.clone(),
        hook_in: TimeSpan::from_millis(from.into()),
        hook_out: TimeSpan::from_millis(to.into()),
        title: e.title.clone(),
        artist: e.artist.clone(),
    })
}
