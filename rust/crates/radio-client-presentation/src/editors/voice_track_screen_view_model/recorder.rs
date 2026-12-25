//! Ce qui demande une voix : la playlist d'antenne et la Programmation. L'ecran s'affiche quand la prise est ouverte.

use std::rc::{Rc, Weak};

use super::{Line, VoiceTrackScreenViewModel};
use crate::{
    abstractions::{Answer, start},
    programming::{LogVoiceRecorder, VoiceSlotRecording},
    shell::{Severity, ShellViewModel, ToastShow},
    view_models::{LogVoiceTrackRequest, VoiceTrackReply},
};

#[derive(Debug)]
pub(super) struct Recorder {
    screen: Weak<VoiceTrackScreenViewModel>,
    shell: Weak<ShellViewModel>,
}

impl Recorder {
    pub(super) fn new(screen: &Weak<VoiceTrackScreenViewModel>, shell: &Rc<ShellViewModel>) -> Rc<Self> {
        Rc::new(Self {
            screen: screen.clone(),
            shell: Rc::downgrade(shell),
        })
    }

    /// L'ecran, s'il est libre. Une prise deja en cours est ramenee devant.
    fn free(&self) -> Option<(Rc<VoiceTrackScreenViewModel>, Rc<ShellViewModel>)> {
        let (screen, shell) = self.screen.upgrade().zip(self.shell.upgrade())?;
        if screen.is_busy_with_take() {
            shell.navigate("voicetrack");
            shell.toasts.show(
                "Une prise est déjà en cours",
                Severity::Info,
                Some("Validez-la ou abandonnez-la avant d'en commencer une autre."),
            );
            return None;
        }
        Some((screen, shell))
    }

    pub(super) async fn open_between(&self, previous: Option<Line>, next: Option<Line>) {
        let Some((screen, shell)) = self.free() else { return };
        if screen.open_between(previous, next, shell.origin()).await {
            shell.navigate("voicetrack");
        }
    }

    pub(super) async fn open_over(&self, host: Line) {
        let Some((screen, shell)) = self.free() else { return };
        if screen.open_over(host, shell.origin()).await {
            shell.navigate("voicetrack");
        }
    }
}

impl LogVoiceRecorder for Recorder {
    fn open_free(&self, request: LogVoiceTrackRequest, reply: VoiceTrackReply) {
        let Some((screen, shell)) = self.free() else { return };
        start(async move {
            if screen.open_log(request, reply, shell.origin()).await {
                shell.navigate("voicetrack");
            }
        });
    }

    /// Le bilan d'une suite et le motif d'un echec s'ecrivent aussi en bandeau.
    fn open_slot(&self, recording: VoiceSlotRecording) -> Answer<bool> {
        let Some((screen, shell)) = self.free() else {
            return Box::pin(async { false });
        };
        let (failed, finished) = (recording.reply.failed.clone(), recording.finished.clone());
        let (toasts, summaries) = (shell.toasts.clone(), shell.toasts.clone());
        let told = VoiceSlotRecording {
            reply: VoiceTrackReply {
                applied: recording.reply.applied.clone(),
                failed: Rc::new(move |reason| {
                    failed(reason);
                    toasts.show("Voice track impossible", Severity::Warning, Some(reason));
                }),
            },
            finished: Some(Rc::new(move |summary| {
                if let Some(finished) = &finished {
                    finished(summary);
                }
                summaries.show(summary, Severity::Info, None);
            })),
            target: recording.target,
        };
        Box::pin(async move {
            let is_open = screen.open_slot(told, shell.origin()).await;
            if is_open {
                shell.navigate("voicetrack");
            }
            is_open
        })
    }
}
