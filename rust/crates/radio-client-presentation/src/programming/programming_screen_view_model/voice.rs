//! Voix enregistrees depuis la Programmation : l'enregistreur est un autre ecran.

use std::{path::Path, rc::Rc};

use radio_contracts::{LogEntryDto, VoiceTrackScheduleItemDto, VoiceTrackScheduleKind};

use super::ProgrammingScreenViewModel;
use crate::{
    abstractions::{Answer, background, blocking, start},
    local_time::in_zone,
    programming::{ProgrammingTab, VoiceRecordingTarget, VoiceSlotRecording, voice_track_page_view_model::VoiceFileResolver},
    session::StationSession,
    view_models::{LogVoiceTrackOpener, LogVoiceTrackRequest, VoiceTrackReply},
};

/// L'ecran qui enregistre les voix. Il ne tient la Programmation que par `Weak`, et elle ne tient que lui : un ecran donne donc un petit objet qui le retrouve par
/// `Weak`.
pub trait LogVoiceRecorder {
    /// Voix libre avant, apres ou pendant une ligne.
    fn open_free(&self, request: LogVoiceTrackRequest, reply: VoiceTrackReply);

    /// Voix d'un emplacement prevu par l'horloge, ou la suite. Faux si l'enregistreur ne s'est pas ouvert ; le motif part par `reply.failed`.
    fn open_slot(&self, recording: VoiceSlotRecording) -> Answer<bool>;
}

/// L'enregistreur tel que le LOG le voit.
struct FromLog {
    screen: std::rc::Weak<ProgrammingScreenViewModel>,
    recorder: Rc<dyn LogVoiceRecorder>,
}

impl LogVoiceTrackOpener for FromLog {
    fn open(&self, request: LogVoiceTrackRequest, reply: VoiceTrackReply) {
        self.recorder.open_free(request, reply);
    }

    fn supports_slots(&self) -> bool {
        true
    }

    fn open_slot(&self, slot: LogEntryDto, hour_label: &str, reply: VoiceTrackReply) {
        if let Some(screen) = self.screen.upgrade() {
            let (recorder, hour_label) = (self.recorder.clone(), hour_label.to_owned());
            start(async move { screen.record_from_log(&*recorder, slot, hour_label, reply).await });
        }
    }
}

impl ProgrammingScreenViewModel {
    /// Branche l'enregistreur du poste ; `None` : « Enregistrer » et les menus « Voice track… » sont grises.
    pub fn set_voice_recorder(&self, recorder: Option<Rc<dyn LogVoiceRecorder>>) {
        self.log
            .set_voice_tracks(recorder.clone().map(|recorder| -> Rc<dyn LogVoiceTrackOpener> {
                Rc::new(FromLog {
                    screen: self.this.clone(),
                    recorder,
                })
            }));
        self.voice_page.set_recorder(
            recorder.map(|recorder| -> crate::programming::SlotRecorder { Rc::new(move |recording| recorder.open_slot(recording)) }),
        );
    }

    /// Emplacement choisi dans le LOG : sa voix est relue dans la liste des voix de sa journee, pour son contexte.
    async fn record_from_log(&self, recorder: &dyn LogVoiceRecorder, slot: LogEntryDto, hour_label: String, reply: VoiceTrackReply) {
        let day = in_zone(slot.hour_start_utc, self.zone).date();
        let item = match self.voice_page.resolve(slot.id, day).await {
            Ok(Some(item)) if item.editable => item,
            Ok(Some(_)) => return (reply.failed)("cette heure ne se prépare plus (chargée ou commencée)."),
            Ok(None) => {
                return (reply.failed)("emplacement introuvable dans la liste des voix (heure régénérée ?) : actualisez le LOG.");
            }
            Err(error) => return (reply.failed)(&error.to_string()),
        };
        let (applied, voices) = (reply.applied, self.voice_page.clone());
        let recording = VoiceSlotRecording {
            target: VoiceRecordingTarget::One {
                item: Box::new(item),
                hour_label,
            },
            reply: VoiceTrackReply {
                applied: Rc::new(move |hour, message| {
                    applied(hour, message);
                    if voices.schedule().is_some() {
                        let voices = voices.clone();
                        start(async move { voices.load(None).await });
                    }
                }),
                failed: reply.failed,
            },
            finished: None,
        };
        recorder.open_slot(recording).await;
    }

    /// « Ouvrir dans le LOG » : la journee, l'heure et la ligne de la voix, qui est dans la liste principale.
    pub(super) fn open_in_log(&self, item: &VoiceTrackScheduleItemDto) {
        self.is_open.set(true);
        self.selected_tab.set(ProgrammingTab::Log);
        self.log.show_main_list();
        let (log, hour, line) = (self.log.clone(), item.hour_start_utc, item.log_entry_id);
        start(async move { log.go_to_entry(hour, line).await });
    }
}

/// Fichier d'une voix : celui du voice track rendu lisible sur ce poste (rapatrie du serveur, ou partage monte), sinon celui de la ligne de log.
pub(super) fn file_resolver(session: &Rc<StationSession>) -> VoiceFileResolver {
    let (log, station) = (session.log.clone(), session.station_id);
    let session = Rc::downgrade(session);
    Rc::new(move |item| {
        let log = log.clone();
        let cues = session.upgrade().map(|session| session.media_cues());
        Box::pin(async move {
            if let Some((cues, media)) = cues.zip(item.media_item_id) {
                let cue = background(async move { cues.get(media).await }).await.ok().flatten();
                if let Some(path) = existing(cue.map(|cue| cue.file_path)).await {
                    return Some(path);
                }
            }
            let (from, id) = (item.hour_start_utc, item.log_entry_id);
            let to = from.add_ms(3_600_000);
            let hours = background(async move { log.get_hours(station, from, to).await }).await.ok()?;
            let line = hours.into_iter().flat_map(|hour| hour.entries).find(|entry| entry.id == id)?;
            let path = if item.kind == VoiceTrackScheduleKind::Overlay {
                line.overlay.map(|overlay| overlay.file_path)
            } else {
                Some(line.file_path)
            };
            existing(path).await
        })
    })
}

async fn existing(path: Option<String>) -> Option<String> {
    let path = path.filter(|path| !path.is_empty())?;
    blocking(move || Path::new(&path).is_file().then_some(path)).await?
}
